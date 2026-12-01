use arcweft_bundle::{BundleArtifact, BundleVirtualFileRef, BundleVirtualFileSpace};
use arcweft_bundle_assets::BundleAssetResolver;
use arcweft_core::entry::RuntimeSchemaLimits;
use arcweft_core::step::{
    RuntimeHostCallError, RuntimeHostCallErrorKind, RuntimeHostCallRequest, RuntimeHostCallResult,
};
use arcweft_core::task::{
    BoundTaskOutcome, GenerationId, HostTaskRequest, ProgramTaskPublicationBatch,
    RuntimeProgramOwner, RuntimeTaskIngress, RuntimeTaskPublication, TaskEventKind,
    TaskOutcomeContract,
};
use arcweft_core::value::{RuntimeBundleAssetContext, RuntimeValue};
use arcweft_host_adapter::{
    HostAdapterRegistry, HostSystemInfo, HostTaskCompletion, SystemInfoAdapter,
};
use arcweft_runtime_driver::task::HostTaskDispatch;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// Browser host task broker for the synchronous embedded-VFS MVP slice.
///
/// Fetch, `IndexedDB`, `WebAudio`, and nested Wasm are explicit post-MVP adapters.
/// Unsupported calls produce deterministic task errors instead of being ignored.
#[derive(Debug)]
pub struct BrowserTaskBroker {
    adapters: HostAdapterRegistry,
    catalogs: BTreeMap<GenerationId, BrowserHostCatalog>,
    written_files: BTreeMap<String, Vec<u8>>,
    asset_resolver: BundleAssetResolver,
    queued_task_events: Vec<RuntimeTaskIngress>,
    queued_host_call_results: Vec<RuntimeHostCallResult>,
    program_dispatches: BTreeMap<arcweft_core::task::TaskId, HostTaskDispatch>,
}

#[derive(Debug)]
struct BrowserHostCatalog {
    allowed_calls: BTreeSet<String>,
    artifact: BundleArtifact,
}

