use crate::bundle_asset::BundleAssetAdapter;
use crate::native_system::host_system_info;
use arcweft_adapter_context::{
    manifest::{AdapterHostCall, AdapterManifest},
    standard,
};
use arcweft_bundle::{BundleVirtualFileRef, BundleVirtualFileSpace};
use arcweft_bundle_assets::BundleAssetResolver;
use arcweft_core::entry::RuntimeSchemaLimits;
use arcweft_core::pattern::RuntimeCheckedType;
use arcweft_core::step::{
    RuntimeHostCallError, RuntimeHostCallErrorKind, RuntimeHostCallMode, RuntimeHostCallRequest,
    RuntimeHostCallResult,
};
use arcweft_core::task::{
    BoundTaskOutcome, BoundTaskSpec, CancelScopeId, GenerationId, HostTaskRequest, LogicalEpoch,
    RuntimeProgramOwner, SchedulerBudget, TaskCompletionError, TaskDispatchIdentity,
    TaskDispatchStart, TaskEnsureError, TaskEvent, TaskEventKind, TaskId, TaskKey,
    TaskOutcomeBindingError, TaskOutcomeContract, TaskPolicy, TaskPriority,
    TaskPublicationRevision, TaskSequence, TaskSpec, TaskSubmission, normalize_task_events,
};
use arcweft_core::task::{ProgramTaskPublicationBatch, RuntimeTaskIngress, RuntimeTaskPublication};
use arcweft_core::value::{
    RuntimeBundleAssetContext, RuntimePayload, RuntimeUnsignedIntWidth, RuntimeValue,
    RuntimeVirtualPath, RuntimeVirtualPathSpace, runtime_sequence_dense_bytes,
    runtime_sequence_values,
};
use arcweft_host_adapter::{
    HostAdapter, HostAdapterCompletion, HostAdapterError, HostAdapterRegistry,
    HostAdapterRegistryBuilder, HostCallArgs, HostCallPolicy, HostTaskAttempt,
    HostTaskAttemptAuthority, HostTaskCompletion, HostTaskMetrics, HostTaskOutcome,
    HostTaskSubmission, HostTaskSubmissionContext, SystemInfoAdapter,
};
use arcweft_runtime_scheduler::{RuntimeScheduler, RuntimeSchedulerStats, TaskClassCounts};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;
use thiserror::Error;

mod save;
pub use save::{
    NativeTaskBridgeSaveError, NativeTaskBridgeSaveSnapshot, PreparedNativeTaskSessionRestore,
};

pub type NativeAdapterRegistrar =
    fn(&Path, HostAdapterRegistryBuilder) -> Result<HostAdapterRegistryBuilder, HostAdapterError>;

/// Physical roots mounted behind Arcweft's native virtual file spaces.
///
/// Authored assets are read-only and may live outside the tool-owned state
/// directory. Save, temporary, and export paths remain under `state`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeFileRoots {
    asset: PathBuf,
    state: PathBuf,
}

#[derive(Debug)]
pub struct NativeTaskBridge {
    policy: HostCallPolicy,
    registry: HostAdapterRegistry,
    sequence: u64,
    dispatches: BTreeMap<TaskId, HostTaskAttempt>,
    attempts: HostTaskAttemptAuthority,
    publication_frontiers: BTreeMap<TaskId, TaskPublicationRevision>,
    restored_dispatches: BTreeMap<TaskId, (TaskDispatchStart, TaskSubmission)>,
    scheduler: RuntimeScheduler,
    pending_host_calls: BTreeMap<TaskId, PendingRuntimeHostCall>,
    retired_host_call_tasks: BTreeMap<TaskId, HostTaskAttempt>,
    seen_host_calls: BTreeSet<arcweft_core::step::RuntimeHostCallId>,
    ready_host_call_results: Vec<RuntimeHostCallResult>,
    stats: NativeTaskStats,
}

#[derive(Clone, Debug)]
struct PendingRuntimeHostCall {
    dispatch: HostTaskAttempt,
    id: arcweft_core::step::RuntimeHostCallId,
    program: RuntimeProgramOwner,
    deterministic: bool,
    result: BoundTaskOutcome,
    publication_revision: Option<TaskPublicationRevision>,
}

#[derive(Debug, Error)]
pub enum NativeTaskBridgeError {
    #[error("failed to bind a task result to its selected program: {0}")]
    TaskBinding(#[from] TaskOutcomeBindingError),
    #[error("task submission rejected a conflicting specification: {0}")]
    TaskSubmission(#[from] TaskEnsureError),
    #[error("task completion rejected an unregistered or repeated event: {0}")]
    TaskCompletion(#[from] TaskCompletionError),
    #[error("native host task dispatch identity sequence is exhausted")]
    DispatchSequenceExhausted,
    #[error("task {task_id:?} has no admitted original program owner")]
    MissingDispatchProgramOwner { task_id: TaskId },
    #[error("task {task_id:?} publication revision is exhausted")]
    PublicationRevisionExhausted { task_id: TaskId },
    #[error(
        "task {task_id:?} asset context generation {context_generation:?} differs from dispatch generation {dispatch_generation:?}"
    )]
    BundleAssetContextGenerationMismatch {
        task_id: TaskId,
        context_generation: GenerationId,
        dispatch_generation: GenerationId,
    },
}

/// One task paired with the exact dispatch start and its retained bundle asset
/// identity, when the request is a bundle-backed asset load.
#[derive(Clone, Debug)]
pub struct NativeTaskDispatch {
    start: TaskDispatchStart,
    task: TaskSubmission,
    bundle_asset_context: Option<RuntimeBundleAssetContext>,
}

impl NativeTaskDispatch {
    #[must_use]
    pub const fn new(
        start: TaskDispatchStart,
        task: TaskSubmission,
        bundle_asset_context: Option<RuntimeBundleAssetContext>,
    ) -> Self {
        Self {
            start,
            task,
            bundle_asset_context,
        }
    }

    #[must_use]
    pub const fn start(&self) -> &TaskDispatchStart {
        &self.start
    }

    #[must_use]
    pub const fn task(&self) -> &TaskSpec {
        self.task.spec()
    }

    pub const fn correlation(&self) -> arcweft_core::task::TaskCorrelation {
        self.task.handle().correlation
    }

