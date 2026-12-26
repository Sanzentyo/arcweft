use super::super::bench::{RuntimeBenchRunError, run_runtime_bench_steps_with_pure};
use super::super::executor::RuntimeExecutorTemplate;
use super::super::expectations::{
    RuntimeExpectationView, ScriptContext, evaluate_runtime_expectation, script_commands,
};
use super::super::invocation::seal_resolved_flow_invocation;
use super::super::options::ScriptBenchOptions;
use super::super::steps::{
    NativeRunHost, NativeRunSource, RuntimeStepRunConfig, run_runtime_flow_steps,
};
use super::BenchRuntimeContext;
use super::samples::{RuntimeBenchSamples, bench_goto_flow, validate_bench_section};
use crate::output::script_diagnostic::{
    BenchIterationFailure, BenchPhase, ScriptDiagnostic, ScriptIssue,
};
use crate::output::{
    RuntimeExecutorTier, ScriptBenchMeasurementSummary, ScriptBenchRunSummary,
    ScriptBenchSectionRunSummary, ScriptBenchSectionStatus, ScriptBenchStatus,
};
use arcweft_core::engine::{FlowFiberStatus, FlowStatusLabelStyle};
use arcweft_core::plan::RuntimePlan;
use arcweft_runtime_host::host_system_info;
use arcweft_test::{BenchSection, ScriptBench, ScriptCommand, ScriptExpectation};
use std::path::Path;
use std::time::Instant;

impl RuntimeBenchRunError {
    fn into_diagnostic(self, phase: BenchPhase, iteration: usize) -> ScriptDiagnostic {
        let message = format!("{phase} iteration {iteration} failed: {self}");
        let failure = match self {
            Self::Step(_) => BenchIterationFailure::Step,
            Self::Failed { steps_run, reason } => BenchIterationFailure::Failed {
                steps_run,
                diagnostic: Box::new(reason),
            },
            Self::StepLimit { step_limit, .. } => BenchIterationFailure::StepLimit { step_limit },
        };
        ScriptIssue::BenchIteration {
            phase,
            iteration,
            failure,
        }
        .report(message)
    }
}

fn validate_script_bench(bench: &ScriptBench) -> ScriptBenchRunSummary {
    let sections = bench
        .sections
        .iter()
        .map(|section| validate_bench_section(section, &bench.target))
        .collect::<Vec<_>>();
    let mut diagnostics = Vec::new();
    let has_measure = bench
        .sections
        .iter()
        .any(|section| section.name == "measure");
    if !has_measure {
        diagnostics.push(ScriptIssue::MissingMeasure.report("bench requires a `measure` section"));
    }
    diagnostics.extend(
        sections
            .iter()
            .flat_map(|section| section.diagnostics.iter().cloned()),
    );
    let has_error = sections.iter().any(|section| {
        matches!(
            section.status,
            ScriptBenchSectionStatus::Unknown | ScriptBenchSectionStatus::Failed
        )
    }) || !has_measure;
    let status = if has_error {
        ScriptBenchStatus::Failed
    } else if sections
        .iter()
        .any(|section| section.status == ScriptBenchSectionStatus::Skipped)
    {
        ScriptBenchStatus::Skipped
    } else {
        ScriptBenchStatus::Validated
    };
    ScriptBenchRunSummary::new(bench, status, sections, diagnostics)
}

pub(in crate::app) fn run_script_bench(
    bench: &ScriptBench,
    plan: &RuntimePlan,
    source_path: &Path,
    options: &ScriptBenchOptions,
    runtime: BenchRuntimeContext<'_>,
) -> ScriptBenchRunSummary {
    let mut summary = validate_script_bench(bench);
    if summary.status != ScriptBenchStatus::Validated {
        return summary;
    }
    if !options.values.is_empty()
        && bench
            .sections
            .iter()
            .any(|section| bench_pure_helper_name(section).is_some())
    {
        summary.status = ScriptBenchStatus::Failed;
        summary.diagnostics.push(ScriptIssue::PureFlowInputs.report("--value supplies Flow inputs. Pure helper measurements use their checked generated input series."));
        return summary;
    }
    if !options.values.is_empty()
        && !bench
            .sections
            .iter()
            .any(|section| bench_goto_flow(section).is_some())
    {
        summary.status = ScriptBenchStatus::Failed;
        summary
            .diagnostics
            .push(ScriptIssue::MissingMeasuredFlow.report("--value requires a measured goto Flow"));
        return summary;
    }
    summary.sections = bench
        .sections
        .iter()
        .zip(summary.sections)
        .map(|(section, validated)| {
            if section.name == "measure" {
                measure_bench_section(section, validated, plan, source_path, options, runtime)
            } else {
                validated
            }
        })
        .collect();
    let has_status = |status| {
        summary
            .sections
            .iter()
            .any(|section| section.status == status)
    };
    if has_status(ScriptBenchSectionStatus::Measured)
        && !has_status(ScriptBenchSectionStatus::Failed)
    {
        summary.status = ScriptBenchStatus::Measured;
        if let Err(error) = evaluate_bench_assertions(
            bench,
            &mut summary.sections,
            plan,
            source_path,
            options,
            runtime,
        ) {
            summary.status = ScriptBenchStatus::Failed;
            summary.diagnostics.push(error);
        }
    }
    for section in &summary.sections {
        if section.status == ScriptBenchSectionStatus::Failed {
            summary.status = ScriptBenchStatus::Failed;
            summary
                .diagnostics
                .extend(section.diagnostics.iter().cloned());
        }
    }
    summary
}

