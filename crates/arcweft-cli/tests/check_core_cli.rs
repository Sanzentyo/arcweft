#[path = "support/cli.rs"]
mod cli;

#[path = "support/diagnostics.rs"]
mod project_diagnostics;

#[path = "support/source.rs"]
mod fixture_source;

use std::ffi::OsStr;
use std::fs;

use cli::CommandOutput;
use fixture_source::temp_arcw;

#[test]
fn help_and_argument_errors_use_separate_channels_outside_a_project() {
    let project = tempfile::tempdir().unwrap();
    let run = |arg: &str| {
        cli::arcw_command()
            .current_dir(project.path())
            .arg(arg)
            .output()
            .unwrap()
    };
    let help = run("--help");
    assert_eq!(help.status.code(), Some(0));
    assert!(
        !help.stdout.is_empty() && help.stderr.is_empty(),
        "{help:?}"
    );
    let invalid = run("--definitely-not-an-arcweft-option");
    assert_eq!(invalid.status.code(), Some(2));
    assert!(
        invalid.stdout.is_empty() && !invalid.stderr.is_empty(),
        "{invalid:?}"
    );
    assert_eq!(fs::read_dir(project.path()).unwrap().count(), 0);
}

#[test]
fn check_reports_each_rejected_expression_once_at_its_source() {
    for (name, source, stage, code, focus) in [
        (
            "assertion-unknown-mode",
            "flow demo {\n    assert.assume(true)\n}\n",
            "parse",
            "syntax.assert.unknown_mode",
            "assume",
        ),
        (
            "surplus-call",
            "fn identity(value: i64) -> i64 { value }\nflow main() -> Unit { identity(1i64, 2i64); }\nentry cli @entry.main { goto @flow.main }\n",
            "type-check",
            "sema.call.no_viable_signature",
            "identity(1i64, 2i64)",
        ),
        (
            "non-callable",
            "flow main() -> Unit { let value = 1i64; value(); }\nentry cli @entry.main { goto @flow.main }\n",
            "type-check",
            "sema.call.non_callable_target",
            "value()",
        ),
    ] {
        let path = temp_arcw(name, source);
        let output = cli::arcw_command()
            .args(["check", "--json"])
            .arg(&path)
            .output()
            .unwrap();
        let diagnostic = project_diagnostics::rejection(&output, stage, code);
        assert_eq!(
            project_diagnostics::excerpt(source, &diagnostic["span"]),
            focus
        );
    }
}

#[test]
fn check_suggests_a_revision_bound_remainder_edit_that_compiles() {
    let mut source = String::from("fn value() -> i32 { /* 前 */ 10%3 }");
    let path = temp_arcw("remainder-edit", &source);
    let check = || {
        cli::arcw_command()
            .args(["check", "--json"])
            .arg(&path)
            .output()
            .unwrap()
    };
    let diagnostic =
        project_diagnostics::rejection(&check(), "parse", "syntax.expression.percent_suffix");
    assert_eq!(
        project_diagnostics::excerpt(&source, &diagnostic["span"]),
        "%"
    );
    let suggestions = diagnostic["suggestions"].as_array().unwrap();
    assert_eq!(suggestions.len(), 1);
    let suggestion = &suggestions[0];
    assert_eq!(suggestion["applicability"], "maybe_incorrect");
    let edits = suggestion["edits"].as_array().unwrap();
    assert_eq!(edits.len(), 1);
    let edit = &edits[0];
    assert_eq!(edit["span"], diagnostic["span"]);
    source.replace_range(
        project_diagnostics::range(&edit["span"]),
        edit["replacement"].as_str().unwrap(),
    );
    assert_eq!(source, "fn value() -> i32 { /* 前 */ 10 % 3 }");
    fs::write(&path, source).unwrap();
    let fixed = check();
    assert!(fixed.status.success(), "{fixed:?}");
    let report: serde_json::Value = serde_json::from_slice(&fixed.stdout).unwrap();
    assert_eq!(report["status"], "ok");
}

#[test]
fn check_counts_only_applicable_warnings_and_accepts_hints() {
    for (source, expected) in [
        ("flow opening {}", 0),
        ("flow @flow.opening {}", 0),
        ("flow @flow.opening opening {}", 1),
        ("mod route.opening\nflow @flow.opening {}", 0),
        ("mod route.opening\nflow @flow.prologue {}", 1),
        (
            "mod route.opening\n#[allow(id::flow_module_mismatch)]\nflow @flow.prologue {}",
            0,
        ),
        (
            "mod route.opening\n#[allow(AWF0002)]\nflow @flow.prologue {}",
            0,
        ),
        (
            "#[allow(style::redundant_decl_identity)]\nflow @flow.opening opening {}",
            0,
        ),
        ("#![allow(AWF0101)]\nflow @flow.opening opening {}", 0),
        ("#[generated(tool)]\nflow @flow.opening opening {}", 0),
        (
            "#[generated(tool = \"arcw\")]\nflow @flow.opening opening {}",
            0,
        ),
        (
            "mod route.opening\n#[generated(tool)]\nflow @flow.prologue {}",
            1,
        ),
    ] {
        let path = temp_arcw("explicit-id-lint", source);
        let output =
            CommandOutput::run([OsStr::new("check"), path.as_os_str(), OsStr::new("--json")])
                .unwrap();
        output.assert_success();
        let report: serde_json::Value = output.json();
        assert_eq!(report["status"], "ok");
        assert_eq!(report["syntax_warnings"], expected, "{source}");
        assert_eq!(report["flows"], 1);
    }
}

#[path = "check_core_cli/locale.rs"]
mod locale;

#[path = "check_core_cli/contracts.rs"]
mod contracts;

