use super::executor::RuntimeExecutorInstance;
use super::options::{CliRuntimeExecutorTier, CliRuntimeStepMode, RuntimeRunOptions};
use super::parse::step_options;
use crate::output::RuntimeStepRunSummary;
use arcweft_bundle::BundleArtifact;
use arcweft_compiler::runtime_diagnostics::ExecutionDiagnosticContext;
use arcweft_core::engine::FlowFiberStatus;
use arcweft_core::plan::{EntryRuntimeId, RuntimeFlowInvocation, RuntimePlan};
use arcweft_core::step::RuntimeStepInput;
use arcweft_core::task::LogicalEpoch;
use arcweft_host_adapter::HostCallPolicy;
use arcweft_profile::{Phase, Recorder, measure};
use arcweft_runtime_accelerator::RuntimePureAcceleratorConfig;
use arcweft_runtime_host::native_task::standard_cli_registry_builder;
use arcweft_runtime_host::{
    BundleAssetAdapter, NativeAdapterRegistrar, NativeFileRoots, NativeTaskBridge, NativeTaskStats,
    RuntimeExecutorStats,
};
use std::path::Path;
use std::process::ExitCode;
use thiserror::Error;

mod session;
pub(in crate::app) use session::NativeSessionFiles;

pub(in crate::app) fn run_runtime_steps(
    plan: RuntimePlan,
    entry: &EntryRuntimeId,
    host_config: NativeRunHost<'_>,
    config: RuntimeStepRunConfig<'_>,
    execution_diagnostics: &ExecutionDiagnosticContext,
) -> Result<RuntimeRunTrace, ExitCode> {
    let mut executor = RuntimeExecutorInstance::new(
        plan,
        entry,
        config.executor,
        config.pure_config,
        host_config
            .bundle_assets
            .map(|assets| assets.product.clone()),
    )
    .map_err(|error| {
        eprintln!(
            "error: failed to start entry `{}`: {error}",
            entry.public_label()
        );
        ExitCode::FAILURE
    })?;
    run_runtime_steps_with_files(
        &mut executor,
        host_config,
        config.steps,
        config.mode,
        config.max_ops,
        config.session,
        execution_diagnostics,
    )
}

pub(in crate::app) fn run_runtime_flow_steps(
    invocation: RuntimeFlowInvocation,
    host_config: NativeRunHost<'_>,
    config: RuntimeStepRunConfig<'_>,
    execution_diagnostics: &ExecutionDiagnosticContext,
) -> Result<RuntimeRunTrace, ExitCode> {
    let mut executor = RuntimeExecutorInstance::from_flow_invocation(
        invocation,
        config.executor,
        config.pure_config,
        host_config
            .bundle_assets
            .map(|assets| assets.product.clone()),
    )
    .map_err(|error| {
        eprintln!("error: failed to start explicit Flow invocation: {error}");
        ExitCode::FAILURE
    })?;
    run_runtime_steps_with_files(
        &mut executor,
        host_config,
        config.steps,
        config.mode,
        config.max_ops,
        config.session,
        execution_diagnostics,
    )
}

pub(in crate::app) fn run_runtime_steps_with_executor(
    executor: &mut RuntimeExecutorInstance,
    host_config: NativeRunHost<'_>,
    steps: usize,
    mode: CliRuntimeStepMode,
    max_ops: usize,
    execution_diagnostics: &ExecutionDiagnosticContext,
) -> Result<RuntimeRunTrace, ExitCode> {
    run_runtime_steps_with_files(
        executor,
        host_config,
        steps,
        mode,
        max_ops,
        NativeSessionFiles::default(),
        execution_diagnostics,
    )
}

pub(in crate::app) fn run_profiled_runtime_steps(
    executor: &mut RuntimeExecutorInstance,
    host_config: NativeRunHost<'_>,
    steps: usize,
    mode: CliRuntimeStepMode,
    max_ops: usize,
    execution_diagnostics: &ExecutionDiagnosticContext,
    session: NativeSessionFiles<'_>,
    profile: Option<&mut Recorder<'_>>,
) -> Result<RuntimeRunTrace, ExitCode> {
    try_run_runtime_steps_with_executor(
        executor,
        host_config,
        steps,
        mode,
        max_ops,
        session,
        execution_diagnostics,
        profile,
    )
    .map_err(|error| {
        eprintln!("error: {error}");
        ExitCode::FAILURE
    })
}