fn evaluate_bench_assertions(
    bench: &ScriptBench,
    summaries: &mut [ScriptBenchSectionRunSummary],
    plan: &RuntimePlan,
    source_path: &Path,
    options: &ScriptBenchOptions,
    runtime: BenchRuntimeContext<'_>,
) -> Result<(), ScriptDiagnostic> {
    // Reports retain declaration order, including repeated assert sections.
    let mut assertions = bench
        .sections
        .iter()
        .zip(summaries)
        .filter(|(section, _)| section.name == "assert")
        .peekable();
    if assertions.peek().is_none() {
        return Ok(());
    }
    let flow = bench
        .sections
        .iter()
        .find_map(bench_goto_flow)
        .ok_or_else(|| {
            ScriptIssue::MissingMeasuredFlow
                .report("bench assertions require a runnable `measure { goto @flow.id }` section")
        })?;
    let (flow, _) = ScriptContext::Bench.resolve(plan, &flow)?;
    let invocation =
        seal_resolved_flow_invocation(plan.clone(), flow, &options.values).map_err(|_| {
            ScriptIssue::FlowInputs.report("bench assertion Flow inputs failed typed admission")
        })?;
    let frames = run_runtime_flow_steps(
        invocation,
        NativeRunHost {
            source: Some(NativeRunSource::new(source_path, runtime.file_roots)),
            bundle_assets: Some(runtime.bundle_assets),
            policy: runtime.host_policy,
            adapter_registrars: runtime.adapter_registrars,
            cli_args: &[],
        },
        RuntimeStepRunConfig {
            session: Default::default(),
            steps: options.steps,
            mode: options.mode,
            max_ops: options.max_ops,
            executor: options.executor,
            pure_config: runtime.pure_config,
        },
        runtime.execution_diagnostics,
    )
    .map_err(|_| ScriptIssue::EntryStart.report("bench assertion failed to produce a trace"))?;
    match &frames.final_status {
        FlowFiberStatus::Done(_) => {}
        FlowFiberStatus::Failed(reason) => {
            return Err(ScriptIssue::Runtime {
                diagnostic: Box::new(reason.clone()),
            }
            .report(format!("bench assertion execution failed: {reason}")));
        }
        status => {
            return Err(ScriptIssue::StepLimit {
                step_limit: options.steps,
            }
            .report(format!(
                "bench assertion execution did not complete: {}",
                status.status_label(FlowStatusLabelStyle::Compact)
            )));
        }
    }
    let observations = RuntimeExpectationView::new(&frames.steps, Some(runtime.file_roots));
    for (section, summary) in assertions {
        if let Err(error) = bench_assertion_expectation(section)
            .and_then(|expectation| evaluate_runtime_expectation(expectation, &observations))
        {
            summary.status = ScriptBenchSectionStatus::Failed;
            summary.diagnostics.push(error);
        }
    }
    Ok(())
}

fn bench_assertion_expectation(
    section: &BenchSection,
) -> Result<&ScriptExpectation, ScriptDiagnostic> {
    let commands = script_commands(&section.body)
        .into_iter()
        .filter(|command| !matches!(command, ScriptCommand::Scope { .. }))
        .collect::<Vec<_>>();
    let [ScriptCommand::Expectation { expectation }] = commands.as_slice() else {
        return Err(ScriptIssue::InvalidAssertion.report(format!(
            "bench assert must contain exactly one typed expectation, found `{}`",
            section.text
        )));
    };
    Ok(expectation)
}

fn bench_pure_helper_name(section: &BenchSection) -> Option<&str> {
    let [ScriptCommand::Pure { helper }] = section.body.as_slice() else {
        return None;
    };
    Some(helper)
}

