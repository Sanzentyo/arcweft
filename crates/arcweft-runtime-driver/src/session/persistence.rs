//! Foreground runtime activation and atomic session snapshot persistence.

use crate::session_save::{
    BundleSessionBoundSavePayload, BundleSessionRestoreState, BundleSessionRetiredArtifactSnapshot,
    BundleSessionTaskDispatchSnapshot, required_retired_runtime_generations,
};
use arcweft_core::entry::RuntimeSchemaLimits;
use arcweft_core::plan::{RuntimeDialogueContentApplicationKey, RuntimeLineId};
use arcweft_core::task::{GenerationId, RuntimeProgramOwner, TaskId, TaskSequence};
use arcweft_core::value::{
    RuntimeBundleAssetContext, RuntimeBundleAssetOpaqueRole, RuntimeFormatContext,
};
use std::collections::BTreeMap;

use super::retained_assets::RetainedAssetReferences;
use super::{
    Arc, ArcweftRuntimeExecutorSnapshot, BUNDLE_SESSION_SAVE_SCHEMA_ID,
    BUNDLE_SESSION_SAVE_SCHEMA_VERSION, BundleEntryStart, BundleEntryStartError,
    BundlePresentationSnapshot, BundleSession, BundleSessionCharacterPresentationSnapshot,
    BundleSessionExecutorSnapshot, BundleSessionGenerationSnapshot, BundleSessionPendingBlocker,
    BundleSessionRuntimeSnapshot, BundleSessionSaveError, BundleSessionSavePayload,
    BundleSessionSnapshot, BundleViewRuntime, RuntimeExecutor, RuntimeTaskRegistry, SessionRuntime,
    StartedForegroundEntry, TaskRuntimePin, ViewProjectionInput, ViewVirtualizationRuntime,
    digest_label, project_view_resources, reconciled_root_handles_for_restore,
    validate_presentation_runtime_status, validate_presentation_snapshot,
    validate_virtual_list_scroll_owner,
};

mod cold_restore;

#[derive(Clone, Copy)]
enum DirectCallRestorePolicy {
    ExternalReply,
    RetainedReply,
}
pub use cold_restore::PreparedBundleSessionRestore;

struct RestoredSessionResources {
    tasks: RuntimeTaskRegistry,
    task_pins: BTreeMap<TaskSequence, TaskRuntimePin>,
    reensure: BTreeMap<TaskId, super::HostTaskDispatch>,
    virtualization: ViewVirtualizationRuntime,
    view_runtime: BundleViewRuntime,
}

struct SessionRestoreValueValidator<'a> {
    callback: Option<
        &'a mut dyn for<'value> FnMut(
            arcweft_core::value::RuntimeBorrowedValue<'value>,
        ) -> Result<(), String>,
    >,
    missing_catalog_role: Option<RuntimeBundleAssetOpaqueRole>,
    needs_catalog: bool,
    assets: RetainedAssetReferences,
}

impl<'a> SessionRestoreValueValidator<'a> {
    fn new(
        callback: Option<
            &'a mut dyn for<'value> FnMut(
                arcweft_core::value::RuntimeBorrowedValue<'value>,
            ) -> Result<(), String>,
        >,
    ) -> Self {
        Self {
            callback,
            missing_catalog_role: None,
            needs_catalog: true,
            assets: RetainedAssetReferences::default(),
        }
    }

    fn recording() -> Self {
        Self {
            needs_catalog: false,
            ..Self::new(None)
        }
    }

    fn validate_value(
        &mut self,
        value: arcweft_core::value::RuntimeBorrowedValue<'_>,
    ) -> Result<(), String> {
        if let Some((role, context)) = RuntimeBundleAssetContext::from_retained_value(value)
            .map_err(|error| error.to_string())?
        {
            self.assets.record(context)?;
            if self.needs_catalog && self.callback.is_none() {
                self.missing_catalog_role = Some(role);
                return Err(format!(
                    "bundle asset value {role:?} requires a catalog validator"
                ));
            }
        }
        if let Some(callback) = self.callback.as_deref_mut() {
            callback(value)
        } else {
            Ok(())
        }
    }

    fn finish(&mut self, result: Result<(), String>) -> Result<(), BundleSessionSaveError> {
        if let Some(role) = self.missing_catalog_role.take() {
            return Err(BundleSessionSaveError::BundleAssetCatalogValidatorRequired { role });
        }
        result.map_err(|message| BundleSessionSaveError::RuntimeValueValidation { message })
    }

    fn visit_presentation(
        &mut self,
        presentation: &BundlePresentationSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        let result = presentation.try_visit_frames(|frame| {
            frame.visit_runtime_values(|value| self.validate_value(value))
        });
        self.finish(result)?;
        self.visit_stage(&presentation.line_stage)
    }

    fn visit_stage(
        &mut self,
        stage: &crate::line_stage::BundleLineStage,
    ) -> Result<(), BundleSessionSaveError> {
        let result = stage
            .actors()
            .iter()
            .try_for_each(|actor| self.assets.record(actor.origin()));
        self.finish(result)
    }

    fn visit_snapshot(
        &mut self,
        snapshot: &BundleSessionSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        let result = snapshot
            .executor
            .state
            .visit_borrowed_runtime_values(|value| self.validate_value(value))
            .map_err(|error| error.to_string());
        self.finish(result)?;
        let result = snapshot
            .view_runtime
            .visit_borrowed_runtime_values(|value| self.validate_value(value));
        self.finish(result)?;
        self.visit_presentation(&snapshot.presentation)
    }

    fn visit_payload(
        &mut self,
        payload: &BundleSessionBoundSavePayload,
    ) -> Result<(), BundleSessionSaveError> {
        let result = payload
            .executor
            .state
            .visit_borrowed_runtime_values(|value| self.validate_value(value))
            .map_err(|error| error.to_string());
        self.finish(result)?;
        let result = payload
            .view_runtime
            .visit_borrowed_runtime_values(|value| self.validate_value(value));
        self.finish(result)?;
        let result = payload.presentation.try_visit_frames(|frame| {
            frame.visit_runtime_values(|value| self.validate_value(value))
        });
        self.finish(result)?;
        self.visit_stage(&payload.presentation.line_stage)
    }
}