#[path = "check_core_cli/runtime_exit.rs"]
mod runtime_exit;

#[test]
fn plan_reports_initial_line_inputs_separately_from_shared_work_inputs() {
    let path = temp_arcw(
        "line-input-summary",
        r#"
pub character alice {}
flow run() -> Unit {
    let initial = "initial"
    let shared = "shared"
    alice()[Report[p]] with {
        let _ = initial
        cancel on input(.SkipLine) { let _ = shared; out () }
    }
}
entry cli @entry.run { goto @flow.run }
"#,
    );
    let output = CommandOutput::run([OsStr::new("plan"), path.as_os_str(), OsStr::new("--json")])
        .expect("run the actual plan report");
    output.assert_success();
    let report: serde_json::Value = output.json();
    let lines = report["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{report}");
    assert_eq!(lines[0]["initial_inputs"], 2, "{report}");
    assert_eq!(lines[0]["shared_inputs"], 1, "{report}");
    assert!(lines[0].get("captures").is_none(), "{report}");
}

#[path = "check_core_cli/runtime_dialogue.rs"]
mod runtime_dialogue;

#[path = "check_core_cli/portable_bundle.rs"]
mod portable_bundle;

#[test]
fn source_and_project_checks_publish_the_same_diagnostic_positions_in_json() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src");
    fs::create_dir(&src).unwrap();
    let direct = src.join("main.arcw");
    let manifest = root.path().join("arcw.toml");
    let source = "entry cli @entry.cli.main { goto @flow.main }\nflow main() -> i32 { let 名前 = \"🌙\"; return 3u32 }";
    fs::write(&direct, source).unwrap();
    fs::write(
        &manifest,
        r#"
schema = 1
[package]
id = "org.arcweft.test.source-spans"
version = "0.1.0"
[profiles."cli.main"]
kind = "cli"
entry = "@entry.cli.main"
source = "src/main.arcw"
adapter = "native-cli"
"#,
    )
    .unwrap();
    for args in [
        vec![direct.as_os_str()],
        vec!["--manifest-path".as_ref(), manifest.as_os_str()],
        vec![
            "--manifest-path".as_ref(),
            manifest.as_os_str(),
            "--profile".as_ref(),
            "cli.main".as_ref(),
        ],
    ] {
        let output = cli::arcw_command()
            .args(["check", "--json"])
            .args(args)
            .output()
            .unwrap();
        let diagnostic =
            project_diagnostics::rejection(&output, "type-check", "sema.type.mismatch");
        let text = |span: &serde_json::Value| project_diagnostics::excerpt(source, span);
        assert_eq!(text(&diagnostic["span"]), "3u32");
        assert_eq!(text(&diagnostic["labels"][1]["span"]), "i32");
        let edit = &diagnostic["suggestions"][0]["edits"][0];
        assert_eq!(text(&edit["span"]), "u32");
        assert_eq!(edit["replacement"], "i32");
    }
}

#[test]
fn break_value_diagnostic_points_to_the_value_and_the_actual_target_loop() {
    for header in [
        "while true",
        "while let .Some(item) = Some(42i64)",
        "for item in [1i64]",
    ] {
        let target = format!("{header} {{ break 42i64 }}");
        let source = format!(
            "flow main() -> i64 {{ let answer = 'outer: loop {{ {target} }}; return answer }}\nentry cli @entry.main {{ goto @flow.main }}\n"
        );
        let path = temp_arcw("break-target", &source);
        let output = cli::arcw_command()
            .args(["check", "--json"])
            .arg(&path)
            .output()
            .unwrap();
        let diagnostic =
            project_diagnostics::rejection(&output, "type-check", "sema.break.value_target");
        let [value, recipient] = diagnostic["labels"].as_array().unwrap().as_slice() else {
            panic!("expected the break value and the statement loop: {diagnostic}");
        };
        assert_eq!(value["span"], diagnostic["span"]);
        assert_eq!(
            project_diagnostics::excerpt(&source, &value["span"]),
            "42i64"
        );
        assert_eq!(
            project_diagnostics::excerpt(&source, &recipient["span"]),
            target
        );
    }
}

#[test]
fn float_matrix_bindings_report_reference_kernels_at_the_declared_format() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("software_float.arcw");
    for (tag, ty, value, bytes) in [
        ("f16", "MatrixF16", "1.5", 2),
        ("bf16", "MatrixBF16", "1e30", 2),
        ("f128", "MatrixF128", "1e4000", 16),
    ] {
        fs::write(
            &path,
            format!("flow multiply(lhs: {ty}, rhs: {ty}) -> {ty} {{ return math.matmul_{tag}(lhs, rhs) }}\n"),
        ).unwrap();
        let lhs = format!("lhs=matrix/{tag}/1x1:{value}");
        let rhs = format!("rhs=matrix/{tag}/1x1:1");
        let mut args = vec![OsStr::new("run"), path.as_os_str()];
        args.extend(
            [
                "--flow",
                "flow.multiply",
                "--mode",
                "drain",
                "--steps",
                "1",
                "--max-ops",
                "8",
                "--value",
                &lhs,
                "--value",
                &rhs,
                "--json",
            ]
            .map(OsStr::new),
        );
        let output = CommandOutput::run(args).unwrap();
        output.assert_success();
        let report: serde_json::Value = output.json();
        assert_eq!(report["return_value"], format!("matrix/{tag}/1x1"));
        let math = &report["executor_stats"]["math"];
        assert_eq!(math["scalar_calls"], 1, "{report}");
        assert_eq!(math["last_backend"], "scalar", "{report}");
        assert_eq!(math["bytes_borrowed"], 2 * bytes, "{report}");
        assert_eq!(math["bytes_copied"], 0, "{report}");
    }
}
