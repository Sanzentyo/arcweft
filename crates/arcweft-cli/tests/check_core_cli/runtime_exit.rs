use super::CommandOutput;
use arcweft_core::{
    engine::FlowRunOutcome,
    step::{RuntimeDiagnostic, RuntimeStepStopReason, RuntimeTrapCode},
};
use std::{ffi::OsStr, fs, path::Path};

const EXECUTORS: [&str; 3] = ["bytecode-vm", "aot", "awbc-product"];

#[test]
fn all_bounded_commands_report_the_typed_outcome_and_exit_after_reporting() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("program.arcw");
    let product = directory.path().join("program.awfb");
    for (divisor, steps, expected) in [
        (0, "32", FlowRunOutcome::Failed),
        (1, "32", FlowRunOutcome::Completed),
        (0, "1", FlowRunOutcome::Pending),
    ] {
        fs::write(&source, format!(
            "entry cli @entry.main {{ goto @flow.main }}\nflow main() -> i32 {{\n    let n = {divisor}i32\n    log.info(\"before\")\n    return 1i32 / n\n}}"
        )).unwrap();
        CommandOutput::run([
            OsStr::new("bundle"),
            source.as_os_str(),
            OsStr::new("--output"),
            product.as_os_str(),
        ])
        .unwrap()
        .assert_success();
        for command in ["run", "cli", "profile", "run-bundle"] {
            let input = if command == "run-bundle" {
                &product
            } else {
                &source
            };
            for json in [true, false] {
                let mut args = vec![OsStr::new(command), input.as_os_str()];
                args.extend(
                    [
                        "--entry",
                        "entry.main",
                        "--mode",
                        "one-op",
                        "--steps",
                        steps,
                        "--max-ops",
                        "1",
                    ]
                    .map(OsStr::new),
                );
                if json {
                    args.push(OsStr::new("--json"));
                }
                let result = CommandOutput::run(args).unwrap();
                assert_execution(&result, command, json, expected, "1");
            }
        }
    }
}

#[track_caller]
fn assert_execution(
    result: &CommandOutput,
    command: &str,
    json: bool,
    expected: FlowRunOutcome,
    expected_return: &str,
) {
    result.assert_exit(i32::from(expected == FlowRunOutcome::Failed));
    if !json {
        assert!(
            !result.stdout().trim_ascii().is_empty(),
            "{command} must publish its observation"
        );
        return;
    }
    let report: serde_json::Value = result.json();
    let runtime = if command == "profile" {
        &report["runtime"]
    } else {
        &report
    };
    let outcome: FlowRunOutcome = serde_json::from_value(runtime["outcome"].clone()).unwrap();
    assert_eq!(outcome, expected, "{command}: {report}");
    let steps = runtime["steps"].as_array().unwrap();
    let last = steps
        .last()
        .expect("command published its bounded observation");
    let stop: RuntimeStepStopReason = serde_json::from_value(last["stop_reason"].clone()).unwrap();
    match outcome {
        FlowRunOutcome::Failed => {
            assert_eq!(stop, RuntimeStepStopReason::Failed);
            assert!(runtime.get("return_value").is_none());
            let diagnostics: Vec<RuntimeDiagnostic> =
                serde_json::from_value(last["diagnostics"].clone()).unwrap();
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.trap_code()
                        == Some(RuntimeTrapCode::DivisionByZero)),
                "{report}"
            );
        }
        FlowRunOutcome::Completed => {
            assert_eq!(stop, RuntimeStepStopReason::Done);
            assert_eq!(runtime["return_value"], expected_return);
        }
        FlowRunOutcome::Pending => {
            assert!(runtime.get("return_value").is_none());
            assert_eq!(steps.len(), 1);
            assert_eq!(stop, RuntimeStepStopReason::OneOp, "{report}");
        }
    }
}

fn run(path: &Path, executor: &str, divisor: &str, flags: &[&str]) -> CommandOutput {
    let mut arguments = vec![OsStr::new("run"), path.as_os_str()];
    arguments.extend(
        ["--flow", "work", "--executor", executor, "--value", divisor]
            .into_iter()
            .map(OsStr::new),
    );
    arguments.extend(flags.iter().copied().map(OsStr::new));
    CommandOutput::run(arguments).expect("execute the catalog-built CLI")
}

#[test]
fn executors_agree_on_bounded_observations_and_exit_codes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("work.arcw");
    fs::write(
        &path,
        r#"
flow work(divisor: i64) -> i64 {
    log.info("first")
    log.info("second")
    return 7i64 / divisor
}
"#,
    )
    .unwrap();
    for executor in EXECUTORS {
        for (divisor, mode, steps, ops, outcome) in [
            ("divisor=0", "drain", "2", "64", FlowRunOutcome::Failed),
            ("divisor=1", "drain", "2", "64", FlowRunOutcome::Completed),
            ("divisor=1", "one-op", "1", "1", FlowRunOutcome::Pending),
        ] {
            let flags = ["--mode", mode, "--steps", steps, "--max-ops", ops, "--json"];
            let result = run(&path, executor, divisor, &flags);
            assert_execution(&result, executor, true, outcome, "7");
            if outcome == FlowRunOutcome::Failed {
                let plain = run(&path, executor, divisor, &flags[..flags.len() - 1]);
                assert_execution(&plain, executor, false, outcome, "7");
            }
        }
    }
}