impl BundleSession {
    /// The wire projection cannot manufacture a second presentation authority.
    /// Both live save and staged restore compare it with the exact executor.
    fn validate_execution_presentation(
        &self,
        executor: &super::ArcweftRuntimeExecutor,
        presentation: &BundlePresentationSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        let reject = |message| BundleSessionSaveError::Presentation { message };
        self.validate_retained_line_stage(executor, &presentation.line_stage)
            .map_err(|error| reject(error.to_owned()))?;
        let frame = executor
            .presentation_frame(arcweft_core::entry::RuntimeSchemaLimits::engine_default())
            .map_err(|error| reject(error.to_string()))?;
        let projection = crate::presentation_projection::PresentationProjection::try_new(
            frame,
            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
        )
        .map_err(|error| reject(error.to_string()))?;
        let images = if self.view_runtime.has_program() {
            project_view_resources(
                &presentation.view,
                &ViewProjectionInput {
                    executable_definitions: &self.view_runtime.definition_ids(),
                    current_images: &projection.images,
                    current_text_inputs: &presentation.text_inputs,
                    images: &self.image_objects,
                    text_inputs: &self.text_inputs,
                    action_buttons: &self.action_buttons,
                    focus_groups: &self.focus_groups,
                    focus_navigation: &self.focus_navigation,
                },
            )
            .images
        } else {
            projection.images
        };
        if presentation.presentation_handles != projection.handles
            || presentation.images != images
            || presentation.viewport_fit != projection.viewport_fit
        {
            return Err(reject("saved display resources differ from the original execution custody and retained View frame".to_owned()));
        }
        Ok(())
    }

    /// Starts a fresh foreground entry on the currently committed active generation.
    pub fn start_foreground_entry_on_current_generation(
        &mut self,
        start: BundleEntryStart,
    ) -> Result<StartedForegroundEntry, BundleEntryStartError> {
        let generation = self.swap.active_generation_id();
        let runtime = self
            .runtime_images
            .get(generation)?
            .runtime()
            .start_entry(start, &self.options.root_command_host_calls)?;
        let mut environment = self.environment.clone();
        let _environment_update = environment.replace_theme(runtime.view_theme_environment)?;
        let entry = runtime.entry;
        let mut executor = runtime.spawn_executor()?;
        executor.inherit_product_host_call_sequence(&self.executor);
        self.activate_runtime(runtime);
        self.executor = executor;
        self.environment = environment;
        self.presentation_generation = self.swap.pin_active_generation();
        self.executable_generation = self.swap.pin_active_generation();
        self.runtime_generation_pin = Some(self.swap.pin_active_generation());
        self.pending_input_events.clear();
        self.pending_dialogue_input_actions.clear();
        self.pending_presentation_inputs.clear();
        self.pending_host_call_results.clear();
        self.pending_deferred_root_events.clear();
        self.pending_root_command_results.clear();
        self.waiting_action_receive_calls.clear();
        self.presentation = BundlePresentationSnapshot::default();
        self.view_virtualization = ViewVirtualizationRuntime::default();
        self.retire_unused_generations();
        Ok(StartedForegroundEntry { generation, entry })
    }

    pub fn snapshot_session(&self) -> Result<BundleSessionSnapshot, BundleSessionSaveError> {
        let executable = self.installed_executable_image()?;
        let mut admission = executable
            .program
            .retained_value_admission(RuntimeSchemaLimits::engine_default());
        admission
            .validate_metadata_string(&self.source_label)
            .map_err(|error| BundleSessionSaveError::Encode {
                message: error.to_string(),
            })?;
        let needs = self.executor.quiescence_blocking_needs();
        if !needs.is_empty() {
            return Err(BundleSessionSaveError::NeedsQuiescence { needs });
        }
        let blockers = self.session_save_blockers();
        if !blockers.is_empty() {
            return Err(BundleSessionSaveError::NonQuiescent { blockers });
        }
        let recoverable_tasks = self
            .tasks
            .snapshot_recoverable(
                &self.executor.recoverable_dispatches(),
                self.next_task_sequence,
            )
            .map_err(|message| BundleSessionSaveError::TaskDispatch { message })?;
        let runtime_generation_pin = self.current_fiber_generation();
        validate_presentation_snapshot(&self.presentation, &self.fx_definitions)?;
        self.validate_execution_presentation(&self.executor, &self.presentation)?;
        self.validate_presentation_runtime_context(&self.presentation)?;
        validate_dialogue_view_save_point(&self.view_runtime, &self.presentation)?;
        validate_presentation_runtime_status(
            &self.presentation,
            &self.executor.fiber().frame.status,
        )?;
        let active = self.active_generation();
        let state = self.executor.snapshot_product_for_save()?;
        let executor = BundleSessionExecutorSnapshot {
            generation: self.executable_generation.id,
            state,
        };
        let active_entry = self
            .executor
            .active_entry_snapshot_identity()
            .map_err(|error| BundleSessionSaveError::Root {
                message: error.to_string(),
            })?
            .ok_or_else(|| BundleSessionSaveError::UnsupportedExecutorTier {
                tier: self.executor.tier().as_str().to_owned(),
            })?;
        let next_step_index =
            u64::try_from(self.next_step_index).map_err(|_| BundleSessionSaveError::Encode {
                message: "next step index does not fit the final u64 session field".to_owned(),
            })?;
        let mut snapshot = BundleSessionSnapshot {
            generation: BundleSessionGenerationSnapshot {
                active_generation: active.id,
                artifact: active.artifact_identity,
                dialogue_content: active.dialogue_content,
                awbc_abi: active.awbc_abi,
                adapter_requirements: active.adapter_requirements,
                presentation_generation: self.presentation_generation.id,
                retired_artifacts: Vec::new(),
            },
            active_locale: self.active_locale.clone(),
            character_presentation: self.character_presentation_snapshot(&self.presentation)?,
            active_entry,
            runtime: BundleSessionRuntimeSnapshot {
                source_label: self.source_label.clone(),
                next_step_index,
                next_task_sequence: self.next_task_sequence,
                next_dialogue_input_sequence: self.next_dialogue_input_sequence,
                next_generation_id: self.next_generation_id,
                runtime_generation_pin,
                recoverable_tasks,
            },
            executor,
            presentation: self.presentation.clone(),
            view_virtualization: self.view_virtualization.snapshot(),
            view_runtime: self.view_runtime.snapshot().map_err(|error| {
                BundleSessionSaveError::ViewRuntime {
                    message: error.to_string(),
                }
            })?,
        };
        let mut visitor = SessionRestoreValueValidator::recording();
        visitor.visit_snapshot(&snapshot)?;
        let mut origins = visitor
            .assets
            .resolve(|id| self.asset_artifact_identity_for_generation(id))
            .map_err(|message| BundleSessionSaveError::RuntimeValueValidation { message })?;
        for row in self.retired_runtime_artifacts(
            runtime_generation_pin,
            &snapshot.runtime.recoverable_tasks,
        )? {
            origins
                .insert(row.generation, row.artifact)
                .map_err(|message| BundleSessionSaveError::RuntimeValueValidation { message })?;
        }
        snapshot.generation.retired_artifacts = origins.into_rows(active.id);
        Ok(snapshot)
    }