#[derive(Clone, Debug, Error, PartialEq)]
pub enum BrowserHostTaskError {
    #[error(transparent)]
    TaskCompletion(#[from] arcweft_core::task::TaskCompletionError),
    #[error(transparent)]
    TaskOutcome(#[from] arcweft_core::task::TaskOutcomeValueError),
    #[error(transparent)]
    TaskOutcomeBinding(#[from] arcweft_core::task::TaskOutcomeBindingError),
    #[error("host call `{0}` is not declared by the dispatch generation's bundle manifests")]
    UndeclaredHostCall(String),
    #[error("browser MVP does not implement host call `{0}`")]
    UnsupportedHostCall(String),
    #[error("browser host call `{call}` failed: {message}")]
    HostTaskFailed { call: String, message: String },
    #[error("virtual path must be relative, normalized, and use asset/save/temp/export")]
    InvalidVirtualPath,
    #[error("virtual file `{0}` was not found")]
    MissingVirtualFile(String),
    #[error("virtual file `{0}` is not valid UTF-8")]
    InvalidUtf8(String),
    #[error("asset virtual files are read-only")]
    ReadOnlyAsset,
    #[error("failed to initialize the bundle asset resolver: {0}")]
    AssetResolver(String),
    #[error("no browser host catalog is installed for dispatch generation {0:?}")]
    MissingDispatchGeneration(GenerationId),
}

impl BrowserTaskBroker {
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn audio_artifact(
        &self,
        context: RuntimeBundleAssetContext,
    ) -> Option<BundleArtifact> {
        self.asset_resolver.artifact_for_context(context).ok()
    }

    pub fn from_bundle(
        artifact: BundleArtifact,
        context: RuntimeBundleAssetContext,
    ) -> Result<Self, BrowserHostTaskError> {
        // This synchronous broker exposes one cooperative execution lane.
        let adapters = HostAdapterRegistry::builder()
            .register(SystemInfoAdapter::new(HostSystemInfo {
                physical_cores: 1,
                logical_threads: 1,
                available_parallelism: 1,
            }))
            .expect("the standard SystemInfo manifest has valid unique calls")
            .build();
        let mut broker = Self {
            adapters,
            catalogs: BTreeMap::new(),
            written_files: BTreeMap::new(),
            asset_resolver: BundleAssetResolver::new(),
            queued_task_events: Vec::new(),
            queued_host_call_results: Vec::new(),
            program_dispatches: BTreeMap::new(),
        };
        broker.install_bundle(context, artifact)?;
        Ok(broker)
    }

    /// Stages a generation's accepted virtual files and host capability set.
    pub(crate) fn install_bundle(
        &mut self,
        context: RuntimeBundleAssetContext,
        artifact: BundleArtifact,
    ) -> Result<(), BrowserHostTaskError> {
        let bundle = artifact.bundle();
        let allowed_calls = bundle
            .manifest
            .required_host_calls
            .iter()
            .cloned()
            .chain(
                bundle
                    .adapter_manifests
                    .iter()
                    .flat_map(|manifest| manifest.host_calls.iter().map(|call| call.id.clone())),
            )
            .collect();
        for file in &bundle.virtual_files {
            validate_virtual_path(&virtual_file_key(file.space, &file.path))?;
        }
        self.asset_resolver
            .bind_generation(context, artifact.clone())
            .map_err(|error| BrowserHostTaskError::AssetResolver(error.to_string()))?;
        self.catalogs.insert(
            context.generation(),
            BrowserHostCatalog {
                allowed_calls,
                artifact,
            },
        );
        Ok(())
    }

    /// Removes the unpublished host resources after a rejected transaction.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn discard_bundle(
        &mut self,
        generation: GenerationId,
    ) -> Result<(), BrowserHostTaskError> {
        self.asset_resolver
            .retire_generation(generation)
            .map_err(|error| BrowserHostTaskError::AssetResolver(error.to_string()))?;
        self.catalogs.remove(&generation);
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn retain_session_artifacts(
        &mut self,
        session: &arcweft_runtime_driver::session::BundleSession,
    ) -> Result<(), BrowserHostTaskError> {
        let released = self
            .catalogs
            .iter()
            .filter(|(id, catalog)| {
                session.asset_artifact_identity_for_generation(**id)
                    != Some(catalog.artifact.artifact_identity())
            })
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in released {
            self.discard_bundle(id)?;
        }
        Ok(())
    }

    /// Resolves currently supported work and queues task events for the next VM
    /// step. The return value is a queue count, not a claim that the VM has
    /// already consumed those completions.
    pub fn queue_dispatches(
        &mut self,
        dispatches: Vec<HostTaskDispatch>,
        mut program_for_dispatch: impl FnMut(&HostTaskDispatch) -> Option<RuntimeProgramOwner>,
    ) -> usize {
        let events = dispatches
            .into_iter()
            .filter_map(|dispatch| {
                let owner = match &dispatch.task.spec().outcome {
                    TaskOutcomeContract::Standalone { .. } => None,
                    TaskOutcomeContract::Program { .. } => program_for_dispatch(&dispatch),
                };
                if matches!(
                    &dispatch.task.spec().request,
                    arcweft_core::task::TaskRequest::Program(_)
                ) {
                    let task_id = dispatch.task.task_id();
                    if let Err(error) = BoundTaskOutcome::bind_submission(
                        &dispatch.task,
                        owner,
                        RuntimeSchemaLimits::engine_default(),
                    ) {
                        return Some(dispatch.failed(error.to_string()));
                    }
                    if let Some(pending) = self.program_dispatches.get(&task_id) {
                        if pending.identity() == dispatch.identity()
                            && pending.last_publication_revision
                                == dispatch.last_publication_revision
                            && pending.task.spec().same_join_contract(dispatch.task.spec())
                        {
                            return None;
                        }
                        return Some(
                            dispatch
                                .failed("program task dispatch conflicts with its active owner"),
                        );
                    }
                    self.program_dispatches.insert(task_id, dispatch);
                    return None;
                }
                let kind = self.resolve(&dispatch, owner).unwrap_or_else(|error| {
                    TaskEventKind::InfrastructureFailure(
                        arcweft_core::task::RuntimeTaskFailure::new(
                            arcweft_core::task::RuntimeTaskFailureKind::AdapterUnavailable,
                            error.to_string(),
                        ),
                    )
                });
                Some(dispatch.into_event(kind))
            })
            .collect::<Vec<_>>();
        self.queued_task_events
            .extend(events.into_iter().map(RuntimeTaskIngress::from));
        self.queued_task_events.sort_by(RuntimeTaskIngress::compare);
        self.queued_task_events.len()
    }

    /// Queues actual Core program retirement, never a host marker's success.
    pub fn queue_program_completions(
        &mut self,
        completions: &mut Vec<arcweft_core::task::ProgramTaskCompletion>,
    ) -> Result<usize, BrowserHostTaskError> {
        let batch = ProgramTaskPublicationBatch::bind(completions, |completion| {
            let task_id = completion.handle().correlation.task_id;
            let dispatch = self
                .program_dispatches
                .get(&task_id)
                .ok_or(arcweft_core::task::TaskCompletionError::UnknownTask { task_id })?;
            let revision = dispatch
                .dispatch_start()
                .next_publication_revision()
                .ok_or(
                    arcweft_core::task::TaskCompletionError::PublicationRevisionExhausted {
                        task_id,
                    },
                )?;
            Ok((&dispatch.task, dispatch.identity(), revision))
        })?;
        // Core already validated and retained the body value in its local task
        // state. This broker acknowledges the exact original retirement only.
        for packet in batch.packets() {
            self.program_dispatches
                .remove(&packet.event().correlation.task_id);
        }
        self.queued_task_events.extend(
            batch
                .into_publications()
                .into_iter()
                .map(RuntimeTaskIngress::from),
        );
        self.queued_task_events.sort_by(RuntimeTaskIngress::compare);
        Ok(self.queued_task_events.len())
    }

    pub fn drain_queued_task_events(&mut self) -> Vec<RuntimeTaskIngress> {
        std::mem::take(&mut self.queued_task_events)
    }

    /// Discards buffered completions for the session's accepted cancellations.
    pub fn retire_cancelled_tasks(
        &mut self,
        cancelled: &arcweft_runtime_driver::task::HostTaskCancellations<'_>,
    ) {
        cancelled.remove_retired_publications(&mut self.queued_task_events);
    }

    /// The browser supports manifest-selected tasks through `queue_dispatches`.
    /// External direct calls receive a typed refusal for their exact issuance.
    pub fn queue_rejected_host_calls(&mut self, calls: Vec<RuntimeHostCallRequest>) {
        self.queued_host_call_results
            .extend(calls.into_iter().map(|request| {
                let reason = BrowserHostTaskError::UnsupportedHostCall(request.public_id());
                RuntimeHostCallResult {
                    id: request.id,
                    outcome: Err(RuntimeHostCallError {
                        kind: RuntimeHostCallErrorKind::UnsupportedCapability,
                        message: reason.to_string(),
                    }),
                }
            }));
    }

    pub fn drain_queued_host_call_results(&mut self) -> Vec<RuntimeHostCallResult> {
        std::mem::take(&mut self.queued_host_call_results)
    }

    pub fn queued_task_event_count(&self) -> usize {
        self.queued_task_events.len()
    }

    fn resolve(
        &mut self,
        dispatch: &HostTaskDispatch,
        owner: Option<RuntimeProgramOwner>,
    ) -> Result<TaskEventKind, BrowserHostTaskError> {
        let Some(request) = dispatch.task.spec().request.as_host() else {
            return Err(arcweft_core::task::TaskCompletionError::DispatchMismatch {
                task_id: dispatch.task.task_id(),
            }
            .into());
        };
        let generation = dispatch.task.handle().correlation.generation;
        let catalog = self
            .catalogs
            .get(&generation)
            .ok_or(BrowserHostTaskError::MissingDispatchGeneration(generation))?;
        let call = request.host_call_id();
        if !catalog.allowed_calls.contains(&call) {
            return Err(BrowserHostTaskError::UndeclaredHostCall(call));
        }
        let limits = RuntimeSchemaLimits::engine_default();
        if self.adapters.contains(&call) {
            let Some(outcome) = self
                .adapters
                .dispatch_submission(&dispatch.task, owner, limits)?
            else {
                return Err(BrowserHostTaskError::UnsupportedHostCall(call));
            };
            return match outcome.completion {
                HostTaskCompletion::Ready(value) => Ok(TaskEventKind::Ready(value)),
                HostTaskCompletion::Progress(progress) => Ok(TaskEventKind::Progress(progress)),
                HostTaskCompletion::Failed(message) => {
                    Err(BrowserHostTaskError::HostTaskFailed { call, message })
                }
            };
        }
        let outcome = BoundTaskOutcome::bind_submission(&dispatch.task, owner, limits)?;
        match request {
            HostTaskRequest::FileReadText(request) => {
                let text = std::str::from_utf8(self.read_file(generation, &request.path)?)
                    .map_err(|_| BrowserHostTaskError::InvalidUtf8(request.path.clone()))?;
                Ok(TaskEventKind::Ready(outcome.try_success_text(text)?))
            }
            HostTaskRequest::FileReadBytes(request) => Ok(TaskEventKind::Ready(
                outcome.try_success_bytes(self.read_file(generation, &request.path)?)?,
            )),
            HostTaskRequest::FileWriteText(request) => {
                self.write_bytes(&request.path, request.text.as_bytes(), &outcome)
            }
            HostTaskRequest::FileWriteBytes(request) => {
                self.write_bytes(&request.path, &request.bytes, &outcome)
            }
            HostTaskRequest::AssetLoad(request) => {
                let context = dispatch.bundle_asset_context().ok_or_else(|| {
                    BrowserHostTaskError::AssetResolver(
                        "asset task has no exact generation context".to_owned(),
                    )
                })?;
                if context.generation() != dispatch.task.handle().correlation.generation {
                    return Err(BrowserHostTaskError::AssetResolver(
                        "asset task context does not match its dispatch generation".to_owned(),
                    ));
                }
                let value = self
                    .asset_resolver
                    .load(request.kind, context, &request.id)
                    .map_err(|error| BrowserHostTaskError::AssetResolver(error.to_string()))?;
                Ok(TaskEventKind::Ready(outcome.try_payload(value)?))
            }
            request => Err(BrowserHostTaskError::UnsupportedHostCall(
                request.host_call_id(),
            )),
        }
    }

    fn read_file(
        &self,
        generation: GenerationId,
        path: &str,
    ) -> Result<&[u8], BrowserHostTaskError> {
        let (space, relative) = validate_virtual_path(path)?;
        let catalog = self
            .catalogs
            .get(&generation)
            .ok_or(BrowserHostTaskError::MissingDispatchGeneration(generation))?;
        if let Some(bytes) = self.written_files.get(path) {
            return Ok(bytes);
        }
        let file = BundleVirtualFileRef {
            space,
            path: relative.to_owned(),
        };
        catalog
            .artifact
            .bundle()
            .virtual_file(&file)
            .map(|file| file.bytes.as_slice())
            .ok_or_else(|| BrowserHostTaskError::MissingVirtualFile(path.to_owned()))
    }

    fn write_bytes(
        &mut self,
        path: &str,
        bytes: &[u8],
        outcome: &BoundTaskOutcome,
    ) -> Result<TaskEventKind, BrowserHostTaskError> {
        match validate_virtual_path(path)?.0 {
            BundleVirtualFileSpace::Asset => Err(BrowserHostTaskError::ReadOnlyAsset),
            BundleVirtualFileSpace::Save
            | BundleVirtualFileSpace::Temp
            | BundleVirtualFileSpace::Export => {
                let payload = outcome.try_success(RuntimeValue::Unit)?;
                self.written_files.insert(path.to_owned(), bytes.to_vec());
                Ok(TaskEventKind::Ready(payload))
            }
        }
    }
}

fn virtual_file_key(space: BundleVirtualFileSpace, path: &str) -> String {
    format!("{}:{path}", space.as_str())
}

fn validate_virtual_path(
    path: &str,
) -> Result<(BundleVirtualFileSpace, &str), BrowserHostTaskError> {
    let (space, relative) = path
        .split_once(':')
        .ok_or(BrowserHostTaskError::InvalidVirtualPath)?;
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative.contains('\0')
        || relative
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(BrowserHostTaskError::InvalidVirtualPath);
    }
    let space = match space {
        "asset" => BundleVirtualFileSpace::Asset,
        "save" => BundleVirtualFileSpace::Save,
        "temp" => BundleVirtualFileSpace::Temp,
        "export" => BundleVirtualFileSpace::Export,
        _ => return Err(BrowserHostTaskError::InvalidVirtualPath),
    };
    Ok((space, relative))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_audio_core::graph::{
        AudioAsset, AudioBusDef, AudioDecodeStrategy, AudioFormat, AudioGraph,
    };
    use arcweft_bundle::BundleArtifactIdentity;
    use arcweft_bundle::resource_codec::SourceMapSection;
    use arcweft_bundle::{
        ArcweftBundle, BundleImageAnimation, BundleImageAsset, BundleImageFormat, BundleManifest,
        BundleRuntimeSummary, BundleVirtualFile, BundleVirtualFileRef,
    };
    use arcweft_core::awbc::schema::{
        AwbcBlock, AwbcBlockId, AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget,
        AwbcFlowBinding, AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFunction,
        AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId, AwbcFunctionKind, AwbcSafePointKind,
        AwbcSignature, AwbcSignatureId, AwbcStringId, AwbcTableRange, AwbcTerminator,
    };
    use arcweft_core::effect::RuntimeArtifactFingerprint;
    use arcweft_core::entry::{EntryBindingIdentity, FlowContractHash, RuntimeFlowExecutable};
    use arcweft_core::pattern::{
        RuntimeBuiltinVariantCaseIdentity, RuntimeSemanticTypeId, runtime_standard_opaque_type,
    };
    use arcweft_core::plan::{RuntimePlanBuilder, RuntimePlanTypeProjection, RuntimePlanTypeSeed};
    use arcweft_core::task::{
        AssetLoadKind, AssetRequest, CancelScopeId, GenerationId, TaskClass, TaskOutcomeContract,
        TaskPolicy, TaskPriority, TaskSpec,
    };
    use arcweft_core::value::{
        RuntimeAssetErrorValue, RuntimeAudioHandleValue, RuntimeBundleAssetArtifactDigest,
        RuntimeImageHandleValue, RuntimeVoiceErrorValue,
    };
    use arcweft_interaction_model::audio::{
        AudioBusId, AudioLoopMode, AudioResourceId, GainDbMilli,
    };
    use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
    use arcweft_text_model::DialogueContentCatalog;
    use std::sync::Arc;

    const IMAGE_BYTES: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn program_terminals_require_the_exact_source_and_preserve_pending_dispatch_on_rejection() {
        use arcweft_core::task::{
            LogicalEpoch, ProgramTaskCompletion, TaskDispatchIdentity, TaskDispatchStart,
            TaskPublicationRevision, TaskSequence, TaskSubmission,
        };
        fn trace() -> (RuntimeProgramOwner, TaskSubmission, ProgramTaskCompletion) {
            use arcweft_core::{
                engine::FlowFiberStatus,
                executor::{ArcweftExecutionTier, ArcweftRuntimeExecutor, RuntimeExecutor},
                plan::RuntimeEntryTarget,
                step::{RuntimeStepInput, RuntimeStepOptions},
            };
            let compiled = arcweft_compiler::source::compile_source(
                "entry cli @entry.main { goto @flow.main }\nflow main() -> String effects { control.spawn, log.write } {\nthread worker { log.info(\"worker\") }\nreturn \"done\"\n}",
            ).unwrap();
            let RuntimeEntryTarget::Flow(flow) = &compiled.plan.entries()[0].target else {
                panic!("Flow entry")
            };
            let flow = flow.clone();
            let mut executor = ArcweftRuntimeExecutor::from_runtime_flow_invocation(
                compiled.plan.seal_flow_invocation(flow, []).unwrap(),
                ArcweftExecutionTier::RuntimePlanVm,
            )
            .unwrap();
            let owner = executor.program_owner();
            let mut tasks = Vec::new();
            let mut reports = Vec::new();
            let mut logged = false;
            for _ in 0..64 {
                let step =
                    executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
                assert!(step.stats.executed_ops <= 1);
                assert!(step.output.diagnostics.is_empty(), "{:?}", step.output);
                logged |= step.output.effects.line.iter().any(|effect| {
                    matches!(effect,
                    arcweft_core::effect::LineEffectRequest::Log(log) if log.message == "worker")
                });
                tasks.extend(step.output.requests.tasks);
                reports.extend(step.output.requests.program_task_completions);
                if matches!(executor.fiber().frame.status, FlowFiberStatus::Done(_)) {
                    assert!(logged);
                    assert_eq!(tasks.len(), 1);
                    assert_eq!(reports.len(), 1);
                    return (owner, tasks.pop().unwrap(), reports.pop().unwrap());
                }
            }
            panic!("actual Core Thread did not retire");
        }
        let (owner, task, report) = trace();
        let (_, _, foreign_report) = trace();
        assert_eq!(foreign_report.handle(), report.handle());
        assert_ne!(foreign_report.source(), report.source());
        let artifact = BundleArtifact::from_logical(Arc::new(asset_test_bundle())).unwrap();
        let identity = artifact.artifact_identity();
        let context = test_asset_context(identity, 0);
        let mut broker = BrowserTaskBroker::from_bundle(artifact, context).unwrap();
        let identity =
            TaskDispatchIdentity::new(task.handle().correlation, LogicalEpoch(9), TaskSequence(4));
        let subsequent = TaskPublicationRevision::FIRST.checked_next().unwrap();
        assert!(matches!(
            report
                .clone()
                .bind_publication(&task, identity.clone(), subsequent),
            Err(arcweft_core::task::ProgramTaskCompletionRejection {
                reason: arcweft_core::task::TaskCompletionError::DispatchMismatch { .. },
                ..
            })
        ));
        let dispatch =
            HostTaskDispatch::try_new(TaskDispatchStart::new(identity, None), task, None).unwrap();
        assert_eq!(
            broker.queue_dispatches(vec![dispatch.clone()], |_| Some(owner.clone())),
            0
        );
        assert_eq!(
            broker.queue_dispatches(vec![dispatch.clone()], |_| Some(owner.clone())),
            0
        );
        assert_eq!(broker.program_dispatches.len(), 1);
        let mut rejected = vec![foreign_report];
        let expected = rejected.clone();
        assert!(matches!(
            broker.queue_program_completions(&mut rejected),
            Err(BrowserHostTaskError::TaskCompletion(
                arcweft_core::task::TaskCompletionError::DispatchMismatch { .. }
            ))
        ));
        assert_eq!(rejected, expected);
        let mut duplicate = vec![report.clone(), report.clone()];
        let expected = duplicate.clone();
        assert!(broker.queue_program_completions(&mut duplicate).is_err());
        assert_eq!(duplicate, expected);
        assert_eq!(broker.program_dispatches.len(), 1);
        assert_eq!(
            broker.program_dispatches[&report.handle().correlation.task_id],
            dispatch
        );
        assert!(broker.queued_task_events.is_empty());
        let mut reports = vec![report.clone()];
        assert_eq!(broker.queue_program_completions(&mut reports).unwrap(), 1);
        assert!(reports.is_empty());
        let events = broker.drain_queued_task_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event().correlation, report.handle().correlation);
        assert_eq!(events[0].event().cursor.sequence.0, 1);
        assert!(matches!(
            &events[0].event().kind,
            TaskEventKind::ProgramTerminal(arcweft_core::task::ProgramTaskTerminal::Completed)
        ));
        assert!(broker.program_dispatches.is_empty());
        let mut replay = vec![report];
        assert!(broker.queue_program_completions(&mut replay).is_err());
        assert_eq!(replay.len(), 1);
        assert!(broker.queued_task_events.is_empty());
    }

    #[test]
    fn asset_loads_publish_typed_image_and_voice_results() {
        let artifact = BundleArtifact::from_logical(Arc::new(asset_test_bundle()))
            .expect("logical bundle identity");
        let identity = artifact.artifact_identity();
        let context = test_asset_context(identity, 0);
        let mut broker = BrowserTaskBroker::from_bundle(artifact, context)
            .expect("browser broker binds the complete bundle catalog");
        let (program, image_result, voice_result) = asset_result_program();
        let owner = RuntimeProgramOwner::Plan(Arc::clone(&program));

        let dispatches = vec![
            asset_dispatch(
                context,
                0,
                AssetLoadKind::Image,
                "asset.image.good",
                image_result,
            ),
            asset_dispatch(
                context,
                1,
                AssetLoadKind::Voice,
                "asset.voice.good",
                voice_result,
            ),
        ];
        let correlations = dispatches
            .iter()
            .map(|dispatch| dispatch.task.handle().correlation)
            .collect::<Vec<_>>();
        broker.queue_dispatches(dispatches, |_| Some(owner.clone()));
        let events = broker.drain_queued_task_events();
        let event_for = |position: usize| {
            events
                .iter()
                .map(RuntimeTaskIngress::event)
                .find(|event| event.correlation == correlations[position])
                .expect("each accepted dispatch publishes its own result")
        };
        assert_eq!(events.len(), 2);

        let image = ready_result_payload(
            &event_for(0).kind,
            RuntimeBuiltinVariantCaseIdentity::ResultOk,
        )
        .expect("image load succeeds");
        let image = RuntimeImageHandleValue::try_from_runtime_value(image)
            .expect("image success carries the standard ImageHandle");
        assert_eq!(
            broker
                .asset_resolver
                .resolve_image_handle(&image)
                .expect("image bytes remain bound to this generation")
                .as_ref(),
            IMAGE_BYTES
        );

        let voice = ready_result_payload(
            &event_for(1).kind,
            RuntimeBuiltinVariantCaseIdentity::ResultOk,
        )
        .expect("voice load succeeds");
        let voice = RuntimeAudioHandleValue::try_from_runtime_value(voice)
            .expect("voice success carries the standard AudioHandle");
        assert_eq!(
            broker
                .asset_resolver
                .resolve_voice_handle(&voice)
                .expect("voice bytes remain bound to this generation")
                .as_ref(),
            pcm_wav().as_slice()
        );
    }

    #[test]
    fn missing_and_malformed_assets_publish_typed_domain_errors() {
        let artifact = BundleArtifact::from_logical(Arc::new(asset_test_bundle()))
            .expect("logical bundle identity");
        let identity = artifact.artifact_identity();
        let context = test_asset_context(identity, 0);
        let mut broker = BrowserTaskBroker::from_bundle(artifact, context)
            .expect("browser broker binds the complete bundle catalog");
        let (program, image_result, voice_result) = asset_result_program();
        let owner = RuntimeProgramOwner::Plan(program);

        let dispatches = vec![
            asset_dispatch(
                context,
                0,
                AssetLoadKind::Image,
                "asset.image.missing",
                image_result,
            ),
            asset_dispatch(
                context,
                1,
                AssetLoadKind::Voice,
                "asset.voice.missing",
                voice_result,
            ),
            asset_dispatch(
                context,
                2,
                AssetLoadKind::Image,
                "asset.image.malformed",
                image_result,
            ),
            asset_dispatch(
                context,
                3,
                AssetLoadKind::Voice,
                "asset.voice.malformed",
                voice_result,
            ),
        ];
        let correlations = dispatches
            .iter()
            .map(|dispatch| dispatch.task.handle().correlation)
            .collect::<Vec<_>>();
        broker.queue_dispatches(dispatches, |_| Some(owner.clone()));
        let events = broker.drain_queued_task_events();
        let event_for = |position: usize| {
            events
                .iter()
                .map(RuntimeTaskIngress::event)
                .find(|event| event.correlation == correlations[position])
                .expect("each accepted dispatch publishes its own result")
        };
        assert_eq!(events.len(), 4);

        let image_missing = ready_result_payload(
            &event_for(0).kind,
            RuntimeBuiltinVariantCaseIdentity::ResultErr,
        )
        .expect("missing image is a completed domain result");
        assert_eq!(
            RuntimeAssetErrorValue::try_from_runtime_value(image_missing)
                .expect("image failure uses AssetError")
                .failure()
                .reason(),
            arcweft_core::value::RuntimeBundleAssetFailureReason::Missing
        );

        let voice_missing = ready_result_payload(
            &event_for(1).kind,
            RuntimeBuiltinVariantCaseIdentity::ResultErr,
        )
        .expect("missing voice is a completed domain result");
        assert_eq!(
            RuntimeVoiceErrorValue::try_from_runtime_value(voice_missing)
                .expect("voice failure uses VoiceError")
                .failure()
                .reason(),
            arcweft_core::value::RuntimeBundleAssetFailureReason::Missing
        );

        assert_eq!(
            RuntimeAssetErrorValue::try_from_runtime_value(
                ready_result_payload(
                    &event_for(2).kind,
                    RuntimeBuiltinVariantCaseIdentity::ResultErr,
                )
                .expect("malformed image has Result::Err")
            )
            .expect("malformed image uses AssetError")
            .failure()
            .reason(),
            arcweft_core::value::RuntimeBundleAssetFailureReason::Decode
        );
        assert_eq!(
            RuntimeVoiceErrorValue::try_from_runtime_value(
                ready_result_payload(
                    &event_for(3).kind,
                    RuntimeBuiltinVariantCaseIdentity::ResultErr,
                )
                .expect("malformed voice has Result::Err")
            )
            .expect("malformed voice uses VoiceError")
            .failure()
            .reason(),
            arcweft_core::value::RuntimeBundleAssetFailureReason::Decode
        );
    }

    #[test]
    fn asset_dispatch_context_mismatch_is_a_failed_task() {
        let artifact = BundleArtifact::from_logical(Arc::new(asset_test_bundle()))
            .expect("logical bundle identity");
        let identity = artifact.artifact_identity();
        let context = test_asset_context(identity, 0);
        let wrong_context = test_asset_context(identity, 1);
        let mut broker = BrowserTaskBroker::from_bundle(artifact, context)
            .expect("browser broker binds the complete bundle catalog");
        let (program, image_result, _) = asset_result_program();
        let owner = RuntimeProgramOwner::Plan(program);

        broker.queue_dispatches(
            vec![asset_dispatch(
                wrong_context,
                0,
                AssetLoadKind::Image,
                "asset.image.good",
                image_result,
            )],
            |_| Some(owner.clone()),
        );

        assert!(matches!(
            broker.drain_queued_task_events()[0].event().kind,
            TaskEventKind::InfrastructureFailure(_)
        ));
    }

    fn asset_test_bundle() -> ArcweftBundle {
        let mut bundle = empty_asset_test_bundle();
        bundle
            .manifest
            .required_host_calls
            .extend(["asset.image".to_owned(), "asset.voice".to_owned()]);
        bundle.image_assets.extend([
            BundleImageAsset {
                id: "asset.image.good".to_owned(),
                file: BundleVirtualFileRef {
                    space: BundleVirtualFileSpace::Asset,
                    path: "images/good.png".to_owned(),
                },
                format: BundleImageFormat::Png,
                animation: BundleImageAnimation::Static,
                dimensions: None,
            },
            BundleImageAsset {
                id: "asset.image.malformed".to_owned(),
                file: BundleVirtualFileRef {
                    space: BundleVirtualFileSpace::Asset,
                    path: "images/malformed.png".to_owned(),
                },
                format: BundleImageFormat::Png,
                animation: BundleImageAnimation::Static,
                dimensions: None,
            },
        ]);
        bundle.virtual_files.extend([
            BundleVirtualFile {
                space: BundleVirtualFileSpace::Asset,
                path: "images/good.png".to_owned(),
                bytes: IMAGE_BYTES.to_vec(),
            },
            BundleVirtualFile {
                space: BundleVirtualFileSpace::Asset,
                path: "images/malformed.png".to_owned(),
                bytes: b"not a png".to_vec(),
            },
            BundleVirtualFile {
                space: BundleVirtualFileSpace::Asset,
                path: "audio/good.wav".to_owned(),
                bytes: pcm_wav(),
            },
            BundleVirtualFile {
                space: BundleVirtualFileSpace::Asset,
                path: "audio/malformed.wav".to_owned(),
                bytes: b"not a wav".to_vec(),
            },
        ]);
        let master_bus = AudioBusId::new("bus.master").expect("bus identity");
        bundle.audio = Some(AudioGraph {
            master_bus: master_bus.clone(),
            assets: vec![
                AudioAsset {
                    id: AudioResourceId::new("asset.voice.good").expect("voice identity"),
                    path: "audio/good.wav".to_owned(),
                    format: AudioFormat::Wav,
                    strategy: AudioDecodeStrategy::Preload,
                    default_loop: AudioLoopMode::None,
                },
                AudioAsset {
                    id: AudioResourceId::new("asset.voice.malformed").expect("voice identity"),
                    path: "audio/malformed.wav".to_owned(),
                    format: AudioFormat::Wav,
                    strategy: AudioDecodeStrategy::Preload,
                    default_loop: AudioLoopMode::None,
                },
            ],
            buses: vec![AudioBusDef {
                id: master_bus,
                parent: None,
                gain: GainDbMilli::UNITY,
                muted: false,
                effects: Vec::new(),
            }],
            snapshots: Vec::new(),
        });
        bundle
    }

    fn empty_asset_test_bundle() -> ArcweftBundle {
        ArcweftBundle::try_new(
            BundleManifest {
                profile_id: None,
                profile_kind: None,
                entry: Some("entry.main".to_owned()),
                adapter: None,
                locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
                adapter_manifest_ids: Vec::new(),
                required_host_calls: Vec::new(),
                runtime: BundleRuntimeSummary {
                    artifact_fingerprint: RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
                        .expect("test artifact fingerprint is non-zero"),
                    entry_flow: Some("flow.main".to_owned()),
                    flows: 1,
                    bytecode_instructions: 0,
                    line_task_groups: 0,
                    stream_plans: 0,
                },
            },
            asset_test_source_map(),
            minimal_asset_test_program(),
            DialogueContentCatalog::new(),
        )
        .expect("minimal test bundle joins its required standard documents")
    }

    fn asset_test_source_map() -> SourceMapSection {
        let document = SourceDocument::try_new(
            SourceDocumentId::try_new("browser_asset_load.arcw").expect("source id"),
            SourceName::path("browser_asset_load.arcw"),
            "flow main { return \"ok\" }",
        )
        .expect("test source document");
        SourceMapSection::try_from_documents(&[&document]).expect("test source map")
    }

    fn minimal_asset_test_program() -> arcweft_core::awbc::schema::AwbcProgram {
        let flow = arcweft_core::plan::FlowRuntimeId::from_checked_declaration_digest(
            [0xa4; 32],
            "flow.main",
        )
        .expect("test flow identity");
        arcweft_core::awbc::schema::AwbcProgram {
            strings: vec!["entry.main".to_owned()],
            signatures: vec![AwbcSignature {
                params: Vec::new(),
                result: None,
                effects: AwbcEffectSetId(0),
            }],
            frame_layouts: vec![AwbcFrameLayout {
                scopes: Vec::new(),
                slots: Vec::new(),
                max_scope_depth: 0,
            }],
            functions: vec![AwbcFunction {
                definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-player-web.src.host.minimal_asset_test_program.definition.0.v1\0").as_bytes()),
                semantic_role: arcweft_core::plan::RuntimeFunctionSemanticRole::Ordinary,
                public_id: Some(AwbcStringId(0)),
                kind: AwbcFunctionKind::Flow,
                signature: AwbcSignatureId(0),
                type_context: None,
                input_ownership: Vec::new(),
                frame_layout: AwbcFrameLayoutId(0),
                blocks: AwbcTableRange::new(0, 1),
                entry_block: AwbcBlockId(0),
                flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
            }],
            flow_bindings: vec![AwbcFlowBinding {
                flow: flow.clone(),
                function: AwbcFunctionId(0),
            }],
            flow_executables: vec![AwbcFlowExecutable {
                metadata: RuntimeFlowExecutable {
                    flow,
                    contract: FlowContractHash::from_bytes([0xb4; 32]),
                    controller: None,
                },
                function: AwbcFunctionId(0),
            }],
            blocks: vec![AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            }],
            entries: vec![AwbcEntry {
                runtime_id: arcweft_core::plan::EntryRuntimeId::from_source_entity_body(
                    "entry.main",
                )
                .expect("test entry identity"),
                binding: EntryBindingIdentity::from_bytes([1; 32]),
                public_id: AwbcStringId(0),
                kind: AwbcEntryKind::Cli,
                target: AwbcEntryTarget::Function {
                    function: AwbcFunctionId(0),
                },
                roles: arcweft_core::entry::RuntimeEntryRoles::None,
            }],
            ..arcweft_core::awbc::schema::AwbcProgram::default()
        }
    }