    #[must_use]
    pub const fn bundle_asset_context(&self) -> Option<RuntimeBundleAssetContext> {
        self.bundle_asset_context
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct NativeTaskStats {
    /// Successful scheduled work and direct runtime host calls together.
    pub completed_tasks: usize,
    pub completed_host_calls: usize,
    pub failed_tasks: usize,
    pub read_ops: usize,
    pub write_ops: usize,
    pub system_info_ops: usize,
    pub bytes_read: usize,
    pub bytes_written: usize,
    pub parallel_batches: usize,
    pub parallel_tasks: usize,
    pub parallel_io_tasks: usize,
    pub parallel_system_info_tasks: usize,
    pub program_task_terminals: usize,
    pub parallel_workers: usize,
    pub scheduler_submit_elapsed_ns: u128,
    pub scheduler_dispatch_elapsed_ns: u128,
    pub host_complete_elapsed_ns: u128,
    pub event_build_elapsed_ns: u128,
    pub scheduler_complete_elapsed_ns: u128,
    pub scheduler: NativeSchedulerStats,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct NativeSchedulerStats {
    pub submitted: usize,
    pub joined: usize,
    pub dispatched: usize,
    pub completed: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub cancel_requested: usize,
    pub in_flight: usize,
    pub max_in_flight: usize,
    pub dispatch_sorts: usize,
    pub dispatch_sort_items: usize,
    pub completion_sorts: usize,
    pub completion_sort_items: usize,
    pub completion_normalization_passes: usize,
    pub completion_normalization_checks: usize,
    pub completion_events_in: usize,
    pub completion_events_out: usize,
    pub completion_sort_skipped_items: usize,
    pub completion_sort_performed_items: usize,
    pub submitted_by_class: NativeTaskClassCounts,
    pub dispatched_by_class: NativeTaskClassCounts,
    pub completed_by_class: NativeTaskClassCounts,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct NativeTaskClassCounts {
    pub local_view: usize,
    pub io: usize,
    pub cpu: usize,
    pub gpu_prepare: usize,
    pub shader_compile: usize,
    pub wasm_call: usize,
    pub asset_decode: usize,
    pub audio_decode: usize,
    pub audio_render: usize,
    pub tts_synthesis: usize,
    pub bgm_precompose: usize,
    pub lsp: usize,
    pub background: usize,
}

impl NativeTaskBridge {
    pub fn try_new(
        source_path: &Path,
        file_roots: NativeFileRoots,
        cli_args: &[String],
        policy: HostCallPolicy,
        registrars: &[NativeAdapterRegistrar],
    ) -> Result<Self, HostAdapterError> {
        let registry = registry_with_registrars(source_path, file_roots, cli_args, registrars)?;
        Self::try_with_registry(policy, registry)
    }

    pub fn try_with_registry(
        policy: HostCallPolicy,
        registry: HostAdapterRegistry,
    ) -> Result<Self, HostAdapterError> {
        policy.ensure_implemented_by(&registry)?;
        Ok(Self {
            policy,
            registry,
            sequence: 0,
            dispatches: BTreeMap::new(),
            attempts: HostTaskAttemptAuthority::default(),
            publication_frontiers: BTreeMap::new(),
            restored_dispatches: BTreeMap::new(),
            scheduler: RuntimeScheduler::default(),
            pending_host_calls: BTreeMap::new(),
            retired_host_call_tasks: BTreeMap::new(),
            seen_host_calls: BTreeSet::new(),
            ready_host_call_results: Vec::new(),
            stats: NativeTaskStats::default(),
        })
    }

    pub fn standard_policy() -> HostCallPolicy {
        HostCallPolicy::from_returning_manifests([
            standard::native_file_manifest(),
            standard::native_cli_manifest(),
            standard::system_info_manifest(),
        ])
    }

    pub fn policy_from_manifest(manifest: &AdapterManifest) -> HostCallPolicy {
        HostCallPolicy::from_manifests([manifest.clone()])
    }

    /// Checks whether the existing registry can implement an additional
    /// generation's manifest-derived host-call policy.
    pub fn validate_policy_extension(
        &self,
        additional: HostCallPolicy,
    ) -> Result<(), HostAdapterError> {
        self.policy
            .clone()
            .union(additional)
            .ensure_implemented_by(&self.registry)
    }

    /// Admits additional manifest-derived calls without replacing the bridge's
    /// registry, scheduler, dispatch journal, or retained generations.
    pub fn try_allow_policy(&mut self, additional: HostCallPolicy) -> Result<(), HostAdapterError> {
        let expanded = self.policy.clone().union(additional);
        expanded.ensure_implemented_by(&self.registry)?;
        self.policy = expanded;
        Ok(())
    }

    pub fn stats(&self) -> NativeTaskStats {
        let mut stats = self.stats;
        stats.scheduler = NativeSchedulerStats::from(self.scheduler.stats());
        stats
    }

    pub fn read_text_snapshot(file_roots: &NativeFileRoots, value: &str) -> Result<String, String> {
        virtual_path(file_roots, value, NativeFileAccess::Read)
            .and_then(|path| fs::read_to_string(path).map_err(|error| error.to_string()))
    }

    /// Runs adapter work that is bound to the embedding event-loop thread.
    pub fn pump_main_thread(&self) -> Result<(), HostAdapterError> {
        self.registry.pump_main_thread()
    }

    /// Converts pending adapter completions into deterministic scheduler events.
    pub fn poll_completions(&mut self) -> Result<Vec<TaskEvent>, NativeTaskBridgeError> {
        let mut completions = self.registry.drain_completions();
        completions.sort_by(|left, right| {
            left.dispatch
                .identity()
                .correlation
                .task_id
                .cmp(&right.dispatch.identity().correlation.task_id)
                .then_with(|| left.publication_revision.cmp(&right.publication_revision))
        });
        let mut owner_ids = BTreeSet::new();
        let mut host_results = Vec::new();
        let mut host_call_progress_metrics = Vec::new();
        let mut retired_seen = Vec::new();
        let saved_stats = self.stats;
        let saved_sequence = self.sequence;
        let mut pending_host_calls_after = self.pending_host_calls.clone();
        let mut terminal_host_calls = BTreeSet::new();
        let mut task_events = Vec::new();
        for HostAdapterCompletion {
            dispatch,
            publication_revision,
            outcome,
        } in completions
        {
            let task_id = dispatch.identity().correlation.task_id;
            if self.attempts.has_retired(&dispatch) {
                continue;
            }
            if terminal_host_calls.contains(&task_id) {
                self.stats = saved_stats;
                return Err(match outcome.completion {
                    HostTaskCompletion::Progress(_) => {
                        TaskCompletionError::EventAfterTerminal { task_id }
                    }
                    _ => TaskCompletionError::DuplicateTerminalEvent { task_id },
                }
                .into());
            }
            if let Some(mut pending) = pending_host_calls_after.get(&task_id).cloned() {
                if pending.dispatch != dispatch {
                    self.stats = saved_stats;
                    return Err(TaskCompletionError::DispatchMismatch { task_id }.into());
                }
                let expected = pending.publication_revision.map_or(
                    Some(TaskPublicationRevision::FIRST),
                    TaskPublicationRevision::checked_next,
                );
                if expected != Some(publication_revision) {
                    self.stats = saved_stats;
                    return Err(TaskCompletionError::StalePublication { task_id }.into());
                }
                if matches!(&outcome.completion, HostTaskCompletion::Progress(_))
                    && publication_revision.checked_next().is_none()
                {
                    self.stats = saved_stats;
                    return Err(
                        TaskCompletionError::PublicationRevisionExhausted { task_id }.into(),
                    );
                }
                pending.publication_revision = Some(publication_revision);
                if matches!(&outcome.completion, HostTaskCompletion::Progress(_)) {
                    host_call_progress_metrics.push(outcome.metrics);
                    pending_host_calls_after.insert(task_id, pending);
                } else {
                    terminal_host_calls.insert(task_id);
                    pending_host_calls_after.insert(task_id, pending.clone());
                    host_results.push((task_id, pending, outcome));
                }
            } else if let Some(retired) = self.retired_host_call_tasks.get(&task_id) {
                if retired != &dispatch {
                    self.stats = saved_stats;
                    return Err(TaskCompletionError::DispatchMismatch { task_id }.into());
                }
                retired_seen.push(task_id);
                continue;
            } else {
                owner_ids.insert(task_id.clone());
                let event = match self.task_event(TaskCompletion {
                    dispatch,
                    completion: outcome.completion,
                    publication_revision,
                    stats: outcome.metrics,
                }) {
                    Ok(event) => event,
                    Err(error) => {
                        self.stats = saved_stats;
                        return Err(error);
                    }
                };
                task_events.push(event);
            }
        }
        // Validate the host-owned frontier before the scheduler can observe
        // any completion. In particular, a freshly restored scheduler has no
        // prior publication state of its own; the bridge's saved dispatch
        // start remains the authority for rejecting a stale replay.
        if let Err(error) = self.prepare_task_event_frontiers(&task_events) {
            self.stats = saved_stats;
            return Err(error);
        }
        let mut scheduler_after = self.scheduler.clone();
        if let Err(error) = scheduler_after.complete(&mut task_events) {
            self.stats = saved_stats;
            self.sequence = saved_sequence;
            return Err(error.into());
        }
        self.record_scheduler_owner_outcomes(&owner_ids, &task_events);
        let events = normalize_task_events(task_events);
        let frontiers = match self.prepare_task_event_frontiers(&events) {
            Ok(frontiers) => frontiers,
            Err(error) => {
                self.stats = saved_stats;
                self.sequence = saved_sequence;
                return Err(error);
            }
        };
        self.scheduler = scheduler_after;
        self.publication_frontiers = frontiers;
        self.retire_terminal_dispatches(&events);
        self.pending_host_calls = pending_host_calls_after;
        for metrics in host_call_progress_metrics {
            self.record_metrics(metrics);
        }
        for task_id in retired_seen {
            self.retired_host_call_tasks.remove(&task_id);
        }
        for (task_id, pending, outcome) in host_results {
            self.pending_host_calls.remove(&task_id);
            let result = self.host_call_result(pending.id, &pending.result, outcome);
            self.ready_host_call_results.push(result);
        }
        self.ready_host_call_results
            .sort_by(|left, right| left.id.cmp(&right.id));
        Ok(events)
    }

    /// Publishes actual Core body retirement through the same dispatch fence,
    /// outcome validation and scheduler transaction as adapter completions.
    /// Rejection restores all reports; success acknowledges Core retirement.
    pub fn complete_program_tasks(
        &mut self,
        completions: &mut Vec<arcweft_core::task::ProgramTaskCompletion>,
    ) -> Result<Vec<RuntimeTaskIngress>, NativeTaskBridgeError> {
        let started = Instant::now();
        let mut batch = ProgramTaskPublicationBatch::bind(completions, |completion| {
            let task_id = completion.handle().correlation.task_id;
            let accepted = self
                .scheduler
                .bound_spec(&task_id)
                .ok_or(TaskCompletionError::UnknownTask { task_id })?;
            let dispatch = self
                .dispatches
                .get(&task_id)
                .ok_or(TaskCompletionError::DispatchMismatch { task_id })?;
            let revision = self
                .publication_frontiers
                .get(&task_id)
                .map_or(Some(TaskPublicationRevision::FIRST), |revision| {
                    revision.checked_next()
                })
                .ok_or(TaskCompletionError::PublicationRevisionExhausted { task_id })?;
            Ok((accepted.submission(), dispatch.identity().clone(), revision))
        })?;
        // One ordered packet preserves the existing scheduler normalization
        // counters. The owning batch restores the source order on any error.
        batch.sort_for_publication();
        let owners = batch
            .packets()
            .iter()
            .map(|packet| packet.event().correlation.task_id)
            .collect::<BTreeSet<_>>();
        let frontiers = self.prepare_task_event_frontiers(
            batch.packets().iter().map(RuntimeTaskPublication::event),
        )?;
        let event_build_elapsed_ns = started.elapsed().as_nanos();
        let started = Instant::now();
        self.scheduler.complete(batch.packets_mut())?;
        let events = batch.into_publications();
        let scheduler_complete_elapsed_ns = started.elapsed().as_nanos();
        self.record_scheduler_owner_outcomes(
            &owners,
            events.iter().map(RuntimeTaskPublication::event),
        );
        self.stats.program_task_terminals += owners.len();
        self.stats.event_build_elapsed_ns = self
            .stats
            .event_build_elapsed_ns
            .saturating_add(event_build_elapsed_ns);
        self.stats.scheduler_complete_elapsed_ns = self
            .stats
            .scheduler_complete_elapsed_ns
            .saturating_add(scheduler_complete_elapsed_ns);
        self.publication_frontiers = frontiers;
        self.retire_terminal_dispatches(events.iter().map(RuntimeTaskPublication::event));
        Ok(events.into_iter().map(RuntimeTaskIngress::from).collect())
    }

    /// Dispatches direct runtime host calls through the same manifest-owned
    /// adapter registry as temporal tasks. Synchronous results are returned in
    /// call-identity order; suspended completions are retrieved with
    /// [`Self::take_host_call_results`] after [`Self::poll_completions`].
    pub fn complete_host_calls(
        &mut self,
        program: RuntimeProgramOwner,
        logical_epoch: LogicalEpoch,
        requests: Vec<RuntimeHostCallRequest>,
    ) -> Vec<RuntimeHostCallResult> {
        let mut results = requests
            .into_iter()
            .filter_map(|request| self.complete_host_call(program.clone(), logical_epoch, request))
            .collect::<Vec<_>>();
        results.sort_by(|left, right| left.id.cmp(&right.id));
        results
    }

    /// Takes adapter completions for previously suspended direct host calls.
    pub fn take_host_call_results(&mut self) -> Vec<RuntimeHostCallResult> {
        std::mem::take(&mut self.ready_host_call_results)
    }

    fn complete_host_call(
        &mut self,
        program: RuntimeProgramOwner,
        logical_epoch: LogicalEpoch,
        request: RuntimeHostCallRequest,
    ) -> Option<RuntimeHostCallResult> {
        let correlation = request.submission().handle().correlation;
        if self
            .pending_host_calls
            .get(&correlation.task_id)
            .is_some_and(|pending| {
                pending.dispatch.identity().correlation == correlation
                    && pending.id == request.id
                    && pending.program.same_program(&program)
                    && pending.deterministic == request.deterministic
                    && request.mode == RuntimeHostCallMode::Suspend
            })
        {
            // A suspended activation may present its same admitted request
            // while waiting. The original worker keeps publication custody.
            return None;
        }
        if !self.seen_host_calls.insert(request.id.clone()) {
            return Some(host_call_error(
                request.id,
                RuntimeHostCallErrorKind::Rejected,
                "duplicate runtime host-call identity",
            ));
        }
        let runtime_id = request.id.clone();
        let mode = request.mode;
        let result = request.result();
        let contract = request.contract();
        let task_id = correlation.task_id;
        let deterministic = request.deterministic;
        if self.scheduler.contains_task_id(&task_id) {
            return Some(host_call_error(
                runtime_id,
                RuntimeHostCallErrorKind::Rejected,
                "runtime host-call receipt collides with scheduled work",
            ));
        }
        let bound = match BoundTaskSpec::bind(
            request.into_submission(),
            Some(program.clone()),
            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
        ) {
            Ok(bound) => bound,
            Err(error) => {
                return Some(host_call_error(
                    runtime_id,
                    RuntimeHostCallErrorKind::Rejected,
                    error.to_string(),
                ));
            }
        };
        let host_request = bound
            .spec()
            .request
            .as_host()
            .expect("admitted runtime host call");
        if !self.policy.allows(&host_request) {
            return Some(host_call_error(
                runtime_id,
                RuntimeHostCallErrorKind::UnsupportedCapability,
                "host call is not admitted by the active adapter manifests",
            ));
        }
        if !self.registry.contains(&host_request.host_call_id()) {
            return Some(host_call_error(
                runtime_id,
                RuntimeHostCallErrorKind::UnsupportedCapability,
                "host call has no native adapter implementation",
            ));
        }
        if contract
            != self
                .registry
                .host_call_contract(&host_request.host_call_id())
        {
            return Some(host_call_error(
                runtime_id,
                RuntimeHostCallErrorKind::Rejected,
                "host-call contract does not match the registered adapter manifest",
            ));
        }
        if !self.registry.host_call_accepts_runtime_result(
            &host_request.host_call_id(),
            mode,
            result,
        ) {
            return Some(host_call_error(
                runtime_id,
                RuntimeHostCallErrorKind::Rejected,
                "host-call result type does not match the registered adapter manifest",
            ));
        }
        let Some(next_sequence) = self.sequence.checked_add(1) else {
            return Some(host_call_error(
                runtime_id,
                RuntimeHostCallErrorKind::Failed,
                "native host task dispatch identity sequence is exhausted",
            ));
        };
        let dispatch = TaskDispatchIdentity::new(
            bound.handle().correlation,
            logical_epoch,
            TaskSequence(self.sequence),
        );
        self.sequence = next_sequence;
        let context = self
            .attempts
            .issue(dispatch, TaskPublicationRevision::FIRST);
        let attempt = context.attempt().clone();
        match self
            .registry
            .submit_runtime_host_call(&bound, mode, context)
        {
            Some(HostTaskSubmission::Completed(outcome)) => {
                Some(self.host_call_result(runtime_id, bound.outcome(), outcome))
            }
            Some(HostTaskSubmission::Pending) if mode == RuntimeHostCallMode::Suspend => {
                self.pending_host_calls.insert(
                    task_id,
                    PendingRuntimeHostCall {
                        dispatch: attempt,
                        id: runtime_id,
                        program,
                        deterministic,
                        result: bound.outcome().clone(),
                        publication_revision: None,
                    },
                );
                None
            }
            Some(HostTaskSubmission::Pending) => {
                self.registry.cancel(bound.spec(), &attempt);
                self.retired_host_call_tasks.insert(task_id, attempt);
                Some(host_call_error(
                    runtime_id,
                    RuntimeHostCallErrorKind::Failed,
                    "immediate host call remained pending",
                ))
            }
            None => Some(host_call_error(
                runtime_id,
                RuntimeHostCallErrorKind::Failed,
                "registered adapter rejected the host-call request shape",
            )),
        }
    }

    fn host_call_result(
        &mut self,
        id: arcweft_core::step::RuntimeHostCallId,
        expected: &BoundTaskOutcome,
        outcome: HostTaskOutcome,
    ) -> RuntimeHostCallResult {
        self.record_metrics(outcome.metrics);
        match outcome.completion {
            HostTaskCompletion::Progress(_) => {
                self.stats.failed_tasks += 1;
                host_call_error(
                    id,
                    RuntimeHostCallErrorKind::Failed,
                    "adapter returned a progress publication as a terminal host-call result",
                )
            }
            HostTaskCompletion::Ready(value)
                if expected.try_payload(value.value().clone()).is_ok() =>
            {
                self.stats.completed_tasks += 1;
                self.stats.completed_host_calls += 1;
                RuntimeHostCallResult {
                    id,
                    outcome: Ok(value),
                }
            }
            HostTaskCompletion::Ready(_) => {
                self.stats.failed_tasks += 1;
                host_call_error(
                    id,
                    RuntimeHostCallErrorKind::Rejected,
                    "adapter result does not satisfy the selected program host-call result type",
                )
            }
            HostTaskCompletion::Failed(message) => {
                self.stats.failed_tasks += 1;
                host_call_error(id, RuntimeHostCallErrorKind::Failed, message)
            }
        }
    }

    fn record_metrics(&mut self, metrics: HostTaskMetrics) {
        self.stats.read_ops += metrics.read_ops;
        self.stats.write_ops += metrics.write_ops;
        self.stats.system_info_ops += metrics.system_info_ops;
        self.stats.bytes_read += metrics.bytes_read;
        self.stats.bytes_written += metrics.bytes_written;
    }

    /// Retires exact host attempts after the session has accepted cancellation.
    /// The session already owns the terminal event delivered to the runtime.
    pub fn retire_cancelled_tasks<'a>(
        &mut self,
        cancelled: impl IntoIterator<Item = &'a TaskDispatchIdentity>,
    ) -> Result<(), NativeTaskBridgeError> {
        let mut events = Vec::new();
        for identity in cancelled {
            let task_id = identity.correlation.task_id;
            let Some(attempt) = self.dispatches.get(&task_id) else {
                // This dispatch can have a buffered terminal or can have
                // been cancelled before its first physical re-ensure.
                continue;
            };
            if attempt.identity() != identity {
                return Err(TaskCompletionError::DispatchMismatch { task_id }.into());
            }
            let revision = self
                .publication_frontiers
                .get(&task_id)
                .map_or(Some(TaskPublicationRevision::FIRST), |revision| {
                    revision.checked_next()
                })
                .ok_or(NativeTaskBridgeError::PublicationRevisionExhausted { task_id })?;
            events.push(TaskEvent::from_dispatch(
                identity.clone(),
                revision,
                TaskEventKind::Cancelled,
            ));
        }
        if events.is_empty() {
            return Ok(());
        }
        self.prepare_task_event_frontiers(&events)?;
        self.scheduler.complete(&mut events)?;
        for event in events {
            let task_id = event.correlation.task_id;
            let attempt = self
                .dispatches
                .remove(&task_id)
                .expect("admitted cancellation retains the physical attempt");
            self.publication_frontiers.remove(&task_id);
            self.retire_host_attempt(&attempt);
        }
        Ok(())
    }

    fn retire_host_attempt(&self, attempt: &HostTaskAttempt) {
        let task_id = attempt.identity().correlation.task_id;
        let Some(spec) = self.scheduler.bound_spec(&task_id) else {
            return;
        };
        if spec.spec().request.as_host().is_some() {
            let retired = self.attempts.retire(attempt);
            debug_assert!(retired, "the bridge issued its dispatched attempt");
            self.registry.cancel(spec.spec(), attempt);
        }
    }

    pub fn complete_tasks(
        &mut self,
        program: RuntimeProgramOwner,
        tasks: Vec<TaskSubmission>,
    ) -> Result<Vec<TaskEvent>, NativeTaskBridgeError> {
        self.complete_tasks_with_generation(program, GenerationId::new(0), LogicalEpoch(0), tasks)
    }

    /// Assigns exact dispatch identities before submission. Restarts of an
    /// already active task reuse its original tuple and publication frontier.
    pub fn complete_tasks_with_generation(
        &mut self,
        program: RuntimeProgramOwner,
        generation: GenerationId,
        request_epoch: LogicalEpoch,
        tasks: Vec<TaskSubmission>,
    ) -> Result<Vec<TaskEvent>, NativeTaskBridgeError> {
        self.complete_tasks_with_generation_and_bundle_asset_context(
            program,
            generation,
            request_epoch,
            tasks,
            None,
        )
    }

    /// Assigns dispatch identities and attaches the exact bundle context only
    /// to asset-load requests in this single-generation batch.
    pub fn complete_tasks_with_generation_and_bundle_asset_context(
        &mut self,
        program: RuntimeProgramOwner,
        generation: GenerationId,
        request_epoch: LogicalEpoch,
        tasks: Vec<TaskSubmission>,
        bundle_asset_context: Option<RuntimeBundleAssetContext>,
    ) -> Result<Vec<TaskEvent>, NativeTaskBridgeError> {
        let mut next_sequence = self.sequence;
        let mut dispatches = Vec::with_capacity(tasks.len());
        let mut seen = BTreeSet::new();
        for task in tasks {
            if task.handle().correlation.generation != generation {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: task.task_id(),
                }
                .into());
            }
            if !seen.insert(task.task_id()) {
                return Err(TaskEnsureError::TaskIdSpecificationConflict {
                    task_id: task.task_id(),
                }
                .into());
            }
            let start = if let Some((start, _)) = self.restored_dispatches.get(&task.task_id()) {
                start.clone()
            } else if let Some(attempt) = self.dispatches.get(&task.task_id()) {
                TaskDispatchStart::new(
                    attempt.identity().clone(),
                    self.publication_frontiers.get(&task.task_id()).copied(),
                )
            } else {
                let identity = TaskDispatchIdentity::new(
                    task.handle().correlation,
                    request_epoch,
                    TaskSequence(next_sequence),
                );
                next_sequence = next_sequence
                    .checked_add(1)
                    .ok_or(NativeTaskBridgeError::DispatchSequenceExhausted)?;
                TaskDispatchStart::new(identity, None)
            };
            let task_asset_context = bundle_asset_context.filter(|_| {
                matches!(
                    task.spec().request.as_host(),
                    Some(HostTaskRequest::AssetLoad(_))
                )
            });
            dispatches.push(NativeTaskDispatch::new(start, task, task_asset_context));
        }
        self.complete_tasks_with_dispatches(program, dispatches)
    }

    /// Submits requests paired with their exact generation, epoch, sequence,
    /// task identity, and optional retained bundle asset identity. This is the
    /// bridge for re-ensure and mixed-generation batches where the caller owns
    /// the dispatch coordinates.
    pub fn complete_tasks_with_dispatches(
        &mut self,
        program: RuntimeProgramOwner,
        dispatches: Vec<NativeTaskDispatch>,
    ) -> Result<Vec<TaskEvent>, NativeTaskBridgeError> {
        self.complete_tasks_with_dispatch_owners(dispatches, |_| Some(program.clone()))
    }

    /// Binds each program-owned result against the executable that issued its
    /// dispatch. All owners are resolved before the scheduler is mutated.
    pub fn complete_tasks_with_dispatch_owners(
        &mut self,
        dispatches: Vec<NativeTaskDispatch>,
        mut program_for_task: impl FnMut(&TaskSubmission) -> Option<RuntimeProgramOwner>,
    ) -> Result<Vec<TaskEvent>, NativeTaskBridgeError> {
        let mut next_sequence = self.sequence;
        let mut candidate_dispatches = BTreeMap::new();
        let mut candidate_start_frontiers = BTreeMap::new();
        let mut submission_contexts = BTreeMap::new();
        let mut identities = BTreeSet::new();
        let mut task_ids = BTreeSet::new();
        let mut tasks = Vec::with_capacity(dispatches.len());
        for NativeTaskDispatch {
            start,
            task,
            bundle_asset_context,
        } in dispatches
        {
            if !task_ids.insert(task.task_id()) {
                return Err(TaskEnsureError::TaskIdSpecificationConflict {
                    task_id: task.task_id(),
                }
                .into());
            }
            let identity = start.identity();
            if identity.correlation != task.handle().correlation {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: task.task_id(),
                }
                .into());
            }
            if let Some((saved, submission)) = self.restored_dispatches.get(&task.task_id())
                && (saved != &start || submission != &task)
            {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: task.task_id(),
                }
                .into());
            }
            if let Some(context) = bundle_asset_context
                && context.generation() != identity.correlation.generation
            {
                return Err(
                    NativeTaskBridgeError::BundleAssetContextGenerationMismatch {
                        task_id: task.task_id(),
                        context_generation: context.generation(),
                        dispatch_generation: identity.correlation.generation,
                    },
                );
            }
            if let Some(existing) = self.dispatches.get(&task.task_id())
                && existing.identity() != identity
            {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: task.task_id(),
                }
                .into());
            }
            let last_publication_revision = start.last_publication_revision();
            if self.dispatches.contains_key(&task.task_id())
                && self.publication_frontiers.get(&task.task_id()).copied()
                    != last_publication_revision
            {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: task.task_id(),
                }
                .into());
            }
            if !self.dispatches.contains_key(&task.task_id())
                && self.publication_frontiers.contains_key(&task.task_id())
            {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: task.task_id(),
                }
                .into());
            }
            let next_publication_revision = start.next_publication_revision().ok_or_else(|| {
                NativeTaskBridgeError::PublicationRevisionExhausted {
                    task_id: task.task_id(),
                }
            })?;
            let tuple = (
                identity.correlation.generation,
                identity.logical_epoch,
                identity.sequence,
            );
            let conflicts = |task_id: &TaskId, existing: &TaskDispatchIdentity| {
                task_id != &task.task_id()
                    && (
                        existing.correlation.generation,
                        existing.logical_epoch,
                        existing.sequence,
                    ) == tuple
            };
            if !identities.insert(tuple)
                || self
                    .dispatches
                    .iter()
                    .any(|(task_id, existing)| conflicts(task_id, existing.identity()))
                || self
                    .restored_dispatches
                    .iter()
                    .any(|(task_id, (saved, _))| conflicts(task_id, saved.identity()))
            {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: task.task_id(),
                }
                .into());
            }
            let following = identity
                .sequence
                .0
                .checked_add(1)
                .ok_or(NativeTaskBridgeError::DispatchSequenceExhausted)?;
            next_sequence = next_sequence.max(following);
            candidate_start_frontiers.insert(task.task_id(), last_publication_revision);
            let mut submission_context = match self.dispatches.get(&task.task_id()) {
                Some(attempt) => HostTaskSubmissionContext::for_attempt(
                    attempt.clone(),
                    next_publication_revision,
                ),
                None => self
                    .attempts
                    .issue(identity.clone(), next_publication_revision),
            };
            if let Some(context) = bundle_asset_context {
                submission_context = submission_context.with_bundle_asset_context(context);
            }
            candidate_dispatches.insert(task.task_id(), submission_context.attempt().clone());
            submission_contexts.insert(task.task_id(), submission_context);
            tasks.push(task);
        }
        for task in &tasks {
            if self.pending_host_calls.contains_key(&task.task_id())
                || self.retired_host_call_tasks.contains_key(&task.task_id())
            {
                return Err(TaskEnsureError::TaskIdSpecificationConflict {
                    task_id: task.task_id(),
                }
                .into());
            }
        }
        let (unauthorized, tasks): (Vec<_>, Vec<_>) =
            tasks
                .into_iter()
                .partition(|task| match &task.spec().request {
                    arcweft_core::task::TaskRequest::Host(request) => !self.policy.allows(request),
                    arcweft_core::task::TaskRequest::Program(_) => false,
                });
        let (unimplemented, tasks): (Vec<_>, Vec<_>) =
            tasks
                .into_iter()
                .partition(|task| match &task.spec().request {
                    arcweft_core::task::TaskRequest::Host(request) => {
                        !self.registry.contains(&request.host_call_id())
                    }
                    arcweft_core::task::TaskRequest::Program(_) => false,
                });
        let scheduled_ids = tasks
            .iter()
            .map(|task| task.task_id())
            .collect::<BTreeSet<_>>();
        let mut rejected_ids = BTreeSet::new();
        for task in unauthorized.iter().chain(&unimplemented) {
            if self.scheduler.contains_task_id(&task.task_id())
                || scheduled_ids.contains(&task.task_id())
                || !rejected_ids.insert(task.task_id())
            {
                return Err(TaskEnsureError::TaskIdSpecificationConflict {
                    task_id: task.task_id(),
                }
                .into());
            }
        }
        let bound_tasks = tasks
            .into_iter()
            .map(|task| {
                let owner = match &task.spec().outcome {
                    TaskOutcomeContract::Standalone { .. } => None,
                    TaskOutcomeContract::Program { .. } => Some(program_for_task(&task).ok_or(
                        NativeTaskBridgeError::MissingDispatchProgramOwner {
                            task_id: task.task_id(),
                        },
                    )?),
                };
                Ok::<_, NativeTaskBridgeError>(BoundTaskSpec::bind(
                    task,
                    owner,
                    arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                )?)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let started = Instant::now();
        if let Err(error) = self.scheduler.submit(bound_tasks) {
            return Err(error.into());
        }
        for (task_id, identity) in candidate_dispatches {
            self.restored_dispatches.remove(&task_id);
            self.dispatches.entry(task_id).or_insert(identity);
        }
        for (task_id, frontier) in candidate_start_frontiers {
            if let Some(frontier) = frontier {
                self.publication_frontiers.insert(task_id, frontier);
            }
        }
        self.sequence = next_sequence;
        self.stats.scheduler_submit_elapsed_ns = self
            .stats
            .scheduler_submit_elapsed_ns
            .saturating_add(started.elapsed().as_nanos());

        let started = Instant::now();
        let dispatch = self.scheduler.dispatch(SchedulerBudget {
            max_events: usize::MAX,
        });
        self.stats.scheduler_dispatch_elapsed_ns = self
            .stats
            .scheduler_dispatch_elapsed_ns
            .saturating_add(started.elapsed().as_nanos());

        let started = Instant::now();
        let host_tasks = dispatch
            .tasks
            .into_iter()
            .filter(|task| {
                matches!(
                    &task.spec().request,
                    arcweft_core::task::TaskRequest::Host(_)
                )
            })
            .collect::<Vec<_>>();
        let completions =
            complete_dispatched_tasks(&self.registry, &host_tasks, &submission_contexts);
        self.stats.host_complete_elapsed_ns = self
            .stats
            .host_complete_elapsed_ns
            .saturating_add(started.elapsed().as_nanos());

        if completions.parallel {
            self.stats.parallel_batches += 1;
            // Pending submissions also ran on the worker pool.
            self.stats.parallel_tasks += host_tasks.len();
            self.stats.parallel_io_tasks += host_tasks
                .iter()
                .filter(|task| task.spec().request.as_host().is_some_and(is_io_task))
                .count();
            self.stats.parallel_system_info_tasks += host_tasks
                .iter()
                .filter(|task| {
                    task.spec()
                        .request
                        .as_host()
                        .is_some_and(|request| SystemInfoAdapter::request_kind(request).is_some())
                })
                .count();
            self.stats.parallel_workers = self
                .stats
                .parallel_workers
                .max(rayon::current_num_threads().min(host_tasks.len()).max(1));
        }

        let started = Instant::now();
        let owner_ids = completions
            .items
            .iter()
            .map(|completion| completion.dispatch.identity().correlation.task_id)
            .collect::<BTreeSet<_>>();
        let mut events = completions
            .items
            .into_iter()
            .map(|completion| self.task_event(completion))
            .collect::<Result<Vec<_>, _>>()?;
        self.stats.event_build_elapsed_ns = self
            .stats
            .event_build_elapsed_ns
            .saturating_add(started.elapsed().as_nanos());

        // Check adapter and synchronous outcomes against the exact dispatch
        // frontier before mutating scheduler state. The post-scheduler check
        // below also validates joined waiter publications.
        self.prepare_task_event_frontiers(&events)?;

        let started = Instant::now();
        let mut scheduler_after = self.scheduler.clone();
        scheduler_after.complete(&mut events)?;
        self.record_scheduler_owner_outcomes(&owner_ids, &events);
        events.extend(
            unauthorized
                .into_iter()
                .map(|task| {
                    let next = submission_contexts
                        .get(&task.task_id())
                        .expect("every submitted task has a publication context")
                        .next_publication_revision();
                    self.rejected_task_event(task, next)
                })
                .collect::<Result<Vec<_>, _>>()?,
        );
        events.extend(
            unimplemented
                .into_iter()
                .map(|task| {
                    let next = submission_contexts
                        .get(&task.task_id())
                        .expect("every submitted task has a publication context")
                        .next_publication_revision();
                    self.unimplemented_task_event(task, next)
                })
                .collect::<Result<Vec<_>, _>>()?,
        );
        self.stats.scheduler_complete_elapsed_ns = self
            .stats
            .scheduler_complete_elapsed_ns
            .saturating_add(started.elapsed().as_nanos());
        let events = normalize_task_events(events);
        let frontiers = self.prepare_task_event_frontiers(&events)?;
        self.scheduler = scheduler_after;
        self.publication_frontiers = frontiers;
        self.retire_terminal_dispatches(&events);
        Ok(events)
    }

    fn rejected_task_event(
        &mut self,
        task: TaskSubmission,
        publication_revision: TaskPublicationRevision,
    ) -> Result<TaskEvent, NativeTaskBridgeError> {
        self.stats.failed_tasks += 1;
        self.event_for_task(
            &task.task_id(),
            publication_revision,
            TaskEventKind::InfrastructureFailure(arcweft_core::task::RuntimeTaskFailure::new(
                arcweft_core::task::RuntimeTaskFailureKind::AdapterUnavailable,
                format!(
                    "host call `{}` is not provided by the active adapter manifest",
                    task.spec()
                        .request
                        .as_host()
                        .expect("host dispatch branch")
                        .host_call_id()
                ),
            )),
        )
    }

    fn unimplemented_task_event(
        &mut self,
        task: TaskSubmission,
        publication_revision: TaskPublicationRevision,
    ) -> Result<TaskEvent, NativeTaskBridgeError> {
        self.stats.failed_tasks += 1;
        self.event_for_task(
            &task.task_id(),
            publication_revision,
            TaskEventKind::InfrastructureFailure(arcweft_core::task::RuntimeTaskFailure::new(arcweft_core::task::RuntimeTaskFailureKind::AdapterUnavailable, format!(
                "host call `{}` is provided by the active adapter manifest but no native adapter implementation is registered",
                task.spec().request.as_host().expect("host dispatch branch").host_call_id()
            ))),
        )
    }

    fn task_event(
        &mut self,
        completion: TaskCompletion,
    ) -> Result<TaskEvent, NativeTaskBridgeError> {
        let task_id = completion.dispatch.identity().correlation.task_id;
        if self.dispatches.get(&task_id) != Some(&completion.dispatch) {
            return Err(TaskCompletionError::DispatchMismatch { task_id }.into());
        }
        self.record_metrics(completion.stats);
        let kind = match completion.completion {
            HostTaskCompletion::Progress(value) => TaskEventKind::Progress(value),
            HostTaskCompletion::Ready(value) => TaskEventKind::Ready(value),
            HostTaskCompletion::Failed(error) => {
                TaskEventKind::InfrastructureFailure(arcweft_core::task::RuntimeTaskFailure::new(
                    arcweft_core::task::RuntimeTaskFailureKind::WorkerFailure,
                    error,
                ))
            }
        };
        self.event_for_task(&task_id, completion.publication_revision, kind)
    }

    fn event_for_task(
        &self,
        task_id: &TaskId,
        publication_revision: TaskPublicationRevision,
        kind: TaskEventKind,
    ) -> Result<TaskEvent, NativeTaskBridgeError> {
        let dispatch = self.dispatches.get(task_id).cloned().ok_or_else(|| {
            TaskCompletionError::DispatchMismatch {
                task_id: task_id.clone(),
            }
        })?;
        Ok(TaskEvent::from_dispatch(
            dispatch.identity().clone(),
            publication_revision,
            kind,
        ))
    }

    fn retire_terminal_dispatches<'a>(&mut self, events: impl IntoIterator<Item = &'a TaskEvent>) {
        for event in events {
            if event.kind.is_terminal() {
                self.dispatches.remove(&event.correlation.task_id);
                self.publication_frontiers
                    .remove(&event.correlation.task_id);
            }
        }
    }

    fn prepare_task_event_frontiers<'a>(
        &self,
        events: impl IntoIterator<Item = &'a TaskEvent>,
    ) -> Result<BTreeMap<TaskId, TaskPublicationRevision>, NativeTaskBridgeError> {
        let mut frontiers = self.publication_frontiers.clone();
        let mut terminal = BTreeSet::new();
        for event in events {
            if terminal.contains(&event.correlation.task_id) {
                return Err(TaskCompletionError::StalePublication {
                    task_id: event.correlation.task_id.clone(),
                }
                .into());
            }
            let identity = self
                .dispatches
                .get(&event.correlation.task_id)
                .ok_or_else(|| TaskCompletionError::DispatchMismatch {
                    task_id: event.correlation.task_id.clone(),
                })?;
            if !event.belongs_to_dispatch(identity.identity()) {
                return Err(TaskCompletionError::DispatchMismatch {
                    task_id: event.correlation.task_id.clone(),
                }
                .into());
            }
            let expected = frontiers
                .get(&event.correlation.task_id)
                .copied()
                .map_or(
                    Some(TaskPublicationRevision::FIRST),
                    TaskPublicationRevision::checked_next,
                )
                .ok_or_else(|| NativeTaskBridgeError::PublicationRevisionExhausted {
                    task_id: event.correlation.task_id.clone(),
                })?;
            if event.cursor.sequence.0 != expected.get() {
                return Err(TaskCompletionError::StalePublication {
                    task_id: event.correlation.task_id.clone(),
                }
                .into());
            }
            if matches!(event.kind, TaskEventKind::Progress(_))
                && event.cursor.sequence.0 == u64::MAX
            {
                return Err(TaskCompletionError::PublicationRevisionExhausted {
                    task_id: event.correlation.task_id.clone(),
                }
                .into());
            }
            frontiers.insert(event.correlation.task_id, expected);
            if event.kind.is_terminal() {
                terminal.insert(event.correlation.task_id.clone());
            }
        }
        Ok(frontiers)
    }

    fn record_scheduler_owner_outcomes<'a>(
        &mut self,
        owner_ids: &BTreeSet<TaskId>,
        events: impl IntoIterator<Item = &'a TaskEvent>,
    ) {
        for event in events {
            if !owner_ids.contains(&event.correlation.task_id) {
                continue;
            }
            match event.kind {
                TaskEventKind::Ready(_)
                | TaskEventKind::ProgramTerminal(
                    arcweft_core::task::ProgramTaskTerminal::Completed,
                ) => self.stats.completed_tasks += 1,
                TaskEventKind::InfrastructureFailure(_)
                | TaskEventKind::ProgramTerminal(
                    arcweft_core::task::ProgramTaskTerminal::Failed(_),
                ) => self.stats.failed_tasks += 1,
                TaskEventKind::Progress(_)
                | TaskEventKind::Cancelled
                | TaskEventKind::ProgramTerminal(
                    arcweft_core::task::ProgramTaskTerminal::Cancelled,
                ) => {}
            }
        }
    }
}