    fn character_presentation_snapshot(
        &self,
        presentation: &BundlePresentationSnapshot,
    ) -> Result<Option<BundleSessionCharacterPresentationSnapshot>, BundleSessionSaveError> {
        let snapshot = self.character_presentation_identity()?;
        self.validate_character_presentation_frames(
            snapshot.as_ref(),
            &self.active_locale,
            presentation,
        )?;
        Ok(snapshot)
    }

    pub(super) fn validate_presentation_runtime_context(
        &self,
        presentation: &BundlePresentationSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        let runtime = self.installed_executable_image()?;
        let owner = RuntimeProgramOwner::Awbc(runtime.program.program_arc());
        validate_dialogue_content_frames(runtime, presentation)?;
        presentation
            .validate_runtime_context(&owner, runtime.character_dialogue_schema.as_deref())
            .map_err(|message| BundleSessionSaveError::Presentation { message })
    }

    fn character_presentation_identity(
        &self,
    ) -> Result<Option<BundleSessionCharacterPresentationSnapshot>, BundleSessionSaveError> {
        match &self.character_presentation {
            Some(catalog) => {
                let generation = catalog.generation();
                Ok(Some(BundleSessionCharacterPresentationSnapshot {
                    semantic_digest: generation.semantic_digest(),
                }))
            }
            None => Ok(None),
        }
    }