    fn test_asset_context(
        identity: BundleArtifactIdentity,
        generation: u64,
    ) -> RuntimeBundleAssetContext {
        RuntimeBundleAssetContext::new(
            GenerationId::new(generation),
            RuntimeBundleAssetArtifactDigest::try_from_bytes(
                identity.binding_digest().as_bytes().to_owned(),
            )
            .expect("artifact digest"),
        )
    }

    fn asset_result_program() -> (
        Arc<arcweft_core::plan::RuntimePlan>,
        RuntimeSemanticTypeId,
        RuntimeSemanticTypeId,
    ) {
        let (image_handle, image_seed) = standard_opaque_seed("ImageHandle");
        let (asset_error, asset_error_seed) = standard_opaque_seed("AssetError");
        let (audio_handle, audio_seed) = standard_opaque_seed("AudioHandle");
        let (voice_error, voice_error_seed) = standard_opaque_seed("VoiceError");
        let image_ok_payload = semantic_type(0x91);
        let image_error_payload = semantic_type(0x92);
        let voice_ok_payload = semantic_type(0x93);
        let voice_error_payload = semantic_type(0x94);
        let image_result = semantic_type(0x95);
        let voice_result = semantic_type(0x96);
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [
                    image_seed,
                    asset_error_seed,
                    audio_seed,
                    voice_error_seed,
                    RuntimePlanTypeSeed::new(
                        image_ok_payload,
                        RuntimePlanTypeProjection::Tuple(Box::new([image_handle])),
                    ),
                    RuntimePlanTypeSeed::new(
                        image_error_payload,
                        RuntimePlanTypeProjection::Tuple(Box::new([asset_error])),
                    ),
                    RuntimePlanTypeSeed::new(
                        voice_ok_payload,
                        RuntimePlanTypeProjection::Tuple(Box::new([audio_handle])),
                    ),
                    RuntimePlanTypeSeed::new(
                        voice_error_payload,
                        RuntimePlanTypeProjection::Tuple(Box::new([voice_error])),
                    ),
                    RuntimePlanTypeSeed::new(
                        image_result,
                        RuntimePlanTypeProjection::Result {
                            value: image_handle,
                            error: asset_error,
                            value_payload: image_ok_payload,
                            error_payload: image_error_payload,
                        },
                    ),
                    RuntimePlanTypeSeed::new(
                        voice_result,
                        RuntimePlanTypeProjection::Result {
                            value: audio_handle,
                            error: voice_error,
                            value_payload: voice_ok_payload,
                            error_payload: voice_error_payload,
                        },
                    ),
                ],
                [],
            )
            .expect("standard asset result type rows admit");
        (
            Arc::new(builder.finish().expect("asset type plan seals")),
            image_result,
            voice_result,
        )
    }

    fn standard_opaque_seed(name: &str) -> (RuntimeSemanticTypeId, RuntimePlanTypeSeed) {
        let owner = runtime_standard_opaque_type(&[name])
            .and_then(|spec| spec.monomorphic_owner())
            .expect("asset carrier is a standard monomorphic opaque type");
        let semantic = owner.semantic_identity();
        (
            semantic,
            RuntimePlanTypeSeed::new(
                semantic,
                RuntimePlanTypeProjection::Opaque {
                    producer: owner.producer().clone(),
                    admission: owner.admission(),
                    value_class: owner.value_class(),
                    persistence: owner.persistence(),
                    arguments: Box::new([]),
                },
            ),
        )
    }

    fn semantic_type(marker: u8) -> RuntimeSemanticTypeId {
        RuntimeSemanticTypeId::from_bytes([marker; 32])
    }

    fn asset_dispatch(
        context: RuntimeBundleAssetContext,
        sequence: u64,
        kind: AssetLoadKind,
        id: &str,
        result_type: RuntimeSemanticTypeId,
    ) -> HostTaskDispatch {
        use arcweft_core::task::{
            NeedProducerContractDigest, NeedProducerFamily, NeedProducerInstance,
            NeedProducerSiteDigest, NeedProducerSpec, RuntimeTypeSemanticDigest,
            TaskAdmissionJournal, TaskPlanSemanticDigest,
        };
        let outcome = TaskOutcomeContract::program(result_type);
        let producer = NeedProducerSpec::new(
            NeedProducerFamily::HostAdapterTask,
            NeedProducerContractDigest::from_bytes([1; 32]),
            TaskPlanSemanticDigest::from_bytes([2; 32]),
            NeedProducerSiteDigest::from_bytes([3; 32]),
            arcweft_core::task::TaskHandleType::Need {
                payload: RuntimeTypeSemanticDigest::from_bytes(*result_type.as_bytes()),
            },
            RuntimeValue::Tuple(vec![
                RuntimeValue::String(kind.as_str().into()),
                RuntimeValue::String(id.into()),
            ])
            .try_digest(1024)
            .unwrap(),
        );
        let spec = TaskSpec {
            generation: context.generation(),
            producer: NeedProducerInstance::try_from(&producer).unwrap(),
            class: TaskClass::AssetDecode,
            priority: TaskPriority(0),
            cancel_scope: CancelScopeId("asset-tests".into()),
            policy: TaskPolicy::JoinSameKey,
            outcome,
            request: (HostTaskRequest::AssetLoad(AssetRequest {
                id: arcweft_core::value::RuntimeBundleAssetResourceId::try_new(id).unwrap(),
                kind,
            }))
            .into(),
            debug_label: id.into(),
        };
        let mut journal = TaskAdmissionJournal::default();
        let handle = journal.ensure_task(spec).unwrap();
        HostTaskDispatch::try_new(
            arcweft_core::task::TaskDispatchStart::new(
                arcweft_core::task::TaskDispatchIdentity::new(
                    handle.correlation,
                    arcweft_core::task::LogicalEpoch(0),
                    arcweft_core::task::TaskSequence(sequence),
                ),
                None,
            ),
            journal.submission(handle).unwrap(),
            Some(context),
        )
        .expect("asset dispatch carries its accepted receipt and exact generation context")
    }

    fn ready_result_payload(
        kind: &TaskEventKind,
        expected_case: RuntimeBuiltinVariantCaseIdentity,
    ) -> Result<&RuntimeValue, String> {
        let TaskEventKind::Ready(payload) = kind else {
            return Err(format!("asset task outcome was not Ready: {kind:?}"));
        };
        let (actual_case, payload) = payload
            .value()
            .builtin_variant_case()
            .ok_or_else(|| "asset result is not a canonical builtin Result".to_owned())?;
        if actual_case != expected_case {
            return Err(format!(
                "asset result case was {actual_case:?}; expected {expected_case:?}"
            ));
        }
        payload.ok_or_else(|| "Result case has no payload".to_owned())
    }

    fn pcm_wav() -> Vec<u8> {
        let samples = [0_i16; 4];
        let data_length = u32::try_from(samples.len() * 2).expect("test samples fit");
        let mut bytes = Vec::with_capacity(44 + data_length as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_length).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&8_000_u32.to_le_bytes());
        bytes.extend_from_slice(&16_000_u32.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_length.to_le_bytes());
        bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        bytes
    }

    #[test]
    fn browser_virtual_writes_leave_embedded_catalog_immutable() {
        let bundle = empty_asset_test_bundle().with_virtual_files([
            BundleVirtualFile {
                space: BundleVirtualFileSpace::Asset,
                path: "base.txt".to_owned(),
                bytes: b"asset".to_vec(),
            },
            BundleVirtualFile {
                space: BundleVirtualFileSpace::Save,
                path: "progress.txt".to_owned(),
                bytes: b"original".to_vec(),
            },
        ]);
        let bytes = bundle
            .to_format_bytes(arcweft_bundle::BundleFormat::Awfb)
            .unwrap();
        let artifact = BundleArtifact::from_awfb(
            &bytes,
            arcweft_runtime_driver::session::BundleSessionOptions::default()
                .engine_resource_types
                .as_ref(),
        )
        .unwrap();
        let logical = BundleArtifact::from_logical(Arc::new(bundle)).unwrap();
        let wrong_context = test_asset_context(logical.artifact_identity(), 0);
        assert!(matches!(
            BrowserTaskBroker::from_bundle(artifact.clone(), wrong_context),
            Err(BrowserHostTaskError::AssetResolver(_))
        ));
        let context = test_asset_context(artifact.artifact_identity(), 0);
        let mut broker = BrowserTaskBroker::from_bundle(artifact.clone(), context).unwrap();
        let unit = TaskOutcomeContract::new(arcweft_core::pattern::RuntimeCheckedType::Unit)
            .bind_standalone()
            .unwrap();
        assert_eq!(
            broker
                .read_file(context.generation(), "asset:base.txt")
                .unwrap(),
            b"asset"
        );
        assert_eq!(
            broker
                .read_file(context.generation(), "save:progress.txt")
                .unwrap(),
            b"original"
        );
        assert!(matches!(
            broker.write_bytes("asset:base.txt", b"modified", &unit),
            Err(BrowserHostTaskError::ReadOnlyAsset)
        ));
        broker
            .write_bytes("save:progress.txt", b"modified", &unit)
            .unwrap();
        assert_eq!(
            broker
                .read_file(context.generation(), "save:progress.txt")
                .unwrap(),
            b"modified"
        );
        let fresh = BrowserTaskBroker::from_bundle(artifact, context).unwrap();
        assert_eq!(
            fresh
                .read_file(context.generation(), "save:progress.txt")
                .unwrap(),
            b"original"
        );
    }

    #[test]
    fn file_tasks_keep_their_original_browser_catalog_across_replacement() {
        use arcweft_core::pattern::RuntimeCheckedType;
        use arcweft_core::task::FileReadTextRequest;

        fn artifact(content: &str) -> BundleArtifact {
            let mut bundle = empty_asset_test_bundle().with_virtual_files([BundleVirtualFile {
                space: BundleVirtualFileSpace::Asset,
                path: "base.txt".to_owned(),
                bytes: content.as_bytes().to_vec(),
            }]);
            bundle.manifest.required_host_calls = vec!["fs.read_text".to_owned()];
            BundleArtifact::from_logical(Arc::new(bundle)).unwrap()
        }

        let previous = artifact("previous");
        let candidate = artifact("candidate");
        let original = test_asset_context(previous.artifact_identity(), 0);
        let replacement = test_asset_context(candidate.artifact_identity(), 1);
        let mut broker = BrowserTaskBroker::from_bundle(previous, original).unwrap();
        broker.install_bundle(replacement, candidate).unwrap();
        for (context, expected) in [(original, "previous"), (replacement, "candidate")] {
            let dispatch = standalone_host_dispatch_at(
                context.generation(),
                context.generation().get(),
                HostTaskRequest::FileReadText(FileReadTextRequest {
                    path: "asset:base.txt".into(),
                }),
                RuntimeCheckedType::Result {
                    ok: Box::new(RuntimeCheckedType::String),
                    error: Box::new(RuntimeCheckedType::String),
                },
            );
            broker.queue_dispatches(vec![dispatch], |_| None);
            let events = broker.drain_queued_task_events();
            assert_eq!(events.len(), 1);
            assert_eq!(
                events[0].event().correlation.generation,
                context.generation()
            );
            assert_eq!(
                ready_result_payload(
                    &events[0].event().kind,
                    RuntimeBuiltinVariantCaseIdentity::ResultOk
                )
                .unwrap(),
                &RuntimeValue::String(expected.to_owned())
            );
        }
        broker.discard_bundle(replacement.generation()).unwrap();
        assert!(
            matches!(broker.read_file(replacement.generation(), "asset:base.txt"),
             Err(BrowserHostTaskError::MissingDispatchGeneration(generation))
                if generation == replacement.generation())
        );
        assert_eq!(
            broker
                .read_file(original.generation(), "asset:base.txt")
                .unwrap(),
            b"previous"
        );
    }

    #[test]
    fn browser_virtual_write_requires_a_valid_outcome_before_mutating() {
        use arcweft_core::pattern::RuntimeCheckedType;
        use arcweft_core::task::{
            FileReadBytesRequest, FileReadTextRequest, FileWriteBytesRequest, FileWriteTextRequest,
        };

        let path = "save:progress.txt";
        let mut bundle = empty_asset_test_bundle().with_virtual_files([BundleVirtualFile {
            space: BundleVirtualFileSpace::Save,
            path: "progress.txt".to_owned(),
            bytes: b"original".to_vec(),
        }]);
        bundle.manifest.required_host_calls = [
            "fs.read_bytes",
            "fs.read_text",
            "fs.write_bytes",
            "fs.write_text",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let artifact = BundleArtifact::from_logical(Arc::new(bundle)).unwrap();
        let context = test_asset_context(artifact.artifact_identity(), 0);
        let mut broker = BrowserTaskBroker::from_bundle(artifact, context).unwrap();
        let write = HostTaskRequest::FileWriteText(FileWriteTextRequest {
            path: path.into(),
            text: "changed".into(),
        });
        let wrong_outcome = standalone_host_dispatch(0, write.clone(), RuntimeCheckedType::String);
        broker.queue_dispatches(vec![wrong_outcome], |_| None);
        assert!(matches!(
            broker.drain_queued_task_events()[0].event().kind,
            TaskEventKind::InfrastructureFailure(_)
        ));
        assert_eq!(
            broker.read_file(context.generation(), path).unwrap(),
            b"original"
        );

        let write_outcome = RuntimeCheckedType::Result {
            ok: Box::new(RuntimeCheckedType::Unit),
            error: Box::new(RuntimeCheckedType::String),
        };
        broker.queue_dispatches(
            vec![standalone_host_dispatch(1, write, write_outcome.clone())],
            |_| None,
        );
        let events = broker.drain_queued_task_events();
        assert_eq!(
            ready_result_payload(
                &events[0].event().kind,
                RuntimeBuiltinVariantCaseIdentity::ResultOk
            )
            .unwrap(),
            &RuntimeValue::Unit
        );

        let read = HostTaskRequest::FileReadBytes(FileReadBytesRequest { path: path.into() });
        let read_outcome = RuntimeCheckedType::Result {
            ok: Box::new(RuntimeCheckedType::Bytes),
            error: Box::new(RuntimeCheckedType::String),
        };
        broker.queue_dispatches(
            vec![standalone_host_dispatch(2, read, read_outcome)],
            |_| None,
        );
        let events = broker.drain_queued_task_events();
        assert_eq!(
            ready_result_payload(
                &events[0].event().kind,
                RuntimeBuiltinVariantCaseIdentity::ResultOk
            )
            .unwrap(),
            &arcweft_core::value::runtime_sequence_dense_bytes(b"changed".to_vec())
        );

        let read = HostTaskRequest::FileReadText(FileReadTextRequest { path: path.into() });
        let read_outcome = RuntimeCheckedType::Result {
            ok: Box::new(RuntimeCheckedType::String),
            error: Box::new(RuntimeCheckedType::String),
        };
        broker.queue_dispatches(
            vec![standalone_host_dispatch(3, read, read_outcome)],
            |_| None,
        );
        let events = broker.drain_queued_task_events();
        assert_eq!(
            ready_result_payload(
                &events[0].event().kind,
                RuntimeBuiltinVariantCaseIdentity::ResultOk
            )
            .unwrap(),
            &RuntimeValue::String("changed".into())
        );

        let bytes = [0, 128, 255];
        let write = HostTaskRequest::FileWriteBytes(FileWriteBytesRequest {
            path: path.into(),
            bytes: bytes.to_vec(),
        });
        let wrong_outcome = standalone_host_dispatch(4, write.clone(), RuntimeCheckedType::String);
        broker.queue_dispatches(vec![wrong_outcome], |_| None);
        assert!(matches!(
            broker.drain_queued_task_events()[0].event().kind,
            TaskEventKind::InfrastructureFailure(_)
        ));
        assert_eq!(
            broker.read_file(context.generation(), path).unwrap(),
            b"changed"
        );
        broker.queue_dispatches(
            vec![standalone_host_dispatch(5, write, write_outcome)],
            |_| None,
        );
        let events = broker.drain_queued_task_events();
        assert_eq!(
            ready_result_payload(
                &events[0].event().kind,
                RuntimeBuiltinVariantCaseIdentity::ResultOk
            )
            .unwrap(),
            &RuntimeValue::Unit
        );
        assert_eq!(broker.read_file(context.generation(), path).unwrap(), bytes);
    }

    #[test]
    fn browser_system_info_completes_each_declared_operation_with_text() {
        use arcweft_core::pattern::RuntimeCheckedType;
        use arcweft_core::task::{SystemInfoKind, SystemInfoRequest};

        let operations = [
            SystemInfoKind::AvailableParallelism,
            SystemInfoKind::CoreCount,
            SystemInfoKind::ThreadCount,
        ];
        let requests =
            operations.map(|kind| HostTaskRequest::SystemInfo(SystemInfoRequest { kind }));
        let mut bundle = empty_asset_test_bundle();
        bundle.manifest.required_host_calls =
            requests.iter().map(HostTaskRequest::host_call_id).collect();
        let artifact = BundleArtifact::from_logical(Arc::new(bundle)).unwrap();
        let context = test_asset_context(artifact.artifact_identity(), 0);
        let mut broker = BrowserTaskBroker::from_bundle(artifact, context).unwrap();
        let mut registry = arcweft_runtime_driver::task::RuntimeTaskRegistry::default();
        let result = RuntimeCheckedType::Result {
            ok: Box::new(RuntimeCheckedType::String),
            error: Box::new(RuntimeCheckedType::String),
        };
        for (sequence, request) in requests.into_iter().enumerate() {
            let dispatch =
                standalone_host_dispatch(sequence.try_into().unwrap(), request, result.clone());
            let correlation = dispatch.identity().correlation;
            registry.register_dispatch(&dispatch);
            assert_eq!(broker.queue_dispatches(vec![dispatch], |_| None), 1);
            let events = broker.drain_queued_task_events();
            assert_eq!(events[0].event().correlation, correlation);
            assert_eq!(
                ready_result_payload(
                    &events[0].event().kind,
                    RuntimeBuiltinVariantCaseIdentity::ResultOk
                )
                .unwrap(),
                &RuntimeValue::String("1".into()),
            );
            let cursor = events[0].event().cursor;
            let cancellation = || arcweft_core::task::TaskEvent {
                correlation,
                cursor,
                kind: TaskEventKind::Cancelled,
            };
            assert!(
                registry
                    .apply_task_events(vec![cancellation().into(), cancellation().into()])
                    .is_empty()
            );
            let accepted = registry.apply_task_events(events);
            assert_eq!(accepted.len(), 1);
            assert_eq!(accepted[0].event().correlation, correlation);
            assert!(
                registry
                    .apply_task_events(vec![cancellation().into()])
                    .is_empty()
            );
        }
    }

    #[test]
    fn browser_refuses_every_unprovided_host_family_with_its_original_correlation() {
        use arcweft_core::pattern::RuntimeCheckedType;
        use arcweft_core::task::{
            AudioDecodeRequest, HttpFetchRequest, HttpRespondRequest, ProcessRunRequest,
            RuntimeTaskFailureKind, ShaderRequest, TtsRequest, WasmCallRequest,
        };

        let requests = [
            HostTaskRequest::HttpFetch(HttpFetchRequest {
                url: "https://example.invalid/fixture".into(),
                method: "GET".into(),
                headers: vec![],
                body: None,
            }),
            HostTaskRequest::HttpRespond(HttpRespondRequest {
                request_id: "fixture".into(),
                status: 200,
                headers: vec![],
                body: None,
            }),
            HostTaskRequest::ProcessRun(ProcessRunRequest {
                program: "fixture".into(),
                args: vec![],
                env: vec![],
            }),
            HostTaskRequest::ShaderCompile(ShaderRequest {
                id: "fixture".into(),
                entry: None,
            }),
            HostTaskRequest::AudioDecode(AudioDecodeRequest {
                id: "fixture".into(),
            }),
            HostTaskRequest::TtsSynthesis(TtsRequest {
                voice: None,
                text: "fixture".into(),
            }),
            HostTaskRequest::WasmCall(WasmCallRequest {
                module: "fixture".into(),
                function: "main".into(),
                args: vec![],
            }),
        ];
        let mut bundle = empty_asset_test_bundle();
        bundle.manifest.required_host_calls =
            requests.iter().map(HostTaskRequest::host_call_id).collect();
        bundle.manifest.required_host_calls.sort();
        let artifact = BundleArtifact::from_logical(Arc::new(bundle)).unwrap();
        let context = test_asset_context(artifact.artifact_identity(), 0);
        let mut broker = BrowserTaskBroker::from_bundle(artifact, context).unwrap();
        let mut expected = BTreeMap::new();
        let dispatches = requests
            .into_iter()
            .enumerate()
            .map(|(sequence, request)| {
                let call = request.host_call_id();
                let dispatch = standalone_host_dispatch(
                    sequence.try_into().unwrap(),
                    request,
                    RuntimeCheckedType::Unit,
                );
                assert!(
                    expected
                        .insert(dispatch.identity().correlation, call)
                        .is_none()
                );
                dispatch
            })
            .collect();
        assert_eq!(
            broker.queue_dispatches(dispatches, |_| None),
            expected.len()
        );
        let events = broker.drain_queued_task_events();
        assert_eq!(events.len(), expected.len());
        for event in events {
            let call = expected.remove(&event.event().correlation).unwrap();
            let TaskEventKind::InfrastructureFailure(failure) = &event.event().kind else {
                panic!("the unsupported request {call} produced a different outcome");
            };
            assert_eq!(failure.kind, RuntimeTaskFailureKind::AdapterUnavailable);
            assert_eq!(
                failure.diagnostic.as_str(),
                format!("browser MVP does not implement host call `{call}`")
            );
        }
        assert!(expected.is_empty());
    }

    fn standalone_host_dispatch(
        sequence: u64,
        request: HostTaskRequest,
        payload: arcweft_core::pattern::RuntimeCheckedType,
    ) -> HostTaskDispatch {
        standalone_host_dispatch_at(GenerationId::new(0), sequence, request, payload)
    }

    fn standalone_host_dispatch_at(
        generation: GenerationId,
        sequence: u64,
        request: HostTaskRequest,
        payload: arcweft_core::pattern::RuntimeCheckedType,
    ) -> HostTaskDispatch {
        use arcweft_core::task::{
            LogicalEpoch, NeedProducerContractDigest, NeedProducerFamily, NeedProducerInstance,
            NeedProducerSiteDigest, NeedProducerSpec, RuntimeTypeSemanticDigest,
            TaskAdmissionJournal, TaskDispatchIdentity, TaskDispatchStart, TaskHandleType,
            TaskPlanSemanticDigest, TaskSequence,
        };
        let outcome = TaskOutcomeContract::new(payload);
        let producer = NeedProducerSpec::new(
            NeedProducerFamily::HostAdapterTask,
            NeedProducerContractDigest::from_bytes([1; 32]),
            TaskPlanSemanticDigest::from_bytes([2; 32]),
            NeedProducerSiteDigest::from_bytes([3; 32]),
            TaskHandleType::Need {
                payload: RuntimeTypeSemanticDigest::from_bytes(
                    *outcome.payload_semantic_identity().as_bytes(),
                ),
            },
            RuntimeValue::usize(sequence).try_digest(1024).unwrap(),
        );
        let mut journal = TaskAdmissionJournal::default();
        let handle = journal
            .ensure_task(TaskSpec {
                generation,
                producer: NeedProducerInstance::try_from(&producer).unwrap(),
                class: TaskClass::Background,
                priority: TaskPriority(0),
                cancel_scope: CancelScopeId("browser-host-tests".into()),
                policy: TaskPolicy::AlwaysStart,
                outcome,
                debug_label: request.host_call_id(),
                request: request.into(),
            })
            .unwrap();
        HostTaskDispatch::try_new(
            TaskDispatchStart::new(
                TaskDispatchIdentity::new(
                    handle.correlation,
                    LogicalEpoch(0),
                    TaskSequence(sequence),
                ),
                None,
            ),
            journal.submission(handle).unwrap(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn virtual_paths_reject_traversal_and_host_paths() {
        for path in [
            "save:../slot.json",
            "save:/slot.json",
            "save:slot//data.json",
            "save:slot\\data.json",
            "native:slot.json",
        ] {
            assert!(
                validate_virtual_path(path).is_err(),
                "path should fail: {path}"
            );
        }
    }
}
