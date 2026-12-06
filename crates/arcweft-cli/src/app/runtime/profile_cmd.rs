use super::entry::select_runtime_entry;
use super::executor::RuntimeExecutorInstance;
use super::options::RuntimeProfileOptions;
use super::profile::{compile_profile_runtime_plan_recording, report_path, run_profile_phase};
use super::source::source_runtime_program_from_compiled;
use super::steps::{
    NativeRunHost, NativeRunSource, NativeSessionFiles, run_profiled_runtime_steps,
};
use crate::app::project::{
    resolve_source_selection, runtime_pure_config_for_selection, semantic_context_for_selection,
};
use crate::app::shared::{is_arcw_path, print_json};
use crate::output::{RuntimeExecutorTier, RuntimeProfileReport, RuntimeProfileRuntime};
use arcweft_core::engine::FlowStatusLabelStyle;
use arcweft_profile::{Phase, Profile, Recorder};
use arcweft_runtime_host::{NativeAdapterRegistrar, host_system_info};
use std::process::ExitCode;
use std::time::{Duration, Instant};

pub(in crate::app) fn runtime_profile_command(
    options: &RuntimeProfileOptions,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), ExitCode> {
    let origin = Instant::now();
    let clock = || origin.elapsed().as_secs_f64() * 1_000.0;
    let mut profile = (!options.coarse_only).then(Profile::default);
    let selection = resolve_source_selection(options.path.as_ref(), &options.profile)?;
    let mut phases = Vec::new();
    let pure_config = runtime_pure_config_for_selection(
        &selection,
        options.pure_backend,
        options.pure_workers,
        options.pure_batch_min_len,
        options.pure_object_artifacts,
        options.math_backend,
        options.math_wgpu_min_elements,
    );
    let semantic = semantic_context_for_selection(&selection, options.adapter.as_deref())?;
    if !is_arcw_path(selection.path()) {
        eprintln!(
            "error: {} is not an .arcw source file",
            selection.path().display()
        );
        return Err(ExitCode::from(2));
    }

    if let Some(profile) = &mut profile {
        profile.phases.record(Phase::SourceLoad, clock());
    }
    let compiled = compile_profile_runtime_plan_recording(
        &selection,
        &semantic,
        &mut phases,
        profile
            .as_mut()
            .map(|report| Recorder::new(&clock, report))
            .as_mut(),
    )?;
    let runtime =
        source_runtime_program_from_compiled(&selection, compiled, options.adapter.as_deref())?;
    let plan = runtime.plan.clone();
    let entry = selection.command_entry(options.entry.as_deref())?;
    let entry = select_runtime_entry(&plan, entry)?;
    let mut executor = run_profile_phase(&mut phases, "executor_prepare", || {
        RuntimeExecutorInstance::new(
            plan,
            &entry,
            options.executor,
            pure_config,
            Some(runtime.product.clone()),
        )
        .map_err(|error| {
            eprintln!(
                "error: failed to start entry `{}`: {error}",
                entry.public_label()
            );
            ExitCode::FAILURE
        })
    })?;
    let file_roots = selection.native_file_roots();
    let trace = run_profile_phase(&mut phases, "run", || {
        run_profiled_runtime_steps(
            &mut executor,
            NativeRunHost {
                source: Some(NativeRunSource::new(selection.path(), &file_roots)),
                bundle_assets: Some(runtime.bundle_assets()),
                policy: &runtime.host_policy,
                adapter_registrars,
                cli_args: &[],
            },
            options.steps,
            options.mode,
            options.max_ops,
            &runtime.execution_diagnostics,
            NativeSessionFiles {
                load: options.session_load.as_deref(),
                save: options.session_save_out.as_deref(),
            },
            profile
                .as_mut()
                .map(|report| Recorder::new(&clock, report))
                .as_mut(),
        )
    })?;
    if let Some(profile) = &mut profile {
        for timing in &phases {
            let phase = match timing.name {
                "product_awbc_lower" => Phase::ProductBytecode,
                "aot_lower" => Phase::AotLowering,
                "executor_prepare" => Phase::ExecutorPrepare,
                "run" => Phase::RuntimeUpdate,
                _ => continue,
            };
            let nanos = u64::try_from(timing.elapsed_ns).unwrap_or(u64::MAX);
            profile
                .phases
                .record(phase, Duration::from_nanos(nanos).as_secs_f64() * 1_000.0);
        }
    }
    let final_status = trace.final_status.status_label(FlowStatusLabelStyle::Debug);
    let report = RuntimeProfileReport {
        source: report_path(selection.path()),
        syntax_warnings: runtime.syntax_warnings,
        line_task_groups: runtime.line_task_groups,
        compiler: runtime.compiler,
        phases,
        runtime: RuntimeProfileRuntime {
            host_system: host_system_info(),
            executor: RuntimeExecutorTier::from(options.executor),
            executor_stats: trace.executor_stats,
            native_io: trace.native_io,
            steps: trace.steps,
            final_status,
        },
        profile,
    };
    if options.json {
        print_json(&report)
    } else {
        println!(
            "ok: {} ({} phase(s), {} step(s), final_status={})",
            report.source,
            report.phases.len(),
            report.runtime.steps.len(),
            report.runtime.final_status
        );
        for phase in &report.phases {
            println!("  phase {} {}ns", phase.name, phase.elapsed_ns);
        }
        Ok(())
    }
}