    fn validate_character_presentation_frames(
        &self,
        snapshot: Option<&BundleSessionCharacterPresentationSnapshot>,
        active_locale: &arcweft_id::LocaleTag,
        presentation: &BundlePresentationSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        let has_dialogue = presentation.dialogue.iter().next().is_some();
        let (Some(_snapshot), Some(catalog)) = (snapshot, self.character_presentation.as_ref())
        else {
            return if has_dialogue {
                Err(BundleSessionSaveError::CharacterPresentation {
                    message: "retained dialogue entries require Character presentation identity"
                        .to_owned(),
                })
            } else {
                Ok(())
            };
        };
        let locales = arcweft_character::presentation_name::CharacterNameResolutionLocales::new(
            active_locale,
            self.project_locale.source(),
            self.project_locale.fallback(),
        );
        for dialogue in presentation.dialogue.iter() {
            for entry in dialogue.entries() {
                let frame = entry.frame();
                let resolved = catalog
                    .data()
                    .resolve(&frame.character.id, locales)
                    .map_err(|error| BundleSessionSaveError::CharacterPresentation {
                        message: format!(
                            "line `{}` Character `{}` cannot be resolved: {error}",
                            frame.line, frame.character.id
                        ),
                    })?;
                if resolved.value() != frame.character.display_name {
                    return Err(BundleSessionSaveError::CharacterPresentation {
                        message: format!(
                            "line `{}` Character `{}` saved display name does not match the accepted catalog",
                            frame.line, frame.character.id
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    pub fn export_session_save_bytes(&self) -> Result<Vec<u8>, BundleSessionSaveError> {
        let snapshot = self.snapshot_session()?;
        let executable = self.installed_executable_image()?;
        let payload = BundleSessionSavePayload::from_snapshot(
            &snapshot,
            &executable.program,
            &self.installed_presentation_image().program,
            executable.character_dialogue_schema.as_deref(),
        )?;
        arcweft_save::encode_typed_json_save(
            &payload,
            arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID),
            BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        )
        .map_err(|error| BundleSessionSaveError::Encode {
            message: error.to_string(),
        })
    }

    pub fn import_session_save_bytes(
        &mut self,
        bytes: &[u8],
        options: &arcweft_save::SaveDecodeOptions,
    ) -> Result<(), BundleSessionSaveError> {
        self.import_session_save_bytes_with_optional_value_validator(
            bytes,
            options,
            None,
            DirectCallRestorePolicy::ExternalReply,
        )
    }

    /// Validates retained values while the save is inert, before constructing
    /// the generation-pinned executor or View state.
    /// The supplied validator should verify bundle-owned handles against the
    /// exact retained catalog for each artifact identity carried by the value.
    pub fn import_session_save_bytes_with_value_validator(
        &mut self,
        bytes: &[u8],
        options: &arcweft_save::SaveDecodeOptions,
        mut validator: impl for<'value> FnMut(
            arcweft_core::value::RuntimeBorrowedValue<'value>,
        ) -> Result<(), String>,
    ) -> Result<(), BundleSessionSaveError> {
        self.import_session_save_bytes_with_optional_value_validator(
            bytes,
            options,
            Some(&mut validator),
            DirectCallRestorePolicy::ExternalReply,
        )
    }

    /// Restores a native hosted checkpoint whose direct replies have already
    /// been recorded under their issued call receipts.
    pub fn import_hosted_session_save_bytes(
        &mut self,
        bytes: &[u8],
        options: &arcweft_save::SaveDecodeOptions,
        mut validator: impl for<'value> FnMut(
            arcweft_core::value::RuntimeBorrowedValue<'value>,
        ) -> Result<(), String>,
    ) -> Result<(), BundleSessionSaveError> {
        self.import_session_save_bytes_with_optional_value_validator(
            bytes,
            options,
            Some(&mut validator),
            DirectCallRestorePolicy::RetainedReply,
        )
    }

    fn import_session_save_bytes_with_optional_value_validator(
        &mut self,
        bytes: &[u8],
        options: &arcweft_save::SaveDecodeOptions,
        validator: Option<
            &mut dyn for<'value> FnMut(
                arcweft_core::value::RuntimeBorrowedValue<'value>,
            ) -> Result<(), String>,
        >,
        host_calls: DirectCallRestorePolicy,
    ) -> Result<(), BundleSessionSaveError> {
        let payload = decode_session_save(bytes, options)?;
        payload.admit_inert_execution_generation()?;
        self.validate_session_save_generations(&payload)?;
        let executable = self.installed_executable_image()?;
        let snapshot = admit_session_save(
            payload,
            executable,
            self.installed_presentation_image(),
            &self.view_runtime,
            validator,
            host_calls,
        )?;
        self.restore_session_snapshot_admitted(snapshot)
    }

    pub fn restore_session_snapshot(
        &mut self,
        snapshot: BundleSessionSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        self.restore_session_snapshot_with_optional_value_validator(snapshot, None)
    }

    /// Checks every retained value before restoring executor or View state.
    pub fn restore_session_snapshot_with_value_validator(
        &mut self,
        snapshot: BundleSessionSnapshot,
        mut validator: impl for<'value> FnMut(
            arcweft_core::value::RuntimeBorrowedValue<'value>,
        ) -> Result<(), String>,
    ) -> Result<(), BundleSessionSaveError> {
        self.restore_session_snapshot_with_optional_value_validator(snapshot, Some(&mut validator))
    }

    fn restore_session_snapshot_with_optional_value_validator(
        &mut self,
        snapshot: BundleSessionSnapshot,
        validator: Option<
            &mut dyn for<'value> FnMut(
                arcweft_core::value::RuntimeBorrowedValue<'value>,
            ) -> Result<(), String>,
        >,
    ) -> Result<(), BundleSessionSaveError> {
        self.validate_session_save_generations(&snapshot)?;
        self.admit_session_snapshot_resources(&snapshot)?;
        let reconciled_roots = reconciled_root_handles_for_restore(
            &snapshot.presentation.presentation_handles,
            snapshot.presentation.dialogue.view_root_handles(),
        )
        .map_err(|error| BundleSessionSaveError::ViewRuntime {
            message: error.to_string(),
        })?;
        snapshot
            .view_runtime
            .admit_occurrence_paths(&self.view_runtime, &reconciled_roots)
            .map_err(|error| BundleSessionSaveError::ViewRuntime {
                message: error.to_string(),
            })?;
        let mut visitor = SessionRestoreValueValidator::recording();
        visitor.visit_snapshot(&snapshot)?;
        validate_retained_asset_inventory(&snapshot, visitor.assets)?;
        SessionRestoreValueValidator::new(validator).visit_snapshot(&snapshot)?;
        self.restore_session_snapshot_admitted(snapshot)
    }

    fn admit_session_snapshot_resources(
        &self,
        snapshot: &BundleSessionSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        let executable = self.installed_executable_image()?;
        let owner = RuntimeProgramOwner::Awbc(executable.program.program_arc());
        let mut admission = executable
            .program
            .retained_value_admission(RuntimeSchemaLimits::engine_default());
        snapshot
            .runtime
            .admit_metadata(&mut admission)
            .map_err(|error| BundleSessionSaveError::TaskDispatch {
                message: error.to_string(),
            })?;
        self.installed_presentation_image()
            .program
            .admit_retained_roots(&mut admission, |admission| {
                snapshot.view_runtime.admit_resources(admission)
            })?;
        snapshot.admit_executor(&owner, &mut admission)?;
        snapshot
            .presentation
            .admit_retained(
                &mut admission,
                executable.character_dialogue_schema.as_deref(),
            )
            .map_err(|message| BundleSessionSaveError::Presentation { message })
    }

    fn restore_session_snapshot_admitted(
        &mut self,
        snapshot: BundleSessionSnapshot,
    ) -> Result<(), BundleSessionSaveError> {
        let (state, snapshot) = snapshot.split_executor();
        self.validate_restored_presentation(&snapshot)?;
        let old_program = self.executor.product_awbc_program().ok_or_else(|| {
            BundleSessionSaveError::UnsupportedExecutorTier {
                tier: self.executor.tier().as_str().to_owned(),
            }
        })?;
        let old_image = self.executor.product_inert_rollback_image()?;
        let old_entry = old_image
            .active_entry_snapshot_identity(old_program)
            .map_err(|error| BundleSessionSaveError::Root {
                message: error.to_string(),
            })?;
        let original = self
            .executor
            .take_product_for_restore()
            .expect("validated Product tier has one executor owner");
        let restored_executor = match original.restore_entry_snapshot(
            ArcweftRuntimeExecutorSnapshot::AwbcProduct(state),
            &snapshot.active_entry,
        ) {
            Ok(executor) => executor,
            Err(error) => {
                let (owner, reason) = error.into_parts();
                self.executor.install_after_restore(owner);
                return Err(reason.into());
            }
        };
        match self.prepare_restored_resources(&snapshot, &restored_executor) {
            Ok(resources) => {
                self.executor.install_after_restore(restored_executor);
                self.commit_restored_state(snapshot, resources);
                Ok(())
            }
            Err(error) => {
                let rollback = restored_executor
                    .restore_product_rollback_image(old_image, &old_entry)
                    .expect("captured inert image restores the exact prior Product owner");
                self.executor.install_after_restore(rollback);
                Err(error)
            }
        }
    }

    fn validate_restored_presentation(
        &self,
        snapshot: &BundleSessionRestoreState,
    ) -> Result<(), BundleSessionSaveError> {
        let expected_character_presentation = self.character_presentation_identity()?;
        if snapshot.character_presentation != expected_character_presentation {
            return Err(BundleSessionSaveError::CharacterPresentation {
                message: "saved Character presentation digest does not match the active artifact"
                    .to_owned(),
            });
        }
        self.validate_character_presentation_frames(
            snapshot.character_presentation.as_ref(),
            &snapshot.active_locale,
            &snapshot.presentation,
        )?;
        validate_presentation_snapshot(&snapshot.presentation, &self.fx_definitions)?;
        self.validate_presentation_runtime_context(&snapshot.presentation)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "task receipts and presentation must all be validated before publication"
    )]
    fn prepare_restored_resources(
        &self,
        snapshot: &BundleSessionRestoreState,
        restored_executor: &super::ArcweftRuntimeExecutor,
    ) -> Result<RestoredSessionResources, BundleSessionSaveError> {
        self.validate_execution_presentation(restored_executor, &snapshot.presentation)?;
        validate_presentation_runtime_status(
            &snapshot.presentation,
            &restored_executor.fiber().frame.status,
        )?;
        let restored_launches = restored_executor.recoverable_dispatches();
        let restored_tasks = RuntimeTaskRegistry::restore_recoverable(
            &snapshot.runtime.recoverable_tasks,
            &restored_launches,
            snapshot.runtime.next_task_sequence,
        )
        .map_err(|message| BundleSessionSaveError::TaskDispatch { message })?;
        let mut restored_task_pins = std::collections::BTreeMap::new();
        let mut restored_reensure = std::collections::BTreeMap::new();
        for row in &snapshot.runtime.recoverable_tasks {
            let image = self
                .runtime_images
                .get(row.correlation.generation)
                .map_err(|_| BundleSessionSaveError::GenerationMismatch {
                    field: "recoverable_task_runtime_image",
                    saved: format!("{:?}", row.correlation.generation),
                    actual: "runtime image unavailable for dispatch recovery".to_owned(),
                })?;
            let generation = Arc::clone(image.generation());
            let launch = restored_launches
                .iter()
                .find(|launch| launch.submission.handle().correlation == row.correlation)
                .expect("registry restore matched each task correlation");
            let task = launch.submission.clone();
            let bundle_asset_context = matches!(
                &task.spec().request,
                arcweft_core::task::TaskRequest::Host(
                    arcweft_core::task::HostTaskRequest::AssetLoad(_)
                )
            )
            .then(|| image.generation().bundle_asset_context());
            let pin = TaskRuntimePin::at_dispatch(generation, restored_executor, &task)
                .ok_or_else(|| BundleSessionSaveError::TaskDispatch {
                    message: "restored task dispatch lacks its original executable".to_owned(),
                })?;
            restored_task_pins.insert(row.sequence, pin);
            restored_reensure.insert(
                row.correlation.task_id,
                super::HostTaskDispatch {
                    logical_epoch: row.logical_epoch,
                    sequence: row.sequence,
                    task,
                    last_publication_revision: row.last_publication_revision,
                    bundle_asset_context,
                },
            );
        }
        let restored_view_virtualization = ViewVirtualizationRuntime::from_snapshot(
            &snapshot.view_virtualization,
        )
        .map_err(|error| BundleSessionSaveError::ViewVirtualization {
            message: error.to_string(),
        })?;
        let mut restored_view_runtime =
            self.view_runtime
                .try_duplicate_unrestricted()
                .map_err(|error| BundleSessionSaveError::ViewRuntime {
                    message: error.to_string(),
                })?;
        let dialogue = snapshot.presentation.dialogue.view_inputs();
        restored_view_runtime
            .validate_dialogue_inputs(&dialogue)
            .map_err(|error| BundleSessionSaveError::ViewRuntime {
                message: error.to_string(),
            })?;
        let reconciled_root_handles = reconciled_root_handles_for_restore(
            &snapshot.presentation.presentation_handles,
            dialogue
                .iter()
                .map(|input| (input.handle.clone(), input.view)),
        )
        .map_err(|error| BundleSessionSaveError::ViewRuntime {
            message: error.to_string(),
        })?;
        restored_view_runtime
            .restore(&snapshot.view_runtime, &reconciled_root_handles)
            .map_err(|error| BundleSessionSaveError::ViewRuntime {
                message: error.to_string(),
            })?;
        validate_dialogue_view_save_point(&restored_view_runtime, &snapshot.presentation)?;
        restored_view_runtime
            .validate_frame(&snapshot.presentation.view)
            .map_err(|error| BundleSessionSaveError::ViewRuntime {
                message: error.to_string(),
            })?;
        let executable_definitions = restored_view_runtime.definition_ids();
        let projected_buttons = project_view_resources(
            &snapshot.presentation.view,
            &ViewProjectionInput {
                executable_definitions: &executable_definitions,
                current_images: &snapshot.presentation.images,
                current_text_inputs: &snapshot.presentation.text_inputs,
                images: &self.image_objects,
                text_inputs: &self.text_inputs,
                action_buttons: &self.action_buttons,
                focus_groups: &self.focus_groups,
                focus_navigation: &self.focus_navigation,
            },
        )
        .action_buttons;
        if snapshot
            .presentation
            .action_buttons
            .iter()
            .filter(|button| button.dialogue_mount.is_some())
            .any(|button| !projected_buttons.contains(button))
        {
            return Err(BundleSessionSaveError::Presentation {
                message: "dialogue action-button provenance differs from its sealed View mount"
                    .to_owned(),
            });
        }
        for list in restored_view_virtualization.mounts() {
            validate_virtual_list_scroll_owner(
                &snapshot.presentation.view,
                list.scroll_target(),
                list.axis(),
            )
            .map_err(|error| BundleSessionSaveError::ViewVirtualization {
                message: error.to_string(),
            })?;
        }
        Ok(RestoredSessionResources {
            tasks: restored_tasks,
            task_pins: restored_task_pins,
            reensure: restored_reensure,
            virtualization: restored_view_virtualization,
            view_runtime: restored_view_runtime,
        })
    }

