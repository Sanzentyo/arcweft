use std::{ffi::OsStr, fs, path::Path};

use super::{CommandOutput, project_diagnostics};
use arcweft_core::effect::{RuntimeAssertionFailure, RuntimeAssertionProfile};
use serde_json::Value;

fn invoke(command: &str, source: &Path, args: &[&str], code: i32) -> Value {
    let result = CommandOutput::run(
        [
            OsStr::new(command),
            source.as_os_str(),
            OsStr::new("--json"),
        ]
        .into_iter()
        .chain(args.iter().map(OsStr::new)),
    )
    .expect("run arcw");
    result.assert_exit(code);
    result.json()
}

#[test]
fn executable_clauses_cover_tail_early_and_implicit_returns_in_every_product() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("contracts.arcw");
    let bundle = directory.path().join("contracts.awfb");
    for (program, failing_expression) in [
        (
            "fn positive(x: i32) -> i32\nensures result > 0i32\n{ x }\nflow main() -> i32 { return positive(0i32) }",
            Some("result > 0i32"),
        ),
        (
            "fn f(x: i32) -> i32\nrequires check x > 0i32\n{ 1i32 / x }\nflow main() -> i32 { return f(0i32) }",
            Some("x > 0i32"),
        ),
        (
            "fn f(x: i32) -> i32\nensures result == old(x) + 1i32\n{ if x == 0i32 {return x}\n x + 1i32 }\nflow main() -> i32 {return f(0i32)}",
            Some("result == old(x) + 1i32"),
        ),
        ("flow main()\nensures false\n{}", Some("false")),
        (
            "flow main() -> i32\nensures result == 2i32\n{ return 3i32 }",
            Some("result == 2i32"),
        ),
        (
            "fn f(x: i32) -> i32\nrequires x == 41i32\nensures check result == old(x) + 1i32\n{ x + 1i32 }\nflow main() -> i32 {return f(41i32)}",
            None,
        ),
    ] {
        let text = format!("entry cli @entry.main {{ goto @flow.main }}\n{program}\n");
        fs::write(&source, &text).unwrap();
        CommandOutput::run([
            OsStr::new("bundle"),
            source.as_os_str(),
            OsStr::new("--output"),
            bundle.as_os_str(),
        ])
        .unwrap()
        .assert_success();
        let code = i32::from(failing_expression.is_some());
        let mut expected_guard = None;
        for (command, path, executor) in [
            ("run", &source, "bytecode-vm"),
            ("run", &source, "aot"),
            ("run", &source, "awbc-product"),
            ("run-bundle", &bundle, "awbc-product"),
        ] {
            let mut args = vec!["--entry", "entry.main", "--steps", "256"];
            if command == "run" {
                args.extend(["--executor", executor]);
            }
            let report = invoke(command, path, &args, code);
            let steps = report["steps"].as_array().unwrap();
            let failures = steps
                .iter()
                .flat_map(|step| step["assertion_failures"].as_array().unwrap())
                .collect::<Vec<_>>();
            if let Some(expression) = failing_expression {
                assert_eq!(report["outcome"], "failed", "{program} {report}");
                let [failure] = failures.as_slice() else {
                    panic!("expected exactly one contract failure: {report}");
                };
                let failure: RuntimeAssertionFailure =
                    serde_json::from_value((*failure).clone()).unwrap();
                let assertion = failure.assertion();
                assert_eq!(assertion.profile(), RuntimeAssertionProfile::Contract);
                let guard = assertion.guard();
                assert_eq!(
                    *expected_guard.get_or_insert(guard),
                    guard,
                    "{command} {executor}"
                );
                // Only the source-based runs have the fresh assertion inventory.
                // The persisted AWFB still has to keep the exact same guard.
                if command == "run" {
                    let last = steps.last().unwrap();
                    let [diagnostic] = last["assertion_diagnostics"].as_array().unwrap().as_slice()
                    else {
                        panic!("expected one source diagnostic: {last}");
                    };
                    assert_eq!(diagnostic["code"], "runtime.assertion_failed");
                    assert_eq!(diagnostic["mode"], "check");
                    assert_eq!(diagnostic["guard"], serde_json::to_value(guard).unwrap());
                    assert_eq!(
                        project_diagnostics::excerpt(&text, &diagnostic["primary"]),
                        expression
                    );
                }
            } else {
                assert_eq!(failures, [] as [&Value; 0], "{command} {executor}");
                assert_eq!(report["outcome"], "completed", "{program} {report}");
                assert_eq!(report["return_value"], "42");
            }
        }
    }
}

#[test]
fn release_lists_all_clauses_and_refuses_a_missing_or_unsupported_proof() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("verified.arcw");
    for (condition, code, outcome) in [
        ("result == old(x)", 0, "automatic"),
        ("result > x", 1, "missing"),
        ("result % 2i32 == 0i32", 1, "unsupported"),
    ] {
        let text = format!(
            "fn f(x: i32) -> i32\nrequires x >= 0i32\nensures document false\nensures prove {condition}\n{{ x }}\nentry cli @entry.main {{ goto @flow.main }}\nflow main() -> i32 {{ return f(2i32) }}\n"
        );
        fs::write(&path, &text).unwrap();
        let report = invoke(
            "verify",
            &path,
            &["--mode", "release", "--backend", "oxiz"],
            code,
        );
        let clauses = report["obligations"].as_array().unwrap();
        assert_eq!(clauses.len(), 3, "{report}");
        for (clause, (phase, mode, discharge, expression)) in clauses.iter().zip([
            ("requires", "default", "runtime_check", "x >= 0i32"),
            ("ensures", "document_only", "documentation", "false"),
            ("ensures", "prove", outcome, condition),
        ]) {
            assert_eq!(clause["kind"], "function_contract");
            assert_eq!(clause["contract"]["phase"], phase);
            assert_eq!(clause["contract"]["mode"], mode);
            assert_eq!(clause["discharge"]["kind"], discharge, "{report}");
            let start = usize::try_from(clause["source"]["start"].as_u64().unwrap()).unwrap();
            let end = usize::try_from(clause["source"]["end"].as_u64().unwrap()).unwrap();
            assert_eq!(&text[start..end], expression);
        }
    }
}