fn host_call_error(
    id: arcweft_core::step::RuntimeHostCallId,
    kind: RuntimeHostCallErrorKind,
    message: impl Into<String>,
) -> RuntimeHostCallResult {
    RuntimeHostCallResult {
        id,
        outcome: Err(RuntimeHostCallError {
            kind,
            message: message.into(),
        }),
    }
}

impl NativeFileRoots {
    pub fn new(asset: impl Into<PathBuf>, state: impl Into<PathBuf>) -> Self {
        Self {
            asset: asset.into(),
            state: state.into(),
        }
    }

    /// Default roots for a standalone source file.
    pub fn for_source(source_path: &Path) -> Self {
        let source_dir = source_path.parent().unwrap_or_else(|| Path::new("."));
        Self::new(source_dir.join("assets"), source_dir.join(".arcweft"))
    }

    /// Roots for a bundle workspace whose encoded assets were materialized by the host.
    pub fn for_bundle_workspace(source_path: &Path) -> Self {
        let source_dir = source_path.parent().unwrap_or_else(|| Path::new("."));
        let state = source_dir.join(".arcweft");
        Self::new(state.join("asset"), state)
    }

    pub fn asset(&self) -> &Path {
        &self.asset
    }

    pub fn state(&self) -> &Path {
        &self.state
    }
}

#[derive(Clone, Debug)]
struct TaskCompletions {
    parallel: bool,
    items: Vec<TaskCompletion>,
}

#[derive(Clone, Debug)]
struct TaskCompletion {
    dispatch: HostTaskAttempt,
    completion: HostTaskCompletion,
    publication_revision: TaskPublicationRevision,
    stats: HostTaskMetrics,
}

#[derive(Clone, Debug)]
struct NativeFileAdapter {
    manifest: AdapterManifest,
    roots: NativeFileRoots,
    bundle: Option<BundleAssetResolver>,
}

#[derive(Clone, Debug)]
struct NativeCliAdapter {
    manifest: AdapterManifest,
    args: Box<[String]>,
}

impl HostAdapter for NativeFileAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn complete(&self, task: &TaskSpec, bound: &BoundTaskOutcome) -> Option<HostTaskOutcome> {
        let host_request = task.request.as_host()?;
        if let HostTaskRequest::Custom {
            capability,
            operation,
            args,
            named_args,
            ..
        } = host_request
            && capability.0 == "path"
        {
            let space = RuntimeVirtualPathSpace::from_label(operation)?;
            let argument = HostCallArgs::new(args, named_args).single("path");
            let completion = match argument {
                Ok(RuntimeValue::String(path)) => bound
                    .try_payload(RuntimeVirtualPath::new(space, path.clone()).into_value())
                    .map_or_else(
                        |error| HostTaskCompletion::Failed(error.to_string()),
                        HostTaskCompletion::Ready,
                    ),
                _ => HostTaskCompletion::Failed(
                    "path constructor expects exactly one String path argument".to_owned(),
                ),
            };
            return Some(HostTaskOutcome {
                completion,
                metrics: HostTaskMetrics::default(),
            });
        }
        if matches!(
            host_request,
            HostTaskRequest::Custom { capability, .. } if capability.0 == "fs"
        ) {
            return Some(complete_manifest_file_call(self, task, bound));
        }
        Some(match host_request {
            HostTaskRequest::FileReadText(request) => self.read(
                &request.path,
                NativeFileReadKind::Text,
                bound,
                task.generation,
            ),
            HostTaskRequest::FileWriteText(request) => {
                complete_file_write(&self.roots, &request.path, request.text.as_bytes(), bound)
            }
            HostTaskRequest::FileReadBytes(request) => self.read(
                &request.path,
                NativeFileReadKind::Bytes,
                bound,
                task.generation,
            ),
            HostTaskRequest::FileWriteBytes(request) => {
                complete_file_write(&self.roots, &request.path, &request.bytes, bound)
            }
            _ => return None,
        })
    }

    fn can_complete_in_parallel(&self, request: &HostTaskRequest) -> bool {
        is_file_read_request(request)
    }
}

impl NativeFileAdapter {
    fn read(
        &self,
        path: &str,
        kind: NativeFileReadKind,
        bound: &BoundTaskOutcome,
        generation: GenerationId,
    ) -> HostTaskOutcome {
        match (self.bundle.as_ref(), path.strip_prefix("asset:")) {
            (Some(bundle), Some(relative)) => {
                complete_bundle_file_read(bundle, generation, relative, kind, bound)
            }
            _ => complete_file_read(&self.roots, path, kind, bound),
        }
    }
}

impl HostAdapter for NativeCliAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn complete(&self, task: &TaskSpec, bound: &BoundTaskOutcome) -> Option<HostTaskOutcome> {
        let host_request = task.request.as_host()?;
        let HostTaskRequest::Custom {
            capability,
            operation,
            args,
            named_args,
            ..
        } = host_request
        else {
            return None;
        };
        if capability.0 != "cli" {
            return None;
        }
        let arguments = HostCallArgs::new(args, named_args);
        let completion = match operation.as_str() {
            "args" if args.is_empty() && named_args.is_empty() => bound
                .try_payload(runtime_sequence_values(
                    self.args
                        .iter()
                        .cloned()
                        .map(RuntimeValue::String)
                        .collect(),
                ))
                .map_or_else(
                    |error| HostTaskCompletion::Failed(error.to_string()),
                    HostTaskCompletion::Ready,
                ),
            "args" => HostTaskCompletion::Failed("cli.args expects no arguments".to_owned()),
            "stdout" | "stderr" => match arguments.single("text") {
                Ok(RuntimeValue::String(text)) => {
                    if operation == "stdout" {
                        Self::write_output(io::stdout().lock(), text, bound)
                    } else {
                        Self::write_output(io::stderr().lock(), text, bound)
                    }
                }
                _ => HostTaskCompletion::Failed(format!(
                    "cli.{operation} expects exactly one String text argument"
                )),
            },
            "exit" => match arguments.single("code").ok().and_then(|value| match value {
                RuntimeValue::Int(value) => value.exact_i32(),
                _ => None,
            }) {
                Some(code) => {
                    // The native process adapter owns termination. A Never call
                    // cannot publish a successful runtime payload or continue.
                    std::process::exit(code);
                }
                _ => HostTaskCompletion::Failed(
                    "cli.exit expects exactly one i32 code argument".to_owned(),
                ),
            },
            _ => return None,
        };
        Some(HostTaskOutcome {
            completion,
            metrics: HostTaskMetrics::default(),
        })
    }

    fn can_complete_in_parallel(&self, request: &HostTaskRequest) -> bool {
        matches!(
            request,
            HostTaskRequest::Custom {
                capability,
                operation,
                ..
            } if capability.0 == "cli" && operation == "args"
        )
    }
}

impl NativeCliAdapter {
    fn write_output(
        mut writer: impl Write,
        text: &str,
        bound: &BoundTaskOutcome,
    ) -> HostTaskCompletion {
        let ready = match bound.try_payload(RuntimeValue::Unit) {
            Ok(value) => HostTaskCompletion::Ready(value),
            Err(error) => return HostTaskCompletion::Failed(error.to_string()),
        };
        match writer
            .write_all(text.as_bytes())
            .and_then(|()| writer.flush())
        {
            Ok(()) => ready,
            Err(error) => HostTaskCompletion::Failed(error.to_string()),
        }
    }
}

fn file_task_error(bound: &BoundTaskOutcome, message: String) -> HostTaskOutcome {
    let Ok(Some(RuntimeCheckedType::Opaque { owner })) = bound.result_error_checked() else {
        return failed_host_task("native file task has no exact opaque domain-error contract");
    };
    if owner.producer().as_str() != "arcweft.adapter.native-file" {
        return failed_host_task(format!(
            "native file task error owner uses foreign producer `{}`",
            owner.producer().as_str()
        ));
    }
    let value = match owner.try_wrap(RuntimeValue::String(message)) {
        Ok(value) => value,
        Err(error) => {
            return failed_host_task(format!(
                "native file task could not materialize its domain error: {error}"
            ));
        }
    };
    HostTaskOutcome {
        completion: bound.try_result_err(value).map_or_else(
            |error| HostTaskCompletion::Failed(error.to_string()),
            HostTaskCompletion::Ready,
        ),
        metrics: HostTaskMetrics::default(),
    }
}