    fn commit_restored_state(
        &mut self,
        snapshot: BundleSessionRestoreState,
        resources: RestoredSessionResources,
    ) {
        let active_generation = self.active_generation().id;
        let restored_locale = snapshot.active_locale;
        let runtime = snapshot.runtime;
        self.executor
            .set_format_context(RuntimeFormatContext::new(restored_locale.clone()));
        let active_image = self
            .runtime_images
            .get_mut(active_generation)
            .expect("validated active generation has one runtime image");
        active_image.runtime_mut().active_locale = restored_locale.clone();

        self.source_label = runtime.source_label;
        self.next_step_index = usize::try_from(runtime.next_step_index)
            .expect("saved step index was checked before restoration");
        self.next_task_sequence = runtime.next_task_sequence;
        self.next_dialogue_input_sequence = runtime.next_dialogue_input_sequence;
        self.next_generation_id = runtime.next_generation_id;
        self.active_locale = restored_locale;
        self.runtime_generation_pin = runtime.runtime_generation_pin.map(|id| {
            Arc::clone(
                self.runtime_images
                    .get(id)
                    .expect("validated saved execution generation has a retained image")
                    .generation(),
            )
        });
        self.pending_input_events.clear();
        self.pending_dialogue_input_actions.clear();
        self.pending_presentation_inputs.clear();
        self.pending_text_control_write_backs.clear();
        self.pending_host_call_results.clear();
        self.pending_deferred_root_events.clear();
        self.pending_root_command_results.clear();
        self.waiting_action_receive_calls.clear();
        self.task_generation_pins = resources.task_pins;
        self.tasks = resources.tasks;
        self.pending_task_reensure = resources.reensure;
        self.presentation = snapshot.presentation;
        self.view_virtualization = resources.virtualization;
        self.view_runtime = resources.view_runtime;
        self.retire_unused_generations();
    }