fn run_runtime_steps_with_files(
    executor: &mut RuntimeExecutorInstance,
    host_config: NativeRunHost<'_>,
    steps: usize,
    mode: CliRuntimeStepMode,
    max_ops: usize,
    session: NativeSessionFiles<'_>,
    execution_diagnostics: &ExecutionDiagnosticContext,
) -> Result<RuntimeRunTrace, ExitCode> {
    try_run_runtime_steps_with_executor(
        executor,
        host_config,
        steps,
        mode,
        max_ops,
        session,
        execution_diagnostics,
        None,
    )
    .map_err(|error| {
        eprintln!("error: {error}");
        ExitCode::FAILURE
    })
}

fn try_run_runtime_steps_with_executor(
    executor: &mut RuntimeExecutorInstance,
    host_config: NativeRunHost<'_>,
    steps: usize,
    mode: CliRuntimeStepMode,
    max_ops: usize,
    session: NativeSessionFiles<'_>,
    execution_diagnostics: &ExecutionDiagnosticContext,
    mut profile: Option<&mut Recorder<'_>>,
) -> Result<RuntimeRunTrace, RuntimeStepRunError> {
    if let Some(assets) = host_config.bundle_assets {
        executor.bind_bundle_external_calls(assets.artifact.bundle())?;
    }
    let assets = host_config
        .source
        .and(host_config.bundle_assets)
        .map(|assets| BundleAssetAdapter::try_new(assets.context, assets.artifact.clone()))
        .transpose()?;
    let mut host = host_config
        .source
        .map(|source| build_native_task_bridge_with_assets(source, host_config, assets.clone()))
        .transpose()?;
    let asset_context = host_config.bundle_assets.map(|assets| assets.context);
    let restore_profile = session.load.and(profile.as_deref_mut());
    let mut next_step_index = measure(restore_profile, Phase::SessionRestore, || {
        session.restore(executor, host.as_mut(), asset_context, assets)
    })?;
    let mut task_events = Vec::new();
    let mut host_call_results = Vec::new();
    let mut summaries = Vec::new();
    let mut final_status = if steps == 0 && session.load.is_some() {
        executor.source_executor().fiber_status()
    } else {
        FlowFiberStatus::Running
    };
    for step_number in 1..=steps {
        let ingress_start = profile.as_deref().map(Recorder::now_millis);
        let step_index = usize::try_from(next_step_index)
            .map_err(|_| RuntimeStepRunError::LogicalEpochOverflow)?;
        let epoch = LogicalEpoch(next_step_index);
        next_step_index = next_step_index
            .checked_add(1)
            .ok_or(RuntimeStepRunError::LogicalEpochOverflow)?;
        if let Some(host) = host.as_mut() {
            host.pump_main_thread()?;
            task_events.extend(
                host.poll_completions()?
                    .into_iter()
                    .map(arcweft_core::task::RuntimeTaskIngress::from),
            );
            host_call_results.extend(host.take_host_call_results());
        }
        if let Some((profile, start)) = profile.as_deref_mut().zip(ingress_start) {
            profile.record_since(Phase::HostIngress, start);
        }
        let completions = task_events.len().saturating_add(host_call_results.len());
        let result = measure(profile.as_deref_mut(), Phase::RuntimeExecution, || {
            executor.step(
                RuntimeStepInput {
                    task_events: std::mem::take(&mut task_events),
                    host_call_results: std::mem::take(&mut host_call_results),
                    ..RuntimeStepInput::default()
                },
                step_options(mode, max_ops),
            )
        });
        if let Some(profile) = profile.as_deref_mut() {
            let requests = result
                .output
                .requests
                .tasks
                .len()
                .saturating_add(result.output.requests.host_calls.len());
            profile.record_runtime(arcweft_core::step::profiling::runtime_sample(
                &result.stats,
                result.stop_reason,
                &result.fiber_status,
                requests,
                completions,
            ));
        }
        let mut result = result;
        let mut program_completions =
            std::mem::take(&mut result.output.requests.program_task_completions);
        let (summary, task_requests, host_call_requests, step_status) =
            RuntimeStepRunSummary::from_result_and_task_requests(
                step_index,
                result,
                executor.fiber(),
                execution_diagnostics,
            )?;
        let done = matches!(
            &step_status,
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
        );
        final_status = step_status;
        summaries.push(summary);
        let dispatch_start = profile.as_deref().map(Recorder::now_millis);
        if let Some(host) = host.as_mut() {
            task_events.extend(
                host.complete_tasks_with_generation_and_bundle_asset_context(
                    executor.program_owner(),
                    executor.source_executor().generation(),
                    epoch,
                    task_requests,
                    asset_context,
                )?
                .into_iter()
                .map(arcweft_core::task::RuntimeTaskIngress::from),
            );
            let checkpoint_step = session.save.is_some() && step_number == steps;
            // At a checkpoint the bridge retains the original dispatch and Core
            // retains its retirement. Resume publishes it to the restored bridge.
            if !checkpoint_step {
                task_events.extend(host.complete_program_tasks(&mut program_completions)?);
            }
            host_call_results =
                host.complete_host_calls(executor.program_owner(), epoch, host_call_requests);
        }
        if let Some((profile, start)) = profile.as_deref_mut().zip(dispatch_start) {
            profile.record_since(Phase::HostDispatch, start);
        }
        if done
            && !task_events
                .iter()
                .any(|packet| matches!(packet, arcweft_core::task::RuntimeTaskIngress::Program(_)))
        {
            break;
        }
    }
    let capture_profile = session.save.and(profile);
    measure(capture_profile, Phase::SessionCapture, || {
        session.capture(
            executor,
            host.as_ref(),
            asset_context,
            next_step_index,
            &task_events,
            &host_call_results,
        )
    })?;
    Ok(RuntimeRunTrace {
        steps: summaries,
        final_status,
        executor_stats: executor.executor_stats(),
        native_io: host
            .as_ref()
            .map_or_else(NativeTaskStats::default, NativeTaskBridge::stats),
    })
}