fn complete_manifest_file_call(
    adapter: &NativeFileAdapter,
    task: &TaskSpec,
    bound: &BoundTaskOutcome,
) -> HostTaskOutcome {
    let Some(host_request) = task.request.as_host() else {
        return failed_host_task("program execution is not a native file request");
    };
    let HostTaskRequest::Custom {
        capability,
        operation,
        manifest_contract,
        ..
    } = host_request
    else {
        return failed_host_task("native file adapter expected a manifest-owned custom request");
    };
    if capability.0 != "fs" {
        return failed_host_task(format!(
            "native file adapter does not implement capability `{}`",
            capability.0
        ));
    }

    let host_call_id = host_request.host_call_id();
    let Some(host_call) = adapter
        .manifest
        .host_calls()
        .iter()
        .find(|call| call.id() == host_call_id)
    else {
        return failed_host_task(format!(
            "native file adapter manifest does not define host call `{host_call_id}`"
        ));
    };
    if *manifest_contract != Some(host_call.contract_digest()) {
        return failed_host_task(format!(
            "host call `{host_call_id}` does not carry its exact native file manifest contract"
        ));
    }

    let names = match manifest_argument_names(host_call) {
        Ok(names) => names,
        Err(message) => return failed_host_task(message),
    };
    let arguments = match manifest_custom_arguments(host_request, &names) {
        Ok(arguments) => arguments,
        Err(message) => return failed_host_task(message),
    };

    match operation.as_str() {
        "read_text" => match arguments.as_slice() {
            [path] => match custom_file_path(path) {
                Ok(path) => adapter.read(&path, NativeFileReadKind::Text, bound, task.generation),
                Err(message) => failed_host_task(message),
            },
            _ => failed_host_task("fs.read_text manifest requires exactly one argument"),
        },
        "read_bytes" => match arguments.as_slice() {
            [path] => match custom_file_path(path) {
                Ok(path) => adapter.read(&path, NativeFileReadKind::Bytes, bound, task.generation),
                Err(message) => failed_host_task(message),
            },
            _ => failed_host_task("fs.read_bytes manifest requires exactly one argument"),
        },
        "write_text" => match arguments.as_slice() {
            [path, body] => {
                let path = match custom_file_path(path) {
                    Ok(path) => path,
                    Err(message) => return failed_host_task(message),
                };
                let RuntimeValue::String(body) = body else {
                    return failed_host_task("fs.write_text body must be String");
                };
                complete_file_write(&adapter.roots, &path, body.as_bytes(), bound)
            }
            _ => failed_host_task("fs.write_text manifest requires exactly two arguments"),
        },
        "write_bytes" => match arguments.as_slice() {
            [path, body] => {
                let path = match custom_file_path(path) {
                    Ok(path) => path,
                    Err(message) => return failed_host_task(message),
                };
                let body = match custom_file_bytes(body) {
                    Ok(body) => body,
                    Err(message) => return failed_host_task(message),
                };
                complete_file_write(&adapter.roots, &path, &body, bound)
            }
            _ => failed_host_task("fs.write_bytes manifest requires exactly two arguments"),
        },
        _ => failed_host_task(format!(
            "native file adapter does not implement host call `{host_call_id}`"
        )),
    }
}

fn manifest_argument_names(host_call: &AdapterHostCall) -> Result<Vec<String>, String> {
    let [group] = host_call.signature().groups() else {
        return Err(format!(
            "host call `{}` has an unsupported native file parameter-group contract",
            host_call.id()
        ));
    };
    group
        .parameters()
        .iter()
        .map(|parameter| {
            parameter
                .name()
                .map(|name| name.as_str().to_owned())
                .ok_or_else(|| {
                    format!(
                        "host call `{}` has an unnamed native file parameter",
                        host_call.id()
                    )
                })
        })
        .collect()
}

fn manifest_custom_arguments<'a>(
    request: &'a HostTaskRequest,
    parameter_names: &[String],
) -> Result<Vec<&'a RuntimeValue>, String> {
    let HostTaskRequest::Custom {
        args, named_args, ..
    } = request
    else {
        return Err("native file adapter expected a custom host request".to_owned());
    };
    if args.len() + named_args.len() != parameter_names.len() {
        return Err(format!(
            "custom file request has {} argument(s), manifest requires {}",
            args.len() + named_args.len(),
            parameter_names.len()
        ));
    }

    let mut values = vec![None; parameter_names.len()];
    for (index, argument) in args.iter().enumerate() {
        values[index] = Some(argument.value());
    }
    for argument in named_args {
        let Some(index) = parameter_names
            .iter()
            .position(|name| name == &argument.name)
        else {
            return Err(format!(
                "custom file request contains unknown argument `{}`",
                argument.name
            ));
        };
        if values[index].replace(argument.value.value()).is_some() {
            return Err(format!(
                "custom file request supplies argument `{}` more than once",
                argument.name
            ));
        }
    }

    values
        .into_iter()
        .zip(parameter_names)
        .map(|(value, name)| {
            value.ok_or_else(|| format!("custom file request is missing argument `{name}`"))
        })
        .collect()
}

fn custom_file_path(value: &RuntimeValue) -> Result<String, String> {
    RuntimeVirtualPath::try_from(value)
        .map(|path| path.runtime_label())
        .map_err(|error| format!("custom file request path is invalid: {error}"))
}

fn custom_file_bytes(value: &RuntimeValue) -> Result<Vec<u8>, String> {
    let RuntimeValue::Seq(sequence) = value else {
        return Err("fs.write_bytes body must be a byte sequence".to_owned());
    };
    if let Some(bytes) = sequence.as_bytes() {
        return Ok(bytes.to_vec());
    }
    let Some(values) = sequence.as_values() else {
        return Err("fs.write_bytes body must be a byte sequence".to_owned());
    };
    values
        .iter()
        .map(|value| match value {
            RuntimeValue::UInt(value) if value.width() == RuntimeUnsignedIntWidth::U8 => value
                .try_into_i64()
                .and_then(|value| u8::try_from(value).ok())
                .ok_or_else(|| "fs.write_bytes body contains a value outside u8".to_owned()),
            _ => Err("fs.write_bytes body must contain only u8 values".to_owned()),
        })
        .collect()
}

fn failed_host_task(message: impl Into<String>) -> HostTaskOutcome {
    HostTaskOutcome {
        completion: HostTaskCompletion::Failed(message.into()),
        metrics: HostTaskMetrics::default(),
    }
}

pub fn standard_cli_registry_builder(
    file_roots: NativeFileRoots,
    cli_args: &[String],
) -> Result<HostAdapterRegistryBuilder, HostAdapterError> {
    native_cli_platform_registry_builder(cli_args)?.register(NativeFileAdapter {
        manifest: standard::native_file_manifest(),
        roots: file_roots,
        bundle: None,
    })
}

/// Builds the generation-independent native adapters. Bundle owners register
/// their file adapter when they install the exact artifact catalogs.
pub fn native_cli_platform_registry_builder(
    cli_args: &[String],
) -> Result<HostAdapterRegistryBuilder, HostAdapterError> {
    HostAdapterRegistry::builder()
        .register(SystemInfoAdapter::new(host_system_info()))?
        .register(NativeCliAdapter {
            manifest: standard::native_cli_manifest(),
            args: cli_args.to_vec().into_boxed_slice(),
        })
}

/// Registers bundle resources and file I/O from the same accepted artifact
/// catalogs. Mutable file spaces use the session roots.
pub fn register_native_bundle_adapters(
    builder: HostAdapterRegistryBuilder,
    roots: NativeFileRoots,
    assets: BundleAssetAdapter,
) -> Result<HostAdapterRegistryBuilder, HostAdapterError> {
    builder
        .register(NativeFileAdapter {
            manifest: standard::native_file_manifest(),
            roots,
            bundle: Some(assets.resolver()),
        })?
        .register(assets)
}

fn registry_with_registrars(
    source_path: &Path,
    file_roots: NativeFileRoots,
    cli_args: &[String],
    registrars: &[NativeAdapterRegistrar],
) -> Result<HostAdapterRegistry, HostAdapterError> {
    registrars
        .iter()
        .try_fold(
            standard_cli_registry_builder(file_roots, cli_args)?,
            |builder, register| register(source_path, builder),
        )
        .map(HostAdapterRegistryBuilder::build)
}

fn complete_dispatched_tasks(
    registry: &HostAdapterRegistry,
    tasks: &[BoundTaskSpec],
    submission_contexts: &BTreeMap<TaskId, HostTaskSubmissionContext>,
) -> TaskCompletions {
    let parallel = should_complete_in_parallel(registry, tasks);
    let items = if parallel {
        tasks
            .par_iter()
            .filter_map(|task| {
                complete_task(
                    registry,
                    task,
                    submission_contexts.get(&task.task_id())?.clone(),
                )
            })
            .collect()
    } else {
        tasks
            .iter()
            .filter_map(|task| {
                complete_task(
                    registry,
                    task,
                    submission_contexts.get(&task.task_id())?.clone(),
                )
            })
            .collect()
    };
    TaskCompletions { parallel, items }
}

fn should_complete_in_parallel(registry: &HostAdapterRegistry, tasks: &[BoundTaskSpec]) -> bool {
    tasks.len() > 1
        && tasks.iter().all(|task| {
            task.spec()
                .request
                .as_host()
                .is_some_and(|request| registry.can_complete_in_parallel(request))
        })
        && tasks.iter().any(|task| {
            task.spec()
                .request
                .as_host()
                .is_some_and(is_parallel_host_work)
        })
}

fn complete_task(
    registry: &HostAdapterRegistry,
    task: &BoundTaskSpec,
    context: HostTaskSubmissionContext,
) -> Option<TaskCompletion> {
    let dispatch = context.attempt().clone();
    let publication_revision = context.next_publication_revision();
    match registry.submit(task, context) {
        Some(HostTaskSubmission::Completed(outcome)) => Some(TaskCompletion {
            dispatch: dispatch.clone(),
            completion: match outcome.completion {
                HostTaskCompletion::Progress(_) => HostTaskCompletion::Failed(
                    "adapter returned progress from an immediate task submission".to_owned(),
                ),
                terminal => terminal,
            },
            publication_revision,
            stats: outcome.metrics,
        }),
        Some(HostTaskSubmission::Pending) => None,
        None => Some(TaskCompletion {
            dispatch,
            completion: HostTaskCompletion::Failed(format!(
                "adapter rejected the registered host-call request `{}`",
                task.spec()
                    .request
                    .as_host()
                    .expect("host dispatch branch")
                    .host_call_id()
            )),
            publication_revision,
            stats: HostTaskMetrics::default(),
        }),
    }
}

#[derive(Clone, Copy)]
enum NativeFileReadKind {
    Text,
    Bytes,
}

impl NativeFileReadKind {
    // Every body byte spends at least one encoded byte. A byte sequence also
    // spends one logical item, node, and validation step per element.
    fn body_limit(self, limits: RuntimeSchemaLimits) -> usize {
        let shape_limit = match self {
            Self::Text => limits.max_string_bytes.min(u64::from(u32::MAX)),
            Self::Bytes => u64::from(limits.max_sequence_items.min(limits.max_nodes))
                .min(limits.max_validation_work),
        };
        usize::try_from(shape_limit.min(limits.max_encoded_bytes)).unwrap_or(usize::MAX)
    }
}

#[derive(Debug, Error)]
enum NativeFileReadError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("native file read exceeds the bound task's {limit}-byte body limit")]
    BodyLimit { limit: usize },
    #[error("native file read could not allocate its bounded buffer: {0}")]
    Allocation(#[from] std::collections::TryReserveError),
}

fn complete_file_read(
    roots: &NativeFileRoots,
    path: &str,
    kind: NativeFileReadKind,
    bound: &BoundTaskOutcome,
) -> HostTaskOutcome {
    match bound.is_result_type() {
        Ok(true) => {}
        Ok(false) => return failed_host_task("native file read requires a Result outcome"),
        Err(error) => return failed_host_task(error.to_string()),
    }
    let file = match virtual_path(roots, path, NativeFileAccess::Read)
        .and_then(|path| fs::File::open(path).map_err(|error| error.to_string()))
    {
        Ok(file) => file,
        Err(message) => return file_task_error(bound, message),
    };
    let bytes = match read_file_body(file, kind.body_limit(bound.schema_limits())) {
        Ok(bytes) => bytes,
        Err(NativeFileReadError::Io(error)) => return file_task_error(bound, error.to_string()),
        Err(error) => return failed_host_task(error.to_string()),
    };
    let bytes_read = bytes.len();
    let completion = match kind {
        NativeFileReadKind::Text => match String::from_utf8(bytes) {
            Ok(text) => bound.try_result_ok_text(text),
            Err(_) => {
                return file_task_error(bound, "stream did not contain valid UTF-8".to_owned());
            }
        },
        NativeFileReadKind::Bytes => bound.try_result_ok_bytes(bytes),
    };
    HostTaskOutcome {
        completion: completion.map_or_else(
            |error| HostTaskCompletion::Failed(error.to_string()),
            HostTaskCompletion::Ready,
        ),
        metrics: HostTaskMetrics {
            read_ops: 1,
            bytes_read,
            ..HostTaskMetrics::default()
        },
    }
}

fn complete_bundle_file_read(
    bundle: &BundleAssetResolver,
    generation: GenerationId,
    relative: &str,
    kind: NativeFileReadKind,
    bound: &BoundTaskOutcome,
) -> HostTaskOutcome {
    match bound.is_result_type() {
        Ok(true) => {}
        Ok(false) => return failed_host_task("native file read requires a Result outcome"),
        Err(error) => return failed_host_task(error.to_string()),
    }
    if let Err(message) = validate_native_relative_path(relative) {
        return file_task_error(bound, message);
    }
    let file = BundleVirtualFileRef {
        space: BundleVirtualFileSpace::Asset,
        path: relative.to_owned(),
    };
    bundle
        .with_virtual_file(generation, &file, |bytes| {
            let Some(bytes) = bytes else {
                return file_task_error(bound, "asset file is missing from the bundle".into());
            };
            if bytes.len() > kind.body_limit(bound.schema_limits()) {
                return failed_host_task("bundle file exceeds the bounded read length");
            }
            let result = match kind {
                NativeFileReadKind::Text => match std::str::from_utf8(bytes) {
                    Ok(text) => bound.try_success_text(text),
                    Err(_) => {
                        return file_task_error(bound, "stream did not contain valid UTF-8".into());
                    }
                },
                NativeFileReadKind::Bytes => bound.try_success_bytes(bytes),
            };
            HostTaskOutcome {
                completion: result.map_or_else(
                    |error| HostTaskCompletion::Failed(error.to_string()),
                    HostTaskCompletion::Ready,
                ),
                metrics: HostTaskMetrics {
                    read_ops: 1,
                    bytes_read: bytes.len(),
                    ..HostTaskMetrics::default()
                },
            }
        })
        .unwrap_or_else(|error| failed_host_task(error.to_string()))
}

fn read_file_body(mut reader: impl Read, limit: usize) -> Result<Vec<u8>, NativeFileReadError> {
    let mut buffer = Vec::new();
    let mut filled = 0;
    loop {
        if filled == limit {
            // Distinguish exact-length input from overflow without extending the retained buffer.
            return match read_retrying_interrupted(&mut reader, &mut [0])? {
                0 => Ok(buffer),
                _ => Err(NativeFileReadError::BodyLimit { limit }),
            };
        }
        if filled == buffer.len() {
            let next = filled.saturating_mul(2).max(8192).min(limit);
            buffer.try_reserve_exact(next - filled)?;
            buffer.resize(next, 0);
        }
        let read = read_retrying_interrupted(&mut reader, &mut buffer[filled..])?;
        if read == 0 {
            buffer.truncate(filled);
            return Ok(buffer);
        }
        filled += read;
    }
}

fn read_retrying_interrupted(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

fn complete_file_write(
    roots: &NativeFileRoots,
    path: &str,
    bytes: &[u8],
    bound: &BoundTaskOutcome,
) -> HostTaskOutcome {
    let ready = match bound.try_result_ok(RuntimeValue::Unit) {
        Ok(value) => HostTaskCompletion::Ready(value),
        Err(error) => return failed_host_task(error.to_string()),
    };
    let result = virtual_path(roots, path, NativeFileAccess::Write).and_then(|path| {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        fs::write(path, bytes).map_err(|error| error.to_string())
    });
    match result {
        Ok(()) => HostTaskOutcome {
            completion: ready,
            metrics: HostTaskMetrics {
                write_ops: 1,
                bytes_written: bytes.len(),
                ..HostTaskMetrics::default()
            },
        },
        Err(message) => file_task_error(bound, message),
    }
}

fn is_io_task(request: &HostTaskRequest) -> bool {
    is_file_read_request(request)
}

fn is_file_read_request(request: &HostTaskRequest) -> bool {
    matches!(
        request,
        HostTaskRequest::FileReadText(_) | HostTaskRequest::FileReadBytes(_)
    ) || matches!(
        request,
        HostTaskRequest::Custom {
            capability,
            operation,
            ..
        } if capability.0 == "fs" && matches!(operation.as_str(), "read_text" | "read_bytes")
    )
}

fn is_parallel_host_work(request: &HostTaskRequest) -> bool {
    is_io_task(request) || SystemInfoAdapter::request_kind(request).is_some()
}

#[derive(Clone, Copy)]
enum NativeFileAccess {
    Read,
    Write,
}

fn virtual_path(
    roots: &NativeFileRoots,
    value: &str,
    access: NativeFileAccess,
) -> Result<PathBuf, String> {
    let (space, relative) = value
        .split_once(':')
        .ok_or_else(|| "file task path must be a virtual path".to_owned())?;
    if !matches!(space, "save" | "asset" | "temp" | "export") {
        return Err(format!("unsupported virtual path space `{space}`"));
    }
    let relative_path = validate_native_relative_path(relative)?;
    match (space, access) {
        ("asset", NativeFileAccess::Read) => Ok(roots.asset().join(relative_path)),
        ("asset", NativeFileAccess::Write) => {
            Err("asset virtual path space is read-only".to_owned())
        }
        ("save" | "temp" | "export", _) => Ok(roots.state().join(space).join(relative_path)),
        _ => unreachable!("virtual path space is validated above"),
    }
}

fn validate_native_relative_path(relative: &str) -> Result<&Path, String> {
    let path = Path::new(relative);
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("virtual path must be relative and normalized".to_owned());
    }
    Ok(path)
}

impl From<RuntimeSchedulerStats> for NativeSchedulerStats {
    fn from(stats: RuntimeSchedulerStats) -> Self {
        Self {
            submitted: stats.submitted,
            joined: stats.joined,
            dispatched: stats.dispatched,
            completed: stats.completed,
            failed: stats.failed,
            cancelled: stats.cancelled,
            cancel_requested: stats.cancel_requested,
            in_flight: stats.in_flight,
            max_in_flight: stats.max_in_flight,
            dispatch_sorts: stats.dispatch_sorts,
            dispatch_sort_items: stats.dispatch_sort_items,
            completion_sorts: stats.completion_sorts,
            completion_sort_items: stats.completion_sort_items,
            completion_normalization_passes: stats.completion_normalization_passes,
            completion_normalization_checks: stats.completion_normalization_checks,
            completion_events_in: stats.completion_events_in,
            completion_events_out: stats.completion_events_out,
            completion_sort_skipped_items: stats.completion_sort_skipped_items,
            completion_sort_performed_items: stats.completion_sort_performed_items,
            submitted_by_class: NativeTaskClassCounts::from(stats.submitted_by_class),
            dispatched_by_class: NativeTaskClassCounts::from(stats.dispatched_by_class),
            completed_by_class: NativeTaskClassCounts::from(stats.completed_by_class),
        }
    }
}

impl From<TaskClassCounts> for NativeTaskClassCounts {
    fn from(counts: TaskClassCounts) -> Self {
        Self {
            local_view: counts.local_view,
            io: counts.io,
            cpu: counts.cpu,
            gpu_prepare: counts.gpu_prepare,
            shader_compile: counts.shader_compile,
            wasm_call: counts.wasm_call,
            asset_decode: counts.asset_decode,
            audio_decode: counts.audio_decode,
            audio_render: counts.audio_render,
            tts_synthesis: counts.tts_synthesis,
            bgm_precompose: counts.bgm_precompose,
            lsp: counts.lsp,
            background: counts.background,
        }
    }
}