    fn session_save_blockers(&self) -> Vec<BundleSessionPendingBlocker> {
        let mut blockers = Vec::new();
        if !self.pending_presentation_inputs.is_empty() {
            blockers.push(BundleSessionPendingBlocker::PendingPresentationInputs {
                count: self.pending_presentation_inputs.len(),
            });
        }
        let pending_input_count = self
            .pending_input_events
            .len()
            .checked_add(self.pending_dialogue_input_actions.len())
            .expect("pending input collections fit addressable memory");
        if pending_input_count > 0 {
            blockers.push(BundleSessionPendingBlocker::PendingInputEvents {
                count: pending_input_count,
            });
        }
        if !self.pending_text_control_write_backs.is_empty() {
            blockers.push(BundleSessionPendingBlocker::PendingTextControlWriteBacks {
                count: self.pending_text_control_write_backs.len(),
            });
        }
        let pending_host_results = self
            .pending_host_call_results
            .len()
            .checked_add(self.pending_root_command_results.len())
            .expect("two live host-result collections cannot exceed addressable memory");
        if pending_host_results > 0 {
            blockers.push(BundleSessionPendingBlocker::PendingHostCallResults {
                count: pending_host_results,
            });
        }
        if !self.waiting_action_receive_calls.is_empty() {
            blockers.push(BundleSessionPendingBlocker::WaitingActionReceiveCalls {
                count: self.waiting_action_receive_calls.len(),
            });
        }
        let active_tasks = self.tasks.active_count();
        let queued_task_events = self.tasks.queued_task_event_count();
        let recoverable = self.executor.recoverable_dispatches();
        let task_rows = self
            .tasks
            .snapshot_recoverable(&recoverable, self.next_task_sequence);
        if task_rows.is_err() || queued_task_events > 0 {
            blockers.push(BundleSessionPendingBlocker::HostTasks {
                active: active_tasks,
                queued_events: queued_task_events,
            });
        }
        let pins_match = task_rows.as_ref().is_ok_and(|rows| {
            rows.len() == self.task_generation_pins.len()
                && rows.iter().all(|row| {
                    self.task_generation_pins
                        .get(&row.sequence)
                        .is_some_and(|pin| pin.generation.id == row.correlation.generation)
                })
        });
        if !pins_match {
            blockers.push(BundleSessionPendingBlocker::TaskGenerationPins {
                count: self.task_generation_pins.len(),
            });
        }
        let mut pending_root_events = self.pending_deferred_root_events.len();
        if let Some(root) = self.executor.product_root_save_blockers() {
            if root.reducer_active {
                blockers.push(BundleSessionPendingBlocker::ReducerTransactionActive);
            }
            pending_root_events = pending_root_events
                .checked_add(root.pending_events as usize)
                .expect("live root-event queues cannot exceed addressable memory");
            if root.pending_commands > 0 {
                blockers.push(BundleSessionPendingBlocker::PendingRootCommands {
                    count: root.pending_commands,
                });
            }
        }
        if pending_root_events > 0 {
            blockers.push(BundleSessionPendingBlocker::PendingRootEvents {
                count: pending_root_events,
            });
        }
        blockers
    }

    fn retired_runtime_artifacts(
        &self,
        runtime_pin: Option<GenerationId>,
        recoverable_tasks: &[BundleSessionTaskDispatchSnapshot],
    ) -> Result<Vec<BundleSessionRetiredArtifactSnapshot>, BundleSessionSaveError> {
        required_retired_runtime_generations(
            self.swap.active_generation_id(),
            self.presentation_generation.id,
            self.executable_generation.id,
            runtime_pin,
            recoverable_tasks,
        )?
        .into_iter()
        .map(|generation| {
            let image = self.runtime_images.get(generation).map_err(|error| {
                BundleSessionSaveError::GenerationMismatch {
                    field: "retired_artifacts",
                    saved: format!("{generation:?}"),
                    actual: error.to_string(),
                }
            })?;
            Ok(BundleSessionRetiredArtifactSnapshot {
                generation,
                artifact: image.artifact_identity(),
            })
        })
        .collect()
    }

    fn installed_presentation_image(&self) -> &SessionRuntime {
        self.runtime_images
            .get(self.presentation_generation.id)
            .expect("the presentation owner retains its runtime image")
            .runtime()
    }

    pub(super) fn executable_image(&self) -> &SessionRuntime {
        self.runtime_images
            .get(self.executable_generation.id)
            .expect("the executable owner retains its runtime image")
            .runtime()
    }

    fn installed_executable_image(&self) -> Result<&SessionRuntime, BundleSessionSaveError> {
        let executable = self.executable_image();
        let owner = RuntimeProgramOwner::Awbc(executable.program.program_arc());
        if !self.executor.program_owner().same_program(&owner) {
            return Err(BundleSessionSaveError::GenerationMismatch {
                field: "executor_program_owner",
                saved: format!("{:?}", self.executable_generation.id),
                actual: "the original admitted executable".into(),
            });
        }
        Ok(executable)
    }

