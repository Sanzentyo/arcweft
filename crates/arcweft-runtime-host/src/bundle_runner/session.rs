use super::{
    BundleRunnerError, BundleRunnerOptions, BundleRunnerPhase, BundleRunnerReport,
    BundleRunnerStepMode, BundleRunnerStepSummary, MaterializedBundleWorkspace,
    RuntimeExecutorInstance, bundle_host_policy, bundle_runner_runtime_program,
    run_bundle_runner_phase, step_options, validate_bundle_image_assets, validate_bundle_kind,
};
use crate::bundle_asset::BundleAssetAdapter;
use crate::native_task::{
    NativeFileRoots, NativeTaskBridge, native_cli_platform_registry_builder,
    register_native_bundle_adapters,
};
use arcweft_bundle::{ArcweftBundle, BundleArtifact};
use arcweft_core::{
    engine::{FlowFiberStatus, FlowStatusLabelStyle},
    step::RuntimeHostCallResult,
    step::RuntimeStepInput,
    task::RuntimeTaskIngress,
};
use arcweft_host_adapter::{HostAdapterError, HostAdapterRegistryBuilder};
use arcweft_interaction_model::audio::{AudioCommandEnvelope, AudioEvent};
use std::{path::Path, sync::Arc, time::Instant};

/// One incremental bundle-runtime step executed by an embedding event loop.
#[derive(Clone, Debug)]
pub struct BundleRunnerSessionStep {
    pub summary: BundleRunnerStepSummary,
    pub audio_commands: Vec<AudioCommandEnvelope>,
    pub finished: bool,
}

/// Stateful bundle runner for hosts that must keep their View event loop alive.
///
/// Unlike `run_bundle_with_native_adapters`, this type executes at most one
/// runtime step per call. `pump_main_thread` may also be called independently
/// while presentation is paused for user input. This is the boundary required
/// by native window-system APIs whose handles and mutations belong to the
/// event-loop thread.
pub struct BundleRunnerSession {
    _workspace: MaterializedBundleWorkspace,
    source: String,
    bytecode_instructions: usize,
    adapter_manifests: usize,
    phases: Vec<BundleRunnerPhase>,
    executor: RuntimeExecutorInstance,
    host: NativeTaskBridge,
    bundle_asset_context: arcweft_core::value::RuntimeBundleAssetContext,
    task_events: Vec<RuntimeTaskIngress>,
    host_call_results: Vec<RuntimeHostCallResult>,
    audio_events: Vec<AudioEvent>,
    mode: BundleRunnerStepMode,
    max_ops: usize,
    max_steps: usize,
    steps: Vec<BundleRunnerStepSummary>,
    run_started: Instant,
    finished: bool,
}

impl BundleRunnerSession {
    /// Creates a stateful bundle runner and lets the embedding host install
    /// adapters that capture event-loop-owned state.
    ///
    /// The installer is consumed synchronously. Captured handles therefore do
    /// not escape into a second setup phase, and the resulting registry remains
    /// the sole owner of the installed adapter set for the session lifetime.
    pub fn with_adapter_installer<F>(
        bundle: &ArcweftBundle,
        options: &BundleRunnerOptions,
        install: F,
    ) -> Result<Self, BundleRunnerError>
    where
        F: FnOnce(
            &Path,
            HostAdapterRegistryBuilder,
        ) -> Result<HostAdapterRegistryBuilder, HostAdapterError>,
    {
        let mut phases = Vec::new();
        run_bundle_runner_phase(&mut phases, "validate_bundle_kind", || {
            validate_bundle_kind(bundle)
        })?;
        run_bundle_runner_phase(&mut phases, "validate_image_assets", || {
            validate_bundle_image_assets(bundle)
        })?;
        let workspace = run_bundle_runner_phase(&mut phases, "materialize_bundle", || {
            MaterializedBundleWorkspace::create(bundle)
        })?;
        let program = run_bundle_runner_phase(&mut phases, "runtime_decode", || {
            bundle_runner_runtime_program(bundle, options)
        })?;
        let artifact = BundleArtifact::from_logical(Arc::new(bundle.clone()))
            .map_err(BundleRunnerError::LogicalArtifactIdentity)?;
        let active_locale = options
            .active_locale
            .as_ref()
            .unwrap_or(bundle.manifest.locale.default_locale())
            .clone();
        let executor = RuntimeExecutorInstance::from_awbc_product(program, active_locale)?;
        let bundle_asset_context =
            super::bundle_asset_context(executor.generation(), artifact.artifact_identity())?;

        let policy = bundle_host_policy(bundle);
        let run_started = Instant::now();
        let builder =
            native_cli_platform_registry_builder(&[]).map_err(BundleRunnerError::NativeAdapter)?;
        let asset_adapter = BundleAssetAdapter::try_new(bundle_asset_context, artifact)
            .map_err(BundleRunnerError::BundleAssetAdapter)?;
        let builder = register_native_bundle_adapters(
            builder,
            NativeFileRoots::for_bundle_workspace(workspace.source_path()),
            asset_adapter,
        )
        .map_err(BundleRunnerError::NativeAdapter)?;
        let registry = install(workspace.source_path(), builder)
            .map(HostAdapterRegistryBuilder::build)
            .map_err(BundleRunnerError::NativeAdapter)?;
        let host = NativeTaskBridge::try_with_registry(policy, registry)
            .map_err(BundleRunnerError::NativeAdapter)?;

        Ok(Self {
            _workspace: workspace,
            source: bundle.source_display_name().to_owned(),
            bytecode_instructions: bundle.runtime_summary().bytecode_instructions,
            adapter_manifests: bundle.adapter_manifests.len(),
            phases,
            executor,
            host,
            bundle_asset_context,
            task_events: Vec::new(),
            host_call_results: Vec::new(),
            audio_events: Vec::new(),
            mode: options.mode,
            max_ops: options.max_ops,
            max_steps: options.steps,
            steps: Vec::new(),
            run_started,
            finished: options.steps == 0,
        })
    }