fn measure_bench_section(
    section: &BenchSection,
    validated: ScriptBenchSectionRunSummary,
    plan: &RuntimePlan,
    source_path: &Path,
    options: &ScriptBenchOptions,
    runtime: BenchRuntimeContext<'_>,
) -> ScriptBenchSectionRunSummary {
    let iterations = match (options.iterations, section.iterations) {
        (Some(iterations), _) => iterations.get(),
        (None, None) => 1,
        (None, Some(iterations)) => match usize::try_from(iterations.get()) {
            Ok(iterations) => iterations,
            Err(_) => {
                return validated.failed(
                    ScriptIssue::IterationLimit
                        .report("authored iteration count exceeds the platform limit"),
                );
            }
        },
    };
    if let Some(helper) = bench_pure_helper_name(section) {
        return super::pure::run(section, helper, validated, iterations, options, runtime);
    }
    let Some(flow) = bench_goto_flow(section) else {
        return validated;
    };
    run_bench_flow_section(
        section,
        plan,
        &flow,
        source_path,
        iterations,
        options,
        runtime,
        validated,
    )
}

fn run_bench_flow_section(
    section: &BenchSection,
    plan: &RuntimePlan,
    flow: &str,
    source_path: &Path,
    iterations: usize,
    options: &ScriptBenchOptions,
    runtime: BenchRuntimeContext<'_>,
    validated: ScriptBenchSectionRunSummary,
) -> ScriptBenchSectionRunSummary {
    let (flow, _) = match ScriptContext::Bench.resolve(plan, flow) {
        Ok(binding) => binding,
        Err(error) => return validated.failed(error),
    };
    let mut samples = match RuntimeBenchSamples::try_with_capacity(iterations) {
        Ok(samples) => samples,
        Err(error) => {
            return validated.failed(ScriptIssue::SampleCapacity { iterations }.report(format!(
                "could not reserve samples for {iterations} iterations: {error}"
            )));
        }
    };
    let Ok(invocation) = seal_resolved_flow_invocation(plan.clone(), flow, &options.values) else {
        return validated
            .failed(ScriptIssue::FlowInputs.report("bench Flow inputs failed typed admission"));
    };
    let executor_template = RuntimeExecutorTemplate::new(
        invocation,
        options.executor,
        Some(runtime.bundle_assets.product.clone()),
    );
    let mut pure = match executor_template.pure_backend(
        runtime.pure_config,
        Some(runtime.bundle_assets.artifact.bundle()),
    ) {
        Ok(pure) => pure,
        Err(error) => return validated.failed(ScriptIssue::BackendSetup.report(error)),
    };
    for (phase, count) in [
        (BenchPhase::Warmup, options.warmup),
        (BenchPhase::Measured, iterations),
    ] {
        for iteration in 0..count {
            pure.reset_runtime_counters();
            let executor = match executor_template.instantiate() {
                Ok(executor) => executor,
                Err(error) => {
                    return validated.failed(
                        ScriptIssue::EntryStart
                            .report(format!("failed to start bench entry: {error}")),
                    );
                }
            };
            let started = Instant::now();
            let trace = run_runtime_bench_steps_with_pure(
                executor,
                Some(NativeRunSource::new(source_path, runtime.file_roots)),
                runtime.bundle_assets,
                RuntimeStepRunConfig {
                    session: Default::default(),
                    steps: options.steps,
                    mode: options.mode,
                    max_ops: options.max_ops,
                    executor: options.executor,
                    pure_config: runtime.pure_config,
                },
                runtime.host_policy,
                runtime.adapter_registrars,
                &mut pure,
            );
            let trace = match trace {
                Ok(trace) => trace,
                Err(error) => return validated.failed(error.into_diagnostic(phase, iteration + 1)),
            };
            let elapsed_ns = started.elapsed().as_nanos();
            if matches!(phase, BenchPhase::Warmup) {
                continue;
            }
            samples.push(elapsed_ns, &trace);
        }
    }
    ScriptBenchSectionRunSummary::measured(
        &section.name,
        validated.diagnostics,
        ScriptBenchMeasurementSummary {
            host_system: host_system_info(),
            executor: RuntimeExecutorTier::from(options.executor),
            executor_stats: samples.executor_stats(),
            native_io: samples.native_io_median(),
            warmup: options.warmup,
            iterations,
            steps: options.steps,
            per_executed_op_ns: samples.per_executed_op_ns(),
            elapsed_ns: samples.elapsed_summary(),
            deterministic: samples.deterministic_summary(),
        },
    )
}