    fn validate_session_save_generations<P, V, S>(
        &self,
        saved: &BundleSessionSnapshot<P, V, S>,
    ) -> Result<(), BundleSessionSaveError> {
        let snapshot = &saved.generation;
        validate_save_header(saved, self.active_generation())?;
        for (field, saved, actual) in [
            (
                "presentation_generation",
                snapshot.presentation_generation,
                self.presentation_generation.id,
            ),
            (
                "executor_generation",
                saved.executor.generation,
                self.executable_generation.id,
            ),
        ] {
            if saved != actual {
                return Err(BundleSessionSaveError::GenerationMismatch {
                    field,
                    saved: format!("{saved:?}"),
                    actual: format!("{actual:?}"),
                });
            }
        }
        if let Some(pin) = saved.runtime.runtime_generation_pin
            && !self.runtime_images.contains_generation(pin)
        {
            return Err(BundleSessionSaveError::GenerationMismatch {
                field: "runtime_generation_pin",
                saved: format!("{pin:?}"),
                actual: "a retained execution generation".to_owned(),
            });
        }
        let expected = self.retired_runtime_artifacts(
            saved.runtime.runtime_generation_pin,
            &saved.runtime.recoverable_tasks,
        )?;
        let limit = RuntimeSchemaLimits::engine_default().max_sequence_items as usize;
        if snapshot.retired_artifacts.len() > limit
            || snapshot
                .retired_artifacts
                .windows(2)
                .any(|pair| pair[0].generation >= pair[1].generation)
            || expected.iter().any(|row| {
                snapshot
                    .retired_artifacts
                    .binary_search_by_key(&row.generation, |item| item.generation)
                    .is_err()
            })
            || snapshot.retired_artifacts.iter().any(|row| {
                row.generation >= self.active_generation().id
                    || self.asset_artifact_identity_for_generation(row.generation)
                        != Some(row.artifact)
            })
        {
            return Err(BundleSessionSaveError::GenerationMismatch {
                field: "retired_artifacts",
                saved: format!(
                    "{} supplied artifact rows",
                    snapshot.retired_artifacts.len()
                ),
                actual: "the original artifact for every referenced generation".into(),
            });
        }
        Ok(())
    }

    pub(super) fn activate_runtime(&mut self, runtime: SessionRuntime) {
        self.source_label = runtime.source_label;
        self.character_presentation = runtime.character_presentation;
        self.project_locale = runtime.project_locale;
        self.active_locale = runtime.active_locale;
        self.image_objects = runtime.image_objects;
        self.text_inputs = runtime.text_inputs;
        self.action_buttons = runtime.action_buttons;
        self.focus_groups = runtime.focus_groups;
        self.focus_navigation = runtime.focus_navigation;
        self.fx_definitions = runtime.fx_definitions;
        self.view_runtime = runtime.view_runtime;
        self.view_style_palettes = runtime.view_style_palettes;
    }

    pub(super) fn prune_runtime_images(&mut self) {
        let live = self.swap.live_generation_ids();
        self.runtime_images.retain_generations(&live);
    }

    pub(super) fn release_table_only_retired_runtime_images(&mut self) {
        let table_only_generations = self
            .swap
            .retired()
            .iter()
            .filter(|generation| {
                self.runtime_images.contains_generation(generation.id)
                    && Arc::strong_count(generation) <= 2
            })
            .map(|generation| generation.id)
            .collect::<Vec<_>>();
        for generation in table_only_generations {
            self.runtime_images.remove(generation);
        }
    }
}

fn validate_save_header<P, V, S>(
    saved: &BundleSessionSnapshot<P, V, S>,
    active: &super::ProgramGeneration,
) -> Result<(), BundleSessionSaveError> {
    let snapshot = &saved.generation;
    if snapshot.active_generation != active.id {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "active_generation",
            saved: format!("{:?}", snapshot.active_generation),
            actual: format!("{:?}", active.id),
        });
    }
    if saved.runtime.next_generation_id <= active.id.get() {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "next_generation_id",
            saved: saved.runtime.next_generation_id.to_string(),
            actual: format!("greater than active generation {}", active.id.get()),
        });
    }
    usize::try_from(saved.runtime.next_step_index).map_err(|_| {
        BundleSessionSaveError::CounterOutOfRange {
            field: "next_step_index",
            value: saved.runtime.next_step_index,
        }
    })?;
    let actual_artifact = active.artifact_identity;
    if snapshot.artifact != actual_artifact {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "artifact",
            saved: format!("{:?}", snapshot.artifact),
            actual: format!("{actual_artifact:?}"),
        });
    }
    if snapshot.dialogue_content != active.dialogue_content {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "dialogue_content",
            saved: digest_label(&snapshot.dialogue_content),
            actual: digest_label(&active.dialogue_content),
        });
    }
    if snapshot.awbc_abi != active.awbc_abi {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "awbc_abi",
            saved: snapshot.awbc_abi.to_string(),
            actual: active.awbc_abi.to_string(),
        });
    }
    if snapshot.adapter_requirements != active.adapter_requirements {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "adapter_requirements",
            saved: digest_label(&snapshot.adapter_requirements),
            actual: digest_label(&active.adapter_requirements),
        });
    }
    Ok(())
}

fn decode_session_save(
    bytes: &[u8],
    options: &arcweft_save::SaveDecodeOptions,
) -> Result<BundleSessionSavePayload, BundleSessionSaveError> {
    arcweft_save::decode_strict_typed_json_save(
        bytes,
        &arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID),
        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        options,
    )
    .map_err(|error| BundleSessionSaveError::Decode {
        message: error.to_string(),
    })
}