#[cfg(test)]
mod program_execution_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_core::pattern::{RuntimeCheckedType, RuntimeSemanticTypeId};
    use arcweft_core::plan::{
        RuntimePlanBuilder, RuntimePlanSequenceKind, RuntimePlanTypeProjection, RuntimePlanTypeSeed,
    };
    use arcweft_core::task::{
        CancelScopeId, GenerationId, HostTaskRequest, LogicalEpoch, Progress, SystemInfoKind,
        SystemInfoRequest, TaskClass, TaskDispatchIdentity, TaskDispatchStart, TaskOutcomeContract,
        TaskPolicy, TaskPriority, TaskPublicationRevision, TaskSequence,
    };
    use arcweft_core::value::runtime_sequence_dense_u8;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NATIVE_FILE_TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempNativeFileRoot(PathBuf);

    impl TempNativeFileRoot {
        fn new() -> Self {
            let index = NATIVE_FILE_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "arcweft-native-file-custom-{}-{index}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("native file test root is created");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempNativeFileRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn native_dispatch(start: TaskDispatchStart, mut task: TaskSpec) -> NativeTaskDispatch {
        task.generation = start.identity().correlation.generation;
        NativeTaskDispatch::new(start, admit_fixture_task(task), None)
    }

    #[derive(Debug)]
    struct PendingWrongValueAdapter {
        manifest: AdapterManifest,
        completions: Mutex<Vec<HostAdapterCompletion>>,
    }

    #[derive(Debug)]
    struct RevisionPublishingAdapter {
        manifest: AdapterManifest,
        completions: std::sync::Arc<Mutex<Vec<HostAdapterCompletion>>>,
    }

    #[derive(Debug)]
    struct RestoreRevisionAdapter {
        manifest: AdapterManifest,
        complete_on_submit: bool,
        completions: Mutex<Vec<HostAdapterCompletion>>,
    }

    #[derive(Debug)]
    struct DecliningAdapter {
        manifest: AdapterManifest,
    }

    impl HostAdapter for DecliningAdapter {
        fn manifest(&self) -> &AdapterManifest {
            &self.manifest
        }

        fn can_complete_in_parallel(&self, _request: &HostTaskRequest) -> bool {
            false
        }
    }

    impl HostAdapter for RevisionPublishingAdapter {
        fn manifest(&self) -> &AdapterManifest {
            &self.manifest
        }

        fn submit(
            &self,
            task: &BoundTaskSpec,
            context: HostTaskSubmissionContext,
        ) -> Option<HostTaskSubmission> {
            let first = context.next_publication_revision();
            let second = first.checked_next().expect("revision space remains");
            let third = second.checked_next().expect("revision space remains");
            let completion = |completion| HostTaskOutcome {
                completion,
                metrics: HostTaskMetrics::default(),
            };
            self.completions.lock().expect("completion queue").extend([
                HostAdapterCompletion {
                    dispatch: context.attempt().clone(),
                    publication_revision: first,
                    outcome: completion(HostTaskCompletion::Progress(
                        Progress::new(0.25).expect("valid progress"),
                    )),
                },
                HostAdapterCompletion {
                    dispatch: context.attempt().clone(),
                    publication_revision: second,
                    outcome: completion(HostTaskCompletion::Progress(
                        Progress::new(0.75).expect("valid progress"),
                    )),
                },
                HostAdapterCompletion {
                    dispatch: context.attempt().clone(),
                    publication_revision: third,
                    outcome: completion(HostTaskCompletion::Ready(RuntimePayload::from("done"))),
                },
            ]);
            Some(HostTaskSubmission::Pending)
        }

        fn drain_completions(&self) -> Vec<HostAdapterCompletion> {
            std::mem::take(&mut *self.completions.lock().expect("completion queue"))
        }

        fn can_complete_in_parallel(&self, _request: &HostTaskRequest) -> bool {
            false
        }
    }

    impl HostAdapter for PendingWrongValueAdapter {
        fn manifest(&self) -> &AdapterManifest {
            &self.manifest
        }

        fn submit(
            &self,
            task: &BoundTaskSpec,
            context: HostTaskSubmissionContext,
        ) -> Option<HostTaskSubmission> {
            self.completions
                .lock()
                .expect("completion queue")
                .push(HostAdapterCompletion {
                    dispatch: context.attempt().clone(),
                    publication_revision: context.next_publication_revision(),
                    outcome: HostTaskOutcome {
                        completion: HostTaskCompletion::Ready(RuntimePayload(RuntimeValue::Bool(
                            true,
                        ))),
                        metrics: HostTaskMetrics::default(),
                    },
                });
            Some(HostTaskSubmission::Pending)
        }

        fn drain_completions(&self) -> Vec<HostAdapterCompletion> {
            std::mem::take(&mut *self.completions.lock().expect("completion queue"))
        }

        fn can_complete_in_parallel(&self, _request: &HostTaskRequest) -> bool {
            false
        }
    }

    impl HostAdapter for RestoreRevisionAdapter {
        fn manifest(&self) -> &AdapterManifest {
            &self.manifest
        }

        fn submit(
            &self,
            task: &BoundTaskSpec,
            context: HostTaskSubmissionContext,
        ) -> Option<HostTaskSubmission> {
            if self.complete_on_submit {
                return Some(HostTaskSubmission::Completed(HostTaskOutcome {
                    completion: HostTaskCompletion::Ready(RuntimePayload::from("restored-done")),
                    metrics: HostTaskMetrics::default(),
                }));
            }
            let first = context.next_publication_revision();
            let second = first.checked_next().expect("revision space remains");
            self.completions.lock().expect("completion queue").extend(
                [(first, 0.25), (second, 0.75)].map(|(publication_revision, ratio)| {
                    HostAdapterCompletion {
                        dispatch: context.attempt().clone(),
                        publication_revision,
                        outcome: HostTaskOutcome {
                            completion: HostTaskCompletion::Progress(
                                Progress::new(ratio).expect("valid progress"),
                            ),
                            metrics: HostTaskMetrics::default(),
                        },
                    }
                }),
            );
            Some(HostTaskSubmission::Pending)
        }

        fn drain_completions(&self) -> Vec<HostAdapterCompletion> {
            std::mem::take(&mut *self.completions.lock().expect("completion queue"))
        }

        fn can_complete_in_parallel(&self, _request: &HostTaskRequest) -> bool {
            false
        }
    }

    #[test]
    fn pending_task_completion_is_checked_against_its_retained_outcome() {
        let manifest = AdapterManifest::new("pending-wrong-value", "Pending Wrong Value")
            .with_host_call(AdapterHostCall::new("pending.echo", []));
        let registry = HostAdapterRegistry::builder()
            .register(PendingWrongValueAdapter {
                manifest: manifest.clone(),
                completions: Mutex::new(Vec::new()),
            })
            .expect("pending adapter")
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .expect("implemented policy");
        let pending = fixture_spec(
            HostTaskRequest::custom("pending", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".to_owned()),
            TaskPolicy::JoinSameKey,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );

        assert!(
            bridge
                .complete_tasks(
                    standalone_test_program(),
                    (vec![pending])
                        .into_iter()
                        .map(admit_fixture_task)
                        .collect()
                )
                .expect("pending task submission")
                .is_empty()
        );
        let events = bridge.poll_completions().expect("pending completion");
        assert!(
            matches!(events.as_slice(), [TaskEvent { kind: TaskEventKind::InfrastructureFailure(message), .. }] if message.diagnostic.as_str().contains("standalone task outcome rejected"))
        );
        assert!(bridge.poll_completions().unwrap().is_empty());
    }

    #[test]
    fn registered_adapter_decline_publishes_a_terminal_failure() {
        let manifest = AdapterManifest::new("declining-adapter", "Declining Adapter")
            .with_host_call(AdapterHostCall::new("decline.echo", []));
        let registry = HostAdapterRegistry::builder()
            .register(DecliningAdapter {
                manifest: manifest.clone(),
            })
            .expect("declining adapter")
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .expect("registered call implements selected policy");
        let request = fixture_spec(
            HostTaskRequest::custom("decline", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".to_owned()),
            TaskPolicy::AlwaysStart,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );

        let events = bridge
            .complete_tasks(
                standalone_test_program(),
                (vec![request])
                    .into_iter()
                    .map(admit_fixture_task)
                    .collect(),
            )
            .expect("declined registered request becomes an event");

        assert!(matches!(
            events.as_slice(),
            [TaskEvent {
                kind: TaskEventKind::InfrastructureFailure(message),
                ..
            }] if message.diagnostic.as_str().contains("adapter rejected the registered host-call request `decline.echo`")
        ));
        assert_eq!(bridge.stats().failed_tasks, 1);
        assert_eq!(bridge.stats().scheduler.in_flight, 0);
    }

    #[test]
    fn progress_revisions_preserve_each_generation_and_publication() {
        let manifest = AdapterManifest::new("progress-adapter", "Progress Adapter")
            .with_host_call(AdapterHostCall::new("progress.echo", []));
        let registry = HostAdapterRegistry::builder()
            .register(RevisionPublishingAdapter {
                manifest: manifest.clone(),
                completions: std::sync::Arc::new(Mutex::new(Vec::new())),
            })
            .expect("progress adapter")
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .expect("implemented policy");
        let make_task = |_id: &str| {
            fixture_spec(
                HostTaskRequest::custom("progress", "echo", []),
                TaskClass::Cpu,
                TaskPriority(0),
                CancelScopeId("test".to_owned()),
                TaskPolicy::JoinSameKey,
                TaskOutcomeContract::new(RuntimeCheckedType::String),
            )
        };
        let owner_identity = TaskDispatchIdentity::new(
            fixture_correlation(&make_task("progress-owner"), GenerationId::new(3)),
            LogicalEpoch(5),
            TaskSequence(11),
        );
        let waiter_identity = TaskDispatchIdentity::new(
            fixture_correlation(&make_task("progress-waiter"), GenerationId::new(8)),
            LogicalEpoch(9),
            TaskSequence(27),
        );

        assert!(
            bridge
                .complete_tasks_with_dispatches(
                    standalone_test_program(),
                    vec![native_dispatch(
                        TaskDispatchStart::new(owner_identity.clone(), None),
                        make_task("progress-owner"),
                    )],
                )
                .expect("owner starts")
                .is_empty()
        );
        assert!(
            bridge
                .complete_tasks_with_dispatches(
                    standalone_test_program(),
                    vec![native_dispatch(
                        TaskDispatchStart::new(waiter_identity.clone(), None),
                        make_task("progress-waiter"),
                    )],
                )
                .expect("waiter joins")
                .is_empty()
        );

        let events = bridge.poll_completions().expect("three host publications");
        assert_eq!(events.len(), 6);
        let expected = [
            (&owner_identity, 1),
            (&owner_identity, 2),
            (&owner_identity, 3),
            (&waiter_identity, 1),
            (&waiter_identity, 2),
            (&waiter_identity, 3),
        ];
        for (event, (identity, revision)) in events.iter().zip(expected) {
            assert_eq!(event.correlation, identity.correlation);
            assert_eq!(event.cursor.logical_epoch, identity.logical_epoch);
            assert_eq!(event.cursor.sequence.0, revision);
        }
        assert!(matches!(
            events[0].kind,
            TaskEventKind::Progress(ref progress) if progress.ratio() == 0.25
        ));
        assert!(matches!(
            events[1].kind,
            TaskEventKind::Progress(ref progress) if progress.ratio() == 0.75
        ));
        assert!(matches!(
            events[2].kind,
            TaskEventKind::Ready(ref value) if value.value() == &RuntimeValue::String("done".to_owned())
        ));
        assert!(matches!(
            events[3].kind,
            TaskEventKind::Progress(ref progress) if progress.ratio() == 0.25
        ));
        assert!(matches!(
            events[4].kind,
            TaskEventKind::Progress(ref progress) if progress.ratio() == 0.75
        ));
        assert!(matches!(
            events[5].kind,
            TaskEventKind::Ready(ref value) if value.value() == &RuntimeValue::String("done".to_owned())
        ));
    }

    #[test]
    fn worker_attempt_fence_rejects_stale_packet_before_publication() {
        let manifest = AdapterManifest::new("fenced-worker", "Fenced worker")
            .with_host_call(AdapterHostCall::new("progress.echo", []));
        let queue = std::sync::Arc::new(Mutex::new(Vec::new()));
        let registry = HostAdapterRegistry::builder()
            .register(RevisionPublishingAdapter {
                manifest: manifest.clone(),
                completions: std::sync::Arc::clone(&queue),
            })
            .unwrap()
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .unwrap();
        let task = fixture_spec(
            HostTaskRequest::custom("progress", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".into()),
            TaskPolicy::AlwaysStart,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );
        let dispatch = TaskDispatchIdentity::new(
            fixture_correlation(&task, GenerationId::new(4)),
            LogicalEpoch(7),
            TaskSequence(11),
        );
        bridge
            .complete_tasks_with_dispatches(
                standalone_test_program(),
                vec![native_dispatch(
                    TaskDispatchStart::new(dispatch.clone(), None),
                    task,
                )],
            )
            .unwrap();
        let original = queue.lock().unwrap().clone();
        let mut stale_identity = dispatch.clone();
        stale_identity.sequence = TaskSequence(10);
        queue.lock().unwrap()[0].dispatch =
            HostTaskSubmissionContext::new(stale_identity, TaskPublicationRevision::FIRST)
                .attempt()
                .clone();
        let before_scheduler = bridge.scheduler.clone();
        let before_dispatches = bridge.dispatches.clone();
        let before_frontiers = bridge.publication_frontiers.clone();
        let before_stats = bridge.stats();
        assert!(
            matches!(bridge.poll_completions(), Err(NativeTaskBridgeError::TaskCompletion(
            TaskCompletionError::DispatchMismatch { task_id })
        ) if task_id == dispatch.correlation.task_id)
        );
        assert_eq!(bridge.scheduler, before_scheduler);
        assert_eq!(bridge.dispatches, before_dispatches);
        assert_eq!(bridge.publication_frontiers, before_frontiers);
        assert_eq!(bridge.stats(), before_stats);
        queue.lock().unwrap().extend(original);
        let accepted = bridge.poll_completions().unwrap();
        assert_eq!(accepted.len(), 3);
        assert!(
            accepted
                .iter()
                .all(|event| event.correlation == dispatch.correlation
                    && event.cursor.logical_epoch == dispatch.logical_epoch)
        );
        assert_eq!(
            accepted
                .iter()
                .map(|event| event.cursor.sequence.0)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(dispatch.sequence, TaskSequence(11));
    }

    #[test]
    fn restoring_a_timeline_replaces_the_worker_but_preserves_the_dispatch() {
        let manifest = AdapterManifest::new("restoring-worker", "Restoring worker")
            .with_host_call(AdapterHostCall::new("progress.echo", []));
        let queue = std::sync::Arc::new(Mutex::new(Vec::new()));
        let registry = HostAdapterRegistry::builder()
            .register(RevisionPublishingAdapter {
                manifest: manifest.clone(),
                completions: std::sync::Arc::clone(&queue),
            })
            .unwrap()
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .unwrap();
        let task = fixture_spec(
            HostTaskRequest::custom("progress", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".into()),
            TaskPolicy::AlwaysStart,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );
        let dispatch = TaskDispatchIdentity::new(
            fixture_correlation(&task, GenerationId::new(4)),
            LogicalEpoch(7),
            TaskSequence(11),
        );
        let submit = |bridge: &mut NativeTaskBridge| {
            let task =
                native_dispatch(TaskDispatchStart::new(dispatch.clone(), None), task.clone());
            assert!(
                bridge
                    .complete_tasks_with_dispatches(standalone_test_program(), vec![task])
                    .unwrap()
                    .is_empty()
            );
            bridge.dispatches[&dispatch.correlation.task_id].clone()
        };
        let original = submit(&mut bridge);
        assert_eq!(queue.lock().unwrap().len(), 3);
        bridge.prepare_session_restore().unwrap().commit();
        assert_eq!(bridge.scheduler.stats().in_flight, 0);
        let restored = submit(&mut bridge);
        assert_eq!(original.identity(), restored.identity());
        assert_ne!(original, restored);
        assert_eq!(queue.lock().unwrap().len(), 6);
        let accepted = bridge.poll_completions().unwrap();
        assert_eq!(accepted.len(), 3);
        assert!(
            accepted
                .iter()
                .all(|event| event.belongs_to_dispatch(&dispatch))
        );
        assert!(matches!(&accepted[2].kind, TaskEventKind::Ready(_)));
        assert_eq!(bridge.scheduler.stats().completed, 1);
        assert_eq!(bridge.scheduler.stats().dispatched, 2);
    }

    #[test]
    fn retiring_one_worker_preserves_independent_publications_and_fences_late_attempts() {
        let manifest = AdapterManifest::new("fenced-worker", "Fenced worker")
            .with_host_call(AdapterHostCall::new("progress.echo", []));
        let queue = std::sync::Arc::new(Mutex::new(Vec::new()));
        let registry = HostAdapterRegistry::builder()
            .register(RevisionPublishingAdapter {
                manifest: manifest.clone(),
                completions: std::sync::Arc::clone(&queue),
            })
            .unwrap()
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .unwrap();
        let task = fixture_spec(
            HostTaskRequest::custom("progress", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".into()),
            TaskPolicy::AlwaysStart,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );
        let cancelled = TaskDispatchIdentity::new(
            fixture_correlation(&task, GenerationId::new(4)),
            LogicalEpoch(7),
            TaskSequence(11),
        );
        let independent = TaskDispatchIdentity::new(
            fixture_correlation(&task, GenerationId::new(5)),
            LogicalEpoch(7),
            TaskSequence(12),
        );
        let dispatches = [&cancelled, &independent]
            .into_iter()
            .map(|identity| {
                native_dispatch(TaskDispatchStart::new(identity.clone(), None), task.clone())
            })
            .collect();
        assert!(
            bridge
                .complete_tasks_with_dispatches(standalone_test_program(), dispatches)
                .unwrap()
                .is_empty()
        );
        let original = bridge.dispatches[&cancelled.correlation.task_id].clone();
        let mut wrong = independent.clone();
        wrong.sequence = TaskSequence(99);
        let prior_stats = bridge.scheduler.stats();
        assert!(bridge.retire_cancelled_tasks([&cancelled, &wrong]).is_err());
        assert_eq!(bridge.scheduler.stats(), prior_stats);
        assert_eq!(bridge.dispatches[&cancelled.correlation.task_id], original);

        bridge.retire_cancelled_tasks([&cancelled]).unwrap();
        assert!(
            !bridge
                .dispatches
                .contains_key(&cancelled.correlation.task_id)
        );
        assert_eq!(bridge.scheduler.stats().cancelled, 1);
        let events = bridge.poll_completions().unwrap();
        assert_eq!(events.len(), 3);
        assert!(
            events
                .iter()
                .all(|event| event.belongs_to_dispatch(&independent))
        );
        assert!(matches!(events[2].kind, TaskEventKind::Ready(_)));

        let new_attempt =
            HostTaskSubmissionContext::new(cancelled.clone(), TaskPublicationRevision::FIRST);
        queue.lock().unwrap().push(HostAdapterCompletion {
            dispatch: new_attempt.attempt().clone(),
            publication_revision: TaskPublicationRevision::FIRST,
            outcome: failed_host_task("unrelated worker with the same coordinates"),
        });
        assert!(matches!(
            bridge.poll_completions(),
            Err(NativeTaskBridgeError::TaskCompletion(
                TaskCompletionError::DispatchMismatch { .. }
            )),
        ));
        assert!(bridge.poll_completions().unwrap().is_empty());
        assert!(bridge.attempts.has_retired(&original));
    }

    #[test]
    fn pending_host_call_accepts_progress_then_ready_in_one_fenced_batch() {
        use arcweft_adapter_context::manifest::{
            AdapterCallableGroupIndex, AdapterFunctionSignature, AdapterParameterGroup,
            AdapterTypeKind,
        };
        let call = AdapterHostCall::with_signature(
            "progress.echo",
            AdapterFunctionSignature::try_new(
                vec![
                    AdapterParameterGroup::try_new(
                        AdapterCallableGroupIndex::try_from_usize(0).unwrap(),
                        vec![],
                    )
                    .unwrap(),
                ],
                AdapterTypeKind::Need {
                    item: Box::new(AdapterTypeKind::String),
                },
            )
            .unwrap(),
            [],
        );
        let contract = call.contract_digest();
        let manifest = AdapterManifest::new("fenced-root", "Fenced root").with_host_call(call);
        let queue = std::sync::Arc::new(Mutex::new(Vec::new()));
        let registry = HostAdapterRegistry::builder()
            .register(RevisionPublishingAdapter {
                manifest: manifest.clone(),
                completions: std::sync::Arc::clone(&queue),
            })
            .unwrap()
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .unwrap();
        let result = RuntimeCheckedType::String.semantic_identity_digest();
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [RuntimePlanTypeSeed::new(
                    result,
                    RuntimePlanTypeProjection::String,
                )],
                [],
            )
            .unwrap();
        let program = RuntimeProgramOwner::Plan(std::sync::Arc::new(builder.finish().unwrap()));
        let request = fixture_host_call(arcweft_core::step::RuntimeHostCallStart {
            id: arcweft_core::step::RuntimeHostCallId("root.progress".into()),
            producer: arcweft_core::task::HostCallProducerDefinition {
                contract: arcweft_core::task::NeedProducerContractDigest::from_bytes([1; 32]),
                plan: arcweft_core::task::TaskPlanSemanticDigest::from_bytes([2; 32]),
                site: arcweft_core::task::NeedProducerSiteDigest::from_bytes([3; 32]),
            },
            request: HostTaskRequest::Custom {
                capability: arcweft_core::task::HostCapabilityId("progress".into()),
                operation: "echo".into(),
                args: vec![],
                named_args: vec![],
                manifest_contract: Some(contract),
            },
            result,
            mode: RuntimeHostCallMode::Suspend,
            deterministic: true,
        });
        let correlation = request.submission().handle().correlation;
        assert!(
            bridge
                .complete_host_calls(program.clone(), LogicalEpoch(13), vec![request.clone()])
                .is_empty()
        );
        assert!(matches!(
            bridge.admit_direct_call_save_boundary(),
            Err(NativeTaskBridgeSaveError::HostCalls)
        ));
        let original = queue.lock().unwrap().clone();
        assert!(
            bridge
                .complete_host_calls(program.clone(), LogicalEpoch(14), vec![request.clone()])
                .is_empty()
        );
        assert_eq!(*queue.lock().unwrap(), original, "the adapter starts once");
        let first = queue.lock().unwrap()[0].clone();
        // Missing revision 2 must leave the completed value and pending owner unpublished.
        queue.lock().unwrap().remove(1);
        let before = bridge.stats();
        assert!(
            matches!(bridge.poll_completions(), Err(NativeTaskBridgeError::TaskCompletion(
            TaskCompletionError::StalePublication { task_id })
        ) if task_id == correlation.task_id)
        );
        assert_eq!(bridge.stats(), before);
        assert!(bridge.ready_host_call_results.is_empty());
        assert!(
            bridge.pending_host_calls[&correlation.task_id]
                .publication_revision
                .is_none()
        );
        assert_eq!(first.dispatch.identity().correlation, correlation);
        queue.lock().unwrap().extend(original);
        assert!(bridge.poll_completions().unwrap().is_empty());
        assert!(bridge.pending_host_calls.is_empty());
        assert!(matches!(
            bridge.admit_direct_call_save_boundary(),
            Err(NativeTaskBridgeSaveError::HostCalls)
        ));
        let results = bridge.take_host_call_results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id.0, "root.progress");
        assert_eq!(
            results[0].outcome.as_ref().unwrap().value(),
            &RuntimeValue::String("done".into())
        );
        assert!(bridge.take_host_call_results().is_empty());
        bridge.admit_direct_call_save_boundary().unwrap();
        let repeated = bridge.complete_host_calls(program, LogicalEpoch(15), vec![request]);
        let [repeated] = repeated.as_slice() else {
            panic!("a retired direct call cannot be started again");
        };
        assert!(matches!(
            &repeated.outcome,
            Err(RuntimeHostCallError {
                kind: RuntimeHostCallErrorKind::Rejected,
                ..
            })
        ));
    }

    #[test]
    fn restored_host_bridge_rejects_previous_worker_with_identical_saved_coordinates() {
        let manifest = AdapterManifest::new("restore-worker", "Restore worker")
            .with_host_call(AdapterHostCall::new("progress.echo", []));
        let queue = std::sync::Arc::new(Mutex::new(Vec::new()));
        let registry = HostAdapterRegistry::builder()
            .register(RevisionPublishingAdapter {
                manifest: manifest.clone(),
                completions: std::sync::Arc::clone(&queue),
            })
            .unwrap()
            .build();
        let task = fixture_spec(
            HostTaskRequest::custom("progress", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".into()),
            TaskPolicy::AlwaysStart,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );
        let identity = TaskDispatchIdentity::new(
            fixture_correlation(&task, GenerationId::new(14)),
            LogicalEpoch(23),
            TaskSequence(5),
        );
        let mut initial = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry.clone(),
        )
        .unwrap();
        initial
            .complete_tasks_with_dispatches(
                standalone_test_program(),
                vec![native_dispatch(
                    TaskDispatchStart::new(identity.clone(), None),
                    task.clone(),
                )],
            )
            .unwrap();
        let stale = queue.lock().unwrap().pop().unwrap();
        let progress = initial.poll_completions().unwrap();
        assert_eq!(
            progress
                .iter()
                .map(|event| event.cursor.sequence.0)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        let mut restored = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .unwrap();
        restored
            .complete_tasks_with_dispatches(
                standalone_test_program(),
                vec![native_dispatch(
                    TaskDispatchStart::new(
                        identity.clone(),
                        Some(TaskPublicationRevision::new(
                            std::num::NonZeroU64::new(2).unwrap(),
                        )),
                    ),
                    task,
                )],
            )
            .unwrap();
        let mut fresh = queue.lock().unwrap().remove(0);
        fresh.outcome.completion = HostTaskCompletion::Ready(RuntimePayload::from("fresh"));
        assert_eq!(fresh.dispatch.identity(), stale.dispatch.identity());
        assert_ne!(fresh.dispatch, stale.dispatch);
        assert_eq!(fresh.publication_revision, stale.publication_revision);
        queue.lock().unwrap().clear();
        queue.lock().unwrap().push(stale);
        let before_scheduler = restored.scheduler.clone();
        let before_dispatches = restored.dispatches.clone();
        let before_frontiers = restored.publication_frontiers.clone();
        let before_stats = restored.stats();
        assert!(
            matches!(restored.poll_completions(), Err(NativeTaskBridgeError::TaskCompletion(
            TaskCompletionError::DispatchMismatch { task_id }
        )) if task_id == identity.correlation.task_id)
        );
        assert_eq!(restored.scheduler, before_scheduler);
        assert_eq!(restored.dispatches, before_dispatches);
        assert_eq!(restored.publication_frontiers, before_frontiers);
        assert_eq!(restored.stats(), before_stats);
        queue.lock().unwrap().push(fresh);
        let accepted = restored.poll_completions().unwrap();
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0].correlation, identity.correlation);
        assert_eq!(accepted[0].cursor.logical_epoch, identity.logical_epoch);
        assert_eq!(accepted[0].cursor.sequence.0, 3);
        assert!(matches!(&accepted[0].kind, TaskEventKind::Ready(value)
            if value.value() == &RuntimeValue::String("fresh".into())));
    }

    #[test]
    fn restored_host_bridge_continues_publication_revision_frontier() {
        let manifest = AdapterManifest::new("restore-adapter", "Restore Adapter")
            .with_host_call(AdapterHostCall::new("restore.echo", []));
        let task = fixture_spec(
            HostTaskRequest::custom("restore", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".to_owned()),
            TaskPolicy::AlwaysStart,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );
        let identity = TaskDispatchIdentity::new(
            fixture_correlation(&task, GenerationId::new(14)),
            LogicalEpoch(23),
            TaskSequence(5),
        );

        let initial_registry = HostAdapterRegistry::builder()
            .register(RestoreRevisionAdapter {
                manifest: manifest.clone(),
                complete_on_submit: false,
                completions: Mutex::new(Vec::new()),
            })
            .expect("initial adapter")
            .build();
        let mut initial = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            initial_registry,
        )
        .expect("implemented policy");
        let dispatch = native_dispatch(TaskDispatchStart::new(identity.clone(), None), task);
        let submission = dispatch.task.clone();
        assert!(
            initial
                .complete_tasks_with_dispatches(standalone_test_program(), vec![dispatch],)
                .expect("initial start")
                .is_empty()
        );
        let progress = initial.poll_completions().expect("two progress events");
        assert_eq!(progress.len(), 2);
        assert_eq!(progress[0].cursor.sequence.0, 1);
        assert_eq!(progress[1].cursor.sequence.0, 2);
        assert!(
            progress
                .iter()
                .all(|event| matches!(event.kind, TaskEventKind::Progress(_)))
        );
        let mut launch = arcweft_core::task::RuntimeRecoverableTaskDispatch {
            submission,
            publication: Some(progress[1].cursor),
            needs_reensure: false,
        };
        let snapshot = initial
            .snapshot_dispatch_journal(std::slice::from_ref(&launch))
            .unwrap();
        let wire = serde_json::to_vec(&snapshot).unwrap();
        drop(initial);
        launch.needs_reensure = true;

        // A restored bridge has no in-memory scheduler or adapter task. The
        // exact saved dispatch and publication frontier resume at revision 3.
        let restored_registry = HostAdapterRegistry::builder()
            .register(RestoreRevisionAdapter {
                manifest: manifest.clone(),
                complete_on_submit: true,
                completions: Mutex::new(Vec::new()),
            })
            .expect("restored adapter")
            .build();
        let mut restored = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            restored_registry,
        )
        .expect("implemented policy");
        let mut wrong = snapshot.clone();
        wrong.dispatches[0] = TaskDispatchStart::new(identity.clone(), None);
        assert!(matches!(
            restored.restore_dispatch_journal(wrong, std::slice::from_ref(&launch)),
            Err(NativeTaskBridgeSaveError::DispatchJournal),
        ));
        assert_eq!(restored.sequence, 0);
        assert!(restored.restored_dispatches.is_empty());
        restored
            .restore_dispatch_journal(
                serde_json::from_slice(&wire).unwrap(),
                std::slice::from_ref(&launch),
            )
            .unwrap();
        assert_eq!(
            restored
                .snapshot_dispatch_journal(std::slice::from_ref(&launch))
                .unwrap(),
            snapshot,
        );
        let ready = restored
            .complete_tasks_with_generation(
                standalone_test_program(),
                identity.correlation.generation,
                LogicalEpoch(99),
                vec![launch.submission],
            )
            .expect("restored re-ensure");
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].correlation, identity.correlation);
        assert_eq!(ready[0].cursor.logical_epoch, identity.logical_epoch);
        assert_eq!(ready[0].cursor.sequence.0, 3);
        assert!(restored.restored_dispatches.is_empty());
        assert_eq!(restored.sequence, snapshot.next_sequence);
        assert!(matches!(
            &ready[0].kind,
            TaskEventKind::Ready(value)
                if value.value() == &RuntimeValue::String("restored-done".to_owned())
        ));
    }

    #[test]
    fn dispatch_bridge_rejects_misbound_and_duplicate_task_ids_atomically() {
        let registry = HostAdapterRegistry::builder().build();
        let mut bridge = NativeTaskBridge::try_with_registry(HostCallPolicy::default(), registry)
            .expect("empty policy needs no adapters");
        let task = fixture_spec(
            HostTaskRequest::custom("bridge", "echo", []),
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".to_owned()),
            TaskPolicy::AlwaysStart,
            TaskOutcomeContract::new(RuntimeCheckedType::String),
        );
        let identity = TaskDispatchIdentity::new(
            fixture_correlation(&task, GenerationId::new(0)),
            LogicalEpoch(0),
            TaskSequence(1),
        );
        let mismatched = TaskDispatchIdentity::new(
            {
                let mut correlation = fixture_correlation(&task, GenerationId::new(0));
                correlation.producer_contract =
                    arcweft_core::task::NeedProducerContractDigest::from_bytes([0x77; 32]);
                correlation
            },
            LogicalEpoch(0),
            TaskSequence(1),
        );

        assert!(matches!(
            bridge.complete_tasks_with_dispatches(
                standalone_test_program(),
                vec![native_dispatch(
                    TaskDispatchStart::new(mismatched, None),
                    task.clone()
                )],
            ),
            Err(NativeTaskBridgeError::TaskCompletion(
                TaskCompletionError::DispatchMismatch { .. }
            ))
        ));
        assert!(matches!(
            bridge.complete_tasks_with_dispatches(
                standalone_test_program(),
                vec![
                    native_dispatch(TaskDispatchStart::new(identity.clone(), None), task.clone()),
                    native_dispatch(TaskDispatchStart::new(identity, None), task),
                ],
            ),
            Err(NativeTaskBridgeError::TaskSubmission(
                TaskEnsureError::TaskIdSpecificationConflict { .. }
            ))
        ));
        assert_eq!(bridge.stats().scheduler.submitted, 0);
    }

    #[test]
    fn different_payload_producers_preserve_each_pending_owner() {
        let manifest = AdapterManifest::new("pending-join", "Pending Join")
            .with_host_call(AdapterHostCall::new("pending.echo", []));
        let registry = HostAdapterRegistry::builder()
            .register(PendingWrongValueAdapter {
                manifest: manifest.clone(),
                completions: Mutex::new(Vec::new()),
            })
            .unwrap()
            .build();
        let mut bridge = NativeTaskBridge::try_with_registry(
            NativeTaskBridge::policy_from_manifest(&manifest),
            registry,
        )
        .unwrap();
        let make_task = |payload| {
            admit_fixture_task(fixture_spec(
                HostTaskRequest::custom("pending", "echo", []),
                TaskClass::Cpu,
                TaskPriority(0),
                CancelScopeId("test".into()),
                TaskPolicy::JoinSameKey,
                TaskOutcomeContract::new(payload),
            ))
        };
        let original = make_task(RuntimeCheckedType::Bool);
        let other = make_task(RuntimeCheckedType::String);
        assert_ne!(
            original.task_key(),
            other.task_key(),
            "payload type belongs to producer identity"
        );
        bridge
            .complete_tasks(
                standalone_test_program(),
                vec![original.clone(), other.clone()],
            )
            .unwrap();
        let events = bridge.poll_completions().unwrap();
        assert_eq!(events.len(), 2);
        assert!(events.iter().any(|event| event.correlation == original.handle().correlation
            && matches!(&event.kind, TaskEventKind::Ready(value) if value.value() == &RuntimeValue::Bool(true))));
        assert!(
            events
                .iter()
                .any(|event| event.correlation == other.handle().correlation
                    && matches!(&event.kind, TaskEventKind::InfrastructureFailure(failure)
                if failure.kind == arcweft_core::task::RuntimeTaskFailureKind::AdapterProtocolViolation))
        );
    }

    #[test]
    fn native_bridge_rejects_host_call_missing_from_manifest() {
        let source_path = std::env::temp_dir().join("arcweft-native-bridge-reject.arcw");
        let mut bridge = NativeTaskBridge::try_new(
            &source_path,
            NativeFileRoots::for_source(&source_path),
            &[],
            HostCallPolicy::default(),
            &[],
        )
        .expect("standard native adapters are unique");
        let events = bridge
            .complete_tasks(
                standalone_test_program(),
                (vec![task(
                    "missing",
                    HostTaskRequest::SystemInfo(SystemInfoRequest {
                        kind: SystemInfoKind::CoreCount,
                    }),
                )])
                .into_iter()
                .map(admit_fixture_task)
                .collect(),
            )
            .expect("rejected host call event");

        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0].kind,
            TaskEventKind::InfrastructureFailure(message)
                if message.diagnostic.as_str().contains("host call `system.core_count` is not provided")
        ));
        assert_eq!(bridge.stats().failed_tasks, 1);
        assert_eq!(bridge.stats().scheduler.submitted, 0);
    }

    #[test]
    fn standard_native_bridge_refuses_every_unprovided_host_family() {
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
        let mut expected = BTreeMap::new();
        let submissions = requests
            .into_iter()
            .map(|request| {
                let call = request.host_call_id();
                let class = request.task_class();
                let submission = admit_fixture_task(fixture_spec_with_arguments(
                    request,
                    class,
                    TaskPriority(0),
                    CancelScopeId("unprovided-native-host-families".to_owned()),
                    TaskPolicy::AlwaysStart,
                    TaskOutcomeContract::new(RuntimeCheckedType::Unit),
                    vec![RuntimeValue::String(call.clone())],
                ));
                assert!(
                    expected
                        .insert(submission.handle().correlation, call)
                        .is_none()
                );
                submission
            })
            .collect();
        let path = std::env::temp_dir().join("arcweft-native-bridge-unprovided.arcw");
        let mut bridge = NativeTaskBridge::try_new(
            &path,
            NativeFileRoots::for_source(&path),
            &[],
            NativeTaskBridge::standard_policy(),
            &[],
        )
        .unwrap();
        let events = bridge
            .complete_tasks(standalone_test_program(), submissions)
            .unwrap();
        assert_eq!(events.len(), expected.len());
        for event in events {
            let call = expected.remove(&event.correlation).unwrap();
            let TaskEventKind::InfrastructureFailure(failure) = event.kind else {
                panic!("the unsupported request {call} produced a different outcome");
            };
            assert_eq!(failure.kind, RuntimeTaskFailureKind::AdapterUnavailable);
            assert!(failure.diagnostic.as_str().contains(&call));
        }
        assert!(expected.is_empty());
        assert_eq!(bridge.stats().failed_tasks, 7);
        assert_eq!(bridge.stats().scheduler.submitted, 0);
    }

    #[test]
    fn native_bridge_completes_system_info_allowed_by_manifest() {
        let source_path = std::env::temp_dir().join("arcweft-native-bridge-system.arcw");
        let policy = NativeTaskBridge::policy_from_manifest(&standard::system_info_manifest());
        let mut bridge = NativeTaskBridge::try_new(
            &source_path,
            NativeFileRoots::for_source(&source_path),
            &[],
            policy,
            &[],
        )
        .expect("standard native adapters are unique");
        let events = bridge
            .complete_tasks(
                standalone_test_program(),
                (vec![task(
                    "system",
                    HostTaskRequest::SystemInfo(SystemInfoRequest {
                        kind: SystemInfoKind::AvailableParallelism,
                    }),
                )])
                .into_iter()
                .map(admit_fixture_task)
                .collect(),
            )
            .expect("completed host call event");

        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0].kind, TaskEventKind::Ready(value) if !value.label().is_empty())
        );
        assert_eq!(bridge.stats().completed_tasks, 1);
        assert_eq!(bridge.stats().system_info_ops, 1);
        assert_eq!(bridge.stats().scheduler.submitted, 1);
    }

    #[test]
    fn native_bridge_rejects_allowed_host_call_without_native_implementation() {
        let source_path = std::env::temp_dir().join("arcweft-native-bridge-unimplemented.arcw");
        let policy = HostCallPolicy::from_manifests([standard::native_http_manifest()]);

        let error = NativeTaskBridge::try_new(
            &source_path,
            NativeFileRoots::for_source(&source_path),
            &[],
            policy,
            &[],
        )
        .expect_err("missing native implementations are rejected before task execution");
        assert!(matches!(
            error,
            HostAdapterError::MissingHostCallImplementations { host_call_ids }
                if host_call_ids == vec!["http.respond".to_owned()]
        ));
    }

    #[test]
    fn standard_cli_host_policy_is_manifest_derived() {
        let policy = NativeTaskBridge::standard_policy();

        for id in [
            "cli.args",
            "cli.stdout",
            "cli.stderr",
            "fs.read_text",
            "fs.read_bytes",
            "fs.write_text",
            "fs.write_bytes",
            "system.core_count",
            "system.thread_count",
            "system.available_parallelism",
        ] {
            assert!(policy.contains(id), "missing host call {id}");
        }
        assert!(!policy.contains("cli.exit"));
        assert!(
            NativeTaskBridge::policy_from_manifest(&standard::native_cli_manifest())
                .contains("cli.exit")
        );
    }

    #[test]
    fn native_cli_rejects_malformed_process_arguments_without_side_effects() {
        let adapter = NativeCliAdapter {
            manifest: standard::native_cli_manifest(),
            args: Box::new([]),
        };
        let exact_code =
            RuntimePayload::new(RuntimeValue::Int(arcweft_core::value::RuntimeInt::i32(7)));
        let wider_code =
            RuntimePayload::new(RuntimeValue::Int(arcweft_core::value::RuntimeInt::i64(7)));
        let never = TaskOutcomeContract::new(RuntimeCheckedType::Never)
            .bind_standalone()
            .unwrap();
        for request in [
            HostTaskRequest::custom_with_named_args("cli", "exit", [], []),
            HostTaskRequest::custom_with_named_args("cli", "exit", [wider_code], []),
            HostTaskRequest::custom_with_named_args("cli", "exit", [RuntimePayload::from("7")], []),
            HostTaskRequest::custom_with_named_args(
                "cli",
                "exit",
                [exact_code.clone(), exact_code.clone()],
                [],
            ),
            HostTaskRequest::custom_with_named_args(
                "cli",
                "exit",
                [],
                [("wrong".to_owned(), exact_code.clone())],
            ),
            HostTaskRequest::custom_with_named_args(
                "cli",
                "exit",
                [exact_code.clone()],
                [("code".to_owned(), exact_code)],
            ),
        ] {
            let outcome = adapter
                .complete(&task("bad-exit", request), &never)
                .unwrap();
            assert!(matches!(outcome.completion, HostTaskCompletion::Failed(_)));
        }
        let unit = TaskOutcomeContract::new(RuntimeCheckedType::Unit)
            .bind_standalone()
            .unwrap();
        for operation in ["stdout", "stderr"] {
            let request = HostTaskRequest::custom_with_named_args(
                "cli",
                operation,
                [RuntimePayload::new(RuntimeValue::Bool(true))],
                [],
            );
            let outcome = adapter
                .complete(&task("bad-output", request), &unit)
                .unwrap();
            assert!(matches!(outcome.completion, HostTaskCompletion::Failed(_)));
        }
    }

    #[test]
    fn native_cli_exit_requires_exact_manifest_and_never_result_before_dispatch() {
        let source_path = std::env::temp_dir().join("arcweft-native-cli-exit-contract.arcw");
        let manifest = standard::native_cli_manifest();
        let call = manifest
            .host_calls()
            .iter()
            .find(|call| call.id() == "cli.exit")
            .unwrap();
        let result = RuntimeCheckedType::Never.semantic_identity_digest();
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [RuntimePlanTypeSeed::new(
                    result,
                    RuntimePlanTypeProjection::Never,
                )],
                [],
            )
            .unwrap();
        let program = RuntimeProgramOwner::Plan(std::sync::Arc::new(builder.finish().unwrap()));
        for (contract, requested_result) in [
            (None, result),
            (
                Some(arcweft_core::step::HostCallContractDigest::from_bytes(
                    [0xa5; 32],
                )),
                result,
            ),
            (
                Some(call.contract_digest()),
                RuntimeCheckedType::Unit.semantic_identity_digest(),
            ),
        ] {
            let mut bridge = NativeTaskBridge::try_new(
                &source_path,
                NativeFileRoots::for_source(&source_path),
                &[],
                NativeTaskBridge::policy_from_manifest(&manifest),
                &[],
            )
            .unwrap();
            let results = bridge.complete_host_calls(
                program.clone(),
                LogicalEpoch(13),
                vec![fixture_host_call(
                    arcweft_core::step::RuntimeHostCallStart {
                        id: arcweft_core::step::RuntimeHostCallId("cli.exit.invalid".to_owned()),
                        producer: arcweft_core::task::HostCallProducerDefinition {
                            contract: arcweft_core::task::NeedProducerContractDigest::from_bytes(
                                [1; 32],
                            ),
                            plan: arcweft_core::task::TaskPlanSemanticDigest::from_bytes([2; 32]),
                            site: arcweft_core::task::NeedProducerSiteDigest::from_bytes([3; 32]),
                        },
                        request: HostTaskRequest::Custom {
                            capability: arcweft_core::task::HostCapabilityId("cli".to_owned()),
                            operation: "exit".to_owned(),
                            manifest_contract: contract,
                            args: vec![RuntimePayload::new(RuntimeValue::Int(
                                arcweft_core::value::RuntimeInt::i32(7),
                            ))],
                            named_args: Vec::new(),
                        },
                        result: requested_result,
                        mode: RuntimeHostCallMode::Immediate,
                        deterministic: true,
                    },
                )],
            );
            assert!(matches!(
                results.as_slice(),
                [RuntimeHostCallResult {
                    outcome: Err(RuntimeHostCallError {
                        kind: RuntimeHostCallErrorKind::Rejected,
                        ..
                    }),
                    ..
                }]
            ));
            assert_eq!(bridge.stats().completed_tasks, 0);
        }
    }

    #[test]
    fn native_cli_args_complete_through_the_checked_host_call_contract() {
        let source_path = std::env::temp_dir().join("arcweft-native-cli-args.arcw");
        let policy = NativeTaskBridge::policy_from_manifest(&standard::native_cli_manifest());
        let mut bridge = NativeTaskBridge::try_new(
            &source_path,
            NativeFileRoots::for_source(&source_path),
            &["chapter.arcw".to_owned(), "--fast".to_owned()],
            policy,
            &[],
        )
        .expect("native cli adapter is registered exactly once");

        let result_type = bridge
            .registry
            .host_call_result_type("cli.args")
            .expect("registered result type");
        let results = bridge.complete_host_calls(
            cli_test_program(result_type),
            LogicalEpoch(13),
            vec![fixture_host_call(
                arcweft_core::step::RuntimeHostCallStart {
                    id: arcweft_core::step::RuntimeHostCallId("cli.args.0".to_owned()),
                    producer: arcweft_core::task::HostCallProducerDefinition {
                        contract: arcweft_core::task::NeedProducerContractDigest::from_bytes(
                            [1; 32],
                        ),
                        plan: arcweft_core::task::TaskPlanSemanticDigest::from_bytes([2; 32]),
                        site: arcweft_core::task::NeedProducerSiteDigest::from_bytes([3; 32]),
                    },
                    request: HostTaskRequest::Custom {
                        capability: arcweft_core::task::HostCapabilityId("cli".to_owned()),
                        operation: "args".to_owned(),
                        manifest_contract: Some(
                            standard::native_cli_manifest().host_calls()[0].contract_digest(),
                        ),
                        args: Vec::new(),
                        named_args: Vec::new(),
                    },
                    result: result_type,
                    mode: RuntimeHostCallMode::Immediate,
                    deterministic: true,
                },
            )],
        );

        assert_eq!(results.len(), 1);
        let RuntimeValue::Seq(values) = results[0]
            .outcome
            .as_ref()
            .expect("cli.args succeeds")
            .value()
        else {
            panic!("cli.args returns a sequence");
        };
        assert_eq!(
            values.clone().into_values(),
            vec![
                RuntimeValue::String("chapter.arcw".to_owned()),
                RuntimeValue::String("--fast".to_owned()),
            ]
        );
    }

    #[test]
    fn native_cli_args_rejects_a_foreign_manifest_contract_before_dispatch() {
        let source_path = std::env::temp_dir().join("arcweft-native-cli-contract.arcw");
        let policy = NativeTaskBridge::policy_from_manifest(&standard::native_cli_manifest());
        let mut bridge = NativeTaskBridge::try_new(
            &source_path,
            NativeFileRoots::for_source(&source_path),
            &[],
            policy,
            &[],
        )
        .expect("native cli adapter is registered exactly once");

        let result_type = bridge
            .registry
            .host_call_result_type("cli.args")
            .expect("registered result type");
        let results = bridge.complete_host_calls(
            cli_test_program(result_type),
            LogicalEpoch(13),
            vec![fixture_host_call(
                arcweft_core::step::RuntimeHostCallStart {
                    id: arcweft_core::step::RuntimeHostCallId("cli.args.0".to_owned()),
                    producer: arcweft_core::task::HostCallProducerDefinition {
                        contract: arcweft_core::task::NeedProducerContractDigest::from_bytes(
                            [1; 32],
                        ),
                        plan: arcweft_core::task::TaskPlanSemanticDigest::from_bytes([2; 32]),
                        site: arcweft_core::task::NeedProducerSiteDigest::from_bytes([3; 32]),
                    },
                    request: HostTaskRequest::Custom {
                        capability: arcweft_core::task::HostCapabilityId("cli".to_owned()),
                        operation: "args".to_owned(),
                        manifest_contract: Some(
                            arcweft_core::step::HostCallContractDigest::from_bytes([0xa5; 32]),
                        ),
                        args: Vec::new(),
                        named_args: Vec::new(),
                    },
                    result: result_type,
                    mode: RuntimeHostCallMode::Immediate,
                    deterministic: true,
                },
            )],
        );

        assert!(matches!(
            results.as_slice(),
            [RuntimeHostCallResult {
                outcome: Err(RuntimeHostCallError {
                    kind: RuntimeHostCallErrorKind::Rejected,
                    ..
                }),
                ..
            }]
        ));
        assert_eq!(bridge.stats().completed_tasks, 0);
    }

    #[test]
    fn native_cli_args_rejects_a_tampered_result_type_before_dispatch() {
        let source_path = std::env::temp_dir().join("arcweft-native-cli-result.arcw");
        let manifest = standard::native_cli_manifest();
        let policy = NativeTaskBridge::policy_from_manifest(&manifest);
        let mut bridge = NativeTaskBridge::try_new(
            &source_path,
            NativeFileRoots::for_source(&source_path),
            &["matching-payload".to_owned()],
            policy,
            &[],
        )
        .expect("native cli adapter is registered exactly once");

        let result_type = bridge
            .registry
            .host_call_result_type("cli.args")
            .expect("registered result type");
        let results = bridge.complete_host_calls(
            cli_test_program(result_type),
            LogicalEpoch(13),
            vec![fixture_host_call(
                arcweft_core::step::RuntimeHostCallStart {
                    id: arcweft_core::step::RuntimeHostCallId("cli.args.0".to_owned()),
                    producer: arcweft_core::task::HostCallProducerDefinition {
                        contract: arcweft_core::task::NeedProducerContractDigest::from_bytes(
                            [1; 32],
                        ),
                        plan: arcweft_core::task::TaskPlanSemanticDigest::from_bytes([2; 32]),
                        site: arcweft_core::task::NeedProducerSiteDigest::from_bytes([3; 32]),
                    },
                    request: HostTaskRequest::Custom {
                        capability: arcweft_core::task::HostCapabilityId("cli".to_owned()),
                        operation: "args".to_owned(),
                        manifest_contract: Some(manifest.host_calls()[0].contract_digest()),
                        args: Vec::new(),
                        named_args: Vec::new(),
                    },
                    result: RuntimeCheckedType::String.semantic_identity_digest(),
                    mode: RuntimeHostCallMode::Immediate,
                    deterministic: true,
                },
            )],
        );

        assert!(matches!(
            results.as_slice(),
            [RuntimeHostCallResult {
                outcome: Err(RuntimeHostCallError {
                    kind: RuntimeHostCallErrorKind::Rejected,
                    ..
                }),
                ..
            }]
        ));
        assert_eq!(bridge.stats().completed_tasks, 0);
        assert_eq!(bridge.stats().failed_tasks, 0);
    }

    #[test]
    fn selected_native_policy_does_not_grant_unselected_host_calls() {
        let empty = NativeTaskBridge::policy_from_manifest(&standard::sans_io_manifest());
        assert!(!empty.contains("path.save"));
        assert!(!empty.contains("cli.args"));
        assert!(!empty.contains("flow_thread.run_child"));
        let file = NativeTaskBridge::policy_from_manifest(&standard::native_file_manifest());
        assert!(file.contains("path.save"));
        assert!(file.contains("fs.read_text"));
        assert!(!file.contains("cli.args"));
    }

    #[test]
    fn native_path_constructor_returns_the_exact_standard_opaque_value() {
        let adapter = NativeFileAdapter {
            bundle: None,
            manifest: standard::native_file_manifest(),
            roots: NativeFileRoots::new("assets", "state"),
        };
        let bound = TaskOutcomeContract::new(RuntimeCheckedType::Opaque {
            owner: RuntimeVirtualPath::exact_owner(),
        })
        .bind_standalone()
        .unwrap();
        for space in ["save", "asset", "temp", "export"] {
            let request = HostTaskRequest::custom_with_named_args(
                "path",
                space,
                [RuntimePayload::from("nested/profile.json")],
                [],
            );
            let result = adapter.complete(&task("path", request), &bound).unwrap();
            let HostTaskCompletion::Ready(value) = result.completion else {
                panic!("path constructor failed");
            };
            let path = RuntimeVirtualPath::try_from(value.value()).unwrap();
            assert_eq!(path.runtime_label(), format!("{space}:nested/profile.json"));
        }
    }

    #[test]
    fn native_file_adapter_completes_manifest_bound_custom_file_calls() {
        let temporary = TempNativeFileRoot::new();
        let assets = temporary.path().join("assets");
        let state = temporary.path().join("state");
        let save = state.join("save");
        fs::create_dir_all(&save).expect("save directory is created");
        fs::write(save.join("profile.txt"), "existing text").expect("text fixture is written");
        fs::write(save.join("profile.bin"), [1_u8, 2, 3]).expect("byte fixture is written");

        let manifest = standard::native_file_manifest();
        let adapter = NativeFileAdapter {
            bundle: None,
            manifest: manifest.clone(),
            roots: NativeFileRoots::new(&assets, &state),
        };
        let path = |relative: &str| {
            RuntimeVirtualPath::new(RuntimeVirtualPathSpace::Save, relative).into_value()
        };
        let string_result = || result_type(RuntimeCheckedType::String);
        let byte_sequence = || {
            RuntimeCheckedType::Sequence(Box::new(RuntimeCheckedType::Unsigned(
                RuntimeUnsignedIntWidth::U8,
            )))
        };

        let (read_text, read_text_bound) = manifest_file_task(
            &manifest,
            "read-text",
            "read_text",
            [("path", path("profile.txt"))],
            string_result(),
        );
        let read_text_outcome = adapter
            .complete(&read_text, &read_text_bound)
            .expect("manifest-bound custom read_text is implemented");
        assert_eq!(
            read_text_outcome.completion,
            HostTaskCompletion::Ready(RuntimePayload::new(RuntimeValue::result_ok(
                RuntimeValue::String("existing text".to_owned())
            )))
        );
        assert_eq!(read_text_outcome.metrics.read_ops, 1);

        let (read_bytes, read_bytes_bound) = manifest_file_task(
            &manifest,
            "read-bytes",
            "read_bytes",
            [("path", path("profile.bin"))],
            result_type(byte_sequence()),
        );
        let read_bytes_outcome = adapter
            .complete(&read_bytes, &read_bytes_bound)
            .expect("manifest-bound custom read_bytes is implemented");
        assert_eq!(
            read_bytes_outcome.completion,
            HostTaskCompletion::Ready(RuntimePayload::new(RuntimeValue::result_ok(
                runtime_sequence_dense_bytes(vec![1, 2, 3])
            )))
        );
        assert_eq!(read_bytes_outcome.metrics.bytes_read, 3);

        let (write_text, write_text_bound) = manifest_file_task(
            &manifest,
            "write-text",
            "write_text",
            [
                ("path", path("nested/output.txt")),
                ("body", RuntimeValue::String("written text".to_owned())),
            ],
            result_type(RuntimeCheckedType::Unit),
        );
        let write_text_outcome = adapter
            .complete(&write_text, &write_text_bound)
            .expect("manifest-bound custom write_text is implemented");
        assert_eq!(
            write_text_outcome.completion,
            HostTaskCompletion::Ready(RuntimePayload::new(RuntimeValue::result_ok(
                RuntimeValue::Unit
            )))
        );
        assert_eq!(
            fs::read_to_string(save.join("nested/output.txt")).expect("text output exists"),
            "written text"
        );

        let (write_bytes, write_bytes_bound) = manifest_file_task(
            &manifest,
            "write-bytes",
            "write_bytes",
            [
                ("path", path("nested/output.bin")),
                ("body", runtime_sequence_dense_u8(vec![4, 5, 6])),
            ],
            result_type(RuntimeCheckedType::Unit),
        );
        let write_bytes_outcome = adapter
            .complete(&write_bytes, &write_bytes_bound)
            .expect("manifest-bound custom write_bytes is implemented");
        assert_eq!(
            write_bytes_outcome.completion,
            HostTaskCompletion::Ready(RuntimePayload::new(RuntimeValue::result_ok(
                RuntimeValue::Unit
            )))
        );
        assert_eq!(
            fs::read(save.join("nested/output.bin")).expect("byte output exists"),
            vec![4, 5, 6]
        );

        for request in [&read_text, &read_bytes] {
            assert!(adapter.can_complete_in_parallel(request.request.as_host().unwrap()));
            assert!(is_io_task(request.request.as_host().unwrap()));
        }
        assert!(!adapter.can_complete_in_parallel(write_text.request.as_host().unwrap()));
        assert!(!adapter.can_complete_in_parallel(write_bytes.request.as_host().unwrap()));
    }

    #[test]
    fn native_file_custom_calls_reject_wrong_contract_and_argument_shape() {
        let temporary = TempNativeFileRoot::new();
        let manifest = standard::native_file_manifest();
        let adapter = NativeFileAdapter {
            bundle: None,
            manifest: manifest.clone(),
            roots: NativeFileRoots::new(temporary.path().join("assets"), temporary.path()),
        };
        let request_path =
            RuntimeVirtualPath::new(RuntimeVirtualPathSpace::Save, "profile.txt").into_value();
        let (request, bound) = manifest_file_task(
            &manifest,
            "wrong-contract",
            "read_text",
            [("path", request_path.clone())],
            result_type(RuntimeCheckedType::String),
        );
        let mut wrong_contract = request.clone();
        let HostTaskRequest::Custom {
            manifest_contract, ..
        } = wrong_contract.request.as_host_mut().unwrap()
        else {
            panic!("fixture request is custom");
        };
        *manifest_contract =
            Some(arcweft_adapter_context::manifest::HostCallContractDigest::from_bytes([0xff; 32]));
        assert!(matches!(
            adapter.complete(&wrong_contract, &bound).map(|outcome| outcome.completion),
            Some(HostTaskCompletion::Failed(message))
                if message.contains("exact native file manifest contract")
        ));

        let (wrong_arguments, wrong_arguments_bound) = manifest_file_task(
            &manifest,
            "wrong-arguments",
            "read_text",
            [("unexpected", request_path)],
            result_type(RuntimeCheckedType::String),
        );
        assert!(matches!(
            adapter
                .complete(&wrong_arguments, &wrong_arguments_bound)
                .map(|outcome| outcome.completion),
            Some(HostTaskCompletion::Failed(message))
                if message.contains("unknown argument `unexpected`")
        ));

        let (missing_arguments, missing_arguments_bound) = manifest_file_task(
            &manifest,
            "missing-arguments",
            "read_text",
            [],
            result_type(RuntimeCheckedType::String),
        );
        assert!(matches!(
            adapter
                .complete(&missing_arguments, &missing_arguments_bound)
                .map(|outcome| outcome.completion),
            Some(HostTaskCompletion::Failed(message))
                if message.contains("manifest requires 1")
        ));
    }

    #[test]
    fn native_file_reader_bounds_growth_and_probes_at_most_one_extra_byte() {
        let maximum = 16_385;
        let bytes: Vec<u8> = (0..65_536).map(|index| (index % 251) as u8).collect();
        let mut oversized = io::Cursor::new(&bytes);
        assert!(
            matches!(read_file_body(&mut oversized, maximum), Err(NativeFileReadError::BodyLimit { limit }) if limit == maximum)
        );
        assert_eq!(oversized.position(), (maximum + 1) as u64);

        let mut exact = io::Cursor::new(&bytes[..maximum]);
        assert_eq!(
            read_file_body(&mut exact, maximum).unwrap(),
            bytes[..maximum]
        );
        assert_eq!(exact.position(), maximum as u64);
        assert!(read_file_body(io::empty(), 0).unwrap().is_empty());
        assert!(matches!(
            read_file_body(&bytes[..1], 0),
            Err(NativeFileReadError::BodyLimit { limit: 0 })
        ));
    }

    #[test]
    fn manifest_file_read_rejects_a_body_over_the_bound_text_limit() {
        let temporary = TempNativeFileRoot::new();
        let manifest = standard::native_file_manifest();
        let adapter = NativeFileAdapter {
            bundle: None,
            manifest: manifest.clone(),
            roots: NativeFileRoots::new(temporary.path().join("assets"), temporary.path()),
        };
        let save = temporary.path().join("save");
        fs::create_dir(&save).unwrap();
        let file = fs::File::create(save.join("boundary.txt")).unwrap();
        let path =
            RuntimeVirtualPath::new(RuntimeVirtualPathSpace::Save, "boundary.txt").into_value();
        let (task, bound) = manifest_file_task(
            &manifest,
            "bounded",
            "read_text",
            [("path", path)],
            result_type(RuntimeCheckedType::String),
        );
        let limit = bound.schema_limits().max_string_bytes;
        file.set_len(limit + 1).unwrap();
        let oversized = adapter.complete(&task, &bound).unwrap();
        assert!(
            matches!(oversized.completion, HostTaskCompletion::Failed(message) if message.contains(&format!("{limit}-byte body limit")))
        );
        assert_eq!(oversized.metrics.read_ops, 0);

        file.set_len(limit).unwrap();
        drop(file);
        let exact = adapter.complete(&task, &bound).unwrap();
        assert!(matches!(exact.completion, HostTaskCompletion::Ready(_)));
        assert_eq!(exact.metrics.bytes_read as u64, limit);
    }

    #[test]
    fn native_file_write_checks_the_success_type_before_touching_disk() {
        let temporary = TempNativeFileRoot::new();
        let manifest = standard::native_file_manifest();
        let adapter = NativeFileAdapter {
            bundle: None,
            manifest: manifest.clone(),
            roots: NativeFileRoots::new(temporary.path().join("assets"), temporary.path()),
        };
        let save = temporary.path().join("save");
        fs::create_dir_all(&save).expect("save directory is created");
        let original = save.join("profile.txt");
        fs::write(&original, "original").expect("fixture is written");
        let path = RuntimeVirtualPath::new(RuntimeVirtualPathSpace::Save, "profile.txt");
        let (manifest_write, manifest_bound) = manifest_file_task(
            &manifest,
            "wrong-result",
            "write_text",
            [
                ("path", path.into_value()),
                ("body", RuntimeValue::String("changed".to_owned())),
            ],
            result_type(RuntimeCheckedType::String),
        );
        let direct_write = task(
            "wrong-result-bytes",
            HostTaskRequest::FileWriteBytes(arcweft_core::task::FileWriteBytesRequest {
                path: "save:nested/new.bin".to_owned(),
                bytes: vec![1, 2],
            }),
        );
        let direct_bound = direct_write.outcome.bind_standalone().unwrap();
        for (request, bound) in [
            (&manifest_write, &manifest_bound),
            (&direct_write, &direct_bound),
        ] {
            let outcome = adapter
                .complete(request, bound)
                .expect("write is recognized");
            assert!(matches!(outcome.completion, HostTaskCompletion::Failed(_)));
            assert_eq!(outcome.metrics.write_ops, 0);
        }
        assert_eq!(
            fs::read_to_string(&original).expect("original remains"),
            "original"
        );
        assert!(!save.join("nested").exists());
    }

    #[test]
    fn native_cli_output_checks_the_success_type_before_writing() {
        let invalid = TaskOutcomeContract::new(RuntimeCheckedType::String)
            .bind_standalone()
            .unwrap();
        let valid = TaskOutcomeContract::new(RuntimeCheckedType::Unit)
            .bind_standalone()
            .unwrap();
        let mut bytes = Vec::new();
        assert!(matches!(
            NativeCliAdapter::write_output(&mut bytes, "rejected", &invalid),
            HostTaskCompletion::Failed(_)
        ));
        assert!(bytes.is_empty());
        assert_eq!(
            NativeCliAdapter::write_output(&mut bytes, "accepted", &valid),
            HostTaskCompletion::Ready(RuntimePayload::new(RuntimeValue::Unit))
        );
        assert_eq!(bytes, b"accepted");
    }

    #[test]
    fn native_file_roots_separate_read_only_assets_from_mutable_state() {
        let roots = NativeFileRoots::new("project/assets", "project/.arcweft");

        assert_eq!(
            virtual_path(&roots, "asset:bg/room.png", NativeFileAccess::Read).unwrap(),
            Path::new("project/assets/bg/room.png")
        );
        assert_eq!(
            virtual_path(&roots, "save:slot/one.json", NativeFileAccess::Write).unwrap(),
            Path::new("project/.arcweft/save/slot/one.json")
        );
        assert_eq!(
            virtual_path(&roots, "asset:bg/room.png", NativeFileAccess::Write).unwrap_err(),
            "asset virtual path space is read-only"
        );
    }

    fn task(_id: &str, request: HostTaskRequest) -> TaskSpec {
        fixture_spec(
            request,
            TaskClass::Cpu,
            TaskPriority(0),
            CancelScopeId("test".to_owned()),
            TaskPolicy::JoinSameKey,
            TaskOutcomeContract::new(RuntimeCheckedType::Result {
                ok: Box::new(RuntimeCheckedType::String),
                error: Box::new(RuntimeCheckedType::String),
            }),
        )
    }

    fn result_type(ok: RuntimeCheckedType) -> RuntimeCheckedType {
        RuntimeCheckedType::Result {
            ok: Box::new(ok),
            error: Box::new(RuntimeCheckedType::String),
        }
    }

    fn manifest_file_task(
        manifest: &AdapterManifest,
        _id: &str,
        operation: &str,
        named_arguments: impl IntoIterator<Item = (&'static str, RuntimeValue)>,
        result_type: RuntimeCheckedType,
    ) -> (TaskSpec, BoundTaskOutcome) {
        let host_call_id = format!("fs.{operation}");
        let contract = manifest
            .host_calls()
            .iter()
            .find(|call| call.id() == host_call_id)
            .expect("file host call is in the selected manifest")
            .contract_digest();
        let outcome = TaskOutcomeContract::new(result_type);
        let bound = outcome
            .clone()
            .bind_standalone()
            .expect("standalone test outcome binds");
        let request = HostTaskRequest::custom_with_named_args_and_manifest_contract(
            "fs",
            operation,
            [],
            named_arguments
                .into_iter()
                .map(|(name, value)| (name.to_owned(), RuntimePayload::new(value))),
            contract,
        );
        let task = fixture_spec(
            request,
            TaskClass::Io,
            TaskPriority(0),
            CancelScopeId("native-file-test".to_owned()),
            TaskPolicy::AlwaysStart,
            outcome,
        );
        (task, bound)
    }

    fn standalone_test_program() -> RuntimeProgramOwner {
        RuntimeProgramOwner::Plan(std::sync::Arc::new(
            RuntimePlanBuilder::new().finish().expect("empty program"),
        ))
    }

    fn cli_test_program(result: RuntimeSemanticTypeId) -> RuntimeProgramOwner {
        let item = RuntimeCheckedType::String.semantic_identity_digest();
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [
                    RuntimePlanTypeSeed::new(item, RuntimePlanTypeProjection::String),
                    RuntimePlanTypeSeed::new(
                        result,
                        RuntimePlanTypeProjection::Sequence {
                            kind: RuntimePlanSequenceKind::Vec,
                            item,
                        },
                    ),
                ],
                [],
            )
            .expect("CLI result graph");
        RuntimeProgramOwner::Plan(std::sync::Arc::new(builder.finish().expect("CLI program")))
    }
    #[test]
    fn native_system_info_adapter_completes_all_typed_and_manifest_selected_requests() {
        use arcweft_core::pattern::{RuntimeOpaqueTypeOwner, RuntimeOpaqueTypeProducerId};
        use arcweft_host_adapter::HostSystemInfo;

        let adapter = SystemInfoAdapter::new(HostSystemInfo {
            physical_cores: 4,
            logical_threads: 8,
            available_parallelism: 6,
        });
        let [declaration] = adapter.manifest().nominal_declarations() else {
            panic!("the SystemInfo manifest has one exact SystemError declaration");
        };
        let outcome = TaskOutcomeContract::new(RuntimeCheckedType::Result {
            ok: Box::new(RuntimeCheckedType::String),
            error: Box::new(RuntimeCheckedType::Opaque {
                owner: RuntimeOpaqueTypeOwner::exact(
                    RuntimeOpaqueTypeProducerId::try_new(declaration.opaque_producer().as_str())
                        .unwrap(),
                    RuntimeSemanticTypeId::from_bytes([0x50; 32]),
                ),
            }),
        });
        let bound = outcome.bind_standalone().unwrap();
        for (kind, expected) in [
            (SystemInfoKind::CoreCount, "4"),
            (SystemInfoKind::ThreadCount, "8"),
            (SystemInfoKind::AvailableParallelism, "6"),
        ] {
            let typed = HostTaskRequest::SystemInfo(SystemInfoRequest { kind });
            let identity = typed.host_call_id();
            let contract = adapter
                .manifest()
                .host_calls()
                .iter()
                .find(|call| call.id() == identity)
                .expect("the exact typed SystemInfo operation is registered")
                .contract_digest();
            let selected = HostTaskRequest::custom_with_named_args_and_manifest_contract(
                "system",
                kind.as_str(),
                [],
                [],
                contract,
            );
            for request in [typed, selected] {
                assert_eq!(SystemInfoAdapter::request_kind(&request), Some(kind));
                assert!(is_parallel_host_work(&request));
                assert!(adapter.can_complete_in_parallel(&request));
                let task = fixture_spec(
                    request,
                    TaskClass::Background,
                    TaskPriority(0),
                    CancelScopeId("system-info-projection-test".to_owned()),
                    TaskPolicy::AlwaysStart,
                    outcome.clone(),
                );
                let result = adapter
                    .complete(&task, &bound)
                    .expect("registered request completes");
                assert_eq!(
                    result.completion,
                    HostTaskCompletion::Ready(RuntimePayload::new(RuntimeValue::result_ok(
                        RuntimeValue::String(expected.to_owned())
                    )))
                );
                assert_eq!(result.metrics.system_info_ops, 1);
                assert_eq!(result.metrics.read_ops, 0);
                assert_eq!(result.metrics.write_ops, 0);
            }
        }
    }

    #[test]
    fn native_system_info_projection_rejects_foreign_or_malformed_requests() {
        use arcweft_host_adapter::HostSystemInfo;

        let adapter = SystemInfoAdapter::new(HostSystemInfo {
            physical_cores: 4,
            logical_threads: 8,
            available_parallelism: 6,
        });
        let bound = TaskOutcomeContract::new(RuntimeCheckedType::String)
            .bind_standalone()
            .unwrap();
        for request in [
            HostTaskRequest::custom("other", SystemInfoKind::CoreCount.as_str(), []),
            HostTaskRequest::custom("system", "unknown", []),
            HostTaskRequest::custom("system", SystemInfoKind::CoreCount.as_str(), []),
            HostTaskRequest::custom(
                "system",
                SystemInfoKind::CoreCount.as_str(),
                [RuntimePayload::from("unexpected")],
            ),
            HostTaskRequest::custom_with_named_args(
                "system",
                SystemInfoKind::CoreCount.as_str(),
                [],
                [("unexpected".to_owned(), RuntimePayload::from("value"))],
            ),
        ] {
            assert_eq!(SystemInfoAdapter::request_kind(&request), None);
            assert!(!is_parallel_host_work(&request));
            assert!(!adapter.can_complete_in_parallel(&request));
            assert!(
                adapter
                    .complete(&task("invalid-system", request), &bound)
                    .is_none()
            );
        }
    }

    fn fixture_spec(
        request: HostTaskRequest,
        class: TaskClass,
        priority: TaskPriority,
        cancel_scope: CancelScopeId,
        policy: TaskPolicy,
        outcome: TaskOutcomeContract,
    ) -> TaskSpec {
        let values = match &request {
            HostTaskRequest::Custom {
                args, named_args, ..
            } => args
                .iter()
                .map(|arg| arg.value())
                .chain(named_args.iter().map(|arg| arg.value.value()))
                .map(|value| {
                    assert!(
                        value.ownership().permits_copy(),
                        "this host fixture has Copy arguments"
                    );
                    value.clone()
                })
                .collect(),
            HostTaskRequest::SystemInfo(_) => Vec::new(),
            HostTaskRequest::FileWriteBytes(request) => vec![
                RuntimeValue::String(request.path.clone()),
                runtime_sequence_dense_bytes(request.bytes.clone()),
            ],
            _ => panic!("fixture request requires an explicit typed argument inventory"),
        };
        fixture_spec_with_arguments(
            request,
            class,
            priority,
            cancel_scope,
            policy,
            outcome,
            values,
        )
    }

    fn fixture_spec_with_arguments(
        request: HostTaskRequest,
        class: TaskClass,
        priority: TaskPriority,
        cancel_scope: CancelScopeId,
        policy: TaskPolicy,
        outcome: TaskOutcomeContract,
        values: Vec<RuntimeValue>,
    ) -> TaskSpec {
        use arcweft_core::task::{
            NeedProducerContractDigest, NeedProducerFamily, NeedProducerInstance,
            NeedProducerSiteDigest, NeedProducerSpec, RuntimeTypeSemanticDigest,
            TaskPlanSemanticDigest,
        };
        let producer = NeedProducerSpec::new(
            NeedProducerFamily::HostAdapterTask,
            NeedProducerContractDigest::from_bytes([1; 32]),
            TaskPlanSemanticDigest::from_bytes([2; 32]),
            NeedProducerSiteDigest::from_bytes([3; 32]),
            arcweft_core::task::TaskHandleType::Need {
                payload: RuntimeTypeSemanticDigest::from_bytes(
                    *outcome.payload_semantic_identity().as_bytes(),
                ),
            },
            RuntimeValue::Tuple(values).try_digest(1024 * 1024).unwrap(),
        );
        TaskSpec {
            generation: GenerationId::new(0),
            producer: NeedProducerInstance::try_from(&producer).unwrap(),
            class,
            priority,
            cancel_scope,
            policy,
            outcome,
            debug_label: request.host_call_id(),
            request: (request).into(),
        }
    }
    fn admit_fixture_task(spec: TaskSpec) -> TaskSubmission {
        let mut journal = arcweft_core::task::TaskAdmissionJournal::default();
        let handle = journal.ensure_task(spec).unwrap();
        journal.submission(handle).unwrap()
    }
    fn fixture_correlation(
        spec: &TaskSpec,
        generation: GenerationId,
    ) -> arcweft_core::task::TaskCorrelation {
        let mut spec = spec.clone();
        spec.generation = generation;
        admit_fixture_task(spec).handle().correlation
    }
    fn fixture_host_call(
        start: arcweft_core::step::RuntimeHostCallStart,
    ) -> RuntimeHostCallRequest {
        let mut executor = arcweft_core::executor::ArcweftRuntimeExecutor::from_runtime_plan(
            RuntimePlanBuilder::new().finish().unwrap(),
            arcweft_core::executor::ArcweftExecutionTier::RuntimePlanVm,
        )
        .unwrap();
        executor.admit_host_call(start).unwrap()
    }
}