    /// Runs queued `HostMainThread` adapter work and records deterministic task
    /// completion events without advancing the Arcweft runtime.
    pub fn pump_main_thread(&mut self) -> Result<usize, BundleRunnerError> {
        self.host
            .pump_main_thread()
            .map_err(BundleRunnerError::NativeAdapter)?;
        let completions = self.host.poll_completions()?;
        let completion_count = completions.len();
        self.task_events
            .extend(completions.into_iter().map(RuntimeTaskIngress::from));
        let host_call_results = self.host.take_host_call_results();
        let host_call_completion_count = host_call_results.len();
        self.host_call_results.extend(host_call_results);
        Ok(completion_count.saturating_add(host_call_completion_count))
    }

    /// Executes at most one Arcweft runtime step.
    pub fn step(&mut self) -> Result<Option<BundleRunnerSessionStep>, BundleRunnerError> {
        if self.finished {
            return Ok(None);
        }

        self.pump_main_thread()?;
        let index = self.steps.len();
        let result = self.executor.step(
            RuntimeStepInput {
                task_events: std::mem::take(&mut self.task_events),
                host_call_results: std::mem::take(&mut self.host_call_results),
                audio_events: std::mem::take(&mut self.audio_events),
                ..RuntimeStepInput::default()
            },
            step_options(self.mode, self.max_ops),
        );
        let mut result = result;
        let mut program_completions =
            std::mem::take(&mut result.output.requests.program_task_completions);
        let (summary, task_requests, host_call_requests, audio_commands) =
            BundleRunnerStepSummary::from_result(index, result);
        let runtime_finished = matches!(
            self.executor.fiber().frame.status,
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
        );
        self.task_events.extend(
            self.host
                .complete_tasks_with_generation_and_bundle_asset_context(
                    self.executor.program_owner(),
                    self.executor.generation(),
                    super::logical_epoch(index)?,
                    task_requests,
                    Some(self.bundle_asset_context),
                )?
                .into_iter()
                .map(RuntimeTaskIngress::from),
        );
        self.host_call_results.extend(self.host.complete_host_calls(
            self.executor.program_owner(),
            super::logical_epoch(index)?,
            host_call_requests,
        ));

        self.task_events
            .extend(self.host.complete_program_tasks(&mut program_completions)?);

        self.steps.push(summary.clone());
        self.finished = runtime_finished || self.steps.len() >= self.max_steps;
        Ok(Some(BundleRunnerSessionStep {
            summary,
            audio_commands,
            finished: self.finished,
        }))
    }

    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn push_audio_events(&mut self, events: impl IntoIterator<Item = AudioEvent>) {
        self.audio_events.extend(events);
    }

    pub fn steps(&self) -> &[BundleRunnerStepSummary] {
        &self.steps
    }

    pub fn final_status(&self) -> String {
        self.executor
            .fiber()
            .frame
            .status
            .status_label(FlowStatusLabelStyle::Runtime)
    }

    pub fn into_report(mut self) -> BundleRunnerReport {
        self.phases.push(BundleRunnerPhase {
            name: "run",
            elapsed_ns: self.run_started.elapsed().as_nanos(),
        });
        let status = &self.executor.fiber().frame.status;
        BundleRunnerReport {
            source: self.source,
            bytecode_instructions: self.bytecode_instructions,
            adapter_manifests: self.adapter_manifests,
            phases: self.phases,
            executor_stats: self.executor.executor_stats(),
            native_io: self.host.stats(),
            steps: self.steps,
            outcome: status.outcome(),
            return_value: status.returned().map(str::to_owned),
            final_status: status.status_label(FlowStatusLabelStyle::Runtime),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_session_step_registers_requests_before_publishing_body_retirement() {
        let (bundle, executor) = super::super::tests::terminal_thread_fixture();
        let mut session = BundleRunnerSession::with_adapter_installer(
            &bundle,
            &BundleRunnerOptions {
                steps: 1,
                mode: BundleRunnerStepMode::Drain,
                max_ops: 64,
                ..BundleRunnerOptions::default()
            },
            |_path, builder| Ok(builder),
        )
        .unwrap();
        // Both admitted tiers share this runner. Use the actual Native source
        // so its private Core retirement report is emitted in the final step.
        session.executor = executor;
        let step = session.step().unwrap().expect("one terminal step");
        assert!(step.finished);
        assert_eq!(step.summary.task_requests, 1);
        assert!(step.summary.executed_ops <= 64);
        assert!(session.step().unwrap().is_none());
        let report = session.into_report();
        assert_eq!(report.steps.len(), 1);
        assert_eq!(
            report.outcome,
            arcweft_core::engine::FlowRunOutcome::Completed
        );
        assert_eq!(report.return_value.as_deref(), Some("done"));
        assert_eq!(report.native_io.scheduler.submitted, 1);
        assert_eq!(report.native_io.completed_tasks, 1);
        assert_eq!(report.native_io.program_task_terminals, 1);
        assert_eq!(report.native_io.completed_host_calls, 0);
    }
}
