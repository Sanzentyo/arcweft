use super::expectations::{
    RuntimeExpectationView, ScriptContext, script_command_diagnostics, test_expectation_failures,
    test_goto_flow,
};
use super::options::ScriptTestOptions;
use super::source::compile_source_runtime_program;
use super::steps::{NativeRunHost, NativeRunSource, RuntimeStepRunConfig, run_runtime_steps};
use crate::app::project::{
    SourceSelection, require_profile_kind, resolve_source_selection,
    runtime_pure_config_for_selection,
};
use crate::app::shared::print_json;
use crate::output::script_diagnostic::ScriptIssue;
use crate::output::{
    ScriptTestFinalStatus, ScriptTestRunReport, ScriptTestRunSummary, ScriptTestStatus,
};
use arcweft_core::engine::{FlowFiberStatus, FlowStatusLabelStyle};
use arcweft_core::plan::RuntimePlan;
use arcweft_launch::LaunchKind;
use arcweft_runtime_host::NativeAdapterRegistrar;
use arcweft_test::{ScriptTest, collect_script_tests};
use std::process::ExitCode;

pub(in crate::app) fn script_test_command(
    options: &ScriptTestOptions,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), ExitCode> {
    let selection = resolve_source_selection(options.path.as_ref(), &options.profile)?;
    require_profile_kind(&selection, LaunchKind::Test, "test")?;
    let pure_config = runtime_pure_config_for_selection(
        &selection,
        options.pure_backend,
        options.pure_workers,
        options.pure_batch_min_len,
        options.pure_object_artifacts,
        options.math_backend,
        options.math_wgpu_min_elements,
    );
    script_test_selection(
        &selection,
        RuntimeStepRunConfig {
            session: Default::default(),
            steps: options.steps,
            mode: options.mode,
            max_ops: options.max_ops,
            executor: options.executor,
            pure_config,
        },
        adapter_registrars,
        options.json,
    )
}

pub(in crate::app) fn script_test_selection(
    selection: &SourceSelection,
    config: RuntimeStepRunConfig<'_>,
    adapter_registrars: &[NativeAdapterRegistrar],
    json: bool,
) -> Result<(), ExitCode> {
    let mut phases = Vec::new();
    let runtime = compile_source_runtime_program(selection, None, &mut phases)?;
    let manifest = collect_script_tests(runtime.compiled.analysis_lease().hir_project());
    let plan = runtime.plan.clone();
    let file_roots = selection.native_file_roots();
    let source = NativeRunSource::new(selection.path(), &file_roots);
    let bundle_assets = runtime.bundle_assets();
    let output = ScriptTestRunReport {
        tests: manifest
            .tests
            .iter()
            .map(|test| {
                run_script_test(
                    test,
                    &plan,
                    NativeRunHost {
                        source: Some(source),
                        bundle_assets: Some(bundle_assets),
                        policy: &runtime.host_policy,
                        adapter_registrars,
                        cli_args: &[],
                    },
                    config,
                    &runtime.execution_diagnostics,
                )
            })
            .collect(),
    };
    let failed = output
        .tests
        .iter()
        .any(|test| test.status == ScriptTestStatus::Failed);
    if json {
        print_json(&output)?;
    } else {
        for test in &output.tests {
            println!(
                "{} {} {} ({} step(s))",
                test.id, test.kind, test.status, test.steps_run
            );
            for diagnostic in &test.diagnostics {
                println!("  diagnostic {diagnostic}");
            }
        }
        println!(
            "{}: {} ({} script test(s))",
            if failed { "failed" } else { "ok" },
            selection.path().display(),
            output.tests.len()
        );
    }
    if failed {
        Err(ExitCode::FAILURE)
    } else {
        Ok(())
    }
}

fn run_script_test(
    test: &ScriptTest,
    plan: &RuntimePlan,
    host_config: NativeRunHost<'_>,
    config: RuntimeStepRunConfig<'_>,
    execution_diagnostics: &arcweft_compiler::runtime_diagnostics::ExecutionDiagnosticContext,
) -> ScriptTestRunSummary {
    if test.kind != "scenario" {
        return ScriptTestRunSummary::skipped(
            test,
            format!(
                "headless execution for `{}` tests is not implemented",
                test.kind
            ),
        );
    }
    let reject = |diagnostics| {
        ScriptTestRunSummary::completed(
            test,
            ScriptTestFinalStatus::NotStarted,
            diagnostics,
            Vec::new(),
        )
    };
    let script_diagnostics = test
        .steps
        .iter()
        .flat_map(|step| {
            script_command_diagnostics(std::slice::from_ref(&step.command), ScriptContext::Scenario)
        })
        .collect::<Vec<_>>();
    if !script_diagnostics.is_empty() {
        return reject(script_diagnostics);
    }
    let Some(start) = test_goto_flow(test) else {
        return reject(vec![
            ScriptIssue::MissingGoto.report("scenario test requires `goto @flow.id`"),
        ]);
    };
    let entry = match ScriptContext::Scenario.resolve(plan, &start) {
        Ok((_, entry)) => entry,
        Err(error) => return reject(vec![error]),
    };
    let Ok(trace) = run_runtime_steps(
        plan.clone(),
        entry,
        host_config,
        config,
        execution_diagnostics,
    ) else {
        return ScriptTestRunSummary::completed(
            test,
            ScriptTestFinalStatus::AdapterError,
            vec![ScriptIssue::EntryStart.report("scenario execution failed to produce a trace")],
            Vec::new(),
        );
    };
    let final_status = trace.final_status.status_label(FlowStatusLabelStyle::Debug);
    let runtime_issue = |diagnostic: &arcweft_core::step::RuntimeDiagnostic| {
        ScriptIssue::Runtime {
            diagnostic: Box::new(diagnostic.clone()),
        }
        .report(&diagnostic.message)
    };
    // A terminal failure is already published by the owning fiber. Its full
    // step history remains available without repeating the failure in the summary.
    let mut diagnostics = if let FlowFiberStatus::Failed(failure) = &trace.final_status {
        vec![runtime_issue(failure)]
    } else {
        trace
            .steps
            .iter()
            .flat_map(|step| step.diagnostics.iter().map(runtime_issue))
            .collect()
    };
    diagnostics.extend(trace.steps.iter().flat_map(|step| {
        step.assertion_diagnostics.iter().map(|diagnostic| {
            ScriptIssue::Assertion {
                assertion_code: diagnostic.code().to_owned(),
            }
            .report(format!("{}: {}", diagnostic.code(), diagnostic.message()))
        })
    }));
    let observations = RuntimeExpectationView::new(
        &trace.steps,
        host_config.source.map(NativeRunSource::file_roots),
    );
    diagnostics.extend(test_expectation_failures(test, &observations));
    if !matches!(
        trace.final_status,
        FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
    ) {
        diagnostics.push(
            ScriptIssue::StepLimit {
                step_limit: config.steps,
            }
            .report(format!(
                "scenario did not finish within {} step(s): {final_status}",
                config.steps
            )),
        );
    }
    ScriptTestRunSummary::completed(
        test,
        ScriptTestFinalStatus::Flow(final_status),
        diagnostics,
        trace.steps,
    )
}