pub(in crate::app) fn build_native_task_bridge(
    source: NativeRunSource<'_>,
    host_config: NativeRunHost<'_>,
) -> Result<NativeTaskBridge, RuntimeStepRunError> {
    let assets = host_config
        .bundle_assets
        .map(|assets| BundleAssetAdapter::try_new(assets.context, assets.artifact.clone()))
        .transpose()?;
    build_native_task_bridge_with_assets(source, host_config, assets)
}

fn build_native_task_bridge_with_assets(
    source: NativeRunSource<'_>,
    host_config: NativeRunHost<'_>,
    asset_adapter: Option<BundleAssetAdapter>,
) -> Result<NativeTaskBridge, RuntimeStepRunError> {
    let builder = standard_cli_registry_builder(source.file_roots().clone(), host_config.cli_args)?;
    let builder = host_config
        .adapter_registrars
        .iter()
        .try_fold(builder, |builder, register| {
            register(source.path(), builder)
        })?;
    let builder = if let Some(assets) = asset_adapter {
        builder.register(assets)?
    } else {
        builder
    };
    NativeTaskBridge::try_with_registry(host_config.policy.clone(), builder.build())
        .map_err(Into::into)
}

#[derive(Debug, Error)]
pub(in crate::app) enum RuntimeStepRunError {
    #[error("runtime bundle producer admission failed: {0}")]
    BundleProducer(#[from] arcweft_bundle::BundleCodecError),
    #[error(transparent)]
    Host(#[from] arcweft_host_adapter::HostAdapterError),
    #[error(transparent)]
    NativeTask(#[from] arcweft_runtime_host::native_task::NativeTaskBridgeError),
    #[error("fresh runtime assertion identity projection failed: {0}")]
    Assertion(#[from] arcweft_runtime_plan::assertion_identity::RuntimeAssertionProjectionError),
    #[error(transparent)]
    BundleAsset(#[from] arcweft_runtime_host::BundleAssetAdapterError),
    #[error("runtime step index does not fit a task logical epoch")]
    LogicalEpochOverflow,
    #[error(transparent)]
    Session(#[from] arcweft_runtime_host::native_session::NativeSourceSessionSaveError),
    #[error("source session files require a native host bridge")]
    SessionHostRequired,
    #[error("source session files require a source bundle asset catalog")]
    SessionAssetCatalogRequired,
    #[error("source session file {} could not be accessed: {source}", .path.display())]
    SessionFile {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
}

pub(in crate::app) struct RuntimeRunTrace {
    pub(in crate::app) steps: Vec<RuntimeStepRunSummary>,
    pub(in crate::app) final_status: FlowFiberStatus,
    pub(in crate::app) executor_stats: RuntimeExecutorStats,
    pub(in crate::app) native_io: NativeTaskStats,
}

impl RuntimeRunTrace {
    pub(super) fn into_report(
        self,
        executor: CliRuntimeExecutorTier,
    ) -> crate::output::RuntimeRunReport {
        crate::output::RuntimeRunReport {
            outcome: self.final_status.outcome(),
            return_value: self.final_status.returned().map(str::to_owned),
            host_system: arcweft_runtime_host::host_system_info(),
            executor: executor.into(),
            executor_stats: self.executor_stats,
            native_io: self.native_io,
            steps: self.steps,
            final_status: self
                .final_status
                .status_label(arcweft_core::engine::FlowStatusLabelStyle::Debug),
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::app) struct NativeRunHost<'a> {
    pub(in crate::app) source: Option<NativeRunSource<'a>>,
    pub(in crate::app) bundle_assets: Option<RuntimeBundleAssets<'a>>,
    pub(in crate::app) policy: &'a HostCallPolicy,
    pub(in crate::app) adapter_registrars: &'a [NativeAdapterRegistrar],
    pub(in crate::app) cli_args: &'a [String],
}

#[derive(Clone, Copy)]
pub(in crate::app) struct RuntimeBundleAssets<'a> {
    pub(in crate::app) artifact: &'a BundleArtifact,
    pub(in crate::app) product: &'a arcweft_core::awbc::product_step::AwbcProductProgram,
    pub(in crate::app) context: arcweft_core::value::RuntimeBundleAssetContext,
}

#[derive(Clone, Copy)]
pub(in crate::app) struct NativeRunSource<'a> {
    path: &'a Path,
    file_roots: &'a NativeFileRoots,
}

impl<'a> NativeRunSource<'a> {
    pub(in crate::app) const fn new(path: &'a Path, file_roots: &'a NativeFileRoots) -> Self {
        Self { path, file_roots }
    }

    pub(in crate::app) const fn path(self) -> &'a Path {
        self.path
    }

    pub(in crate::app) const fn file_roots(self) -> &'a NativeFileRoots {
        self.file_roots
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct RuntimeStepRunConfig<'a> {
    pub(in crate::app) steps: usize,
    pub(in crate::app) mode: CliRuntimeStepMode,
    pub(in crate::app) max_ops: usize,
    pub(in crate::app) executor: CliRuntimeExecutorTier,
    pub(in crate::app) pure_config: RuntimePureAcceleratorConfig,
    pub(in crate::app) session: NativeSessionFiles<'a>,
}

pub(in crate::app) fn runtime_step_run_config_from_run_options(
    options: &RuntimeRunOptions,
    pure_config: RuntimePureAcceleratorConfig,
) -> RuntimeStepRunConfig<'_> {
    RuntimeStepRunConfig {
        steps: options.steps,
        mode: options.mode,
        max_ops: options.max_ops,
        executor: options.executor,
        pure_config,
        session: NativeSessionFiles {
            load: options.session_load.as_deref(),
            save: options.session_save_out.as_deref(),
        },
    }
}