fn admit_session_save(
    payload: BundleSessionSavePayload,
    executable: &SessionRuntime,
    installed: &SessionRuntime,
    view_runtime: &BundleViewRuntime,
    validator: Option<
        &mut dyn for<'value> FnMut(
            arcweft_core::value::RuntimeBorrowedValue<'value>,
        ) -> Result<(), String>,
    >,
    host_calls: DirectCallRestorePolicy,
) -> Result<BundleSessionSnapshot, BundleSessionSaveError> {
    let program = &executable.program;
    let owner = RuntimeProgramOwner::Awbc(program.program_arc());
    let dialogue_schema = executable.character_dialogue_schema.as_deref();
    let view_program = &installed.program;
    let generation = payload.executor.generation;
    let artifact = if generation == payload.generation.active_generation {
        Some(payload.generation.artifact)
    } else {
        payload
            .generation
            .retired_artifacts
            .iter()
            .find(|row| row.generation == generation)
            .map(|row| row.artifact)
    };
    let expected_voice_bundle = artifact.and_then(|artifact| {
        super::ProgramGeneration::bundle_asset_context_for(generation, artifact).ok()
    });
    payload.executor.state.validate_voice_tickets(|ticket| {
        if Some(ticket.bundle()) == expected_voice_bundle
            && super::voice::contains_recording(
                executable.audio_graph.as_deref(),
                ticket.resource(),
            )
        {
            Ok(())
        } else {
            Err(BundleSessionSaveError::RuntimeValueValidation {
                message:
                    "dialogue voice ticket does not belong to its original executable audio catalog"
                        .to_owned(),
            })
        }
    })?;
    let payload = payload.bind_executor(program)?;
    payload.admit_retained(
        &owner,
        view_program,
        &mut program.retained_value_admission(RuntimeSchemaLimits::engine_default()),
        dialogue_schema,
    )?;
    if matches!(host_calls, DirectCallRestorePolicy::RetainedReply)
        && payload.executor.state.has_unanswered_host_calls()
    {
        return Err(BundleSessionSaveError::UnansweredHostCalls);
    }
    let reconciled_roots = reconciled_root_handles_for_restore(
        &payload.presentation.presentation_handles,
        payload.presentation.dialogue.view_root_handles(),
    )
    .map_err(|error| BundleSessionSaveError::ViewRuntime {
        message: error.to_string(),
    })?;
    payload
        .view_runtime
        .admit_occurrence_paths(view_runtime, &reconciled_roots)
        .map_err(|error| BundleSessionSaveError::ViewRuntime {
            message: error.to_string(),
        })?;
    let mut visitor = SessionRestoreValueValidator::recording();
    visitor.visit_payload(&payload)?;
    validate_retained_asset_inventory(&payload, visitor.assets)?;
    SessionRestoreValueValidator::new(validator).visit_payload(&payload)?;
    payload.into_admitted_snapshot(&owner, view_program, dialogue_schema)
}

fn validate_retained_asset_inventory<P, V, S>(
    snapshot: &BundleSessionSnapshot<P, V, S>,
    references: RetainedAssetReferences,
) -> Result<(), BundleSessionSaveError> {
    let header = &snapshot.generation;
    let artifact = |id| {
        if id == header.active_generation {
            Some(header.artifact)
        } else {
            header
                .retired_artifacts
                .binary_search_by_key(&id, |row| row.generation)
                .ok()
                .map(|index| header.retired_artifacts[index].artifact)
        }
    };
    let invalid = |message| BundleSessionSaveError::RuntimeValueValidation { message };
    let mut expected = references.resolve(artifact).map_err(invalid)?;
    for id in required_retired_runtime_generations(
        header.active_generation,
        header.presentation_generation,
        snapshot.executor.generation,
        snapshot.runtime.runtime_generation_pin,
        &snapshot.runtime.recoverable_tasks,
    )? {
        let identity = artifact(id)
            .ok_or_else(|| invalid(format!("runtime generation {id:?} has no exact artifact")))?;
        expected.insert(id, identity).map_err(invalid)?;
    }
    if expected.into_rows(header.active_generation) != header.retired_artifacts {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "retired_artifacts",
            saved: format!("{} supplied artifact rows", header.retired_artifacts.len()),
            actual: "exactly the generations referenced by execution and retained asset values"
                .into(),
        });
    }
    Ok(())
}

fn validate_dialogue_view_save_point(
    runtime: &BundleViewRuntime,
    presentation: &BundlePresentationSnapshot,
) -> Result<(), BundleSessionSaveError> {
    runtime
        .validate_dialogue_snapshot(
            &presentation.view,
            &presentation.dialogue.view_inputs(),
            &presentation.presentation_handles,
        )
        .map_err(|error| BundleSessionSaveError::ViewRuntime {
            message: error.to_string(),
        })
}

fn validate_dialogue_content_frames(
    runtime: &SessionRuntime,
    presentation: &BundlePresentationSnapshot,
) -> Result<(), BundleSessionSaveError> {
    let catalog = &runtime.dialogue_content;
    if let Some(line) = presentation
        .dialogue
        .read_lines()
        .find(|line| !catalog.accepts_read_key(line))
    {
        return Err(BundleSessionSaveError::Presentation {
            message: format!(
                "read history contains an unknown or provisional line {}",
                line.public_label()
            ),
        });
    }
    for dialogue in presentation.dialogue.iter() {
        for entry in dialogue.entries() {
            let frame = entry.frame();
            let content = &frame.content;
            if content.artifact() != entry.activation().artifact() {
                return Err(BundleSessionSaveError::Presentation {
                    message: format!(
                        "dialogue line `{}` Content envelope artifact does not match activation",
                        frame.line
                    ),
                });
            }
            let key =
                RuntimeDialogueContentApplicationKey::new(frame.line.clone(), content.template());
            let content_index = entry.activation().content().get().get() - 1;
            let unit = runtime.program.content_units.get(content_index as usize);
            let matches_original_unit = unit.is_some_and(|unit| {
                unit.template == content.template()
                    && runtime
                        .program
                        .strings
                        .get(unit.public_id.index())
                        .is_some_and(|line| {
                            RuntimeLineId::from_runtime_line_value(line)
                                .is_ok_and(|line| line == frame.line)
                        })
            });
            if !matches_original_unit {
                return Err(BundleSessionSaveError::Presentation {
                    message: format!(
                        "dialogue line `{}` does not match its original executable Content unit",
                        frame.line
                    ),
                });
            }
            let Some(spec) = catalog.find(&key) else {
                return Err(BundleSessionSaveError::Presentation {
                    message: format!(
                        "dialogue line `{}` Content envelope has no catalog record",
                        frame.line
                    ),
                });
            };
            let Some(template) = catalog.find_template(content.template()) else {
                return Err(BundleSessionSaveError::Presentation {
                    message: format!(
                        "dialogue line `{}` Content envelope references missing template {}",
                        frame.line,
                        content.template()
                    ),
                });
            };
            if spec.template_id() != content.template()
                || spec.template_digest() != content.template_digest()
                || template.digest() != content.template_digest()
            {
                return Err(BundleSessionSaveError::Presentation {
                    message: format!(
                        "dialogue line `{}` Content envelope template identity or digest does not match the catalog",
                        frame.line
                    ),
                });
            }
        }
    }
    Ok(())
}
