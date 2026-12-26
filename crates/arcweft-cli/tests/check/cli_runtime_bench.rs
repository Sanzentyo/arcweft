#[test]
fn run_json_uses_jit_for_map_closure_pure_batch() {
    let path = temp_arcw(
        "runtime-map-pure-jit",
        r#"
entry cli @entry.run { goto @flow.map_pure }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

flow map_pure() -> String {
    let values: Vec<i64> = [1i64, 2i64, 3i64, 4i64]
    let scores: Vec<i64> = values.map(|item| score(item, 2i64))
    for item in scores {
        log.info(item)
    }
    return "done"
}
"#,
    );

    assert_source_map_one_op_prefix(&path);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.run"])
        .arg("--mode")
        .arg("drain")
        .args(["--max-ops", "1"])
        .arg("--steps")
        .arg("32")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw run executes map-closure pure batch");

    assert!(
        output.status.success(),
        "runtime map pure JIT run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("run output is structured JSON");
    assert_source_map_step_output(&json, 1, &["4", "8", "12", "16"]);
    assert_eq!(json["outcome"], "completed");
    assert_eq!(json["return_value"], "done");
    assert_eq!(sum_step_pure_counter(&json, "pure_calls"), 4);
    assert_eq!(sum_step_pure_counter(&json, "batch_calls"), 1);
    assert_eq!(sum_step_pure_counter(&json, "batch_items"), 4);
    assert_eq!(sum_step_pure_counter(&json, "jit_calls"), 4);
    assert_eq!(sum_step_pure_counter(&json, "arg_stack_packs"), 0);
    assert_eq!(sum_step_pure_counter(&json, "arg_vec_allocations"), 0);
    assert_eq!(sum_step_pure_counter(&json, "arg_bytes_copied"), 0);
    assert_eq!(sum_step_pure_counter(&json, "arg_bytes_borrowed"), 64);
    assert_eq!(sum_step_pure_counter(&json, "result_bytes_copied"), 32);
    assert_eq!(json["executor_stats"]["pure_config"]["backend"], "jit");
    assert_eq!(json["executor_stats"]["pure_compile"]["jit_successes"], 1);
}

#[test]
fn run_json_fuses_jit_map_closure_pure_sum() {
    let path = temp_arcw(
        "runtime-map-pure-jit-sum",
        r#"
entry cli @entry.run { goto @flow.map_pure_sum }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

flow map_pure_sum() -> String {
    let values: Vec<i64> = [1i64, 2i64, 3i64, 4i64]
    let total: i64 = values.map(|item| score(item, 2i64)).sum()
    log.info(total)
    return "done"
}
"#,
    );

    assert_source_map_one_op_prefix(&path);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.run"])
        .arg("--mode")
        .arg("drain")
        .args(["--max-ops", "2"])
        .arg("--steps")
        .arg("32")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw run executes fused map-closure pure sum");

    assert!(
        output.status.success(),
        "runtime map pure JIT sum run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("run output is structured JSON");
    assert_source_map_step_output(&json, 2, &["40"]);
    assert_eq!(json["outcome"], "completed");
    assert_eq!(json["return_value"], "done");
    assert_eq!(sum_step_pure_counter(&json, "pure_calls"), 4);
    assert_eq!(sum_step_pure_counter(&json, "batch_calls"), 1);
    assert_eq!(sum_step_pure_counter(&json, "batch_items"), 4);
    assert_eq!(sum_step_pure_counter(&json, "jit_calls"), 4);
    assert_eq!(sum_step_pure_counter(&json, "arg_stack_packs"), 0);
    assert_eq!(sum_step_pure_counter(&json, "arg_vec_allocations"), 0);
    assert_eq!(sum_step_pure_counter(&json, "arg_bytes_copied"), 0);
    assert_eq!(sum_step_pure_counter(&json, "arg_bytes_borrowed"), 64);
    assert_eq!(sum_step_pure_counter(&json, "result_bytes_copied"), 0);
    assert_eq!(json["executor_stats"]["pure_config"]["backend"], "jit");
    assert_eq!(json["executor_stats"]["pure_compile"]["jit_successes"], 1);
}

#[test]
fn check_accepts_valid_arcw_file() {
    let path = temp_arcw(
        "valid",
        r#"
character alice {
    display = "Alice"
}

flow opening {
    alice()[待って。[mark @.release][p]]
    with:
        init:
            log.info("ready")
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("check")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw check runs");

    assert!(
        output.status.success(),
        "expected success, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["status"], "ok");
    assert_eq!(report["line_task_groups"], 1);
}

#[test]
fn check_rejects_decl_binding_mismatch_lint_error() {
    let path = temp_arcw(
        "decl-binding-mismatch",
        r"
flow @flow.opening start {
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["check", "--json"])
        .arg(&path)
        .output()
        .unwrap();
    let diagnostic = project_diagnostics::rejection(&output, "lint", "AWF0102");
    let source = fs::read_to_string(&path).unwrap();
    let focus = project_diagnostics::excerpt(&source, &diagnostic["span"]);
    assert_eq!(focus, "@flow.opening");
}

#[test]
fn check_json_reports_compiler_pipeline_summary() {
    let path = temp_arcw(
        "valid-json",
        r#"
flow opening() -> String {
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("check")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw check runs");

    assert!(
        output.status.success(),
        "expected JSON check success, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_check_json_pipeline_summary(&cli_report(&output));
}

#[test]
fn check_accepts_state_write_effect_contract() {
    let path = temp_arcw(
        "state-write-effect",
        r"
flow registry
effects { state.write('flow) }
{
    'flow.flags.seen <- true
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("check")
        .arg(&path)
        .output()
        .expect("arcw check runs");

    assert!(
        output.status.success(),
        "expected state.write effect to pass, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn check_rejects_malformed_line_plan_init() {
    let path = temp_arcw(
        "malformed-line-plan-init",
        r#"
pub character alice {
}

flow malformed {
    alice()[待って。[p]]
    with:
        init: log.info("ready")
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["check", "--json"])
        .arg(&path)
        .output()
        .unwrap();
    let diagnostic = project_diagnostics::rejection(
        &output,
        "parse",
        "syntax.dialogue.line_plan_init_invalid_indent",
    );
    let source = fs::read_to_string(&path).unwrap();
    let focus = project_diagnostics::excerpt(&source, &diagnostic["span"]);
    assert!(focus.contains("log.info"), "{diagnostic}");
}

#[test]
fn check_rejects_invalid_arcw_file() {
    let path = temp_arcw(
        "invalid",
        r"
flow bad {
    alice[unclosed
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["check", "--json"])
        .arg(&path)
        .output()
        .unwrap();
    let diagnostic = project_diagnostics::rejection(
        &output,
        "parse",
        "syntax.expression.missing_postfix_bracket_close",
    );
    let source = fs::read_to_string(&path).unwrap();
    let focus = project_diagnostics::excerpt(&source, &diagnostic["span"]);
    assert!(focus.is_empty());
}

#[test]
fn check_json_rejects_runtime_promotion_with_original_source_labels() {
    let source = "proof keep() = ()\nflow verify { let summary = \"owned\".promote('flow, proof = @proof.keep) }\n";
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("promotion.arcw");
    std::fs::write(&path, source).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["check", "--json"])
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["status"], "denied");
    assert_eq!(json["stage"], "runtime-plan-lower");
    let diagnostic = &json["diagnostics"][0]["diagnostic"];
    assert_eq!(diagnostic["code"], "verify.promotion.execution_unavailable");
    let labels = diagnostic["labels"].as_array().unwrap();
    let highlighted = labels
        .iter()
        .map(|label| {
            let start = usize::try_from(label["span"]["start"].as_u64().unwrap()).unwrap();
            let end = usize::try_from(label["span"]["end"].as_u64().unwrap()).unwrap();
            &source[start..end]
        })
        .collect::<Vec<_>>();
    assert_eq!(
        highlighted,
        [
            "\"owned\".promote('flow, proof = @proof.keep)",
            "\"owned\"",
            "'flow",
            "@proof.keep",
            "proof keep() = ()",
        ]
    );
    assert_eq!(labels[0]["style"], "primary");
    assert!(json.get("obligations").is_none());
    assert!(json.get("solver_checks").is_none());
}

#[test]
fn verify_json_requires_complete_metadata_for_the_selected_promotion_audit() {
    for (safety_doc, expected) in [
        (
            "/// SAFETY: the input is owned and carries no scoped resources.",
            "audited_unsafe",
        ),
        ("", "missing"),
    ] {
        let source = format!(
            "flow verify {{
                unsafe lifetime @unsafe.keep reason = \"explicit lifetime audit\" {{
                    {safety_doc}
                    let _ = 42i64.promote_unchecked('flow);
                }}
            }}\n"
        );
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("promotion.arcw");
        std::fs::write(&path, source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["verify", "--mode", "test", "--backend", "oxiz", "--json"])
            .arg(&path)
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let obligation = report["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|obligation| obligation["kind"] == "lifetime_promotion")
            .expect("checked lifetime promotion obligation");
        assert_eq!(
            output.status.success(),
            expected == "audited_unsafe",
            "{report}"
        );
        assert_eq!(obligation["discharge"]["kind"], expected, "{report}");
        assert_eq!(obligation["subject"], "unsafe.keep");
        assert!(report["solver_checks"].as_array().unwrap().is_empty());
    }
}

#[test]
fn verify_json_discharges_the_typed_lifetime_proof_and_promotion() {
    let path = temp_arcw(
        "verify-lifetime-outlives",
        r#"
proof keep(value: String) ensures value.outlives('flow) = ()
flow verify {
    let summary = "owned".promote('flow, proof = @proof.keep)
}
"#,
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--backend", "oxiz", "--json"])
        .arg(&path)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{report}");
    let [body, promotion] = report["obligations"].as_array().unwrap().as_slice() else {
        panic!("expected a proof body and a promotion: {report}");
    };
    assert_eq!(body["kind"], "proof_body");
    assert_eq!(promotion["kind"], "lifetime_promotion");
    assert_eq!(body["discharge"], promotion["discharge"]);
    assert_eq!(promotion["discharge"]["kind"], "formal_proof");
    assert_eq!(report["proofs"][0]["trust"]["kind"], "verified");
    assert!(report["solver_checks"].as_array().unwrap().is_empty());
}

#[test]
fn verify_json_reports_missing_promotion_proof() {
    let path = temp_arcw(
        "verify-missing-proof",
        r#"
flow verify {
    let summary = "owned".promote('flow)
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--mode")
        .arg("test")
        .arg("--json")
        .output()
        .expect("arcw verify runs");

    assert!(
        !output.status.success(),
        "missing promotion proof should fail test-mode verification"
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let [obligation] = report["obligations"].as_array().unwrap().as_slice() else {
        panic!("expected one verifier obligation: {report}");
    };
    assert_eq!(obligation["kind"], "lifetime_promotion");
    assert_eq!(obligation["discharge"]["kind"], "missing");
    assert!(
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["obligation"] == obligation["id"]
                && diagnostic["severity"] == "error")
    );
}

#[test]
fn verify_json_records_required_solver_checks() {
    let path = temp_arcw(
        "verify-solver-check",
        r#"
flow verify {
    let summary = "owned".promote('flow)
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--mode")
        .arg("test")
        .arg("--backend")
        .arg("oxiz")
        .arg("--json")
        .output()
        .expect("arcw verify with oxiz runs");

    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let [obligation] = report["obligations"].as_array().unwrap().as_slice() else {
        panic!("expected one lifetime obligation: {report}");
    };
    let [check] = report["solver_checks"].as_array().unwrap().as_slice() else {
        panic!("expected one required solver check: {report}");
    };
    assert_eq!(obligation["kind"], "lifetime_promotion");
    assert_eq!(obligation["discharge"]["kind"], "missing");
    assert!(obligation["smt"].is_null());
    assert_eq!(check["obligation"], obligation["id"]);
    assert_eq!(check["backend"], "oxiz");
    assert_eq!(check["outcome"], "unknown");
    assert_eq!(check["required"], true);
    assert!(check["error"].is_string());
    assert!(check.get("model").is_none());
    assert!(check.get("raw_output").is_none());
    assert!(
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| {
                entry["obligation"] == obligation["id"] && entry["severity"] == "error"
            })
    );
}

#[test]
fn verify_oxiz_solves_typed_boolean_assertions_and_reports_counterexamples() {
    let source = "flow verify(flag: bool) { assert.prove(flag || !flag) }\n";
    let path = temp_arcw("verify-propositional-proof", source);
    let artifacts = tempfile::tempdir().unwrap();
    let smt_dir = artifacts.path().join("smt");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--backend", "oxiz", "--json"])
        .arg(&path)
        .arg("--emit-smt")
        .arg(&smt_dir)
        .output()
        .expect("arcw verifies a Boolean tautology through OxiZ");
    assert!(
        output.status.success(),
        "stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let [obligation] = report["obligations"].as_array().unwrap().as_slice() else {
        panic!("one exact condition obligation: {report}");
    };
    let [check] = report["solver_checks"].as_array().unwrap().as_slice() else {
        panic!("one actual solver check: {report}");
    };
    assert_eq!(obligation["kind"], "assertion_proof");
    assert_eq!(obligation["discharge"]["kind"], "solver");
    assert_eq!(check["backend"], "oxiz");
    assert_eq!(check["obligation"], obligation["id"]);
    assert_eq!(check["outcome"], "unsat");
    assert_eq!(check["required"], true);
    assert!(report["diagnostics"].as_array().unwrap().is_empty());
    let artifact = smt_dir.join(format!("{}.smt2", obligation["id"].as_str().unwrap()));
    let query = fs::read_to_string(&artifact).expect("emitted SMT-LIB input");
    assert_eq!(query.matches("(declare-const ").count(), 1);
    assert!(query.contains("(declare-const bool_0 Bool)"));
    assert!(query.contains("(check-sat)"));

    let path = temp_arcw(
        "verify-propositional-counterexample",
        concat!(
            "fn passthrough(flag: bool) -> bool { flag }\n",
            "flow verify(flag: bool) { assert.prove(flag, passthrough(flag)) }\n",
        ),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--backend", "oxiz", "--json"])
        .arg(&path)
        .output()
        .expect("arcw verifies the accepted assertion inputs");
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let [refuted, unsupported] = report["obligations"].as_array().unwrap().as_slice() else {
        panic!("both undischarged obligations remain: {report}");
    };
    let [check] = report["solver_checks"].as_array().unwrap().as_slice() else {
        panic!("only the representable condition reaches the backend: {report}");
    };
    assert_eq!(check["obligation"], refuted["id"]);
    assert_eq!(check["outcome"], "sat");
    assert_eq!(check["required"], true);
    assert_eq!(check["model"]["bool_0"], "false");
    assert_eq!(refuted["discharge"]["kind"], "missing");
    assert_eq!(unsupported["discharge"]["kind"], "missing");
    assert!(unsupported["smt"].is_null());
    assert!(
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["id"] == "verify.proof.unresolved"
                    && diagnostic["obligation"] == unsupported["id"]
            })
    );
}

#[test]
fn plan_json_reuses_proved_assertions_from_the_compiled_project() {
    let path = temp_arcw(
        "plan-proved-assertions",
        r"
fn carry<T>(value: T, flag: bool) -> T {
    assert.prove(flag || !flag);
    value
}

flow main() -> i64 {
    let flag = true;
    assert.prove(flag => flag);
    return carry(42i64, flag);
}

entry cli @entry.main { goto @flow.main }
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("plan")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw publishes the verified runtime plan");
    assert!(
        output.status.success(),
        "stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["verifier_obligations"], 2);
    assert_eq!(report["verifier_diagnostics"], 0);
}

#[test]
fn verify_json_reports_semantic_thread_join_conflict() {
    let conflict = r#"thread { if true { return 1i32 } else { return "bad" } }"#;
    let other = r#"thread { if true { return 2i32 } else { return "other" } }"#;
    for worker in [
        conflict.to_owned(),
        format!("if true {{ {conflict} }} else {{ {other} }}"),
    ] {
        let source = format!("flow thread_join {{ let worker = {worker} }}\n");
        let path = temp_arcw("verify-thread-join", &source);

        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("verify")
            .arg(&path)
            .arg("--mode")
            .arg("test")
            .arg("--json")
            .output()
            .expect("arcw verify runs");

        assert_eq!(output.status.code(), Some(1));
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("typed thread rejection is JSON");
        assert_eq!(report["version"], 1);
        assert_eq!(report["status"], "denied", "{report}");
        assert_eq!(report["stage"], "type-check", "{report}");
        let [row] = report["diagnostics"].as_array().unwrap().as_slice() else {
            panic!("expected the first conflicting child: {report}");
        };
        let diagnostic = &row["diagnostic"];
        assert_eq!(row["stage"], report["stage"]);
        assert_eq!(diagnostic["code"], "sema.callable.result_type");
        assert_eq!(diagnostic["severity"], "error");
        let span = &diagnostic["span"];
        assert_eq!(project_diagnostics::excerpt(&source, span), conflict);
        let labels = diagnostic["labels"].as_array().unwrap();
        let mut primary = labels.iter().filter(|label| label["style"] == "primary");
        assert_eq!(&primary.next().unwrap()["span"], span);
        assert!(primary.next().is_none());
        let mut values = labels
            .iter()
            .filter(|label| label["style"] == "secondary")
            .map(|label| {
                assert_eq!(label["span"]["source"], span["source"]);
                project_diagnostics::excerpt(&source, &label["span"])
            })
            .collect::<Vec<_>>();
        values.sort_unstable();
        assert_eq!(values, ["\"bad\"", "1i32"]);
        assert!(report.get("obligations").is_none());
        assert!(report.get("solver_checks").is_none());
    }
}

#[test]
fn verify_json_reports_effect_capability_obligation() {
    let path = temp_arcw(
        "verify-effect-capability",
        r"
signal current_flow: Watch<Ref<Flow>>

flow signal_writer
effects {}
{
    signal.set(@signal.current_flow, @flow.signal_writer)
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--mode")
        .arg("test")
        .arg("--json")
        .output()
        .expect("arcw verify runs");

    assert!(
        !output.status.success(),
        "missing effect capability should fail test-mode verification"
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["status"], "denied");
    assert_eq!(json["stage"], "type-check");
    assert_eq!(json["rejected_obligation_kind"], "effect_capability");
    let diagnostic = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["diagnostic"]["code"] == "AWF-EFX-001")
        .expect("original upper-bound source diagnostic");
    let span = &diagnostic["diagnostic"]["span"];
    let source = fs::read_to_string(&path).unwrap();
    assert_eq!(project_diagnostics::excerpt(&source, span), "effects {}");
    assert_eq!(&diagnostic["diagnostic"]["labels"][0]["span"], span);
    assert!(
        json.get("obligations").is_none(),
        "a denied seal is not an accepted verifier generation"
    );
}

#[test]
fn verify_json_accepts_effect_capability_from_flow_contract() {
    let path = temp_arcw(
        "verify-effect-contract",
        r"
signal current_flow: Watch<Ref<Flow>>

flow signal_writer
effects { signal.write }
{
    signal.set(@signal.current_flow, @flow.signal_writer)
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--mode")
        .arg("test")
        .arg("--json")
        .output()
        .expect("arcw verify runs");

    assert!(
        output.status.success(),
        "flow effects clause should discharge signal.write, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn verify_json_reports_invalid_proof_body() {
    let path = temp_arcw(
        "verify-proof-body",
        r"
proof requires_only() requires true = ()
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--mode")
        .arg("test")
        .arg("--json")
        .output()
        .expect("arcw verify runs");

    assert!(
        !output.status.success(),
        "invalid proof body should fail test-mode verification"
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("verification report is JSON");
    assert_eq!(report["policy"]["mode"], "test");
    let obligation = report["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "proof.requires_only.body")
        .expect("the original typed proof body remains unproved");
    assert_eq!(obligation["kind"], "proof_body");
    assert_eq!(obligation["discharge"]["kind"], "missing");
    assert!(!obligation["source"].is_null());
}

#[test]
fn verify_json_discharges_typed_proof_body_postconditions() {
    let path = temp_arcw(
        "verify-typed-proof-contracts",
        r"
proof nonnegative(value: i64)
requires value >= 0i64
ensures value >= 0i64
= ()

proof echo(value: bool) -> bool
ensures result == value
= value

proof excluded_middle(value: bool)
ensures value || !value
= ()

proof assert_from_contract(value: bool) requires value {
    assert.prove(value);
}

proof use_echo(value: bool) -> bool
ensures result == value
{
    let copied = echo(value);
    echo(copied);
    if copied { true } else { false }
}

fn require_true(value: bool) -> bool
requires value
ensures result == value
{ value }

proof guarded_helper(value: bool) -> bool
ensures result == value
{ if value { require_true(value) } else { false } }
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--backend", "emit", "--json"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    for name in [
        "nonnegative",
        "echo",
        "excluded_middle",
        "assert_from_contract",
        "use_echo",
        "guarded_helper",
    ] {
        let id = format!("proof.{name}.body");
        let obligation = report["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|obligation| obligation["id"] == id)
            .unwrap();
        assert_eq!(obligation["kind"], "proof_body");
        assert_eq!(obligation["discharge"]["kind"], "formal_proof");
        assert_eq!(obligation["discharge"]["id"], name);
        assert_eq!(obligation["smt"]["name"], id);
        let proof = report["proofs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|proof| proof["id"] == name)
            .unwrap();
        assert!(proof["source"].is_object());
        assert_eq!(obligation["source"], proof["source"]);
        assert_eq!(proof["trust"]["kind"], "verified");
    }
}

#[test]
fn verify_oxiz_discharges_checked_integer_proof_bodies() {
    let path = temp_arcw(
        "verify-integer-proof-bodies",
        r"
proof increment(value: u8) -> u8
requires value < 255u8
ensures result > value
= value + 1u8

proof increment_wide(value: i64) -> i64
requires value < 9223372036854775807i64
ensures result > value
= value + 1i64

proof add_commutes(a: u64, b: u64) -> u64
requires a <= 18446744073709551615u64 - b
ensures result == b + a
= a + b

proof ground_sum() -> i64
ensures result == 42i64
= 40i64 + 2i64
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--backend", "oxiz", "--json"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    for name in ["increment", "increment_wide", "add_commutes", "ground_sum"] {
        let id = format!("proof.{name}.body");
        let obligation = report["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap();
        assert_eq!(obligation["discharge"]["kind"], "solver");
        assert_eq!(obligation["smt"]["logic"], "qf_lia");
        let solver = report["solver_checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["obligation"] == id)
            .unwrap();
        assert_eq!(solver["backend"], "oxiz");
        assert_eq!(solver["outcome"], "unsat");
        assert!(
            report["proofs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| { row["id"] == name && row["trust"]["kind"] == "verified" })
        );
    }
}

#[test]
fn verify_json_preserves_trusted_proof_metadata_and_enforces_policy() {
    let source = r#"
#[verify.trusted(reason = "  signed\nmanifest  ")]
proof signed_manifest() = ()
proof ordinary() = ()
"#;
    let path = temp_arcw("verify-trusted-proof", source);
    let run = |mode| {
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["verify", "--mode", mode, "--json"])
            .arg(&path)
            .output()
            .expect("arcw verifies the proof declarations")
    };
    let dev = run("dev");
    let release = run("release");

    for (output, allows_trust) in [(dev, true), (release, false)] {
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.success(), allows_trust, "{report}");
        assert_eq!(report["policy"]["allow_trusted_proofs"], allows_trust);
        let proofs = report["proofs"].as_array().unwrap();
        let trusted = proofs
            .iter()
            .find(|proof| proof["id"] == "signed_manifest")
            .unwrap();
        let ordinary = proofs
            .iter()
            .find(|proof| proof["id"] == "ordinary")
            .unwrap();
        assert_eq!(trusted["trust"]["kind"], "trusted");
        assert_eq!(trusted["trust"]["reason"], "  signed\nmanifest  ");
        assert_eq!(ordinary["trust"]["kind"], "pending");
        let attribute = &trusted["trust"]["source"];
        let start = usize::try_from(attribute["start"].as_u64().unwrap()).unwrap();
        let end = usize::try_from(attribute["end"].as_u64().unwrap()).unwrap();
        assert_eq!(
            &source[start..end],
            r#"#[verify.trusted(reason = "  signed\nmanifest  ")]"#
        );
        let body = report["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|obligation| obligation["id"] == "proof.signed_manifest.body")
            .unwrap();
        assert_eq!(body["discharge"]["kind"], "missing");

        let trust_diagnostics: Vec<_> = report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|diagnostic| diagnostic["id"] == "verify.proof.trust_disallowed")
            .collect();
        if allows_trust {
            assert!(trust_diagnostics.is_empty());
        } else {
            let [diagnostic] = trust_diagnostics.as_slice() else {
                panic!("expected one trust policy diagnostic: {report}");
            };
            assert_eq!(diagnostic["severity"], "error");
            assert_eq!(diagnostic["source"], *attribute);
        }
    }
}

#[test]
fn verify_json_reports_direct_and_transitive_trusted_proof_dependencies() {
    let source = r#"
#[verify.trusted(reason = "signed manifest")]
proof origin() = ()
proof middle() { origin(); origin(); }
proof outer() { middle(); }
fn helper() { origin(); }
fn unrelated() { origin(); }
proof via_function() { helper(); }
proof separate() = ()
"#;
    let path = temp_arcw("proof-trust-dependency", source);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "dev", "--json"])
        .arg(&path)
        .output()
        .expect("arcw verifies typed proof dependencies");

    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{report}");
    let proofs = report["proofs"].as_array().unwrap();
    for (name, expected) in [
        ("origin", None),
        ("middle", Some("origin")),
        ("outer", Some("origin")),
        ("via_function", Some("origin")),
        ("separate", None),
    ] {
        let proof = proofs.iter().find(|proof| proof["id"] == name).unwrap();
        let dependencies = &proof["trusted_dependencies"];
        match expected {
            Some(id) => assert_eq!(dependencies, &serde_json::json!([id])),
            None => assert!(dependencies.is_null(), "{proof}"),
        }
    }
    let body = report["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|obligation| obligation["id"] == "proof.outer.body")
        .unwrap();
    assert_eq!(body["discharge"]["kind"], "missing");
}

#[test]
fn verify_json_reports_unknown_proof_dependency() {
    let source = r"
proof missing_dependency() {
    missing();
}
";
    let path = temp_arcw("verify-proof-dependency", source);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--mode")
        .arg("test")
        .arg("--json")
        .output()
        .expect("arcw verify runs");

    assert!(
        !output.status.success(),
        "unknown proof dependency should fail test-mode verification"
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("denied proof report is JSON");
    assert_eq!(report["version"], 1);
    assert_eq!(report["status"], "denied");
    assert_eq!(report["stage"], "type-check");
    let diagnostic = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["diagnostic"]["code"] == "sema.call.unknown_target")
        .expect("the proof call retains its checker-owned unknown target");
    let diagnostic = &diagnostic["diagnostic"];
    let start = usize::try_from(diagnostic["span"]["start"].as_u64().unwrap()).unwrap();
    let end = usize::try_from(diagnostic["span"]["end"].as_u64().unwrap()).unwrap();
    assert_eq!(&source[start..end], "missing");
    assert!(
        diagnostic["labels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|label| label["style"] == "primary")
    );
    assert!(
        report.get("obligations").is_none(),
        "an unknown proof call must not publish an accepted verifier generation"
    );
}

#[test]
fn verify_json_respects_semantic_defer_cancel_discharge() {
    let path = temp_arcw(
        "verify-cancel-defer",
        r#"
character alice {
    display = "Alice"
}

flow cancel_cleanup {
    @<character.alice>()[待って。[p]]
    with:
        init:
            'line.focus <- true
        defer on completed:
            'line.focus? |> drop_optional(^)
        defer on cancelled:
            'line.focus? |> drop_optional(^)
        cancel on input(.SkipLine) { out () }
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--mode")
        .arg("test")
        .arg("--json")
        .output()
        .expect("arcw verify runs");

    assert!(
        output.status.success(),
        "typed completed and cancelled cleanup should verify, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["policy"]["mode"], "test");
    assert!(report["diagnostics"].as_array().unwrap().is_empty());
    assert!(report["obligations"].as_array().unwrap().is_empty());
}

#[test]
fn verify_json_preserves_the_checked_unsafe_audit_reason() {
    let path = temp_arcw(
        "verify-unsafe-audit-reason",
        r#"
flow main {
    unsafe lifetime @unsafe.cache reason = "  audit\ncontext  " {
        /// SAFETY: this fixture exercises the audit header.
    }
}
"#,
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--json"])
        .arg(&path)
        .output()
        .expect("arcw verifies checked audit metadata");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let [audit] = report["unsafe_audits"].as_array().unwrap().as_slice() else {
        panic!("one checked audit header: {report}");
    };
    assert_eq!(audit["id"], "unsafe.cache");
    assert_eq!(audit["has_reason"], true);
    assert_eq!(audit["reason"], "  audit\ncontext  ");
    assert_eq!(audit["has_safety_doc"], true);
    assert!(audit["source"]["source"]["id"].is_string());
}

#[test]
fn unsafe_json_lists_audit_regions() {
    let path = temp_arcw(
        "unsafe-audit",
        r#"
flow audit {
    unsafe lifetime @unsafe.cache reason = "owned local" {
        /// SAFETY: the owned summary stays inside this block.
        let summary = "owned summary"
    }
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("unsafe")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw unsafe runs");

    assert!(
        output.status.success(),
        "unsafe listing should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let audits: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let [audit] = audits.as_array().unwrap().as_slice() else {
        panic!("one checked audit region: {audits}");
    };
    assert_eq!(audit["id"], "unsafe.cache");
    assert_eq!(audit["has_reason"], true);
    assert_eq!(audit["reason"], "owned local");
    assert_eq!(audit["has_safety_doc"], true);
    assert!(audit["source"]["source"]["id"].is_string());
}

#[test]
fn plan_json_lists_runtime_task_graph() {
    let path = runtime_plan_fixture_path();

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("plan")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw plan runs");

    assert!(
        output.status.success(),
        "plan listing should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = cli_report(&output);
    let lines = json["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["child_tasks"], 2);
    let children = lines[0]["root"]["children"][0]["children"]
        .as_array()
        .unwrap();
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["task"]["trigger"], "immediate");
    assert_eq!(children[1]["task"]["trigger"], "mark 1");
    let catalog = &json["dialogue_content_catalog"];
    let decoded: arcweft_text_model::DialogueContentCatalog =
        serde_json::from_value(catalog.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), *catalog);
    let dialogue_content = catalog["records"]
        .as_array()
        .and_then(|catalog| catalog.first())
        .expect("plan JSON includes dialogue content catalog");
    let templates = catalog["templates"]
        .as_array()
        .expect("plan includes the canonical typed content templates");
    let template = templates
        .iter()
        .find(|template| {
            template["id"] == dialogue_content["template"]
                && template["digest"] == dialogue_content["template_digest"]
        })
        .expect("line selects its exact content authority");
    let nodes = template["content"]["nodes"].as_array().unwrap();
    let source = fs::read_to_string(&path).unwrap();
    assert_plan_style_scope(&nodes[0], dialogue_content, &source, "color", "#202122");
    assert_plan_style_scope(
        &nodes[0]["body"][1],
        dialogue_content,
        &source,
        "color",
        "#404142",
    );
    assert_eq!(nodes[0]["body"][0]["text"], "先");
    assert_eq!(nodes[0]["body"][2]["text"], "後");
    assert_plan_style_scope(
        &nodes[1],
        dialogue_content,
        &source,
        "layout",
        "ruby_size=14px",
    );
    assert_eq!(nodes[1]["body"][0]["kind"], "ruby");
    assert_plan_style_scope(&nodes[2], dialogue_content, &source, "color", "#505152");
}

fn runtime_plan_fixture_path() -> crate::fixture_source::TemporarySource {
    temp_arcw(
        "runtime-plan",
        r##"
pub view PlanDialogue(dialogue: DialogueView) {
    Panel {
        Text(dialogue.character.display_name)
        RichText(dialogue.content)
    }
}

pub character alice {
    display = "Alice"
}

flow plan {
    alice()[#color(rgb("#202122"))[先#color(rgb("#404142"))[中]後]#layout(.ruby_over, ruby_size=14px)[|[待](ま)]#color(rgb("#505152"))[って。][mark @.release][p]]
    with:
        thread motion:
            wait(0.1s)
        on mark(@.release):
            log.info("release")
}
"##,
    )
}

#[test]
fn plan_json_keeps_indented_thread_and_mark_children() {
    let path = temp_arcw(
        "line-thread-indent",
        r#"
pub character alice { display = "Alice" }
flow plan {
    alice()[Hello[mark @.release][p]]
    with:
        thread motion:
            wait(0.1s)
        on mark(@.release):
            log.info("release")
}
"#,
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("plan")
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let lines = report["lines"]
        .as_array()
        .expect("typed line-plan summaries");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["child_tasks"], 2);
    let children = lines[0]["root"]["children"][0]["children"]
        .as_array()
        .expect("the Thread and mark handler start together");
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["task"]["trigger"], "immediate");
    assert_eq!(children[0]["task"]["scope"]["node"]["effect"], "1 flow ops");
    assert_eq!(children[1]["task"]["trigger"], "mark 1");
}

fn assert_plan_style_scope(
    scope: &serde_json::Value,
    line: &serde_json::Value,
    source: &str,
    kind: &str,
    authored_value: &str,
) {
    use arcweft_text_model::{CheckedLength, RichTextColor, RichTextStyle};
    assert_eq!(scope["kind"], "scope");
    assert_eq!(scope["style"]["kind"], kind);
    let style: RichTextStyle = serde_json::from_value(scope["style"].clone()).unwrap();
    match (authored_value, style) {
        ("#202122", RichTextStyle::Color { value }) => assert_eq!(
            value,
            RichTextColor::Rgba8 {
                value: [32, 33, 34, 255]
            }
        ),
        ("#404142", RichTextStyle::Color { value }) => assert_eq!(
            value,
            RichTextColor::Rgba8 {
                value: [64, 65, 66, 255]
            }
        ),
        ("#505152", RichTextStyle::Color { value }) => assert_eq!(
            value,
            RichTextColor::Rgba8 {
                value: [80, 81, 82, 255]
            }
        ),
        ("ruby_size=14px", RichTextStyle::Layout { layout }) => {
            assert_eq!(layout.ruby_font_size, Some(CheckedLength::px(14_000)));
            assert_eq!(
                layout.ruby_position,
                Some(arcweft_text_model::RichTextRubyPosition::Over)
            );
        }
        other => panic!("unexpected typed style: {other:?}"),
    }
    assert_eq!(scope["origin"]["kind"], "authored");
    let origin = &scope["origin"]["source"];
    assert_eq!(
        origin["source"], line["source"],
        "exact product source/revision/length"
    );
    let start = usize::try_from(origin["start"].as_u64().unwrap()).unwrap();
    let end = usize::try_from(origin["end"].as_u64().unwrap()).unwrap();
    let authored = source
        .get(start..end)
        .expect("bounded original UTF-8 byte coordinates");
    assert!(
        authored.contains(authored_value),
        "source-backed style: {authored:?}"
    );
}
fn assert_budgeted_dialogue_prefix(output: &std::process::Output, expected_statuses: &[&str]) {
    assert!(
        output.status.success(),
        "bounded dialogue run succeeds: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("typed runtime report");
    assert_eq!(report["executor"], "bytecode_vm", "{report}");
    assert_eq!(report["outcome"], "pending", "{report}");
    let steps = report["steps"].as_array().expect("runtime steps");
    assert_eq!(steps.len(), expected_statuses.len(), "{report}");
    for (index, (step, status)) in steps.iter().zip(expected_statuses).enumerate() {
        assert_eq!(step["index"], index, "{report}");
        assert_eq!(step["fiber_status"]["kind"], *status, "{report}");
        assert_eq!(step["stop_reason"], "OneOp", "{report}");
        assert_eq!(step["stats"]["executed_ops"], 1, "{report}");
        assert_eq!(step["stats"]["child_fibers"], 0, "{report}");
        for field in [
            "diagnostics",
            "flow_events",
            "line_effects",
            "task_requests",
        ] {
            assert_eq!(step[field], serde_json::json!([]), "{field}: {report}");
        }
    }
    assert_eq!(report["native_io"]["completed_tasks"], 0, "{report}");
    for field in ["submitted", "dispatched", "completed", "in_flight"] {
        assert_eq!(
            report["native_io"]["scheduler"][field], 0,
            "{field}: {report}"
        );
    }
}

#[test]
fn run_json_steps_runtime_plan() {
    let path = temp_arcw(
        "runtime-run",
        r"
entry cli @entry.run { goto @flow.run }

pub character alice {
}

enum RunOutcome { Done }

flow run() -> Unit {
    @<character.alice>()[待って。[p]]
    with:
        out RunOutcome.Done
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.run"])
        .arg("--steps")
        .arg("2")
        .arg("--json")
        .output()
        .expect("arcw run runs");

    assert_budgeted_dialogue_prefix(&output, &["running", "dialogue"]);
}

#[test]
fn run_json_can_select_aot_executor() {
    let path = temp_arcw(
        "runtime-run-aot",
        r#"
entry cli @entry.run { goto @flow.run }

flow run() -> String {
    log.info("aot")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.run"])
        .arg("--executor")
        .arg("aot")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--json")
        .output()
        .expect("arcw run runs with AOT executor");

    assert!(
        output.status.success(),
        "AOT run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["executor"], "aot");
    assert_eq!(report["executor_stats"]["aot_fast_path_ops"], 2);
    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["return_value"], "done");
}

#[test]
fn run_json_modes_and_budget_drive_engine_step_boundary() {
    let path = temp_arcw(
        "runtime-step-modes",
        r#"
entry cli @entry.run { goto @flow.run }

flow run() -> String {
    log.info("first")
    log.info("second")
    return "done"
}
"#,
    );

    let run = |mode, budget| {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("run")
            .arg(&path)
            .args([
                "--entry",
                "entry.run",
                "--mode",
                mode,
                "--steps",
                "1",
                "--max-ops",
                budget,
                "--json",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report = cli_report(&output);
        assert_eq!(report["steps"].as_array().unwrap().len(), 1);
        report
    };
    for (mode, budget, reason) in [("one-op", "8", "OneOp"), ("drain", "1", "BudgetExhausted")] {
        let prefix = run(mode, budget);
        assert_eq!(prefix["outcome"], "pending");
        let step = &prefix["steps"][0];
        assert_eq!(step["stop_reason"], reason);
        assert_eq!(step["stats"]["executed_ops"], 1);
        assert_eq!(step["fiber_status"]["kind"], "running");
        assert_eq!(
            step["observations"]["logs"],
            serde_json::json!([
                { "level": "info", "message": "first" }
            ])
        );
    }
    let drain = run("drain", "8");
    assert_eq!(drain["steps"][0]["stop_reason"], "Done");
    assert_eq!(drain["steps"][0]["stats"]["executed_ops"], 3);
    assert_eq!(drain["outcome"], "completed");
    assert_eq!(drain["return_value"], "done");
}

#[test]
fn profile_json_can_select_aot_executor_without_absolute_source() {
    let path = temp_arcw(
        "profile-aot",
        r#"
entry cli @entry.profile { goto @flow.profile }

flow profile() -> String {
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("profile")
        .arg(&path)
        .arg("--entry")
        .arg("entry.profile")
        .arg("--executor")
        .arg("aot")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw profile runs with AOT executor");

    assert!(
        output.status.success(),
        "AOT profile should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = source_report(&output, &path);
    assert_eq!(json["runtime"]["executor"], "aot");
    assert_eq!(json["runtime"]["executor_stats"]["aot_fast_path_ops"], 1);
    assert_eq!(
        json["phases"]
            .as_array()
            .and_then(|phases| phases.last())
            .and_then(|phase| phase["name"].as_str()),
        Some("run")
    );
}

#[test]
fn profile_json_reports_runtime_math_backend_selection() {
    let path = temp_arcw(
        "profile-math-backend",
        r#"
entry cli @entry.profile { goto @flow.profile }

flow profile() -> String {
    log.info("profile math")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("profile")
        .arg(&path)
        .arg("--entry")
        .arg("entry.profile")
        .arg("--math-backend")
        .arg("ndarray")
        .arg("--math-wgpu-min-elements")
        .arg("4096")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw profile runs with explicit math backend");

    assert!(
        output.status.success(),
        "math backend profile should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("profile output is structured JSON");
    let pure_config = &json["runtime"]["executor_stats"]["pure_config"];
    assert_eq!(pure_config["math_backend"], "ndarray");
    assert_eq!(pure_config["math_wgpu_min_elements"], 4096);
    assert_path_absent(&json, &std::env::temp_dir());
}

#[test]
fn run_json_executes_math_intrinsic_with_cli_matrix_bindings() {
    let path = temp_arcw(
        "runtime-math-bindings",
        r"
flow math(lhs: MatrixF32, rhs: MatrixF32) -> MatrixF32 {
    let product = math.matmul_f32(lhs, rhs)
    return product
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .arg("--flow")
        .arg("flow.math")
        .arg("--math-backend")
        .arg("glam")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--value")
        .arg("lhs=matrix/f32/4x4:1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1")
        .arg("--value")
        .arg("rhs=matrix/f32/4x4:2,0,0,0,0,2,0,0,0,0,2,0,0,0,0,2")
        .arg("--json")
        .output()
        .expect("arcw run executes math intrinsic with CLI matrix bindings");

    assert!(
        output.status.success(),
        "runtime math run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("run output is structured JSON");
    assert_eq!(
        json["executor_stats"]["pure_config"]["math_backend"],
        "glam"
    );
    let math = &json["executor_stats"]["math"];
    assert_eq!(math["glam_calls"], 1);
    assert_eq!(math["bytes_borrowed"], 128);
    assert_eq!(math["bytes_copied"], 0);
    assert_eq!(math["last_backend"], "glam");
    let pure = &json["steps"][0]["stats"]["pure"];
    assert_eq!(pure["math_calls"], 1);
    assert_eq!(pure["math_accelerated_calls"], 1);
    assert_eq!(json["outcome"], "completed");
    assert_eq!(json["return_value"], "matrix/f32/4x4");
    assert_path_absent(&json, &std::env::temp_dir());
}

#[test]
fn run_json_executes_f64_math_intrinsic_with_cli_matrix_bindings() {
    let path = temp_arcw(
        "runtime-math-f64-bindings",
        r"
flow math_f64(lhs: MatrixF64, rhs: MatrixF64) -> MatrixF64 {
    let product = math.matmul_f64(lhs, rhs)
    return product
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .arg("--flow")
        .arg("flow.math_f64")
        .arg("--math-backend")
        .arg("ndarray")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--value")
        .arg("lhs=matrix/f64/2x2:1.5,2,3.25,4.5")
        .arg("--value")
        .arg("rhs=matrix/f64/2x2:5,6.5,7,8.25")
        .arg("--json")
        .output()
        .expect("arcw run executes f64 math intrinsic with CLI matrix bindings");

    assert!(
        output.status.success(),
        "runtime f64 math run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("run output is structured JSON");
    assert_eq!(
        json["executor_stats"]["pure_config"]["math_backend"],
        "ndarray"
    );
    let math = &json["executor_stats"]["math"];
    assert_eq!(math["ndarray_calls"], 1);
    assert_eq!(math["bytes_borrowed"], 64);
    assert_eq!(math["bytes_copied"], 0);
    assert_eq!(math["last_backend"], "ndarray");
    let pure = &json["steps"][0]["stats"]["pure"];
    assert_eq!(pure["math_calls"], 1);
    assert_eq!(pure["math_accelerated_calls"], 1);
    assert_eq!(pure["arg_bytes_borrowed"], 64);
    assert_eq!(pure["result_bytes_copied"], 32);
    assert_eq!(json["outcome"], "completed");
    assert_eq!(json["return_value"], "matrix/f64/2x2");
    assert_path_absent(&json, &std::env::temp_dir());
}

#[test]
fn verify_types_json_reports_type_and_runtime_validation_without_absolute_source() {
    let path = temp_arcw(
        "verify-types",
        r#"
entry cli @entry.verify_types { goto @flow.verify_types }

flow verify_types() -> String {
    log.info("verify types")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify-types")
        .arg(&path)
        .args(["--entry", "entry.verify_types"])
        .arg("--run")
        .arg("--executor")
        .arg("aot")
        .arg("--max-ops")
        .arg("8")
        .arg("--json")
        .output()
        .expect("arcw verify-types runs");

    assert!(
        output.status.success(),
        "verify-types should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = source_report(&output, &path);
    assert_verify_types_json_summary(&report);
}

#[test]
fn profile_json_reports_phase_timings_and_runtime_stats_without_absolute_source() {
    let path = temp_arcw(
        "profile-json",
        r#"
entry cli @entry.profile { goto @flow.profile }

flow profile() -> String {
    log.info("profile")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("profile")
        .arg(&path)
        .arg("--entry")
        .arg("entry.profile")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw profile runs");

    assert!(
        output.status.success(),
        "profile should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = source_report(&output, &path);
    assert_profile_json_summary(&report);
    assert_eq!(report["profile"]["schema"], 1);
    for phase in [
        "parse_and_lower",
        "semantic_analysis",
        "verification",
        "view_lowering",
        "runtime_plan",
        "product_bytecode",
        "runtime_execution",
    ] {
        assert!(
            report["profile"]["phases"][phase]["samples"]
                .as_u64()
                .unwrap()
                >= 1,
            "{phase}"
        );
    }
    assert_eq!(report["profile"]["runtime"]["steps"], 1);
}

#[test]
fn profile_json_runs_native_file_tasks_without_absolute_source() {
    let dir = temp_dir("profile-native-file-task");
    let source_path = dir.path().join("profile.arcw");
    let save_dir = dir.path().join(".arcweft").join("save");
    fs::create_dir_all(&save_dir).expect("create virtual save root");
    fs::write(save_dir.join("input.txt"), "profile-native-ok").expect("seed virtual input");
    fs::write(
        &source_path,
        r#"
extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }
entry cli @entry.profile_io { goto @flow.profile_io }
flow profile_io() -> String effects { fs.read(save), fs.write(save) } {
    let text = match (await fs.read_text(path.save("input.txt"))) { .Ok(text) => text, .Err(_) => "read_failed" }
    let output = match (await fs.write_text(path.save("output.txt"), text.to_string())) { .Ok(_) => text, .Err(_) => "write_failed" }
    return output
}
"#,
    )
    .expect("write native profile fixture");

    let prefix = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("profile")
        .arg(&source_path)
        .args([
            "--entry",
            "entry.profile_io",
            "--mode",
            "drain",
            "--steps",
            "5",
            "--max-ops",
            "1",
            "--json",
        ])
        .output()
        .expect("arcw profile observes its original five-operation prefix");
    assert!(
        prefix.status.success(),
        "{}",
        String::from_utf8_lossy(&prefix.stderr)
    );
    let prefix: serde_json::Value = serde_json::from_slice(&prefix.stdout).unwrap();
    let prefix_steps = prefix["runtime"]["steps"].as_array().unwrap();
    assert_eq!(prefix_steps.len(), 5);
    assert!(
        prefix_steps
            .iter()
            .all(|step| step["stats"]["executed_ops"] == 1)
    );
    for (step, id) in [(0, "path.save"), (4, "path.save.1")] {
        assert_eq!(
            prefix_steps[step]["fiber_status"],
            serde_json::json!({"kind": "host_call", "id": id})
        );
    }
    assert_eq!(prefix["runtime"]["outcome"], "pending");
    assert_eq!(prefix["runtime"]["native_io"]["completed_tasks"], 3);
    assert_eq!(prefix["runtime"]["native_io"]["completed_host_calls"], 2);
    assert_eq!(prefix["profile"]["runtime"]["executed_ops"], 5);
    assert!(
        prefix["profile"]["runtime"]["host_requests"]
            .as_u64()
            .unwrap()
            >= 2
    );
    assert_eq!(prefix["profile"]["phases"]["host_ingress"]["samples"], 5);
    assert_eq!(prefix["runtime"]["native_io"]["scheduler"]["submitted"], 1);
    assert_eq!(prefix["runtime"]["native_io"]["read_ops"], 1);
    assert_eq!(prefix["runtime"]["native_io"]["write_ops"], 0);
    assert_eq!(prefix["runtime"]["native_io"]["bytes_read"], 17);
    assert_eq!(prefix["runtime"]["native_io"]["bytes_written"], 0);
    assert!(!save_dir.join("output.txt").exists());

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("profile")
        .arg(&source_path)
        .arg("--entry")
        .arg("entry.profile_io")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("32")
        .args(["--max-ops", "1"])
        .arg("--json")
        .output()
        .expect("arcw profile runs native file task");

    assert!(
        output.status.success(),
        "native file task profile should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, dir.path());
    assert_eq!(json["source"], "profile.arcw");
    let runtime = &json["runtime"];
    assert_eq!(runtime["return_value"], "profile-native-ok");
    let steps = runtime["steps"].as_array().unwrap();
    assert!(steps.len() <= 32);
    assert!(
        steps
            .iter()
            .all(|step| step["stats"]["executed_ops"].as_u64().unwrap() <= 1)
    );
    assert_eq!(
        steps
            .iter()
            .map(|step| step["stats"]["task_events_in"].as_u64().unwrap())
            .sum::<u64>(),
        2
    );
    let native_io = &runtime["native_io"];
    assert_eq!(native_io["completed_tasks"], 4);
    assert_eq!(native_io["completed_host_calls"], 2);
    assert_eq!(native_io["failed_tasks"], 0);
    assert_eq!(native_io["scheduler"]["submitted"], 2);
    assert_eq!(native_io["scheduler"]["dispatched"], 2);
    assert_eq!(native_io["scheduler"]["completed"], 2);
    assert_eq!(native_io["scheduler"]["max_in_flight"], 1);
    assert_eq!(native_io["read_ops"], 1);
    assert_eq!(native_io["write_ops"], 1);
    assert_eq!(native_io["bytes_read"], 17);
    assert_eq!(native_io["bytes_written"], 17);
    assert_eq!(
        fs::read_to_string(save_dir.join("output.txt")).expect("read virtual output"),
        "profile-native-ok"
    );
}

#[test]
fn cli_json_selects_cli_entry_and_binds_args() {
    let path = temp_arcw(
        "cli-entry",
        r"
extern capability cli {
    fn args() -> Vec<String>
}

entry cli @entry.main { goto @flow.main }

flow main() -> Vec<String> {
    return cli.args()
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("cli")
        .arg(&path)
        .args(["--entry", "entry.main"])
        .arg("--json")
        .arg("--steps")
        .arg("2")
        .arg("--")
        .arg("one")
        .arg("two")
        .output()
        .expect("arcw cli runs");
    assert!(
        output.status.success(),
        "cli run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["executor"], "bytecode_vm");
    assert_eq!(report["native_io"]["completed_tasks"], 1);
    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["return_value"], "seq/values/2");
}

#[test]
fn run_explicit_flow_library_preserves_selection_without_public_entry() {
    let path = temp_arcw(
        "explicit-flow-library",
        r#"
flow main() -> String {
    return "unselected"
}
flow opening() -> String {
    return "selected"
}
"#,
    );
    for executor in ["bytecode-vm", "aot"] {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("run")
            .arg(&path)
            .args([
                "--flow",
                "flow.opening",
                "--executor",
                executor,
                "--steps",
                "1",
                "--json",
            ])
            .output()
            .expect("explicit Flow library executes");
        assert!(
            output.status.success(),
            "{executor} Flow library failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("explicit Flow library reports JSON");
        assert_eq!(report["outcome"], "completed", "{report}");
        assert_eq!(report["return_value"], "selected", "{report}");
    }
    let missing_entry = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.missing", "--json"])
        .output()
        .expect("missing public entry is rejected");
    assert_eq!(missing_entry.status.code(), Some(1), "{missing_entry:?}");
    assert!(missing_entry.stdout.is_empty());
}

#[test]
fn run_flow_values_are_sealed_once_by_parameter_coordinate() {
    let path = temp_arcw(
        "explicit-flow-value",
        r#"
flow choose(first: i64, second: i64) -> i64 {
    return first
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .arg("--flow")
        .arg("flow.choose")
        .arg("--value")
        .arg("second=22")
        .arg("--value")
        .arg("first=11")
        .arg("--steps")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw run invokes an explicitly selected Flow");

    assert!(
        output.status.success(),
        "explicit Flow invocation should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["return_value"], "11");
}

#[test]
fn run_flow_values_reject_incomplete_or_ambiguous_external_inventory() {
    let path = temp_arcw(
        "explicit-flow-invalid-values",
        r#"
flow choose(first: i64, second: i64) -> i64 {
    return first
}
"#,
    );
    let run = |bindings: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command
            .arg("run")
            .arg(&path)
            .args(["--flow", "flow.choose", "--steps", "1", "--json"]);
        for binding in bindings {
            command.arg("--value").arg(binding);
        }
        command.output().unwrap()
    };
    let valid = run(&["first=11", "second=22"]);
    assert!(valid.status.success(), "{valid:?}");
    for bindings in [
        &["first=11"][..],
        &["first=11", "first=12", "second=22"],
        &["first=11", "second=22", "third=33"],
        &["first=not-an-integer", "second=22"],
    ] {
        let output = run(bindings);
        assert_eq!(output.status.code(), Some(2), "{bindings:?}: {output:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn run_json_executes_native_file_tasks_through_bytecode_vm() {
    let dir = temp_dir("native-file-task");
    let source_path = dir.path().join("main.arcw");
    let save_dir = dir.path().join(".arcweft").join("save");
    fs::create_dir_all(&save_dir).expect("create virtual save root");
    fs::write(save_dir.join("input.txt"), "native-ok").expect("seed virtual input");
    fs::write(
        &source_path,
        r#"
extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { fs.read(save), fs.write(save) } {
    let text = match (await fs.read_text(path.save("input.txt"))) { .Ok(text) => text, .Err(_) => "read_failed" }
    let output = match (await fs.write_text(path.save("output.txt"), text.to_string())) { .Ok(_) => text, .Err(_) => "write_failed" }
    return output
}
"#,
    )
    .expect("write native file task fixture");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&source_path)
        .args(["--entry", "entry.main"])
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("256")
        .arg("--json")
        .output()
        .expect("arcw run executes native file tasks");

    assert!(
        output.status.success(),
        "native file task run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["executor"], "bytecode_vm");
    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["return_value"], "native-ok");
    let events = report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["stats"]["task_events_in"].as_u64().unwrap())
        .sum::<u64>();
    assert_eq!(events, 2);
    assert_native_file_copy(&report["native_io"], 9);
    assert_eq!(
        fs::read_to_string(save_dir.join("output.txt")).expect("read virtual output"),
        "native-ok"
    );
}

#[test]
fn bundle_json_packages_save_files_and_run_bundle_executes_native_file_tasks() {
    let fixture = bundle_native_file_fixture();
    let package = run_bundle_package_command(&fixture);
    assert_bundle_package_output(&fixture, &package);
    let run = run_bundle_fixture_command(&fixture);
    assert_eq!(
        run["bytecode_instructions"],
        package["bytecode_instructions"]
    );
    assert_eq!(run["adapter_manifests"], package["adapter_manifests"]);
    assert_bundle_execution(&run);
    assert_eq!(run["source"], "main.arcw");
    assert_eq!(run["outcome"], "completed");
    assert_eq!(run["return_value"], "bundle-ok");
    assert_native_file_copy(&run["native_io"], 9);
}

#[test]
fn run_bundle_rejects_image_asset_metadata_mismatch_before_execution() {
    let fixture = bundle_native_file_fixture();
    run_bundle_package_command(&fixture);
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("run-bundle")
            .arg(&fixture.bundle_path)
            .args(["--entry", "entry.main", "--steps", "1", "--json"])
            .output()
            .unwrap()
    };
    let control = run();
    assert!(control.status.success(), "{control:?}");
    let mut bundle = arcweft_bundle::ArcweftBundle::from_format_slice(
        arcweft_bundle::BundleFormat::Awfb,
        &fs::read(&fixture.bundle_path).expect("bundle AWFB is written"),
    )
    .expect("the original bundle decodes through its owning AWFB codec");
    let logo_bytes = bundle
        .image_asset_bytes("asset.view.logo")
        .expect("the logo has a valid packaged virtual file reference")
        .expect("the logo bytes are included")
        .to_vec();
    let logo = bundle
        .image_assets
        .iter_mut()
        .find(|asset| asset.id == "asset.view.logo")
        .expect("static webp image asset is present");
    assert_eq!(logo.animation, arcweft_bundle::BundleImageAnimation::Static);
    assert_eq!(logo.format, arcweft_bundle::BundleImageFormat::WebP);
    logo.animation = arcweft_bundle::BundleImageAnimation::Animated;
    let mutated = bundle
        .to_format_bytes(arcweft_bundle::BundleFormat::Awfb)
        .expect("the contradictory declared image metadata canonically encodes");
    let decoded = arcweft_bundle::ArcweftBundle::from_format_slice(
        arcweft_bundle::BundleFormat::Awfb,
        &mutated,
    )
    .expect("the canonical artifact retains the declared metadata before runtime validation");
    assert_eq!(
        decoded.image_asset("asset.view.logo").unwrap().animation,
        arcweft_bundle::BundleImageAnimation::Animated,
    );
    assert_eq!(
        decoded
            .image_asset_bytes("asset.view.logo")
            .unwrap()
            .unwrap(),
        logo_bytes.as_slice(),
        "only the declared animation changes; the actual static image bytes remain intact",
    );
    assert_eq!(
        decoded.product_awbc_program(),
        bundle.product_awbc_program()
    );
    fs::write(&fixture.bundle_path, mutated).expect("mutated canonical AWFB is written");

    let denied = run();
    assert_eq!(denied.status.code(), Some(1), "{denied:?}");
    assert!(
        denied.stdout.is_empty(),
        "no execution report for a rejected bundle"
    );
}

#[test]
fn bundle_json_packages_image_animation_sample_assets_and_run_bundle_validates_them() {
    let dir = temp_dir("bundle-image-animation-sample");
    let source_path = workspace_root().join("samples/image-animation.arcw");
    let bundle_path = dir.path().join("image-animation.awfb");

    let bundle_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bundle")
        .arg(&source_path)
        .arg("--output")
        .arg(&bundle_path)
        .arg("--json")
        .output()
        .expect("arcw bundle packages image animation sample");

    assert!(
        bundle_output.status.success(),
        "image animation sample bundle should succeed, stderr: {}",
        String::from_utf8_lossy(&bundle_output.stderr)
    );
    let summary = portable_report(&bundle_output, &workspace_root());
    assert_eq!(summary["image_assets"], 5);
    assert_eq!(summary["bundle"], "image-animation.awfb");

    let bundle = arcweft_bundle::ArcweftBundle::from_format_slice(
        arcweft_bundle::BundleFormat::Awfb,
        &fs::read(&bundle_path).expect("image animation AWFB is written"),
    )
    .expect("image animation AWFB decodes");
    assert_image_animation_bundle_assets(&bundle.image_assets);
    assert_path_absent(&serde_json::to_value(&bundle).unwrap(), &workspace_root());

    let run_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run-bundle")
        .arg(&bundle_path)
        .arg("--entry")
        .arg("entry.image_static_png")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("2")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw run-bundle validates image animation sample assets");

    assert!(
        run_output.status.success(),
        "run-bundle should validate and execute image animation sample, stderr: {}",
        String::from_utf8_lossy(&run_output.stderr)
    );
    let report = portable_report(&run_output, &workspace_root());
    assert_bundle_execution(&report);
    assert_phase_timings_include(&report["phases"], &["validate_image_assets"]);
    assert_eq!(report["outcome"], "pending");
    assert_eq!(
        report["steps"].as_array().unwrap().last().unwrap()["fiber_status"]["kind"],
        "dialogue"
    );

    // The bundle JSON intentionally omits typed FlowEvents. Check the line
    // identity on the same decoded product through the public runner API.
    let typed_run = arcweft_runtime_host::run_bundle_file_with_native_adapters(
        &bundle_path,
        &arcweft_runtime_host::BundleRunnerOptions {
            entry: Some(
                arcweft_core::plan::EntryRuntimeId::from_source_entity_body(
                    "entry.image_static_png",
                )
                .expect("sample entry is canonical"),
            ),
            steps: 2,
            mode: arcweft_runtime_host::BundleRunnerStepMode::Drain,
            max_ops: 64,
            ..arcweft_runtime_host::BundleRunnerOptions::default()
        },
        &[],
    )
    .expect("the same decoded image bundle runs through the typed API");
    assert_eq!(
        typed_run.outcome,
        arcweft_core::engine::FlowRunOutcome::Pending
    );
    let dialogue_lines = typed_run
        .steps
        .iter()
        .flat_map(|step| &step.flow_events)
        .filter_map(|event| match event {
            arcweft_core::plan::FlowEvent::DialogueLine { line, .. } => {
                Some(line.public_label().to_string())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(dialogue_lines, ["say.image.static_png"]);
}

fn assert_image_animation_bundle_assets(assets: &[arcweft_bundle::BundleImageAsset]) {
    use arcweft_bundle::{
        BundleImageAnimation::{Animated, Static},
        BundleImageFormat::{Gif, Jpeg, Png, WebP},
    };
    let expected = [
        ("asset.bg.room", "bg/room.png", Png, Static),
        ("asset.bg.garden", "bg/garden.jpg", Jpeg, Static),
        ("asset.bg.poster", "bg/poster.webp", WebP, Static),
        ("asset.bg.pulse", "bg/pulse.gif", Gif, Animated),
        ("asset.bg.loop", "bg/loop.webp", WebP, Animated),
    ];
    assert_eq!(assets.len(), expected.len());
    for (id, path, format, animation) in expected {
        assert_bundle_image_asset(assets, id, path, format, animation);
    }
}

fn assert_bundle_execution(report: &serde_json::Value) {
    assert_eq!(report["executor"], "awbc_product");
    let phases = &report["phases"];
    assert_phase_timings_include(phases, &["decode_bundle", "runtime_decode", "run"]);
    for phase in phases.as_array().unwrap() {
        assert!(
            !matches!(
                phase["name"].as_str(),
                Some(
                    "parse"
                        | "typecheck"
                        | "runtime_plan_lower"
                        | "project_compile"
                        | "product_awbc_lower"
                )
            ),
            "source was recompiled during bundle execution: {phase}"
        );
    }
}

fn assert_bundle_image_asset(
    assets: &[arcweft_bundle::BundleImageAsset],
    id: &str,
    path: &str,
    format: arcweft_bundle::BundleImageFormat,
    animation: arcweft_bundle::BundleImageAnimation,
) {
    let asset = assets
        .iter()
        .find(|asset| asset.id == id)
        .unwrap_or_else(|| panic!("missing image asset {id}"));
    assert_eq!(asset.file.space, arcweft_id::VirtualPathSpace::Asset);
    assert_eq!(asset.file.path, path);
    assert_eq!(asset.format, format);
    assert_eq!(asset.animation, animation);
    assert_eq!(
        asset.dimensions,
        Some(arcweft_bundle::BundleImageDimensions {
            width: 2,
            height: 1
        })
    );
}

struct BundleNativeFileFixture {
    dir: tempfile::TempDir,
    source_path: PathBuf,
    bundle_path: PathBuf,
}

fn bundle_native_file_fixture() -> BundleNativeFileFixture {
    let dir = temp_dir("bundle-native-file-task");
    let source_path = dir.path().join("main.arcw");
    let asset_dir = dir.path().join("assets");
    let save_dir = dir.path().join(".arcweft").join("save");
    let bundle_path = dir.path().join("game.awfb");
    fs::create_dir_all(asset_dir.join("bg")).expect("create virtual asset bg root");
    fs::create_dir_all(asset_dir.join("view")).expect("create virtual asset view root");
    fs::create_dir_all(&save_dir).expect("create virtual save root");
    fs::copy(
        sample_image_asset_path(Path::new("bg").join("room.png")),
        asset_dir.join("bg").join("room.png"),
    )
    .expect("seed png asset");
    fs::copy(
        sample_image_asset_path(Path::new("bg").join("poster.webp")),
        asset_dir.join("view").join("logo.webp"),
    )
    .expect("seed static webp asset");
    fs::write(save_dir.join("input.txt"), "bundle-ok").expect("seed virtual input");
    fs::write(
        &source_path,
        r#"
extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { fs.read(save), fs.write(save) } {
    let text = match (await fs.read_text(path.save("input.txt"))) { .Ok(text) => text, .Err(_) => "read_failed" }
    let output = match (await fs.write_text(path.save("output.txt"), text.to_string())) { .Ok(_) => text, .Err(_) => "write_failed" }
    return output
}
"#,
    )
    .expect("write bundle fixture");
    BundleNativeFileFixture {
        dir,
        source_path,
        bundle_path,
    }
}

fn run_bundle_package_command(fixture: &BundleNativeFileFixture) -> serde_json::Value {
    let bundle_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bundle")
        .arg(&fixture.source_path)
        .arg("--output")
        .arg(&fixture.bundle_path)
        .arg("--include-save")
        .arg("--json")
        .output()
        .expect("arcw bundle packages native file task");

    assert!(
        bundle_output.status.success(),
        "bundle should succeed, stderr: {}",
        String::from_utf8_lossy(&bundle_output.stderr)
    );
    portable_report(&bundle_output, fixture.dir.path())
}

fn assert_bundle_package_output(fixture: &BundleNativeFileFixture, summary: &serde_json::Value) {
    assert_eq!(summary["bundle"], "game.awfb");
    assert_eq!(summary["source"], "main.arcw");
    assert_eq!(
        summary["required_host_calls"],
        serde_json::json!(["fs.read_text", "fs.write_text", "path.save",])
    );
    assert_eq!(summary["adapter_manifests"], 2);
    assert_eq!(summary["virtual_files"], 3);
    assert_eq!(summary["image_assets"], 2);
    assert_phase_timings_include(&summary["phases"], &["product_awbc_lower", "encode_bundle"]);
    let bundle = arcweft_bundle::ArcweftBundle::from_format_slice(
        arcweft_bundle::BundleFormat::Awfb,
        &fs::read(&fixture.bundle_path).expect("bundle AWFB is written"),
    )
    .expect("bundle AWFB decodes");
    assert_eq!(bundle.source_display_name(), "main.arcw");
    assert_eq!(
        bundle
            .source_map
            .primary_document()
            .expect("the decoded source map retains its primary document")
            .text(),
        fs::read_to_string(&fixture.source_path).expect("exact authored source remains packaged")
    );
    let instructions = &bundle.product_awbc_program().instructions;
    assert!(!instructions.is_empty());
    assert_eq!(summary["bytecode_instructions"], instructions.len());
    let runtime = &summary["runtime"];
    let program = bundle.product_awbc_program();
    assert_eq!(runtime["bytecode_instructions"], instructions.len());
    assert_eq!(runtime["flows"], program.flow_executables.len());
    assert_eq!(runtime["line_task_groups"], program.line_task_groups.len());
    assert_eq!(runtime["stream_plans"], program.stream_plans.len());
    assert_eq!(
        runtime["artifact_fingerprint"],
        serde_json::to_value(bundle.manifest.runtime.artifact_fingerprint).unwrap()
    );
    assert_eq!(
        bundle.manifest.adapter_manifest_ids,
        ["native-file", "sans-io"]
    );
    assert_eq!(
        bundle
            .adapter_manifests
            .iter()
            .map(|m| &m.id)
            .collect::<Vec<_>>(),
        bundle
            .manifest
            .adapter_manifest_ids
            .iter()
            .collect::<Vec<_>>()
    );
    assert_eq!(bundle.virtual_files.len(), 3);
    let input = bundle
        .virtual_files
        .iter()
        .find(|file| file.space == arcweft_id::VirtualPathSpace::Save && file.path == "input.txt")
        .expect("the input is in save space");
    assert_eq!(input.bytes, b"bundle-ok");
    use arcweft_bundle::{
        BundleImageAnimation::Static,
        BundleImageFormat::{Png, WebP},
    };
    assert_eq!(bundle.image_assets.len(), 2);
    assert_bundle_image_asset(
        &bundle.image_assets,
        "asset.bg.room",
        "bg/room.png",
        Png,
        Static,
    );
    assert_bundle_image_asset(
        &bundle.image_assets,
        "asset.view.logo",
        "view/logo.webp",
        WebP,
        Static,
    );
    assert_path_absent(&serde_json::to_value(&bundle).unwrap(), fixture.dir.path());
}

fn sample_image_asset_path(relative: impl AsRef<Path>) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("samples")
        .join("assets")
        .join(relative)
}

fn run_bundle_fixture_command(fixture: &BundleNativeFileFixture) -> serde_json::Value {
    let run_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run-bundle")
        .arg(&fixture.bundle_path)
        .args(["--entry", "entry.main"])
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("256")
        .arg("--json")
        .output()
        .expect("arcw run-bundle executes packaged source");

    assert!(
        run_output.status.success(),
        "run-bundle should succeed, stderr: {}",
        String::from_utf8_lossy(&run_output.stderr)
    );
    portable_report(&run_output, fixture.dir.path())
}

fn assert_completed_tasks(io: &serde_json::Value, count: u64) {
    let scheduler = &io["scheduler"];
    assert_eq!(scheduler["submitted"], count);
    assert_eq!(scheduler["dispatched"], count);
    assert_eq!(scheduler["completed"], count);
    assert_eq!(scheduler["in_flight"], 0);
}

fn assert_native_file_copy(io: &serde_json::Value, bytes: u64) {
    assert_completed_tasks(io, 2);
    assert_eq!(io["completed_tasks"], 4);
    assert_eq!(io["completed_host_calls"], 2);
    assert_eq!(io["failed_tasks"], 0);
    assert_eq!(io["read_ops"], 1);
    assert_eq!(io["write_ops"], 1);
    assert_eq!(io["bytes_read"], bytes);
    assert_eq!(io["bytes_written"], bytes);
}

#[test]
fn run_json_executes_traverse_parallel_file_tasks() {
    let dir = temp_dir("native-traverse-parallel");
    let source_path = dir.path().join("main.arcw");
    let save_dir = dir.path().join(".arcweft").join("save");
    fs::create_dir_all(&save_dir).expect("create virtual save root");
    fs::write(save_dir.join("a.txt"), "A").expect("seed input a");
    fs::write(save_dir.join("b.txt"), "B").expect("seed input b");
    fs::write(save_dir.join("c.txt"), "C").expect("seed input c");
    fs::write(
        &source_path,
        r#"
extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
}
extern capability path { fn save(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { fs.read(save), log.write } {
    let paths = [path.save("a.txt"), path.save("b.txt"), path.save("c.txt")]
    let values = match (await paths.traverse(fs.read_text).parallel(limit = 2)) { .Ok(values) => values, .Err(_) => [] }
    log.info("parallel done")
    return match values { ["A", "B", "C"] => "done", _ => "wrong" }
}
"#,
    )
    .expect("write traverse parallel task fixture");

    let prefix = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&source_path)
        .args(["--entry", "entry.main"])
        .args([
            "--mode",
            "drain",
            "--steps",
            "12",
            "--max-ops",
            "1",
            "--json",
        ])
        .output()
        .expect("arcw run observes the original twelve-operation prefix");
    assert!(
        prefix.status.success(),
        "{}",
        String::from_utf8_lossy(&prefix.stderr)
    );
    let prefix: serde_json::Value = serde_json::from_slice(&prefix.stdout).unwrap();
    let prefix_steps = prefix["steps"].as_array().unwrap();
    assert_eq!(prefix_steps.len(), 12);
    assert!(
        prefix_steps
            .iter()
            .all(|step| step["stats"]["executed_ops"] == 1)
    );
    assert_eq!(prefix["outcome"], "pending");
    assert_eq!(
        prefix_steps.last().unwrap()["fiber_status"]["kind"],
        "running"
    );
    assert_eq!(prefix["native_io"]["completed_tasks"], 3);
    assert_eq!(prefix["native_io"]["completed_host_calls"], 3);
    assert_eq!(prefix["native_io"]["read_ops"], 0);
    assert_eq!(prefix["native_io"]["scheduler"]["submitted"], 0);

    // One-op stepping retains the original callback schedule. A larger drain
    // budget also exercises the physical two-request native batch.
    for (executor, max_ops, step_limit, batched) in [
        ("bytecode-vm", 1_u64, 64_usize, false),
        ("awbc-product", 1, 256, false),
        ("bytecode-vm", 64, 12, true),
        ("awbc-product", 64, 12, true),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("run")
            .arg(&source_path)
            .args([
                "--entry",
                "entry.main",
                "--executor",
                executor,
                "--mode",
                "drain",
            ])
            .arg("--steps")
            .arg(step_limit.to_string())
            .arg("--max-ops")
            .arg(max_ops.to_string())
            .arg("--json")
            .output()
            .expect("arcw run executes traverse parallel file tasks");

        assert!(
            output.status.success(),
            "traverse parallel run should succeed, stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json = cli_report(&output);
        let native_io = &json["native_io"];
        assert_eq!(native_io["completed_tasks"], 6);
        assert_eq!(native_io["completed_host_calls"], 3);
        assert_eq!(native_io["failed_tasks"], 0);
        assert_eq!(native_io["read_ops"], 3);
        assert_eq!(native_io["bytes_read"], 3);
        assert_eq!(native_io["write_ops"], 0);
        assert_eq!(native_io["parallel_system_info_tasks"], 0);
        assert_eq!(native_io["program_task_terminals"], 0);
        assert_completed_tasks(native_io, 3);
        assert_eq!(native_io["parallel_batches"], u64::from(batched));
        assert_eq!(native_io["parallel_tasks"], if batched { 2 } else { 0 });
        assert_eq!(native_io["parallel_io_tasks"], if batched { 2 } else { 0 });
        assert_eq!(
            native_io["scheduler"]["max_in_flight"],
            if batched { 2 } else { 1 }
        );
        assert_eq!(json["outcome"], "completed");
        assert_eq!(json["return_value"], "done");
        let steps = json["steps"].as_array().unwrap();
        assert!(steps.len() <= step_limit, "{executor}, max_ops={max_ops}");
        assert!(
            steps
                .iter()
                .all(|step| step["stats"]["executed_ops"].as_u64().unwrap() <= max_ops)
        );
    }
}

#[test]
fn run_json_reports_runtime_system_info_tasks() {
    let path = temp_arcw(
        "system-info-task",
        r#"
extern capability system {
    type SystemError
    fn core_count() -> Need<Result<String, SystemError>> effects { system.read }
    fn thread_count() -> Need<Result<String, SystemError>> effects { system.read }
    fn available_parallelism() -> Need<Result<String, SystemError>> effects { system.read }
}
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { system.read, log.write } {
    let cores = match (await system.core_count()) { .Ok(value) => value, .Err(_) => "core_failed" }
    let threads = match (await system.thread_count()) { .Ok(value) => value, .Err(_) => "thread_failed" }
    let available = match (await system.available_parallelism()) { .Ok(value) => value, .Err(_) => "available_failed" }
    log.info(threads)
    log.info(available)
    return cores
}
"#,
    );

    let prefix = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args([
            "--entry",
            "entry.main",
            "--mode",
            "drain",
            "--steps",
            "8",
            "--max-ops",
            "1",
            "--json",
        ])
        .output()
        .expect("arcw run observes the original eight-operation system-info prefix");
    assert!(
        prefix.status.success(),
        "{}",
        String::from_utf8_lossy(&prefix.stderr)
    );
    let prefix: serde_json::Value = serde_json::from_slice(&prefix.stdout).unwrap();
    let prefix_steps = prefix["steps"].as_array().unwrap();
    assert_eq!(prefix_steps.len(), 8);
    assert!(
        prefix_steps
            .iter()
            .all(|step| step["stats"]["executed_ops"] == 1)
    );
    assert_eq!(prefix["outcome"], "pending");
    assert_eq!(
        prefix_steps.last().unwrap()["fiber_status"]["kind"],
        "running"
    );
    let requests = prefix_steps
        .iter()
        .enumerate()
        .flat_map(|(step, row)| {
            row["task_requests"]
                .as_array()
                .unwrap()
                .iter()
                .map(move |request| (step, request))
        })
        .collect::<Vec<_>>();
    let operations = [
        (0, "system.core_count"),
        (3, "system.thread_count"),
        (6, "system.available_parallelism"),
    ];
    assert_eq!(requests.len(), operations.len());
    let mut identities = std::collections::BTreeSet::new();
    for ((step, request), (expected_step, operation)) in requests.into_iter().zip(operations) {
        assert_eq!(step, expected_step);
        assert_eq!(request["operation"], operation);
        assert_eq!(request["execution"], "Host");
        let id: arcweft_core::task::TaskId =
            serde_json::from_value(request["task_id"].clone()).unwrap();
        assert!(identities.insert(id));
        let next = &prefix_steps[step + 1];
        let [delivery] = next["task_deliveries"].as_array().unwrap().as_slice() else {
            panic!("expected one delivery for {operation}");
        };
        assert_eq!(delivery["task_id"], request["task_id"]);
        let [started, ready] = next["flow_events"].as_array().unwrap().as_slice() else {
            panic!("expected a complete await for {operation}");
        };
        assert_eq!(started["kind"], "await_started");
        assert_eq!(started["task"], request["task_id"]);
        assert_eq!(ready["kind"], "await_ready");
        let need: arcweft_core::task::NeedId =
            serde_json::from_value(started["need"].clone()).unwrap();
        assert_eq!(
            serde_json::from_value::<arcweft_core::task::NeedId>(ready["need"].clone()).unwrap(),
            need
        );
    }
    assert_eq!(
        prefix_steps
            .iter()
            .map(|step| step["stats"]["task_events_in"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 0, 0, 1, 0, 0, 1],
    );
    assert!(
        prefix_steps
            .iter()
            .all(|step| step["observations"]["logs"].as_array().unwrap().is_empty())
    );
    assert_eq!(prefix["native_io"]["completed_tasks"], 3);
    assert_eq!(prefix["native_io"]["system_info_ops"], 3);
    assert_eq!(prefix["native_io"]["scheduler"]["submitted"], 3);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.main"])
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("32")
        .args(["--max-ops", "1"])
        .arg("--json")
        .output()
        .expect("arcw run executes system info tasks");

    assert!(
        output.status.success(),
        "system info task run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = cli_report(&output);
    let io = &json["native_io"];
    assert_eq!(io["system_info_ops"], 3);
    assert_eq!(io["completed_tasks"], 3);
    assert_eq!(io["failed_tasks"], 0);
    assert_completed_tasks(io, 3);
    assert!(json["host_system"]["physical_cores"].as_u64().unwrap_or(0) > 0);
    assert!(json["host_system"]["logical_threads"].as_u64().unwrap_or(0) > 0);
    assert!(
        json["host_system"]["available_parallelism"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
}

fn line_child_fixture_path() -> crate::fixture_source::TemporarySource {
    temp_arcw(
        "line-child-scheduler",
        r#"
entry cli @entry.main { goto @flow.main }

pub character alice {
}

flow main() -> String {
    alice(id=@say.test.child)[待って。[p]]
    with:
        thread motion {
            log.info("motion")
        }
    return "done"
}
"#,
    )
}

#[test]
fn run_json_keeps_three_step_line_child_activation_prefix() {
    let path = line_child_fixture_path();
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.main"])
        .arg("--mode")
        .arg("one-op")
        .arg("--steps")
        .arg("3")
        .arg("--json")
        .output()
        .expect("arcw run observes the bounded line prefix");

    assert_budgeted_dialogue_prefix(&output, &["running", "dialogue", "dialogue"]);
}

#[test]
fn run_json_executes_owned_line_child_without_host_proxy() {
    let path = line_child_fixture_path();
    for (executor, report_executor) in [
        ("bytecode-vm", "bytecode_vm"),
        ("awbc-product", "awbc_product"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("run")
            .arg(&path)
            .args(["--entry", "entry.main", "--executor", executor])
            .args([
                "--mode",
                "one-op",
                "--max-ops",
                "1",
                "--steps",
                "16",
                "--json",
            ])
            .output()
            .expect("arcw run executes the original owned line child");
        assert!(
            output.status.success(),
            "{executor}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("typed runtime report");
        assert_eq!(report["executor"], report_executor, "{report}");
        assert_eq!(report["outcome"], "pending", "{report}");
        let steps = report["steps"].as_array().expect("runtime steps");
        assert_eq!(steps.len(), 16, "{report}");
        for step in steps {
            assert!(
                step["stats"]["executed_ops"].as_u64().unwrap() <= 1,
                "{report}"
            );
            assert_eq!(step["diagnostics"], serde_json::json!([]), "{report}");
            assert_eq!(step["task_requests"], serde_json::json!([]), "{report}");
        }
        let lines = steps
            .iter()
            .flat_map(|step| step["flow_events"].as_array().unwrap())
            .filter(|event| event["kind"] == "dialogue_line")
            .collect::<Vec<_>>();
        let [line] = lines.as_slice() else {
            panic!("one dialogue activation per child: {lines:?}")
        };
        assert_eq!(line["line"], "say.test.child");
        assert_eq!(steps.last().unwrap()["fiber_status"]["kind"], "dialogue");
        let log_effects = steps
            .iter()
            .flat_map(|step| step["line_effects"].as_array().unwrap())
            .filter(|effect| *effect == "log.info")
            .count();
        assert_eq!(log_effects, 1, "{report}");
        assert_eq!(
            steps
                .iter()
                .map(|step| step["stats"]["child_fibers"].as_u64().unwrap())
                .max(),
            Some(1),
            "{report}"
        );
        let last = steps.last().unwrap();
        assert_eq!(last["stats"]["child_fibers"], 0, "{report}");
        assert_eq!(
            last["observations"]["logs"],
            serde_json::json!([{ "level": "info", "message": "motion" }]),
            "{report}"
        );
        for field in [
            "completed_tasks",
            "completed_host_calls",
            "program_task_terminals",
        ] {
            assert_eq!(report["native_io"][field], 0, "{field}: {report}");
        }
        for field in ["submitted", "dispatched", "completed", "in_flight"] {
            assert_eq!(
                report["native_io"]["scheduler"][field], 0,
                "{field}: {report}"
            );
        }
    }
}

#[test]
fn run_json_executes_source_thread_through_actual_program_completion() {
    let path = temp_arcw(
        "source-thread-scheduler",
        r#"
entry cli @entry.main { goto @flow.main }

flow main() -> String {
    thread worker {
        log.info("worker")
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.main"])
        .arg("--mode")
        .arg("one-op")
        .arg("--steps")
        .arg("8")
        .arg("--json")
        .output()
        .expect("arcw run executes source thread body");

    assert!(
        output.status.success(),
        "source thread run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    let io = &report["native_io"];
    assert_completed_tasks(io, 1);
    assert_eq!(io["program_task_terminals"], 1);
    assert_eq!(io["completed_tasks"], 1);
    assert_eq!(report["steps"][0]["stats"]["child_fibers"], 1);
    let last = report["steps"].as_array().unwrap().last().unwrap();
    assert_eq!(
        last["observations"]["logs"],
        serde_json::json!([
            { "level": "info", "message": "worker" }
        ])
    );
    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["return_value"], "done");
}

#[test]
fn run_json_reports_headless_observations() {
    let path = temp_arcw(
        "runtime-observations",
        r#"
entry cli @entry.observed { goto @flow.observed }

signal current_flow: Watch<Ref<Flow>>
metric gauge frame_count: i32 {}

flow observed() -> String
effects { signal.write, metric.write, log.write, event.emit }
{
    log.info("enter observed")
    signal.set(@signal.current_flow, @flow.observed)
    metric.set(@metric.frame_count, 1i32)
    event.emit("GameEvent::Entered")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.observed"])
        .arg("--steps")
        .arg("5")
        .arg("--json")
        .output()
        .expect("arcw run runs");

    assert!(
        output.status.success(),
        "runtime dry-run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 5);
    let observations = &steps.last().unwrap()["observations"];
    assert_eq!(
        observations["signals"],
        serde_json::json!([
            { "target": "signal.current_flow", "value": "flow.observed" }
        ])
    );
    assert_eq!(
        observations["metrics"],
        serde_json::json!([
            { "target": "metric.frame_count", "value": "1" }
        ])
    );
    assert_eq!(
        observations["logs"],
        serde_json::json!([
            { "level": "info", "message": "enter observed" }
        ])
    );
    assert_eq!(
        observations["events"],
        serde_json::json!([{ "event": "GameEvent::Entered" }])
    );
}

#[test]
fn plan_json_lists_stream_generation_plans_without_source_roots() {
    let path = temp_arcw(
        "generation-plan",
        r#"
fn fixture_frames() -> Stream<String, String> {
    yield "frame"
}

flow generation() -> String {
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("plan")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw plan runs");

    assert!(
        output.status.success(),
        "generation plan listing should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["streams"], serde_json::json!([]));
    assert!(report.get("sources").is_none());
}

#[test]
fn run_json_lists_stream_runtime_state_without_source_state() {
    let path = temp_arcw(
        "generation-run",
        r#"
fn fixture_frames() -> Stream<String, String> {
    yield "frame"
}

entry cli @entry.generation { goto @flow.generation }

flow generation() -> String {
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .arg("--entry")
        .arg("entry.generation")
        .arg("--steps")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw run runs");

    assert!(
        output.status.success(),
        "generation runtime dry-run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    let step = &report["steps"][0];
    assert_eq!(step["stream_states"], serde_json::json!([]));
    assert!(step.get("source_states").is_none());
}

#[test]
fn run_json_executes_scope_and_loop_value_bindings() {
    let path = temp_arcw(
        "runtime-value-bindings",
        r#"
entry cli @entry.value_bindings { goto @flow.value_bindings }

flow value_bindings() -> String {
    let local_target = {
        let candidate = @flow.done
        candidate
    }

    let next = 'pick: loop {
        break 'pick local_target
    }

    goto next
}

flow done() -> String {
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.value_bindings"])
        .arg("--steps")
        .arg("12")
        .arg("--json")
        .output()
        .expect("arcw run runs");

    assert!(
        output.status.success(),
        "runtime dry-run should execute scope/loop value bindings, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["return_value"], "done");
}

#[test]
fn fmt_preserves_dialogue_and_agent_sources_without_writing() {
    let dialogue = "flow opening {\n    alice: hi[p]\n}\n";
    let agent = "fn format_smoke() -> Result<Unit, AgentError>\neffects { agent.resource.read, debug.record }\n{\n    // Keep comments and Agent calls stable.\n    let resource = try read_resource(\"arcweft://session/cli/observation/latest.json\")\n    attach(resource)\n    return Ok(())\n}\n\nentry agent @entry.agent.format_smoke {\n    controller = format_smoke\n}\n";
    for (extension, source) in [("arcw", dialogue), ("awfagent", agent)] {
        let path = temp_file("fmt-preserve", extension, source);
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("fmt")
            .arg(&path)
            .arg("--json")
            .output()
            .expect("arcw fmt runs");
        assert!(output.status.success(), "{output:?}");
        let report = cli_report(&output);
        let [file] = report["files"].as_array().unwrap().as_slice() else {
            panic!("one formatting result per input")
        };
        assert_eq!(file["changed"], false);
        assert_eq!(file["edits"], 0);
        assert_eq!(file["output"], source);
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }
}

#[test]
fn fmt_rejects_unknown_option_without_rewriting_source() {
    let source = "fn format_smoke() -> Result<Unit, AgentError> {\n    return Ok(())\n}\n\nentry agent @entry.agent.format_smoke {\n    controller = format_smoke\n}\n";
    let path = temp_file("fmt-agent-reject-unknown", "awfagent", source);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("fmt")
        .arg("--definitely-not-a-fmt-option")
        .arg(&path)
        .output()
        .expect("arcw fmt runs on .awfagent");

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(fs::read_to_string(&path).expect("source remains"), source);
}

#[test]
fn test_json_lists_script_tests() {
    let path = temp_arcw(
        "script-test",
        r"
struct ScenarioState {}
enum ScenarioEvent { Tick }

fn initial_state() -> ScenarioState effects {} { ScenarioState {} }
fn reduce(state: &ScenarioState, event: ScenarioEvent)
    -> Result<Reduction<ScenarioState>, ReducerError>
effects {}
{
    Ok(Reduction.unchanged(state))
}

entry test @entry.opening {
    state = ScenarioState
    initializer = initial_state
    event = ScenarioEvent
    reducer = reduce
    goto @flow.opening
}

flow opening(state: ScenarioState) -> Unit {}

test @test.opening scenario {
    goto @flow.opening
    expect.no_assertion_failures()
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("test")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw test runs");

    assert!(
        output.status.success(),
        "test listing should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    let tests = report["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0]["id"], "test.opening");
    assert_eq!(tests[0]["kind"], "scenario");
}

#[test]
fn test_json_executes_headless_scenario_expectations() {
    let dir = temp_dir("script-test-headless");
    let path = dir.path().join("observed.arcw");
    let save = dir.path().join(".arcweft").join("save");
    fs::create_dir_all(&save).unwrap();
    let checkpoint = save.join("checkpoint.txt");
    fs::write(&checkpoint, "fixture").unwrap();
    fs::write(
        &path,
        r#"
extern capability path { fn save(path: String) -> VirtualPath }
struct ScenarioState {}
enum ScenarioEvent { Tick }

fn initial_state() -> ScenarioState effects {} { ScenarioState {} }
fn reduce(state: &ScenarioState, event: ScenarioEvent)
    -> Result<Reduction<ScenarioState>, ReducerError>
effects {}
{
    Ok(Reduction.unchanged(state))
}

entry test @entry.observed {
    state = ScenarioState
    initializer = initial_state
    event = ScenarioEvent
    reducer = reduce
    goto @flow.observed
}

signal current_flow: Watch<Ref<Flow>>

flow observed(state: ScenarioState) -> String
effects { signal.write, log.write }
{
    log.info("enter observed")
    signal.set(@signal.current_flow, @flow.observed)
    return "done"
}

test @test.observed scenario {
    goto @flow.observed
    expect.log(.info, contains="enter observed")
    expect.signal(@signal.current_flow, @flow.observed)
    expect.no_assertion_failures()
    expect.file(path.save("checkpoint.txt"), equals="fixture")
}
"#,
    )
    .unwrap();

    let run = || {
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("test")
            .arg(&path)
            .args(["--steps", "5", "--json"])
            .output()
            .unwrap()
    };
    let output = run();
    assert!(
        output.status.success(),
        "headless scenario test should pass, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    let tests = report["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 1);
    let result = &tests[0];
    assert_eq!(result["id"], "test.observed");
    assert_eq!(result["kind"], "scenario");
    assert_eq!(result["status"], "passed");
    assert_eq!(result["steps_run"], 1);
    assert_eq!(result["steps"][0]["stop_reason"], "Done");
    assert_eq!(result["diagnostics"], serde_json::json!([]));

    fs::write(checkpoint, "different").unwrap();
    let output = run();
    assert_eq!(output.status.code(), Some(1));
    let report = cli_report(&output);
    let test = &report["tests"][0];
    assert_eq!(test["status"], "failed");
    let [failure] = test["diagnostics"].as_array().unwrap().as_slice() else {
        panic!("one file expectation mismatch")
    };
    assert_eq!(failure["code"], "expectation_mismatch");
    assert_eq!(failure["expectation"]["kind"], "file");
    assert_eq!(failure["expectation"]["path"]["relative"], "checkpoint.txt");
}

#[test]
fn bench_json_validates_headless_script_benches() {
    let path = temp_arcw(
        "script-bench",
        r#"
entry bench @entry.opening { goto @flow.opening }

bench @bench.opening {
    setup {}
    measure iterations = 10 { goto @flow.opening }
    assert { expect.log(.info, contains="opening choices") }
    report {}
}

flow opening() -> String {
    log.info("opening choices")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw bench runs");

    assert!(
        output.status.success(),
        "bench validation should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let bench = &report["benches"][0];
    assert_eq!(bench["id"], "bench.opening");
    assert_eq!(bench["target"]["kind"], "headless");
    assert_eq!(bench["status"], "measured");
    assert_eq!(bench["diagnostics"], serde_json::json!([]));
    let sections = bench["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 4);
    for (section, (name, status)) in sections.iter().zip([
        ("setup", "validated"),
        ("measure", "measured"),
        ("assert", "validated"),
        ("report", "validated"),
    ]) {
        assert_eq!(section["name"], name);
        assert_eq!(section["status"], status);
        assert_eq!(section["diagnostics"], serde_json::json!([]));
    }
    let measurement = &sections[1]["measurement"];
    assert_eq!(measurement["iterations"], 10);
    assert_eq!(measurement["steps"], 32);
    assert_eq!(measurement["warmup"], 0);
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 2);
    assert_eq!(measurement["deterministic"]["line_effects_median"], 1);
    assert_eq!(measurement["deterministic"]["task_requests_median"], 0);
    assert_eq!(measurement["deterministic"]["diagnostics"], 0);

    let oversized = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .args(["--iterations", &usize::MAX.to_string(), "--json"])
        .output()
        .expect("arcw bench returns a structured capacity error");
    let failure = failed_measurement(&oversized, 1, "sample_capacity");
    assert_eq!(
        failure["benches"][0]["diagnostics"][0]["iterations"],
        usize::MAX
    );
}

fn bench_measurement<'a>(report: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    let benches = report["benches"].as_array().unwrap();
    assert_eq!(benches.len(), 1);
    let bench = &benches[0];
    assert_eq!(bench["id"], id);
    assert_eq!(bench["status"], "measured");
    assert_eq!(bench["diagnostics"], serde_json::json!([]));
    let section = &bench["sections"][0];
    assert_eq!(section["name"], "measure");
    assert_eq!(section["status"], "measured");
    assert!(section["measurement"].is_object());
    &section["measurement"]
}

fn assert_failed_bench_assertion(bench: &serde_json::Value, index: usize, kind: &str) {
    assert_eq!(bench["status"], "failed");
    let measurement = &bench["sections"][0];
    assert_eq!(measurement["status"], "measured");
    assert!(measurement["measurement"].is_object());
    assert_eq!(measurement["diagnostics"], serde_json::json!([]));
    let failure = &bench["sections"][index];
    assert_eq!(failure["name"], "assert");
    assert_eq!(failure["status"], "failed");
    for row in [bench, failure] {
        let [diagnostic] = row["diagnostics"].as_array().unwrap().as_slice() else {
            panic!("a single mismatched assertion")
        };
        assert_eq!(diagnostic["code"], "expectation_mismatch");
        assert_eq!(diagnostic["expectation"]["kind"], kind);
    }
}

#[test]
fn bench_json_measures_headless_runtime_sections() {
    let path = temp_arcw(
        "script-bench-measured",
        r#"
entry bench @entry.measured { goto @flow.measured }

bench @bench.runtime {
    measure iterations = 3 { goto @flow.measured }
}

flow measured() -> String {
    log.info("bench")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--json")
        .output()
        .expect("arcw bench runs");

    assert!(
        output.status.success(),
        "measured bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = cli_report(&output);
    let measurement = bench_measurement(&json, "bench.runtime");
    assert_eq!(measurement["iterations"], 2);
    assert_eq!(measurement["warmup"], 1);
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 2);
    assert_eq!(measurement["deterministic"]["line_effects_median"], 1);
    assert_eq!(measurement["deterministic"]["task_requests_median"], 0);
    assert_semantic_metrics(&json["compiler"]["semantic"]);
    assert_syntax_metrics(&json["compiler"]["syntax"]);
    assert_phase_timings_include(
        &json["phases"],
        &[
            "read_source",
            "project_compile",
            "product_awbc_lower",
            "aot_lower",
        ],
    );
    let host = &measurement["host_system"];
    assert!(host["physical_cores"].as_u64().unwrap_or(0) > 0);
    assert!(host["logical_threads"].as_u64().unwrap_or(0) > 0);
    assert!(host["available_parallelism"].as_u64().unwrap_or(0) > 0);
}

#[test]
fn bench_json_can_measure_aot_executor_sections() {
    let path = temp_arcw(
        "script-bench-aot",
        r#"
entry bench @entry.measured { goto @flow.measured }

bench @bench.runtime_aot {
    measure iterations = 1 { goto @flow.measured }
}

flow measured() -> String {
    log.info("bench aot")
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--executor")
        .arg("aot")
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw bench runs with AOT executor");

    assert!(
        output.status.success(),
        "AOT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = cli_report(&output);
    let measurement = bench_measurement(&json, "bench.runtime_aot");
    assert_eq!(measurement["executor"], "aot");
    assert_eq!(measurement["executor_stats"]["aot_fast_path_ops"], 2);
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 2);
}

#[test]
fn bench_json_measures_for_loop_pure_jit_without_arg_vec_allocation() {
    let path = temp_arcw(
        "script-bench-for-pure-jit",
        r#"
entry bench @entry.for_pure { goto @flow.for_pure }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.for_pure {
    measure iterations = 2 { goto @flow.for_pure }
}

flow for_pure() -> String {
    let values: Vec<i64> = [1i64, 2i64, 3i64, 4i64]
    for item in values {
        let scored = score(item, 2i64)
        log.info(scored)
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("32")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures for-loop pure JIT calls");

    assert!(
        output.status.success(),
        "for-loop pure JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let section = &json["benches"][0]["sections"][0];
    assert_eq!(section["status"], "measured");

    let measurement = &section["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["warmup"], 1);
    assert_eq!(measurement["iterations"], 2);
    assert_eq!(measurement["steps"], 32);
    assert!(
        measurement["per_executed_op_ns"].as_u64().is_some(),
        "bench JSON should expose median per-op cost: {measurement}"
    );
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 4);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["executor_stats"]["pure_config"]["backend"],
        "jit"
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        1
    );
    assert!(
        measurement["executor_stats"]["pure_config"]["resolved_workers"]
            .as_u64()
            .is_some_and(|value| value >= 1),
        "bench JSON should expose resolved pure worker count: {measurement}"
    );
}

#[test]
fn bench_json_batches_bracket_sequence_pure_jit_calls() {
    let path = temp_arcw(
        "script-bench-bracket-pure-jit",
        r#"
entry bench @entry.bracket_pure { goto @flow.bracket_pure }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.bracket_pure {
    measure iterations = 2 { goto @flow.bracket_pure }
}

flow bracket_pure() -> String {
    let scores: Vec<i64> = [score(1i64, 2i64), score(2i64, 2i64), score(3i64, 2i64), score(4i64, 2i64)]
    for item in scores {
        log.info(item)
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("32")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures bracket-sequence pure JIT batch");

    assert!(
        output.status.success(),
        "bracket pure JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 4);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        4
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["deterministic"]["pure_flatten_materializations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_flatten_bytes_copied_median"],
        0
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        32
    );
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 0);
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        1
    );
}

#[test]
fn bench_json_fuses_bracket_sequence_pure_sum_jit_calls() {
    let path = temp_arcw(
        "script-bench-bracket-pure-sum-jit",
        r#"
entry bench @entry.bracket_pure_sum { goto @flow.bracket_pure_sum }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.bracket_pure_sum {
    measure iterations = 2 { goto @flow.bracket_pure_sum }
}

flow bracket_pure_sum() -> String {
    let total: i64 = [score(1i64, 2i64), score(2i64, 2i64), score(3i64, 2i64), score(4i64, 2i64)].sum()
    log.info(total)
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("32")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures fused bracket-sequence pure sum JIT batch");

    assert!(
        output.status.success(),
        "bracket pure sum JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 4);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        1
    );
}

#[test]
fn bench_json_batches_bracket_sequence_pure_aot_on_worker_pool() {
    let path = temp_arcw(
        "script-bench-bracket-pure-aot",
        r#"
entry bench @entry.bracket_pure { goto @flow.bracket_pure }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.bracket_pure {
    measure iterations = 2 { goto @flow.bracket_pure }
}

flow bracket_pure() -> String {
    let scores: Vec<i64> = [score(1i64, 2i64), score(2i64, 2i64), score(3i64, 2i64), score(4i64, 2i64)]
    for item in scores {
        log.info(item)
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("32")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("aot")
        .arg("--pure-workers")
        .arg("2")
        .arg("--pure-batch-min-len")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw bench measures bracket-sequence pure AOT batch");

    assert!(
        output.status.success(),
        "bracket pure AOT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert!(
        measurement["deterministic"]["pure_thread_pool_jobs_median"]
            .as_u64()
            .is_some_and(|jobs| jobs >= 2),
        "AOT bracket batch should use the configured worker pool: {measurement}"
    );
    assert_aot_parallel_policy(measurement, "AOT bracket batch");
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 0);
    assert_eq!(
        measurement["executor_stats"]["pure_config"]["backend"],
        "aot"
    );
    assert_eq!(
        measurement["executor_stats"]["pure_config"]["workers"]["fixed"],
        2
    );
    assert_eq!(
        measurement["executor_stats"]["pure_config"]["worker_pool_active"],
        true
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["aot_successes"],
        1
    );
}

#[test]
fn bench_json_batches_map_closure_pure_jit_calls() {
    let path = temp_arcw(
        "script-bench-map-pure-jit",
        r#"
entry bench @entry.map_pure { goto @flow.map_pure }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.map_pure {
    measure iterations = 2 { goto @flow.map_pure }
}

flow map_pure() -> String {
    let values: Vec<i64> = [1i64, 2i64, 3i64, 4i64]
    let scores: Vec<i64> = values.map(|item| score(item, 2i64))
    for item in scores {
        log.info(item)
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("32")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures map-closure pure JIT batch");

    assert!(
        output.status.success(),
        "map pure JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 4);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        1
    );
}

#[test]
fn bench_json_fuses_map_closure_pure_sum_jit_calls() {
    let path = temp_arcw(
        "script-bench-map-pure-sum-jit",
        r#"
entry bench @entry.map_pure_sum { goto @flow.map_pure_sum }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.map_pure_sum {
    measure iterations = 2 { goto @flow.map_pure_sum }
}

flow map_pure_sum() -> String {
    let values: Vec<i64> = [1i64, 2i64, 3i64, 4i64]
    let total: i64 = values.map(|item| score(item, 2i64)).sum()
    log.info(total)
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--json")
        .arg("--samples")
        .arg("2")
        .arg("--steps")
        .arg("32")
        .arg("--pure-backend")
        .arg("jit")
        .output()
        .expect("arcw bench measures fused map-closure pure sum JIT batch");

    assert!(
        output.status.success(),
        "map pure sum JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &path);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 4);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        1
    );
}

#[test]
fn bench_json_batches_map_closure_pure_aot_on_worker_pool() {
    let path = temp_arcw(
        "script-bench-map-pure-aot",
        r#"
entry bench @entry.map_pure { goto @flow.map_pure }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.map_pure {
    measure iterations = 2 { goto @flow.map_pure }
}

flow map_pure() -> String {
    let values: Vec<i64> = [1i64, 2i64, 3i64, 4i64]
    let scores: Vec<i64> = values.map(|item| score(item, 2i64))
    for item in scores {
        log.info(item)
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("32")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("aot")
        .arg("--pure-workers")
        .arg("2")
        .arg("--pure-batch-min-len")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw bench measures map-closure pure AOT batch");

    assert!(
        output.status.success(),
        "map pure AOT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 4);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 4);
    assert!(
        measurement["deterministic"]["pure_thread_pool_jobs_median"]
            .as_u64()
            .is_some_and(|jobs| jobs >= 2),
        "AOT map batch should use the configured worker pool: {measurement}"
    );
    assert_aot_parallel_policy(measurement, "AOT map batch");
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["aot_successes"],
        1
    );
}

fn assert_bench_flow_run(
    path: &Path,
    flow: &str,
    steps: usize,
    max_ops: usize,
    expected_steps: &[(u64, u64, u64)],
    expected_logs: &[&str],
) {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(path)
        .arg("--flow")
        .arg(flow)
        .arg("--steps")
        .arg(steps.to_string())
        .arg("--mode")
        .arg("drain")
        .arg("--max-ops")
        .arg(max_ops.to_string())
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("the original benchmark Flow runs under the same budget");
    assert!(
        output.status.success(),
        "benchmark Flow failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["return_value"], "done");
    let observed = report["steps"].as_array().unwrap();
    let work = observed
        .iter()
        .map(|step| {
            let stats = &step["stats"];
            (
                stats["executed_ops"].as_u64().unwrap(),
                stats["pure"]["jit_calls"].as_u64().unwrap(),
                stats["pure"]["vm_calls"].as_u64().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(work, expected_steps, "(executed ops, JIT calls, VM calls)");
    let max_ops = u64::try_from(max_ops).expect("the step budget fits the JSON counter");
    for step in observed {
        assert!(step["stats"]["executed_ops"].as_u64().unwrap() <= max_ops);
        assert_eq!(step["diagnostics"], serde_json::json!([]));
    }
    let completed = observed.last().unwrap();
    assert_eq!(completed["stop_reason"], "Done");
    assert_eq!(
        completed["flow_events"],
        serde_json::json!([{"kind":"return", "value":"done"}])
    );
    let logs = completed["observations"]["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|log| log["message"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(logs, expected_logs);
}

#[test]
fn bench_json_measures_branching_for_loop_pure_jit_characteristics() {
    let path = temp_arcw(
        "script-bench-branching-for-pure-jit",
        r#"
entry bench @entry.branch_for_pure { goto @flow.branch_for_pure }

#[pure]
fn score(base: i64, bonus: i64, scale: i64) -> i64 {
    let weighted = base * (bonus + 2i64)
    return if base >= 3i64 { weighted + scale } else { scale - weighted }
}

bench @bench.branch_for_pure {
    measure iterations = 2 { goto @flow.branch_for_pure }
}

flow branch_for_pure() -> String {
    let values: Vec<i64> = [1i64, 2i64, 3i64, 4i64]
    for item in values {
        let first = score(item, 2i64, 5i64)
        let second = score(first, 1i64, 7i64)
        log.info(second)
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("48")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures branching for-loop pure JIT calls");

    assert!(
        output.status.success(),
        "branching for-loop pure JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert!(
        measurement["per_executed_op_ns"].as_u64().is_some(),
        "bench JSON should expose median per-op cost: {measurement}"
    );
    let counters = &measurement["deterministic"];
    assert_eq!(counters["pure_calls_median"], 8);
    // The emitted branch scopes consume budget. Only the calls in steps 5
    // and 6 can complete physically with eight operations per dispatch.
    assert_eq!(counters["executed_ops_median"], 79);
    assert_eq!(counters["pure_jit_calls_median"], 2);
    assert_eq!(counters["pure_vm_calls_median"], 6);
    assert_eq!(counters["pure_fallbacks_median"], 6);
    assert_eq!(counters["pure_arg_bytes_copied_median"], 0);
    assert_eq!(counters["pure_arg_stack_packs_median"], 0);
    assert_eq!(counters["pure_arg_vec_allocations_median"], 0);
    assert_eq!(counters["pure_arg_bytes_borrowed_median"], 48);
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        1
    );
    assert_bench_flow_run(
        &path,
        "flow.branch_for_pure",
        48,
        8,
        &[
            (8, 0, 1),
            (8, 0, 1),
            (8, 0, 1),
            (8, 0, 1),
            (8, 0, 0),
            (8, 1, 0),
            (8, 1, 0),
            (8, 0, 1),
            (8, 0, 1),
            (7, 0, 0),
        ],
        &["4", "16", "58", "70"],
    );
}

#[test]
fn bench_json_measures_runtime_match_to_pure_jit_characteristics() {
    let path = temp_arcw(
        "script-bench-match-pure-jit",
        r#"
entry bench @entry.match_pure { goto @flow.match_pure }

#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    return base * (bonus + 2i64)
}

bench @bench.match_pure {
    measure iterations = 2 { goto @flow.match_pure }
}

flow match_pure {
    let next = @flow.scored
    match next {
        @flow.scored => goto @flow.scored
        _ => goto @flow.fallback
    }
}

flow scored() -> String {
    let scored = score(3i64, 2i64)
    log.info(scored)
    return "done"
}

flow fallback() -> String {
    let scored = score(1i64, 1i64)
    log.info(scored)
    return "fallback"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("24")
        .arg("--max-ops")
        .arg("8")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures runtime match to pure JIT calls");

    assert!(
        output.status.success(),
        "runtime match pure JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert!(
        measurement["per_executed_op_ns"].as_u64().is_some(),
        "bench JSON should expose median per-op cost: {measurement}"
    );
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 9);
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 1);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        1
    );
    assert_bench_flow_run(
        &path,
        "flow.match_pure",
        24,
        8,
        &[(8, 1, 0), (1, 0, 0)],
        &["12"],
    );
}

#[test]
fn bench_json_measures_thread_scheduling_characteristics() {
    let path = temp_arcw(
        "script-bench-thread-scheduling",
        r#"
entry bench @entry.threads { goto @flow.threads }

bench @bench.threads {
    measure iterations = 1 { goto @flow.threads }
}

flow threads() -> String {
    thread first {
        log.info("first")
    }
    thread second {
        log.info("second")
    }
    thread third {
        log.info("third")
    }
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("16")
        .arg("--max-ops")
        .arg("1")
        .arg("--mode")
        .arg("drain")
        .arg("--json")
        .output()
        .expect("arcw bench measures flow thread scheduling");

    assert!(
        output.status.success(),
        "thread scheduling bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["task_requests_median"], 3);
    assert_eq!(measurement["native_io"]["scheduler"]["submitted"], 3);
    assert_eq!(measurement["native_io"]["scheduler"]["dispatch_sorts"], 0);
    assert_scheduler_completion_counts(measurement, 3);
    assert_native_bridge_phase_timings(measurement);
    assert_eq!(measurement["native_io"]["completed_tasks"], 3);
    assert!(
        measurement["deterministic"]["child_fiber_ticks_median"]
            .as_u64()
            .is_some_and(|ticks| ticks >= 3),
        "bench JSON should expose child-fiber activity ticks: {measurement}"
    );
    assert_eq!(
        measurement["deterministic"]["max_child_fibers_median"], 3,
        "bench JSON should expose peak flow child-fiber fanout: {measurement}"
    );
}

fn assert_scheduler_completion_counts(measurement: &serde_json::Value, expected_events: u64) {
    let scheduler = &measurement["native_io"]["scheduler"];
    assert_eq!(scheduler["dispatch_sort_items"], 0);
    assert_eq!(scheduler["completion_sorts"], 0);
    assert_eq!(scheduler["completion_sort_items"], 0);
    assert_eq!(scheduler["completion_events_in"], expected_events);
    assert_eq!(scheduler["completion_events_out"], expected_events);
    assert!(
        scheduler["completion_normalization_passes"]
            .as_u64()
            .is_some_and(|passes| passes >= 1),
        "bench JSON should expose completion normalization passes: {measurement}"
    );
    assert!(
        scheduler["completion_normalization_checks"]
            .as_u64()
            .is_some(),
        "bench JSON should expose completion normalization checks: {measurement}"
    );
    assert!(
        scheduler["completion_sort_skipped_items"]
            .as_u64()
            .is_some(),
        "bench JSON should expose skipped completion sort items: {measurement}"
    );
    assert!(scheduler.get("joined_completion_events_emitted").is_none());
}

fn assert_native_bridge_phase_timings(measurement: &serde_json::Value) {
    let native_io = &measurement["native_io"];
    for field in [
        "scheduler_submit_elapsed_ns",
        "scheduler_dispatch_elapsed_ns",
        "host_complete_elapsed_ns",
        "event_build_elapsed_ns",
        "scheduler_complete_elapsed_ns",
    ] {
        assert!(
            native_io[field].as_u64().is_some(),
            "bench JSON should expose native bridge timing field `{field}`: {measurement}"
        );
    }
}

fn assert_aot_parallel_policy(measurement: &serde_json::Value, label: &str) {
    assert_eq!(
        measurement["deterministic"]["pure_parallel_policy_checks_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_parallel_batches_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_parallel_skipped_backend_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_parallel_skipped_small_median"],
        0
    );
    assert!(
        measurement["deterministic"]["pure_parallel_work_units_median"]
            .as_u64()
            .is_some_and(|work| work > 4),
        "{label} should report weighted parallel work: {measurement}"
    );
}

#[test]
fn bench_json_measures_checked_in_thread_scheduling_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/001_thread_scheduling.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("16")
        .arg("--max-ops")
        .arg("16")
        .arg("--mode")
        .arg("drain")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in thread scheduling fixture");

    assert!(
        output.status.success(),
        "checked-in thread scheduling bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["native_io"]["scheduler"]["submitted"], 3);
    assert_eq!(measurement["native_io"]["scheduler"]["max_in_flight"], 3);
    assert_eq!(measurement["native_io"]["parallel_batches"], 0);
    assert_eq!(measurement["native_io"]["program_task_terminals"], 3);
    assert_eq!(measurement["native_io"]["scheduler"]["dispatch_sorts"], 0);
    assert_eq!(measurement["native_io"]["scheduler"]["completion_sorts"], 0);
    assert_native_bridge_phase_timings(measurement);
    assert_eq!(
        measurement["native_io"]["scheduler"]["completion_events_in"],
        3
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["completion_events_out"],
        3
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["completion_sort_skipped_items"],
        3
    );
}

#[test]
fn bench_json_measures_checked_in_system_info_thread_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/004_system_info_threads.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("24")
        .arg("--max-ops")
        .arg("24")
        .arg("--mode")
        .arg("drain")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in system info thread fixture");

    assert!(
        output.status.success(),
        "checked-in system info thread bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["task_requests_median"], 6);
    // Core-owned ProgramTask terminals reach the scheduler directly. Only the
    // three adapter completions come back through the execution input boundary.
    assert_eq!(measurement["deterministic"]["task_events_in_median"], 3);
    assert_eq!(measurement["deterministic"]["max_child_fibers_median"], 3);
    assert_eq!(measurement["native_io"]["system_info_ops"], 3);
    assert_eq!(measurement["native_io"]["completed_tasks"], 6);
    assert_eq!(measurement["native_io"]["parallel_batches"], 1);
    assert_eq!(measurement["native_io"]["parallel_system_info_tasks"], 3);
    assert_eq!(measurement["native_io"]["program_task_terminals"], 3);
    assert_eq!(
        measurement["native_io"]["scheduler"]["completion_events_in"],
        6
    );
    assert!(
        measurement["native_io"]["parallel_workers"]
            .as_u64()
            .is_some_and(|workers| workers >= 1)
    );
    assert_eq!(measurement["native_io"]["scheduler"]["submitted"], 6);
    assert_eq!(measurement["native_io"]["scheduler"]["max_in_flight"], 6);
    assert_eq!(
        measurement["native_io"]["scheduler"]["submitted_by_class"]["cpu"],
        3
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["submitted_by_class"]["background"],
        3
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["dispatched_by_class"]["cpu"],
        3
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["dispatched_by_class"]["background"],
        3
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["completed_by_class"]["cpu"],
        3
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["completed_by_class"]["background"],
        3
    );
    assert_eq!(measurement["native_io"]["scheduler"]["dispatch_sorts"], 0);
    assert_native_bridge_phase_timings(measurement);
}

#[test]
fn bench_json_measures_checked_in_inferred_pure_jit_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/005_inferred_pure_jit.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("4")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in inferred pure fixture");

    assert!(
        output.status.success(),
        "checked-in inferred pure bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(
        measurement["executor_stats"]["pure_acceleration"]["annotated"],
        0
    );
    assert_eq!(
        measurement["executor_stats"]["pure_acceleration"]["inferred"],
        1
    );
    assert_eq!(measurement["executor_stats"]["pure_acceleration"]["jit"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 4);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
}

#[test]
fn bench_json_measures_checked_in_branching_iter_pure_jit_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/007_branching_iter_pure_jit.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("6")
        .arg("--warmup")
        .arg("2")
        .arg("--steps")
        .arg("192")
        .arg("--max-ops")
        .arg("192")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in branching iter pure fixture");

    assert!(
        output.status.success(),
        "checked-in branching iter pure bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 16);
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 32);
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 219);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        16
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        256
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 31);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 1);
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(measurement["deterministic"]["line_effects_median"], 17);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        496
    );
    assert_bench_flow_run(
        &path,
        "flow.branching_iter_pure",
        192,
        192,
        &[(192, 30, 1), (27, 1, 0)],
        &[
            "1", "2", "3", "4", "5", "6", "7", "8", "9", "20", "22", "24", "26", "28", "30", "32",
            "422",
        ],
    );
}

#[test]
fn bench_json_measures_checked_in_scalar_for_pure_jit_perf_guard() {
    let path =
        workspace_root().join("tests/fixtures/arcw/spec_should_pass/bench/003_for_pure_jit.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in scalar for-loop pure JIT fixture");

    assert!(
        output.status.success(),
        "checked-in scalar for pure JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert!(
        json["source"].as_str().is_some_and(|source| {
            source.ends_with("003_for_pure_jit.arcw") && !source.contains(':')
        }),
        "bench source should stay path-free and identify the fixture: {json}"
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    assert_eq!(json["compiler"]["runtime_plan"]["pure_call_exprs"], 1);

    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_observational_bench_timings(measurement);
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 16);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 15);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 1);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        240
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );

    let compile = &measurement["executor_stats"]["pure_compile"];
    assert_eq!(compile["jit_attempts"], 1);
    assert_eq!(compile["jit_successes"], 1);
    assert_eq!(compile["jit_failures"], 0);
    assert_eq!(compile["cache_misses"], 0);
    assert_eq!(compile["cache_hits"], 15);
    assert!(
        compile["compile_elapsed_ns"].as_u64().is_some(),
        "JIT compile timing should remain observable but threshold-free: {compile}"
    );
    assert_bench_flow_run(
        &path,
        "flow.for_pure",
        64,
        64,
        &[(64, 10, 1), (36, 5, 0)],
        &[
            "4", "8", "12", "16", "20", "24", "28", "32", "36", "40", "44", "48", "52", "56", "60",
            "64",
        ],
    );
}

#[test]
fn bench_json_measures_checked_in_mixed_for_iter_pure_jit_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/033_mixed_for_iter_pure_jit.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("1")
        .arg("--steps")
        .arg("128")
        .arg("--max-ops")
        .arg("128")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in mixed for/iter pure fixture");

    assert!(
        output.status.success(),
        "checked-in mixed for/iter pure bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        3
    );
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 40);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 3);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 24);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        3
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        24
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        192
    );
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 153);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 40);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        320
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        96
    );
    assert_bench_flow_run(
        &path,
        "flow.mixed_for_iter_pure_jit",
        128,
        128,
        &[(128, 37, 0), (25, 3, 0)],
        &[
            "3", "4", "5", "8", "10", "12", "14", "16", "5", "5", "5", "5", "5", "5", "5", "5",
            "8", "8", "8",
        ],
    );
}

#[test]
fn bench_json_measures_checked_in_mixed_width_for_iter_pure_jit_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/040_mixed_width_for_iter_pure_jit.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("2")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("1")
        .arg("--steps")
        .arg("128")
        .arg("--max-ops")
        .arg("128")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in mixed width for/iter pure fixture");

    assert!(
        output.status.success(),
        "checked-in mixed width for/iter pure bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        5
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "bytecode_vm");
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        5
    );
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 80);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 5);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 40);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        5
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        40
    );
    let row_width = std::mem::size_of::<i16>()
        + std::mem::size_of::<u16>()
        + std::mem::size_of::<isize>()
        + std::mem::size_of::<usize>()
        + std::mem::size_of::<f64>();
    let flat_input_bytes = 8 * 2 * row_width;
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        serde_json::json!(flat_input_bytes)
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 80);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_stack_packs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_copied_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        serde_json::json!(flat_input_bytes * 2)
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        serde_json::json!(8 * row_width)
    );
}

#[test]
fn bench_json_measures_checked_in_wide_for_pure_jit_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/038_wide_for_pure_jit.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in wide scalar pure JIT fixture");

    assert!(
        output.status.success(),
        "checked-in wide scalar pure JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        2
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 16);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 16);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        512
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 0);
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        2
    );
}

#[test]
fn bench_json_measures_checked_in_hot_for_pure_auto_jit_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/039_hot_for_pure_auto_jit.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("4")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("512")
        .arg("--max-ops")
        .arg("512")
        .arg("--pure-backend")
        .arg("auto")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in hot scalar Auto JIT fixture");

    assert!(
        output.status.success(),
        "checked-in hot scalar Auto JIT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        2
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_calls_median"], 256);
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 256);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_fallbacks_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        5120
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["auto_jit_deferred"],
        2
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["auto_jit_promotions"],
        2
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["jit_successes"],
        2
    );
}

#[test]
fn bench_json_measures_checked_in_large_map_pure_batch_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/008_large_map_pure_batch.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("auto")
        .arg("--pure-workers")
        .arg("4")
        .arg("--pure-batch-min-len")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in large map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in large map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_semantic_metrics(&json["compiler"]["semantic"]);
    assert_eq!(json["compiler"]["semantic"]["expressions"], 20);
    assert_eq!(json["compiler"]["semantic"]["calls"], 4);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(
        measurement["deterministic"]["pure_batch_items_median"],
        4096
    );
    assert_eq!(
        measurement["deterministic"]["pure_jit_calls_median"], 4096,
        "{json}"
    );
    assert_eq!(
        measurement["deterministic"]["pure_aot_calls_median"], 0,
        "{json}"
    );
    assert_eq!(
        measurement["executor_stats"]["pure_compile"]["auto_jit_promotions"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_thread_pool_jobs_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        16
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

#[test]
fn bench_json_measures_checked_in_nonuniform_map_pure_batch_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/009_nonuniform_map_pure_batch.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--pure-workers")
        .arg("4")
        .arg("--pure-batch-min-len")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in nonuniform map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in nonuniform map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_semantic_metrics(&json["compiler"]["semantic"]);
    assert_eq!(json["compiler"]["semantic"]["expressions"], 18);
    assert_eq!(json["compiler"]["semantic"]["calls"], 4);
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_rewrite_expr_visits"],
        0
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["sequence_map_sum_fusions"],
        1
    );
    assert_eq!(json["compiler"]["runtime_plan"]["pure_call_exprs"], 1);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        2048
    );
    assert_eq!(
        measurement["deterministic"]["pure_flatten_materializations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_flatten_bytes_copied_median"],
        0
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        2048
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

#[test]
fn bench_json_measures_checked_in_dense_i32_map_pure_batch_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/016_dense_i32_map_pure_batch.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense i32 map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in dense i32 map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["sequence_map_sum_fusions"],
        1
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        1024
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        1024
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

#[test]
fn bench_json_measures_checked_in_small_dense_integer_map_pure_batch_fixtures() {
    for (fixture, input_bytes) in [
        ("029_dense_i8_map_pure_batch.arcw", 32),
        ("030_dense_i16_map_pure_batch.arcw", 64),
        ("031_dense_u8_map_pure_batch.arcw", 32),
        ("032_dense_u16_map_pure_batch.arcw", 64),
    ] {
        let path = workspace_root()
            .join("tests/fixtures/arcw/spec_should_pass/bench")
            .join(fixture);
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("bench")
            .arg(&path)
            .arg("--iterations")
            .arg("3")
            .arg("--warmup")
            .arg("1")
            .arg("--samples")
            .arg("3")
            .arg("--steps")
            .arg("64")
            .arg("--max-ops")
            .arg("64")
            .arg("--pure-backend")
            .arg("jit")
            .arg("--json")
            .output()
            .unwrap_or_else(|error| panic!("arcw bench measures {fixture}: {error}"));

        assert!(
            output.status.success(),
            "{fixture} bench should succeed, stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json = portable_report(&output, &workspace_root());
        assert_eq!(
            json["compiler"]["runtime_plan"]["pure_function_candidates"],
            1
        );
        assert_eq!(
            json["compiler"]["runtime_plan"]["sequence_map_sum_fusions"],
            1
        );
        let measurement = &json["benches"][0]["sections"][0]["measurement"];
        assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
        assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 16);
        assert_eq!(
            measurement["deterministic"]["pure_flat_batch_calls_median"],
            1
        );
        assert_eq!(
            measurement["deterministic"]["pure_flat_batch_items_median"],
            16
        );
        assert_eq!(
            measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
            input_bytes
        );
        assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 16);
        assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
        assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
        assert_eq!(
            measurement["deterministic"]["pure_arg_vec_allocations_median"],
            0
        );
        assert_eq!(
            measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
            input_bytes
        );
        assert_eq!(
            measurement["deterministic"]["pure_result_bytes_copied_median"],
            0
        );
    }
}

#[test]
fn bench_json_measures_checked_in_dense_f32_map_pure_batch_fixture_with_auto_jit() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/022_dense_f32_map_pure_batch.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense f32 map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in dense f32 map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        1024
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        1024
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        512
    );
}

#[test]
fn bench_json_measures_checked_in_dense_f64_map_pure_batch_fixture_with_auto_jit() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/023_dense_f64_map_pure_batch.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense f64 map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in dense f64 map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        2048
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        2048
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        1024
    );
}

#[test]
fn bench_json_measures_checked_in_matrix_f64_math_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/027_matrix_matmul_f64.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--math-backend")
        .arg("ndarray")
        .arg("--value")
        .arg("lhs=matrix/f64/2x2:1.5,2,3.25,4.5")
        .arg("--value")
        .arg("rhs=matrix/f64/2x2:5,6.5,7,8.25")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in f64 matrix math fixture");

    assert!(
        output.status.success(),
        "checked-in f64 matrix math bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["math_calls_median"], 1);
    assert_eq!(
        measurement["deterministic"]["math_accelerated_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        32
    );
    assert_eq!(measurement["executor_stats"]["math"]["ndarray_calls"], 1);
    assert_eq!(measurement["executor_stats"]["math"]["bytes_borrowed"], 64);
    assert_eq!(measurement["executor_stats"]["math"]["bytes_copied"], 0);
    assert_eq!(
        measurement["executor_stats"]["math"]["last_backend"],
        "ndarray"
    );
}

#[test]
fn bench_json_measures_checked_in_tensor_f64_math_fixture() {
    let path =
        workspace_root().join("tests/fixtures/arcw/spec_should_pass/bench/028_tensor_add_f64.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--math-backend")
        .arg("ndarray")
        .arg("--value")
        .arg("lhs=tensor/f64/2x2:1.5,2.25,3.75,4.5")
        .arg("--value")
        .arg("rhs=tensor/f64/2x2:5,6.25,7.5,8.75")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in f64 tensor math fixture");

    assert!(
        output.status.success(),
        "checked-in f64 tensor math bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["math_calls_median"], 1);
    assert_eq!(
        measurement["deterministic"]["math_accelerated_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        32
    );
    assert_eq!(measurement["executor_stats"]["math"]["ndarray_calls"], 1);
    assert_eq!(measurement["executor_stats"]["math"]["bytes_borrowed"], 64);
    assert_eq!(measurement["executor_stats"]["math"]["bytes_copied"], 0);
    assert_eq!(
        measurement["executor_stats"]["math"]["last_backend"],
        "ndarray"
    );
}

#[test]
fn bench_json_measures_checked_in_matrix_add_f64_math_fixture() {
    let path =
        workspace_root().join("tests/fixtures/arcw/spec_should_pass/bench/035_matrix_add_f64.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--math-backend")
        .arg("ndarray")
        .arg("--value")
        .arg("lhs=matrix/f64/2x2:1.5,2.25,3.75,4.5")
        .arg("--value")
        .arg("rhs=matrix/f64/2x2:5,6.25,7.5,8.75")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in f64 matrix-add fixture");

    assert!(
        output.status.success(),
        "checked-in f64 matrix-add bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["math_calls_median"], 1);
    assert_eq!(
        measurement["deterministic"]["math_accelerated_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        64
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        32
    );
    assert_eq!(measurement["executor_stats"]["math"]["ndarray_calls"], 1);
    assert_eq!(measurement["executor_stats"]["math"]["bytes_borrowed"], 64);
    assert_eq!(measurement["executor_stats"]["math"]["bytes_copied"], 0);
    assert_eq!(
        measurement["executor_stats"]["math"]["last_backend"],
        "ndarray"
    );
}

#[test]
fn bench_json_measures_profile_inference_matmul_bias_adapter_fixture() {
    let scalar = profile_inference_matmul_bias_adapter_measurement("scalar");
    assert_eq!(scalar["deterministic"]["math_calls_median"], 1);
    assert_eq!(scalar["deterministic"]["math_accelerated_calls_median"], 0);
    assert_eq!(
        scalar["deterministic"]["pure_arg_bytes_borrowed_median"],
        40
    );
    assert_eq!(
        scalar["deterministic"]["pure_result_bytes_copied_median"],
        16
    );
    assert_eq!(
        scalar["executor_stats"]["math"]["fused_matmul_bias_add_calls"],
        1
    );
    assert_eq!(scalar["executor_stats"]["math"]["scalar_calls"], 1);
    assert_eq!(scalar["executor_stats"]["math"]["last_backend"], "scalar");

    let ndarray = profile_inference_matmul_bias_adapter_measurement("ndarray");
    assert_eq!(ndarray["deterministic"]["math_calls_median"], 1);
    assert_eq!(ndarray["deterministic"]["math_accelerated_calls_median"], 1);
    assert_eq!(
        ndarray["deterministic"]["pure_arg_bytes_borrowed_median"],
        40
    );
    assert_eq!(
        ndarray["deterministic"]["pure_result_bytes_copied_median"],
        16
    );
    assert_eq!(
        ndarray["executor_stats"]["math"]["fused_matmul_bias_add_calls"],
        1
    );
    assert_eq!(ndarray["executor_stats"]["math"]["ndarray_calls"], 1);
    assert_eq!(ndarray["executor_stats"]["math"]["bytes_borrowed"], 40);
    assert_eq!(ndarray["executor_stats"]["math"]["bytes_copied"], 0);
    assert_eq!(ndarray["executor_stats"]["math"]["last_backend"], "ndarray");
}

fn profile_inference_matmul_bias_adapter_measurement(math_backend: &str) -> serde_json::Value {
    let dir = temp_project(&format!(
        "bench-profile-inference-matmul-bias-{math_backend}"
    ));
    let source = dir.path().join("src/main.arcw");
    let manifest = dir.path().join("arcw.toml");
    fs::write(
        &source,
        r"
entry bench @entry.infer { goto @flow.infer_matmul_bias_add_f32 }

bench @bench.infer_matmul_bias_add_f32 {
    measure iterations = 3 { goto @flow.infer_matmul_bias_add_f32 }
}

flow infer_matmul_bias_add_f32(lhs: TensorF32, rhs: TensorF32, bias: TensorF32) -> TensorF32 {
    let product = infer.matmul_bias_add_f32(lhs, rhs, bias)
    return product
}
",
    )
    .expect("write inference adapter bench source");
    fs::write(
        &manifest,
        r#"
schema = 1

[package]
id = "org.arcweft.test.bench-profile-inference"
version = "0.1.0"

[profiles."bench.infer"]
kind = "bench"
entry = "@entry.infer"
source = "src/main.arcw"
adapter = "inference-tensor"
"#,
    )
    .expect("write inference adapter launch profile");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg("--manifest")
        .arg(&manifest)
        .arg("--profile")
        .arg("bench.infer")
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("8")
        .arg("--math-backend")
        .arg(math_backend)
        .arg("--value")
        .arg("lhs=tensor/f32/2x2:1,2,3,4")
        .arg("--value")
        .arg("rhs=tensor/f32/2x2:5,6,7,8")
        .arg("--value")
        .arg("bias=tensor/f32/2:0.5,1.5")
        .arg("--json")
        .output()
        .expect("arcw bench measures profile-selected inference adapter call");

    assert!(
        output.status.success(),
        "profile inference matmul-bias bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_path_absent(&json, &std::env::temp_dir());
    json["benches"][0]["sections"][0]["measurement"].clone()
}

#[test]
fn bench_json_measures_checked_in_dense_u32_map_pure_batch_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/017_dense_u32_map_pure_batch.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense u32 map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in dense u32 map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["sequence_map_sum_fusions"],
        1
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        1024
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        1024
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

#[test]
fn bench_json_measures_checked_in_dense_u64_map_pure_batch_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/018_dense_u64_map_pure_batch.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense u64 map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in dense u64 map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["sequence_map_sum_fusions"],
        1
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        2048
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        2048
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

#[test]
fn bench_json_measures_checked_in_dense_i128_map_pure_batch_fixture() {
    assert_wide_integer_map_pure_batch_fixture(
        "tests/fixtures/arcw/spec_should_pass/bench/019_dense_i128_map_pure_batch.arcw",
    );
}

#[test]
fn bench_json_measures_checked_in_dense_u128_map_pure_batch_fixture() {
    assert_wide_integer_map_pure_batch_fixture(
        "tests/fixtures/arcw/spec_should_pass/bench/020_dense_u128_map_pure_batch.arcw",
    );
}

#[test]
fn bench_json_measures_checked_in_dense_target_size_integer_map_pure_batch_fixtures() {
    for fixture in [
        "036_dense_isize_map_pure_batch.arcw",
        "037_dense_usize_map_pure_batch.arcw",
    ] {
        assert_target_size_integer_map_pure_batch_fixture(
            &format!("tests/fixtures/arcw/spec_should_pass/bench/{fixture}"),
            fixture,
        );
    }
}

fn assert_wide_integer_map_pure_batch_fixture(relative_path: &str) {
    let path = workspace_root().join(relative_path);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense wide integer map pure batch fixture");

    assert!(
        output.status.success(),
        "checked-in dense wide integer map pure batch bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["sequence_map_sum_fusions"],
        1
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        4096
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        4096
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

fn assert_target_size_integer_map_pure_batch_fixture(relative_path: &str, label: &str) {
    let path = workspace_root().join(relative_path);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--pure-backend")
        .arg("jit")
        .arg("--json")
        .output()
        .unwrap_or_else(|error| panic!("arcw bench measures {label}: {error}"));

    assert!(
        output.status.success(),
        "{label} bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(
        json["compiler"]["runtime_plan"]["pure_function_candidates"],
        1
    );
    assert_eq!(
        json["compiler"]["runtime_plan"]["sequence_map_sum_fusions"],
        1
    );
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["pure_batch_calls_median"], 1);
    assert_eq!(measurement["deterministic"]["pure_batch_items_median"], 128);
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_calls_median"],
        1
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_items_median"],
        128
    );
    assert_eq!(
        measurement["deterministic"]["pure_flat_batch_bytes_borrowed_median"],
        2048
    );
    assert_eq!(measurement["deterministic"]["pure_jit_calls_median"], 128);
    assert_eq!(measurement["deterministic"]["pure_aot_calls_median"], 0);
    assert_eq!(measurement["deterministic"]["pure_vm_calls_median"], 0);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_bytes_borrowed_median"],
        2048
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

#[test]
fn bench_json_measures_checked_in_dense_integer_widths_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/012_dense_integer_widths_sum.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense integer widths fixture");

    assert!(
        output.status.success(),
        "checked-in dense integer widths bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_dense_integer_fixture_typed_execution(&path);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 10);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
}

#[test]
fn bench_json_measures_checked_in_dense_scalar_len_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/013_dense_scalar_len.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense scalar len fixture");

    assert!(
        output.status.success(),
        "checked-in dense scalar len bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert!(
        json["source"]
            .as_str()
            .is_some_and(|source| source.ends_with("013_dense_scalar_len.arcw")),
        "dense scalar len bench should report the fixture source without an absolute path: {json}"
    );
    assert_semantic_metrics(&json["compiler"]["semantic"]);
    assert_eq!(json["compiler"]["semantic"]["locals"], 6);
    assert_eq!(json["compiler"]["semantic"]["expressions"], 54);
    assert_eq!(json["compiler"]["semantic"]["calls"], 6);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 8);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
    assert!(
        measurement["elapsed_ns"]["median"]
            .as_u64()
            .is_some_and(|value| value > 0),
        "dense scalar len bench should record elapsed time: {json}"
    );
}

#[test]
fn bench_json_measures_checked_in_dense_textual_scalar_len_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/014_dense_textual_scalar_len.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense textual scalar len fixture");

    assert!(
        output.status.success(),
        "checked-in dense textual scalar len bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert!(
        json["source"]
            .as_str()
            .is_some_and(|source| source.ends_with("014_dense_textual_scalar_len.arcw")),
        "dense textual scalar len bench should report the fixture source without an absolute path: {json}"
    );
    assert_semantic_metrics(&json["compiler"]["semantic"]);
    assert_eq!(json["compiler"]["semantic"]["locals"], 5);
    assert_eq!(json["compiler"]["semantic"]["types"], 5);
    assert_eq!(json["compiler"]["semantic"]["expressions"], 27);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 7);
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
    assert!(
        measurement["elapsed_ns"]["median"]
            .as_u64()
            .is_some_and(|value| value > 0),
        "dense textual scalar len bench should record elapsed time: {json}"
    );
}

#[test]
fn bench_json_measures_checked_in_dense_wide_numeric_len_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/015_dense_wide_numeric_len.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("3")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("3")
        .arg("--steps")
        .arg("64")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in dense wide numeric len fixture");

    assert!(
        output.status.success(),
        "checked-in dense wide numeric len bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert!(
        json["source"]
            .as_str()
            .is_some_and(|source| source.ends_with("015_dense_wide_numeric_len.arcw")),
        "dense wide numeric len bench should report the fixture source without an absolute path: {json}"
    );
    assert_semantic_metrics(&json["compiler"]["semantic"]);
    assert_eq!(json["compiler"]["semantic"]["locals"], 5);
    assert_eq!(json["compiler"]["semantic"]["types"], 6);
    assert_eq!(json["compiler"]["semantic"]["expressions"], 18);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 7);
    assert_eq!(
        measurement["deterministic"]["pure_flatten_materializations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_arg_vec_allocations_median"],
        0
    );
    assert_eq!(
        measurement["deterministic"]["pure_result_bytes_copied_median"],
        0
    );
    assert!(
        measurement["elapsed_ns"]["median"]
            .as_u64()
            .is_some_and(|value| value > 0),
        "dense wide numeric len bench should record elapsed time: {json}"
    );
}

#[test]
fn bench_json_measures_checked_in_linear_aot_fixture() {
    let path =
        workspace_root().join("tests/fixtures/arcw/spec_should_pass/bench/006_linear_aot.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--executor")
        .arg("aot")
        .arg("--iterations")
        .arg("4")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("8")
        .arg("--max-ops")
        .arg("8")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in linear AOT fixture");

    assert!(
        output.status.success(),
        "checked-in linear AOT bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "aot");
    assert_eq!(measurement["executor_stats"]["aot_fast_path_ops"], 3);
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 3);
    assert_eq!(measurement["deterministic"]["line_effects_median"], 1);
}

#[test]
fn bench_json_measures_checked_in_mixed_aot_prefix_fixture() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_pass/bench/034_mixed_aot_prefix.arcw");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--executor")
        .arg("aot")
        .arg("--iterations")
        .arg("4")
        .arg("--warmup")
        .arg("1")
        .arg("--steps")
        .arg("8")
        .arg("--max-ops")
        .arg("8")
        .arg("--json")
        .output()
        .expect("arcw bench measures checked-in mixed AOT prefix fixture");

    assert!(
        output.status.success(),
        "checked-in mixed AOT prefix bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(json["compiler"]["aot"]["mixed_dispatch_flows"], 1);
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["executor"], "aot");
    assert_eq!(measurement["executor_stats"]["aot_fast_path_ops"], 2);
    assert_eq!(measurement["deterministic"]["executed_ops_median"], 5);
    assert_eq!(measurement["deterministic"]["line_effects_median"], 1);
}

#[test]
fn bench_json_measures_pure_helper_with_vm_aot_and_jit() {
    let path = temp_arcw(
        "script-bench-pure-helper",
        r"
#[pure]
fn score(base: i64, bonus: i64, scale: i64) -> i64 {
    let boosted = bonus + 2
    let weighted = base * boosted
    return if base >= 3 { weighted + scale } else { scale }
}

bench @bench.pure_score {
    measure iterations = 4 { pure(score) }
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("4")
        .arg("--warmup")
        .arg("1")
        .arg("--samples")
        .arg("2")
        .arg("--input-seed")
        .arg("5")
        .arg("--pure-backend")
        .arg("aot")
        .arg("--pure-workers")
        .arg("2")
        .arg("--pure-batch-min-len")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw bench runs pure helper measurement");

    assert!(
        output.status.success(),
        "pure helper bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    assert_eq!(json["benches"][0]["id"], "bench.pure_score");
    assert_eq!(json["benches"][0]["status"], "measured");
    assert_pure_helper_bench_json(&json);
}

fn assert_pure_helper_bench_json(json: &serde_json::Value) {
    let pure_helper = &json["benches"][0]["sections"][0]["pure_helper"];
    assert_eq!(pure_helper["helper"], "score");
    assert_eq!(pure_helper["matches_vm"], true);
    assert_eq!(pure_helper["warmup"], 1);
    assert_eq!(pure_helper["iterations"], 4);
    assert_eq!(pure_helper["samples"], 2);
    assert_eq!(
        pure_helper["deterministic"]["vm_accumulator"],
        pure_helper["deterministic"]["aot_accumulator"]
    );
    assert_eq!(
        pure_helper["deterministic"]["vm_accumulator"],
        pure_helper["deterministic"]["jit_accumulator"]
    );
    assert_eq!(
        pure_helper["deterministic"]["vm_accumulator"],
        pure_helper["deterministic"]["jit_batch_accumulator"]
    );

    let timings = &pure_helper["timings"];
    assert_eq!(
        timings["vm_elapsed_ns"], timings["vm_samples"]["median"],
        "VM median should be exposed both as the top-level elapsed value and in the sample summary"
    );
    assert_eq!(timings["aot_elapsed_ns"], timings["aot_samples"]["median"]);
    assert_eq!(timings["jit_elapsed_ns"], timings["jit_samples"]["median"]);
    assert_sample_summary_is_ordered(&timings["vm_samples"]);
    assert_sample_summary_is_ordered(&timings["aot_samples"]);
    assert_sample_summary_is_ordered(&timings["jit_samples"]);
    assert!(
        timings["vm_per_iteration_ns"]
            .as_u64()
            .is_some_and(|value| value > 0)
            && timings["aot_per_iteration_ns"]
                .as_u64()
                .is_some_and(|value| value > 0)
            && timings["jit_per_iteration_ns"]
                .as_u64()
                .is_some_and(|value| value > 0),
        "per-iteration timings should be positive: {timings}"
    );
    assert!(
        timings["speedup_x"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .is_some(),
        "JIT speedup should be numeric: {timings}"
    );
    assert!(
        timings["aot_speedup_x"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .is_some(),
        "AOT speedup should be numeric: {timings}"
    );
    let jit_batch = &pure_helper["jit_batch"];
    assert_eq!(
        jit_batch["elapsed_ns"], jit_batch["samples"]["median"],
        "JIT batch median should be exposed both as elapsed and in the sample summary"
    );
    assert_sample_summary_is_ordered(&jit_batch["samples"]);
    assert!(
        jit_batch["compile_elapsed_ns"].as_u64().is_some()
            && jit_batch["per_iteration_ns"]
                .as_u64()
                .is_some_and(|value| value > 0)
            && jit_batch["speedup_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some()
            && jit_batch["jit_call_speedup_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some(),
        "pure helper bench should expose batch loop counters: {jit_batch}"
    );
    assert_runtime_pure_batch_json(pure_helper);
    assert_eq!(
        pure_helper["vm_stats"]["evaluated_binary_ops"],
        pure_helper["aot_stats"]["evaluated_binary_ops"]
    );
    let vm_binary_ops = pure_helper["vm_stats"]["evaluated_binary_ops"]
        .as_u64()
        .expect("VM binary op count is numeric");
    let jit_binary_ops = pure_helper["jit_stats"]["evaluated_binary_ops"]
        .as_u64()
        .expect("JIT binary op count is numeric");
    assert!(
        jit_binary_ops >= vm_binary_ops && vm_binary_ops > 0,
        "JIT compile stats cover the full expression while VM/AOT runtime stats cover the exercised branch: {pure_helper}"
    );
    assert!(
        pure_helper["vm_stats"]["evaluated_exprs"]
            .as_u64()
            .is_some_and(|value| value > 0)
    );
}

mod pure_measurement_boundary_tests {
    use super::*;

    const SCORE: &str = r"
#[pure]
fn score(base: i64, bonus: i64, scale: i64) -> i64 {
    let boosted = bonus + 2
    let weighted = base * boosted
    return if base >= 3 { weighted + scale } else { scale }
}
bench @bench.score {
    measure iterations = 4 { pure(score) }
}
";

    fn bench(source: &str, backend: &str, max_ops: usize) -> std::process::Output {
        let path = temp_arcw("pure-measurement-boundary", source);
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("bench")
            .arg(&path)
            .args([
                "--iterations",
                "4",
                "--warmup",
                "1",
                "--samples",
                "2",
                "--input-seed",
                "5",
                "--pure-workers",
                "2",
                "--pure-batch-min-len",
                "1",
            ])
            .arg("--pure-backend")
            .arg(backend)
            .arg("--max-ops")
            .arg(max_ops.to_string())
            .arg("--json")
            .output()
            .unwrap()
    }

    fn measured(output: &std::process::Output) -> serde_json::Value {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["benches"][0]["status"], "measured");
        assert_eq!(value["benches"][0]["sections"][0]["status"], "measured");
        value["benches"][0]["sections"][0]["pure_helper"].clone()
    }

    #[test]
    fn pure_bench_explicit_vm_aot_auto_share_checked_source_and_input_series() {
        let mut expected = None;
        for backend in ["vm", "aot", "auto"] {
            let pure = measured(&bench(SCORE, backend, 64));
            assert_eq!(pure["helper"], "score");
            assert_eq!(
                pure["input_bindings"],
                serde_json::json!(["base", "bonus", "scale"])
            );
            assert_eq!(pure["input_seed"], 5);
            assert_eq!(pure["vm_max_ops"], 64);
            assert_eq!(pure["matches_vm"], true);
            assert_eq!(pure["warmup"], 1);
            assert_eq!(pure["iterations"], 4);
            assert_eq!(pure["samples"], 2);
            let batch = &pure["runtime_batch"];
            assert_eq!(batch["matches_vm"], true);
            assert_eq!(batch["config"]["backend"], backend);
            assert_eq!(batch["stats"]["batch_calls"], 2);
            assert_eq!(batch["stats"]["batch_items"], 8);
            assert_eq!(batch["stats"]["pure_calls"], 8);
            assert_eq!(
                batch["accumulator"],
                pure["deterministic"]["vm_accumulator"]
            );
            assert_eq!(
                pure["deterministic"]["aot_accumulator"],
                batch["accumulator"]
            );
            assert_eq!(
                pure["deterministic"]["jit_accumulator"],
                batch["accumulator"]
            );
            assert_eq!(
                pure["deterministic"]["jit_batch_accumulator"],
                batch["accumulator"]
            );
            if backend == "vm" {
                assert_eq!(batch["stats"]["vm_calls"], 8);
                assert_eq!(batch["stats"]["aot_calls"], 0);
                assert_eq!(batch["stats"]["jit_calls"], 0);
            }
            if let Some(value) = &expected {
                assert_eq!(value, &batch["accumulator"]);
            }
            expected = Some(batch["accumulator"].clone());
            assert_sample_summary_is_ordered(&pure["timings"]["vm_samples"]);
            assert_sample_summary_is_ordered(&batch["samples"]);
        }
    }

    #[test]
    fn pure_bench_fallible_native_body_uses_bounded_vm_in_configured_aot_auto_batch() {
        let source = r"
fn score(base: i64, bonus: i64, scale: i64) -> i64 effects {} {
    let boosted = bonus + 2i64
    let weighted = base * boosted
    let adjusted = -weighted / scale
    return if base >= 3 { adjusted + scale } else { scale }
}
bench @bench.fallible_score { measure { pure(score) } }
";
        for backend in ["aot", "auto"] {
            let pure = measured(&bench(source, backend, 64));
            let batch = &pure["runtime_batch"];
            assert_eq!(batch["config"]["backend"], backend);
            assert_eq!(batch["stats"]["batch_calls"], 2);
            assert_eq!(batch["stats"]["pure_calls"], 8);
            assert_eq!(batch["stats"]["vm_calls"], 8);
            assert_eq!(batch["stats"]["fallbacks"], 8);
            assert_eq!(batch["stats"]["aot_calls"], 0);
            assert_eq!(batch["stats"]["jit_calls"], 0);
            if backend == "aot" {
                assert_eq!(batch["compile"]["aot_successes"], 1);
            }
            let compiled = batch["compile"]["aot_successes"].as_u64().unwrap()
                + batch["compile"]["jit_successes"].as_u64().unwrap();
            assert_eq!(compiled, 1);
            assert_eq!(
                batch["accumulator"],
                pure["deterministic"]["vm_accumulator"]
            );
            assert_eq!(
                pure["deterministic"]["aot_accumulator"],
                batch["accumulator"]
            );
            assert_eq!(
                pure["deterministic"]["jit_accumulator"],
                batch["accumulator"]
            );
            assert_eq!(
                pure["deterministic"]["jit_batch_accumulator"],
                batch["accumulator"]
            );
            assert!(pure["jit_stats"]["evaluated_exprs"].as_u64().unwrap() > 0);
            assert!(pure["aot_stats"]["evaluated_exprs"].as_u64().unwrap() > 0);
        }
    }

    #[test]
    fn pure_bench_zero_argument_checked_function_is_invoked_for_every_row() {
        let source = r"
#[pure]
fn constant() -> i64 {
    let value = 7i64
    return value
}
bench @bench.constant { measure { pure(constant) } }
";
        let pure = measured(&bench(source, "vm", 64));
        assert_eq!(pure["helper"], "constant");
        assert_eq!(pure["input_bindings"], serde_json::json!([]));
        assert_eq!(pure["runtime_batch"]["accumulator"], 56);
        assert_eq!(pure["runtime_batch"]["stats"]["pure_calls"], 8);
        assert_eq!(pure["runtime_batch"]["stats"]["vm_calls"], 8);
        assert_eq!(pure["runtime_batch"]["stats"]["arg_bytes_borrowed"], 0);
        assert_eq!(pure["deterministic"]["vm_accumulator"], 56);
        assert_eq!(pure["deterministic"]["aot_accumulator"], 56);
        assert_eq!(pure["deterministic"]["jit_accumulator"], 56);
        assert_eq!(pure["deterministic"]["jit_batch_accumulator"], 56);
    }

    fn rejected(
        source: &str,
        backend: &str,
        max_ops: usize,
        helper: &str,
        expected: serde_json::Value,
    ) {
        let output = bench(source, backend, max_ops);
        let report = failed_measurement(&output, 0, "pure_helper");
        let diagnostic = &report["benches"][0]["sections"][0]["diagnostics"][0];
        assert_eq!(diagnostic["helper"], helper);
        assert_eq!(diagnostic["failure"], expected);
    }

    #[test]
    fn pure_bench_exhausted_explicit_budget_is_terminal_on_every_requested_backend() {
        for backend in ["vm", "aot", "auto"] {
            rejected(
                SCORE,
                backend,
                0,
                "score",
                serde_json::json!({"kind":"budget_exhausted","max_ops":0}),
            );
        }
    }

    #[test]
    fn pure_bench_unknown_helper_is_rejected_from_the_checked_catalog() {
        let source = r"
fn score(base: i64) -> i64 { return base }
bench @bench.missing { measure { pure(missing) } }
";
        for backend in ["vm", "aot", "auto"] {
            rejected(
                source,
                backend,
                64,
                "missing",
                serde_json::json!({"kind":"missing"}),
            );
        }
    }

    #[test]
    fn pure_bench_effectful_helper_is_rejected_before_invocation() {
        let source = r#"
fn noisy() -> i64 effects { log.write } {
    log.info("must not execute during measurement")
    return 7i64
}
bench @bench.noisy { measure { pure(noisy) } }
"#;
        for backend in ["vm", "aot", "auto"] {
            rejected(
                source,
                backend,
                64,
                "noisy",
                serde_json::json!({"kind":"external_effects"}),
            );
        }
    }

    #[test]
    fn pure_bench_non_i64_abi_is_rejected_without_rebinding_or_coercion() {
        let source = r"
fn boolean(value: bool) -> bool { return value }
bench @bench.boolean { measure { pure(boolean) } }
";
        rejected(
            source,
            "vm",
            64,
            "boolean",
            serde_json::json!({"kind":"unsupported_abi"}),
        );
    }
}

fn assert_runtime_pure_batch_json(pure_helper: &serde_json::Value) {
    let runtime_batch = &pure_helper["runtime_batch"];
    assert_eq!(runtime_batch["matches_vm"], true);
    assert_eq!(
        runtime_batch["accumulator"],
        pure_helper["deterministic"]["vm_accumulator"]
    );
    assert_eq!(runtime_batch["config"]["backend"], "aot");
    assert_eq!(runtime_batch["config"]["workers"]["fixed"], 2);
    assert_eq!(runtime_batch["config"]["resolved_workers"], 2);
    assert_eq!(runtime_batch["config"]["worker_pool_active"], true);
    assert_eq!(runtime_batch["config"]["batch_min_len"], 1);
    assert_eq!(runtime_batch["compile"]["aot_successes"], 1);
    assert_eq!(runtime_batch["stats"]["batch_calls"], 2);
    assert_eq!(runtime_batch["stats"]["batch_items"], 8);
    assert_eq!(runtime_batch["stats"]["pure_calls"], 8);
    assert_eq!(runtime_batch["stats"]["aot_calls"], 8);
    assert_eq!(runtime_batch["stats"]["arg_stack_packs"], 0);
    assert_eq!(runtime_batch["stats"]["arg_vec_allocations"], 0);
    assert_eq!(runtime_batch["stats"]["arg_bytes_copied"], 0);
    assert!(
        runtime_batch["stats"]["arg_bytes_borrowed"]
            .as_u64()
            .is_some_and(|bytes| bytes > 0),
        "runtime pure batch should report borrowed flat input bytes: {runtime_batch}"
    );
    assert!(
        runtime_batch["stats"]["thread_pool_jobs"]
            .as_u64()
            .is_some_and(|jobs| jobs >= 2),
        "runtime pure batch should use the configured worker pool: {runtime_batch}"
    );
}

#[test]
fn bench_json_checks_runtime_assert_sections() {
    let path = temp_arcw(
        "script-bench-assert",
        r#"
entry bench @entry.measured { goto @flow.measured }

signal bench_done: Watch<bool>

bench @bench.runtime_assert {
    measure iterations = 1 { goto @flow.measured }
    assert { expect.log(.info, contains="bench observed") }
    assert { expect.signal(@signal.bench_done, true) }
    assert { expect.no_assertion_failures() }
}

flow measured() -> String effects { signal.write, log.write } {
    log.info("bench observed")
    signal.set(@signal.bench_done, true)
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("4")
        .arg("--json")
        .output()
        .expect("arcw bench runs runtime assertions");

    assert!(
        output.status.success(),
        "bench assertions should pass, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    let bench = &report["benches"][0];
    assert_eq!(bench["id"], "bench.runtime_assert");
    assert_eq!(bench["status"], "measured");
    assert_eq!(bench["diagnostics"], serde_json::json!([]));
    let sections = bench["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 4);
    for section in &sections[1..] {
        assert_eq!(section["name"], "assert");
        assert_eq!(section["status"], "validated");
        assert_eq!(section["diagnostics"], serde_json::json!([]));
    }
}

#[test]
fn bench_json_fails_runtime_assert_sections() {
    let path = temp_arcw(
        "script-bench-assert-fail",
        r#"
entry bench @entry.measured { goto @flow.measured }

signal bench_done: Watch<bool>

bench @bench.runtime_assert_fail {
    measure iterations = 1 { goto @flow.measured }
    assert { expect.no_assertion_failures() }
    assert { expect.signal(@signal.bench_done, false) }
    assert { expect.signal(@signal.bench_done, true) }
}

flow measured() -> String effects { signal.write } {
    signal.set(@signal.bench_done, true)
    return "done"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("4")
        .arg("--json")
        .output()
        .expect("arcw bench runs failing runtime assertions");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = cli_report(&output);
    let bench = &report["benches"][0];
    assert_eq!(bench["id"], "bench.runtime_assert_fail");
    assert_failed_bench_assertion(bench, 2, "signal");
    let sections = bench["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 4);
    for section in [&sections[1], &sections[3]] {
        assert_eq!(section["name"], "assert");
        assert_eq!(section["status"], "validated");
        assert_eq!(section["diagnostics"], serde_json::json!([]));
    }
}

#[test]
fn bench_json_measures_native_file_tasks() {
    let dir = temp_dir("bench-native-file-task");
    let source_path = dir.path().join("bench.arcw");
    let save_dir = dir.path().join(".arcweft").join("save");
    fs::create_dir_all(&save_dir).expect("create virtual save root");
    fs::write(save_dir.join("input.txt"), "bench-native-ok").expect("seed virtual input");
    fs::write(
        &source_path,
        r#"
entry bench @entry.bench_io { goto @flow.bench_io }

extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }

bench @bench.native_io {
    measure iterations = 1 { goto @flow.bench_io }
    assert { expect.file(path.save("output.txt"), equals="bench-native-ok") }
}

flow bench_io() -> String effects { fs.read(save), fs.write(save) } {
    let text = match (await fs.read_text(path.save("input.txt"))) { .Ok(text) => text, .Err(_) => "read_failed" }
    let output = match (await fs.write_text(path.save("output.txt"), text.to_string())) { .Ok(_) => text, .Err(_) => "write_failed" }
    return output
}
"#,
    )
    .expect("write native bench fixture");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&source_path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("5")
        .arg("--json")
        .output()
        .expect("arcw bench runs native file task");

    assert!(
        output.status.success(),
        "native file task bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = portable_report(&output, dir.path());
    let measurement = bench_measurement(&report, "bench.native_io");
    assert_eq!(measurement["deterministic"]["task_requests_median"], 2);
    assert_eq!(measurement["deterministic"]["task_events_in_median"], 2);
    assert_native_file_copy(&measurement["native_io"], 15);
    assert_eq!(
        fs::read_to_string(save_dir.join("output.txt")).expect("read virtual output"),
        "bench-native-ok"
    );
}

#[test]
fn bench_json_measures_traverse_parallel_file_tasks() {
    let dir = temp_dir("bench-traverse-parallel");
    let source_path = dir.path().join("bench.arcw");
    let save_dir = dir.path().join(".arcweft").join("save");
    fs::create_dir_all(&save_dir).expect("create virtual save root");
    fs::write(save_dir.join("a.txt"), "A").expect("seed input a");
    fs::write(save_dir.join("b.txt"), "B").expect("seed input b");
    fs::write(save_dir.join("c.txt"), "C").expect("seed input c");
    fs::write(
        &source_path,
        r#"
entry bench @entry.parallel_io { goto @flow.parallel_io }

extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }

bench @bench.parallel_io {
    measure iterations = 1 { goto @flow.parallel_io }
    assert { expect.file(path.save("output.txt"), equals="done") }
}

flow parallel_io() -> String effects { fs.read(save), fs.write(save) } {
    let paths = [path.save("a.txt"), path.save("b.txt"), path.save("c.txt")]
    let values = match (await paths.traverse(fs.read_text).parallel(limit = 2)) { .Ok(values) => values, .Err(_) => [] }
    let status = match (await fs.write_text(path.save("output.txt"), "done")) { .Ok(_) => "done", .Err(_) => "write_failed" }
    return status
}
"#,
    )
    .expect("write traverse parallel bench fixture");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&source_path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("12")
        .arg("--json")
        .output()
        .expect("arcw bench runs traverse parallel file tasks");

    assert!(
        output.status.success(),
        "traverse parallel bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = portable_report(&output, dir.path());
    let measurement = bench_measurement(&report, "bench.parallel_io");
    assert_eq!(measurement["deterministic"]["task_requests_median"], 4);
    assert_eq!(measurement["deterministic"]["task_events_in_median"], 4);
    let native_io = &measurement["native_io"];
    assert_completed_tasks(native_io, 4);
    assert_eq!(native_io["scheduler"]["max_in_flight"], 2);
    assert_eq!(native_io["parallel_batches"], 1);
    assert_eq!(native_io["parallel_tasks"], 2);
    assert_eq!(native_io["parallel_io_tasks"], 2);
    assert_eq!(native_io["program_task_terminals"], 0);
    assert_eq!(native_io["read_ops"], 3);
    assert_eq!(native_io["write_ops"], 1);
    assert_eq!(
        fs::read_to_string(save_dir.join("output.txt")).expect("read virtual output"),
        "done"
    );
    assert_eq!(native_io["completed_tasks"], 8);
    assert_eq!(native_io["completed_host_calls"], 4);
    assert_eq!(native_io["failed_tasks"], 0);
}

#[test]
fn bench_json_measures_threaded_native_read_scheduling() {
    let dir = temp_dir("bench-threaded-native-read");
    let source_path = dir.path().join("bench.arcw");
    let save_dir = dir.path().join(".arcweft").join("save");
    fs::create_dir_all(&save_dir).expect("create virtual save root");
    fs::write(save_dir.join("a.txt"), "alpha").expect("seed input a");
    fs::write(save_dir.join("b.txt"), "beta").expect("seed input b");
    fs::write(
        &source_path,
        r#"
entry bench @entry.threaded_reads { goto @flow.threaded_reads }

extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
}
extern capability path { fn save(path: String) -> VirtualPath }

bench @bench.threaded_reads {
    measure iterations = 1 { goto @flow.threaded_reads }
}

flow threaded_reads() -> String effects { fs.read(save), log.write, control.spawn } {
    thread left {
        let text = match (await fs.read_text(path.save("a.txt"))) { .Ok(text) => text, .Err(_) => "left_failed" }
        log.info(text)
    }
    thread right {
        let text = match (await fs.read_text(path.save("b.txt"))) { .Ok(text) => text, .Err(_) => "right_failed" }
        log.info(text)
    }
    return "done"
}
"#,
    )
    .expect("write threaded native read bench fixture");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&source_path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("16")
        .arg("--max-ops")
        .arg("16")
        .arg("--mode")
        .arg("drain")
        .arg("--json")
        .output()
        .expect("arcw bench runs threaded native reads");

    assert!(
        output.status.success(),
        "threaded native read bench should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &std::env::temp_dir());
    let measurement = &json["benches"][0]["sections"][0]["measurement"];
    assert_eq!(measurement["deterministic"]["task_requests_median"], 4);
    assert_eq!(measurement["deterministic"]["task_events_in_median"], 2);
    assert_eq!(measurement["deterministic"]["max_child_fibers_median"], 2);
    assert_eq!(measurement["native_io"]["completed_tasks"], 6);
    assert_eq!(measurement["native_io"]["program_task_terminals"], 2);
    assert_eq!(measurement["native_io"]["completed_host_calls"], 2);
    assert_eq!(measurement["native_io"]["read_ops"], 2);
    assert_eq!(measurement["native_io"]["scheduler"]["submitted"], 4);
    assert_eq!(measurement["native_io"]["scheduler"]["dispatched"], 4);
    assert_eq!(measurement["native_io"]["scheduler"]["max_in_flight"], 4);
    assert_eq!(
        measurement["native_io"]["scheduler"]["completion_events_in"],
        4
    );
    assert_eq!(
        measurement["native_io"]["scheduler"]["completion_events_out"],
        4
    );
    assert_native_bridge_phase_timings(measurement);
    assert!(
        measurement["native_io"]["scheduler"]["completion_normalization_checks"]
            .as_u64()
            .is_some_and(|checks| checks >= 1),
        "threaded native reads should expose completion normalization checks: {measurement}"
    );
    assert_eq!(measurement["native_io"]["parallel_io_tasks"], 2);
    assert_eq!(measurement["native_io"]["parallel_system_info_tasks"], 0);
    assert_eq!(measurement["native_io"]["program_task_terminals"], 2);
    assert!(
        measurement["native_io"]["parallel_batches"]
            .as_u64()
            .is_some_and(|batches| batches >= 1),
        "threaded native reads should expose parallel scheduler completion: {measurement}"
    );
}

#[test]
fn bench_json_fails_native_file_assertions() {
    let dir = temp_dir("bench-native-file-assert-fail");
    let source_path = dir.path().join("bench.arcw");
    fs::write(
        &source_path,
        r#"
entry bench @entry.write_actual { goto @flow.write_actual }

extern capability fs {
    type FsError
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }

bench @bench.native_file_assert {
    measure iterations = 1 { goto @flow.write_actual }
    assert { expect.file(path.save("output.txt"), equals="expected") }
}

flow write_actual() -> String effects { fs.write(save) } {
    let status = match (await fs.write_text(path.save("output.txt"), "actual")) { .Ok(_) => "done", .Err(_) => "write_failed" }
    return status
}
"#,
    )
    .expect("write failing native file assertion fixture");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&source_path)
        .arg("--iterations")
        .arg("1")
        .arg("--warmup")
        .arg("0")
        .arg("--steps")
        .arg("4")
        .arg("--json")
        .output()
        .expect("arcw bench runs failing native file assertion");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = portable_report(&output, dir.path());
    let bench = &report["benches"][0];
    assert_eq!(bench["id"], "bench.native_file_assert");
    assert_failed_bench_assertion(bench, 1, "file");
    assert_eq!(
        fs::read_to_string(dir.path().join(".arcweft/save/output.txt")).unwrap(),
        "actual"
    );
}

#[test]
fn bench_json_skips_adapter_only_script_benches() {
    let path = temp_arcw(
        "script-bench-adapter",
        r"
bench @bench.audio audio {
    setup { audio.play(@bgm.alice_theme) }
    measure iterations = 3 { render_audio_offline() }
}
",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw bench runs");

    assert!(
        output.status.success(),
        "adapter-only bench should be skipped, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["benches"][0]["id"], "bench.audio");
    assert_eq!(report["benches"][0]["status"], "skipped");
    assert_eq!(
        report["benches"][0]["sections"].as_array().unwrap().len(),
        2
    );
    assert_eq!(report["benches"][0]["target"]["kind"], "adapter");
    assert_eq!(report["benches"][0]["target"]["name"], "audio");
    for section in report["benches"][0]["sections"].as_array().unwrap() {
        assert_eq!(section["status"], "skipped");
        assert!(section["measurement"].is_null());
    }
}

#[test]
fn bench_json_does_not_guess_an_adapter_from_unsupported_commands() {
    let path = temp_arcw(
        "script-bench-headless-unknown",
        r"
bench @bench.audio {
    setup { audio.play(@bgm.alice_theme) }
    measure iterations = 3 { render_audio_offline() }
}
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bench")
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let bench = &report["benches"][0];
    assert_eq!(bench["target"]["kind"], "headless");
    assert_eq!(bench["status"], "failed");
    let sections = bench["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 2);
    for (section, name) in sections.iter().zip(["setup", "measure"]) {
        assert_eq!(section["name"], name);
        assert_eq!(section["status"], "failed");
        let [diagnostic] = section["diagnostics"].as_array().unwrap().as_slice() else {
            panic!("one unsupported command per section")
        };
        assert_eq!(diagnostic["code"], "unsupported_command");
        assert!(section["measurement"].is_null());
    }
    assert_eq!(bench["diagnostics"].as_array().unwrap().len(), 2);
}

#[test]
fn bench_json_named_adapter_skips_execution_but_keeps_plan_validation() {
    for (body, expected_status) in [
        ("measure { goto @flow.must_not_run }", "skipped"),
        ("setup {}", "failed"),
        ("unknown_section()\nmeasure {}", "failed"),
    ] {
        let source = format!(
            "entry bench @entry.adapter {{ goto @flow.must_not_run }}\nbench @bench.adapter studio {{ {body} }}\nflow must_not_run() -> String {{ return \"not-measured\" }}\n"
        );
        let path = temp_arcw("script-bench-named-adapter", &source);
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("bench")
            .arg(&path)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(output.status.success(), expected_status == "skipped");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let bench = &report["benches"][0];
        assert_eq!(bench["target"]["name"], "studio");
        assert_eq!(bench["status"], expected_status);
        for section in bench["sections"].as_array().unwrap() {
            assert!(section["measurement"].is_null());
            assert!(section["pure_helper"].is_null());
        }
    }
}

#[test]
fn source_tools_reject_other_extensions_without_modifying_the_file() {
    let source = "flow main() -> i32 { return 1i32 }\n";
    for extension in ["arcw", "arwt", "txt", ""] {
        let path = temp_file("direct-extension", extension, source);
        for verb in ["check", "fmt"] {
            let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
                .arg(verb)
                .arg(&path)
                .arg("--json")
                .output()
                .unwrap();
            let expected = if extension == "arcw" { 0 } else { 2 };
            assert_eq!(
                output.status.code(),
                Some(expected),
                "{verb} {extension}: {output:?}"
            );
            if expected != 0 {
                assert!(output.stdout.is_empty());
            }
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
        }
    }
}

#[test]
fn tooling_directory_scan_ignores_non_arcw_files() {
    let dir = temp_dir("tooling-directory-scan");
    let arcw = dir.path().join("valid.arcw");
    let arwt = dir.path().join("invalid.arwt");
    fs::write(
        &arcw,
        r#"
flow main() -> String {
    return "done"
}
"#,
    )
    .expect("write valid arcw fixture");
    fs::write(&arwt, "this is intentionally not arcw {").expect("write ignored arwt fixture");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("fmt")
        .arg(dir.path())
        .output()
        .expect("arcw fmt runs");

    assert!(
        output.status.success(),
        "tooling directory scan should ignore non-arcw files, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn spec_valid_run_edge_fixture_now_executes() {
    let relative_path = "tests/fixtures/arcw/spec_should_pass/check/011_dialogue_line_value_and_handle_discard.arcw";
    let path = workspace_root().join(relative_path);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .arg(&path)
        .args(["--entry", "entry.main"])
        .arg("--json")
        .arg("--steps")
        .arg("5")
        .output()
        .expect("arcw run runs");

    assert!(
        output.status.success(),
        "{} should now execute, stdout: {}, stderr: {}",
        path.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn verify_json_rejects_flow_yield_before_lowering_at_the_authored_statement() {
    let path = workspace_root()
        .join("tests/fixtures/arcw/spec_should_fail/016_yield_in_flow_rejected.arcw");
    let source = fs::read_to_string(&path).expect("read the authored yield fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("verify")
        .arg(&path)
        .arg("--json")
        .output()
        .expect("arcw verify checks the Flow frame");
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("structured semantic rejection");
    assert_eq!(report["status"], "denied");
    assert_eq!(report["stage"], "type-check");
    let diagnostics = report["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0]["diagnostic"];
    assert_eq!(diagnostic["code"], "sema.yield.context");
    assert_eq!(diagnostic["severity"], "error");
    assert_eq!(
        project_diagnostics::excerpt(&source, &diagnostic["span"]),
        "yield 1i32"
    );
    assert!(report.get("obligations").is_none());
    assert!(report.get("solver_checks").is_none());
    let labels = diagnostic["labels"].as_array().unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0]["style"], "primary");
    assert_eq!(labels[0]["span"], diagnostic["span"]);
}

#[test]
fn verify_links_unsafe_audit_actions_to_the_rejected_source_and_obligation() {
    let root = workspace_root().join("tests/fixtures/arcw/spec_should_fail");
    for name in [
        "019_unsafe_lifetime_missing_reason_rejected.arcw",
        "020_unsafe_block_missing_safety_doc_rejected.arcw",
    ] {
        let path = root.join(name);
        let source = std::fs::read_to_string(&path).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("verify")
            .arg(&path)
            .arg("--json")
            .output()
            .expect("verify runs");
        assert_eq!(output.status.code(), Some(1), "{name}");
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("structured verification report");
        let issues = report["diagnostics"].as_array().unwrap();
        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue["id"], "verify.pending.unsafe_audit.unsafe.cache");
        assert_eq!(issue["severity"], "error");
        assert_eq!(issue["obligation"], "unsafe_audit.unsafe.cache");
        assert_eq!(issue["related_ids"], serde_json::json!(["unsafe.cache"]));
        let start = source.find("unsafe lifetime @unsafe.cache").unwrap();
        let end = source.rfind('}').unwrap();
        assert_eq!(
            project_diagnostics::excerpt(&source, &issue["source"]),
            source[start..end].trim_end()
        );
        let actions = issue["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 1);
        let action = &actions[0];
        assert_eq!(action["id"], "action.generate_unsafe_audit");
        assert_eq!(action["kind"], "generate_unsafe_audit");
        let command = &action["command"];
        assert_eq!(command["id"], "arcweft.verify.generateUnsafeAudit");
        assert!(
            action["label"]
                .as_str()
                .is_some_and(|label| !label.is_empty())
        );
        assert_eq!(command["title"], action["label"]);
    }
}

#[test]
fn serve_json_lists_server_routes() {
    let path = temp_arcw(
        "serve-routes",
        r#"
entry server @entry.http {
    route GET "/health" -> @flow.health
    route POST "/save" -> @flow.save
}

flow health() -> String {
    return "ok"
}

flow save() -> String {
    return "saved"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("serve")
        .arg(&path)
        .arg("--entry")
        .arg("entry.http")
        .arg("--adapter")
        .arg("native-http")
        .arg("--json")
        .output()
        .expect("arcw serve runs");

    assert!(
        output.status.success(),
        "expected serve route plan success, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["status"], "planned");
    assert_eq!(report["entry"], "entry.http");
    assert_eq!(report["adapter"], "native-http");
    assert_eq!(
        report["routes"],
        serde_json::json!([
            { "method": "GET", "path": "/health", "target": "flow.health" },
            { "method": "POST", "path": "/save", "target": "flow.save" }
        ])
    );
}

#[test]
fn serve_json_typechecks_explicit_route_parameters() {
    let path = temp_arcw(
        "serve-route-params-explicit",
        r#"
entry server @entry.http {
    route GET "/hello/:name" -> @flow.hello(name = :name)
}

flow hello(name: String) -> String {
    return name
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("serve")
        .arg(&path)
        .arg("--entry")
        .arg("entry.http")
        .arg("--adapter")
        .arg("native-http")
        .arg("--json")
        .output()
        .expect("arcw serve runs");

    assert!(
        output.status.success(),
        "expected explicit route parameters to typecheck in server entry context, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn serve_json_treats_server_run_entry_as_default_route() {
    let path = temp_arcw(
        "serve-run",
        r#"
entry server @entry.server {
    route GET "/" -> @flow.main
}

flow main() -> String {
    return "server"
}
"#,
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("serve")
        .arg(&path)
        .args(["--entry", "entry.server"])
        .arg("--json")
        .output()
        .expect("arcw serve runs");

    assert!(
        output.status.success(),
        "expected server run entry success, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["entry"], "entry.server");
    assert_eq!(
        report["routes"],
        serde_json::json!([
            { "method": "GET", "path": "/", "target": "flow.main" }
        ])
    );
}

#[test]
fn profile_check_accepts_explicit_route_parameters() {
    let dir = temp_project("profile-check-explicit-routes");
    let source = dir.path().join("src/main.arcw");
    let manifest = dir.path().join("arcw.toml");
    fs::write(
        &source,
        r#"
entry server @entry.http {
    route GET "/hello/:name" -> @flow.hello(name = :name)
}

flow hello(name: String) -> String {
    return name
}
"#,
    )
    .expect("write server profile source");
    fs::write(
        &manifest,
        r#"
schema = 1

[package]
id = "org.arcweft.test.profile-check-explicit-routes"
version = "0.1.0"

[profiles."server.dev"]
kind = "server"
source = "src/main.arcw"
entry = "@entry.http"
adapter = "native-http"
"#,
    )
    .expect("write launch manifest");

    let profiled = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("check")
        .arg("--manifest")
        .arg(&manifest)
        .arg("--profile")
        .arg("server.dev")
        .output()
        .expect("arcw check --profile runs");
    assert!(
        profiled.status.success(),
        "profiled check should accept explicit route parameters, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&profiled.stdout),
        String::from_utf8_lossy(&profiled.stderr)
    );
}

#[test]
fn profile_check_rejects_ambient_route_params() {
    let dir = temp_project("profile-check-route-params-rejected");
    let source = dir.path().join("src/main.arcw");
    let manifest = dir.path().join("arcw.toml");
    fs::write(
        &source,
        r#"
entry server @entry.http {
    route GET "/hello/:name" -> @flow.hello
}

flow hello() -> String {
    return route_params.name
}
"#,
    )
    .expect("write server profile source");
    fs::write(
        &manifest,
        r#"
schema = 1

[package]
id = "org.arcweft.test.profile-check-route-params"
version = "0.1.0"

[profiles."server.dev"]
kind = "server"
source = "src/main.arcw"
entry = "@entry.http"
adapter = "native-http"
"#,
    )
    .expect("write launch manifest");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("check")
        .arg("--manifest")
        .arg(&manifest)
        .arg("--profile")
        .arg("server.dev")
        .arg("--json")
        .output()
        .unwrap();
    let diagnostic =
        project_diagnostics::rejection(&output, "type-check", "sema.value.unknown_symbol");
    let text = fs::read_to_string(source).unwrap();
    assert_eq!(
        project_diagnostics::excerpt(&text, &diagnostic["span"]),
        "route_params"
    );
}

#[test]
fn serve_profile_alias_lists_server_routes() {
    let dir = temp_project("serve-profile-routes");
    let source = dir.path().join("src/main.arcw");
    let manifest = dir.path().join("arcw.toml");
    fs::write(
        &source,
        r#"
entry server @entry.http {
    route GET "/health" -> @flow.health
}

flow health() -> String {
    return "ok"
}
"#,
    )
    .expect("write server profile source");
    fs::write(
        &manifest,
        r#"
schema = 1

[package]
id = "org.arcweft.test.serve-profile-routes"
version = "0.1.0"

[profiles."server.plan"]
kind = "server"
source = "src/main.arcw"
entry = "@entry.http"
adapter = "native-http"
"#,
    )
    .expect("write launch manifest");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("serve")
        .arg("--manifest")
        .arg(&manifest)
        .arg("--profile")
        .arg("server.plan")
        .arg("--json")
        .output()
        .expect("arcw serve --profile runs");
    assert!(
        output.status.success(),
        "serve profile should succeed, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report = cli_report(&output);
    assert_eq!(report["entry"], "entry.http");
    assert_eq!(report["adapter"], "native-http");
    assert_eq!(
        report["routes"],
        serde_json::json!([
            { "method": "GET", "path": "/health", "target": "flow.health" }
        ])
    );
}

#[test]
fn profile_source_and_path_are_mutually_exclusive() {
    let dir = temp_project("profile-mutual-exclusion");
    let source = dir.path().join("src/main.arcw");
    let manifest = dir.path().join("arcw.toml");
    fs::write(
        &source,
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    return "done"
}
"#,
    )
    .expect("write profile source");
    fs::write(
        &manifest,
        r#"
schema = 1

[package]
id = "org.arcweft.test.profile-mutual-exclusion"
version = "0.1.0"

[profiles.game]
kind = "cli"
entry = "@entry.main"
source = "src/main.arcw"
adapter = "native-cli"
"#,
    )
    .expect("write launch manifest");

    for (path, profile, exit) in [(true, false, 0), (false, true, 0), (true, true, 2)] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command.args(["check", "--json"]);
        if path {
            command.arg(&source);
        }
        if profile {
            command
                .arg("--manifest")
                .arg(&manifest)
                .args(["--profile", "game"]);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(exit), "{command:?}: {output:?}");
    }
}

#[test]
fn profile_rejects_unknown_adapter() {
    let dir = temp_project("profile-unknown-adapter");
    let source = dir.path().join("src/main.arcw");
    let manifest = dir.path().join("arcw.toml");
    fs::write(
        &source,
        r#"
entry server @entry.http { goto @flow.main }

flow main() -> String {
    return "ok"
}
"#,
    )
    .expect("write server profile source");
    fs::write(
        &manifest,
        r#"
schema = 1

[package]
id = "org.arcweft.test.profile-unknown-adapter"
version = "0.1.0"

[profiles.bad]
kind = "server"
source = "src/main.arcw"
entry = "@entry.http"
adapter = "custom-http"
"#,
    )
    .expect("write launch manifest");

    let check = || {
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["check", "--manifest"])
            .arg(&manifest)
            .args(["--profile", "bad", "--json"])
            .output()
            .unwrap()
    };
    let rejected = check();
    assert_eq!(rejected.status.code(), Some(1), "{rejected:?}");
    let registered = fs::read_to_string(&manifest)
        .unwrap()
        .replace("custom-http", "native-http");
    fs::write(&manifest, registered).unwrap();
    let accepted = check();
    assert!(accepted.status.success(), "{accepted:?}");
    let report: serde_json::Value = serde_json::from_slice(&accepted.stdout).unwrap();
    assert_eq!(report["selected_profile"], "bad");
}

mod source_map_batch_owner_tests {
    use arcweft_core::engine::{Engine, FlowFiberStatus};
    use arcweft_core::pure::{RuntimePureCallBackend, RuntimePureFunctionRef};
    use arcweft_core::step::{RuntimeStepBudget, RuntimeStepMode, RuntimeStepOptions};
    use arcweft_core::value::{RuntimeValue, runtime_sequence_values};
    use arcweft_runtime_accelerator::{
        RuntimePureAccelerator, RuntimePureAcceleratorConfig, RuntimePureBackendMode,
        RuntimePureWorkerCount,
    };
    use std::sync::Arc;

    fn authored(source: &str) -> arcweft_compiler::lower::CompiledDeterministicProgram {
        use arcweft_lang_sema::final_analysis::{
            CheckedExecutionBodyOwner, CheckedExecutionSource,
        };
        let compiled = arcweft_compiler::source::compile_source(source).unwrap();
        let lease = &compiled.analysis;
        let declaration = lease
            .final_analysis()
            .hir_topology()
            .modules()
            .iter()
            .flat_map(|module| module.entries())
            .filter_map(|entry| entry.body())
            .find(|body| body.declaration().name() == "root")
            .unwrap()
            .declaration()
            .clone();
        lease
            .compile_deterministic_program(
                CheckedExecutionSource::InvokeBody(CheckedExecutionBodyOwner::Declaration {
                    declaration,
                    role: arcweft_lang_hir::project::HirDeclarationBodyRootRole::FunctionBody,
                }),
                None,
                &arcweft_compiler::lower::ProjectInstantiationControl::default(),
            )
            .unwrap()
    }
    fn inputs() -> Vec<RuntimeValue> {
        vec![
            runtime_sequence_values(vec![
                RuntimeValue::i64(1),
                RuntimeValue::i64(2),
                RuntimeValue::i64(3),
            ]),
            RuntimeValue::i64(2),
            RuntimeValue::i64(71),
        ]
    }
    fn source(sum: bool) -> String {
        let result = if sum { "i64" } else { "Vec<i64>" };
        let body = if sum {
            "values.map(|item| score(item, bonus, unused)).sum()"
        } else {
            "values.map(|item| score(item, bonus, unused))"
        };
        format!(
            "fn score(value: i64, bonus: i64, unused: i64) -> i64 {{ return value * (bonus + 2i64) }}\npub fn root(values: Vec<i64>, bonus: i64, unused: i64) -> {result} {{ {body} }}\nflow main() -> String {{ return \"ok\" }}\n"
        )
    }
    fn accelerator(
        mode: RuntimePureBackendMode,
        plan: &Arc<arcweft_core::plan::RuntimePlan>,
    ) -> RuntimePureAccelerator {
        RuntimePureAccelerator::with_config(
            RuntimePureAcceleratorConfig {
                backend: mode,
                workers: RuntimePureWorkerCount::Fixed(2),
                batch_min_len: 1,
                ..RuntimePureAcceleratorConfig::default()
            },
            plan,
        )
    }
    fn finish_native(
        selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
        backend: &mut RuntimePureAccelerator,
        mode: RuntimeStepMode,
        budget: usize,
    ) -> RuntimeValue {
        let mut engine = Engine::for_program_invocation(
            Arc::clone(selected.plan()),
            selected.program(),
            inputs(),
        )
        .unwrap();
        for _ in 0..512 {
            let step = engine.step_with_pure_backend(
                Default::default(),
                RuntimeStepOptions {
                    mode,
                    budget: RuntimeStepBudget { max_ops: budget },
                    ..Default::default()
                },
                backend,
            );
            assert!(step.stats.executed_ops <= budget);
            assert!(
                !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
                "{:?}",
                step.output.diagnostics
            );
            if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
                return engine.take_program_result().unwrap().unwrap().1;
            }
            assert!(
                engine.take_program_result().unwrap().is_none(),
                "running invocation cannot expose a result"
            );
        }
        panic!("source Map must complete within the bounded test schedule");
    }
    fn assert_values(value: RuntimeValue) {
        let RuntimeValue::Seq(values) = value else {
            panic!("checked Vec family")
        };
        assert_eq!(values.len(), 3);
        let actual = (0..values.len())
            .map(|index| values.value_at(index))
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            [
                RuntimeValue::i64(4),
                RuntimeValue::i64(8),
                RuntimeValue::i64(12)
            ]
        );
    }
    fn score(
        selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
    ) -> RuntimePureFunctionRef<'_> {
        RuntimePureFunctionRef::eager_candidates(selected.plan())
            .find(|function| {
                function.output_type == arcweft_core::plan::RuntimePureOutputType::I64
                    && function.inputs.len() == 3
                    && function
                        .inputs
                        .iter()
                        .all(|input| input.abi() == arcweft_core::plan::RuntimePureInputType::I64)
            })
            .unwrap()
    }

    #[test]
    fn source_map_batch_preserves_original_captured_and_unused_formals() {
        let selected = authored(&source(false));
        assert!(selected.plan().pure_helpers().is_empty());
        let target = score(&selected);
        assert_eq!(
            target.function_site().unwrap().parameter_inputs().count(),
            3
        );
        assert!(std::ptr::eq(
            target.function_site().unwrap(),
            selected
                .plan()
                .function_sites()
                .get(match target.id() {
                    arcweft_core::pure::RuntimePureFunctionId::Function(site) => site,
                    _ => unreachable!("source FunctionSite"),
                })
                .unwrap()
        ));
        let rejection = Engine::for_program_invocation(
            Arc::clone(selected.plan()),
            selected.program(),
            inputs().into_iter().take(2).collect(),
        )
        .unwrap_err();
        assert_eq!(rejection.into_parts().1.len(), 2);
        for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
            let mut backend = accelerator(mode, selected.plan());
            assert_values(finish_native(
                &selected,
                &mut backend,
                RuntimeStepMode::Drain,
                4096,
            ));
            let stats = backend.stats();
            assert_eq!(stats.pure_calls, 3);
            assert_eq!(stats.batch_calls, 1);
            assert_eq!(stats.batch_items, 3);
            assert_eq!(stats.flat_batch_calls, 1);
            assert_eq!(stats.arg_vec_allocations, 0);
            assert_eq!(stats.arg_bytes_copied, 0);
            assert_eq!(stats.arg_bytes_borrowed, 72);
            assert_eq!(stats.result_bytes_copied, 24);
            assert_eq!(stats.aot_calls + stats.jit_calls, 3);
            assert_eq!(stats.vm_calls, 0);
        }
    }

    #[test]
    fn source_map_forwarding_scope_uses_the_original_native_schedule_and_full_formals() {
        use arcweft_core::plan::{FlowOp, RuntimeFunctionSiteBody};
        let source = source(false).replace(
            "values.map(|item| score(item, bonus, unused))",
            "values.map(|item| { scope forwarding { return score(item, bonus, unused) } })",
        );
        let selected = authored(&source);
        fn retained_forwarding(ops: &[FlowOp], entered: bool) -> bool {
            let mut entered = entered;
            for op in ops {
                match op {
                    FlowOp::EnterScope { .. } => entered = true,
                    FlowOp::Scope { body, .. } if retained_forwarding(body, true) => return true,
                    FlowOp::ProjectCall { .. } if entered => return true,
                    _ => {}
                }
            }
            false
        }
        assert!(selected.plan().function_sites().iter_with_ids().any(|(_, row)|
            matches!(row.body(), RuntimeFunctionSiteBody::Executable(body) if retained_forwarding(body.ops(), false))),
            "the callback must retain an emitted lexical owner around the actual ProjectCall");
        fn finish_with_cost(
            selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
            backend: &mut impl arcweft_core::pure::RuntimeCallBackend,
        ) -> (RuntimeValue, usize) {
            let mut engine = Engine::for_program_invocation(
                Arc::clone(selected.plan()),
                selected.program(),
                inputs(),
            )
            .unwrap();
            let mut ops = 0;
            for _ in 0..64 {
                let step = engine.step_with_pure_backend(
                    Default::default(),
                    RuntimeStepOptions {
                        mode: RuntimeStepMode::Drain,
                        budget: RuntimeStepBudget { max_ops: 4096 },
                        ..Default::default()
                    },
                    backend,
                );
                ops += step.stats.executed_ops;
                assert!(
                    !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
                    "{:?}",
                    step.output.diagnostics
                );
                if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
                    return (engine.take_program_result().unwrap().unwrap().1, ops);
                }
            }
            panic!("accepted scoped forwarding must finish");
        }
        let (expected, expected_ops) = finish_with_cost(
            &selected,
            &mut arcweft_core::pure::VmRuntimePureCallBackend::default(),
        );
        assert_values(expected.clone());
        for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
            let mut backend = accelerator(mode, selected.plan());
            let (actual, actual_ops) = finish_with_cost(&selected, &mut backend);
            assert_eq!(actual, expected);
            assert_eq!(actual_ops, expected_ops);
            let stats = backend.stats();
            assert_eq!(stats.batch_calls, 1);
            assert_eq!(stats.flat_batch_items, 3);
            assert_eq!(stats.pure_calls, 3);
            assert_eq!(stats.vm_calls, 0);
            match mode {
                RuntimePureBackendMode::Aot => assert_eq!(stats.aot_calls, 3),
                RuntimePureBackendMode::Jit => assert_eq!(stats.jit_calls, 3),
                _ => unreachable!(),
            }
            assert_eq!(stats.arg_bytes_borrowed, 72);
            assert_eq!(stats.arg_bytes_copied, 0);
            assert_eq!(stats.arg_vec_allocations, 0);
        }
        assert_values(finish_awbc_inputs(
            &selected,
            inputs(),
            RuntimeStepMode::OneOp,
            64,
        ));
    }

    #[test]
    fn source_map_sum_fuses_only_the_consuming_checked_sum() {
        let selected = authored(&source(true));
        for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
            let mut backend = accelerator(mode, selected.plan());
            assert_eq!(
                finish_native(&selected, &mut backend, RuntimeStepMode::Drain, 4096),
                RuntimeValue::i64(24)
            );
            let stats = backend.stats();
            assert_eq!(stats.batch_calls, 1);
            assert_eq!(stats.flat_batch_items, 3);
            assert_eq!(stats.pure_calls, 3);
            assert_eq!(stats.aot_calls + stats.jit_calls, 3);
            assert_eq!(stats.arg_bytes_borrowed, 72);
            assert_eq!(stats.arg_vec_allocations, 0);
            assert_eq!(stats.result_bytes_copied, 0);
        }
    }

    #[test]
    fn source_map_one_op_and_under_budget_keep_native_and_awbc_continuations() {
        let selected = authored(&source(false));
        for (mode, budget) in [(RuntimeStepMode::Drain, 1), (RuntimeStepMode::OneOp, 64)] {
            let mut backend = accelerator(RuntimePureBackendMode::Jit, selected.plan());
            assert_values(finish_native(&selected, &mut backend, mode, budget));
            assert_eq!(backend.stats().batch_calls, 0);
            assert_eq!(backend.stats().pure_calls, 3);
            assert_eq!(backend.stats().vm_calls, 3);
            assert_eq!(backend.stats().jit_calls, 0);
            assert_eq!(backend.stats().aot_calls, 0);
        }
        let mut plan = selected.plan().as_ref().clone();
        plan.bind_artifact(
            arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([89; 32]).unwrap(),
        )
        .unwrap();
        let product = Arc::new(
            arcweft_runtime_plan::awbc_lower::AwbcLowerer::new(
                &plan,
                &selected.lowering_report().dialogue_content_catalog,
                "numeric-map-budget.arcw",
            )
            .lower()
            .unwrap()
            .program,
        );
        let mut awbc =
            arcweft_core::awbc::product_step::AwbcProductStepExecutor::for_program_invocation(
                product,
                selected.program(),
                inputs(),
                arcweft_core::task::GenerationId::new(0),
                1,
            )
            .unwrap();
        let mut backend = arcweft_core::pure::VmRuntimePureCallBackend::default();
        for _ in 0..512 {
            let step = awbc.step_with_pure_backend(
                Default::default(),
                RuntimeStepOptions {
                    mode: RuntimeStepMode::OneOp,
                    budget: RuntimeStepBudget { max_ops: 1 },
                    ..Default::default()
                },
                &mut backend,
            );
            assert!(step.stats.executed_ops <= 1);
            assert!(
                !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
                "{:?}",
                step.output.diagnostics
            );
            if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
                assert_values(awbc.take_program_result().unwrap().unwrap().1);
                return;
            }
            assert!(awbc.take_program_result().unwrap().is_none());
        }
        panic!("AWBC source Map must retain its bounded one-op continuation");
    }

    #[test]
    fn source_map_batch_declines_a_foreign_plan_with_colliding_sites() {
        let selected = authored(&source(false));
        let foreign = Arc::new(selected.plan().as_ref().clone());
        assert!(!Arc::ptr_eq(&foreign, selected.plan()));
        let mut backend = accelerator(RuntimePureBackendMode::Aot, &foreign);
        assert_values(finish_native(
            &selected,
            &mut backend,
            RuntimeStepMode::Drain,
            4096,
        ));
        let stats = backend.stats();
        assert_eq!(stats.batch_calls, 0);
        assert_eq!(stats.aot_calls, 0);
        assert_eq!(stats.jit_calls, 0);
        assert_eq!(stats.vm_calls, 3);
        assert_eq!(stats.fallbacks, 3);
    }

    #[test]
    fn source_map_fallible_callback_preserves_prior_rows_and_failure_owner() {
        use arcweft_core::plan::FlowOp;
        use arcweft_core::value::{RuntimeExprKind, RuntimeLocalReadMode};
        fn accumulator(
            ops: &[FlowOp],
        ) -> Option<arcweft_core::runtime_id::RuntimeLocalDeclarationId> {
            for op in ops {
                if let FlowOp::Let { expr, .. } = op
                    && let RuntimeExprKind::SequencePush { place, value } = expr.kind()
                {
                    assert!(
                        matches!(value.kind(), RuntimeExprKind::Local(read) if read.mode() == RuntimeLocalReadMode::Move)
                    );
                    return Some(place.local());
                }
                for (_, body) in op.owned_bodies() {
                    if let Some(found) = accumulator(body) {
                        return Some(found);
                    }
                }
            }
            None
        }
        let selected = authored(
            "fn score(value: i64, bonus: i64, unused: i64) -> i64 { return value / (value - bonus) }\npub fn root(values: Vec<i64>, bonus: i64, unused: i64) -> Vec<i64> { values.map(|item| score(item, bonus, unused)) }\nflow main() -> String { return \"ok\" }\n",
        );
        let root = selected
            .plan()
            .function_sites()
            .get(selected.function_site().unwrap())
            .unwrap();
        let arcweft_core::plan::RuntimeFunctionSiteBody::Executable(body) = root.body() else {
            panic!("Map execution owner")
        };
        let accumulator = accumulator(body.ops()).unwrap();
        for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
            let mut backend = accelerator(mode, selected.plan());
            let mut engine = Engine::for_program_invocation(
                Arc::clone(selected.plan()),
                selected.program(),
                inputs(),
            )
            .unwrap();
            let mut failed = false;
            for _ in 0..512 {
                let step = engine.step_with_pure_backend(
                    Default::default(),
                    RuntimeStepOptions {
                        mode: RuntimeStepMode::Drain,
                        budget: RuntimeStepBudget { max_ops: 1 },
                        ..Default::default()
                    },
                    &mut backend,
                );
                assert!(step.stats.executed_ops <= 1);
                if matches!(step.fiber_status, FlowFiberStatus::Failed(_)) {
                    assert_eq!(
                        step.stop_reason,
                        arcweft_core::step::RuntimeStepStopReason::Failed
                    );
                    failed = true;
                    break;
                }
                assert!(engine.take_program_result().unwrap().is_none());
            }
            assert!(failed);
            assert!(engine.take_program_result().unwrap().is_none());
            let RuntimeValue::Seq(previous) = engine.fiber().frame.env.get(accumulator).unwrap()
            else {
                panic!("original accumulator")
            };
            assert_eq!(previous.len(), 1);
            assert_eq!(previous.value_at(0), RuntimeValue::i64(-1));
            assert_eq!(backend.stats().batch_calls, 0);
            let after = previous.value_at(0);
            let repeat = engine.step_with_pure_backend(
                Default::default(),
                RuntimeStepOptions {
                    mode: RuntimeStepMode::Drain,
                    budget: RuntimeStepBudget { max_ops: 64 },
                    ..Default::default()
                },
                &mut backend,
            );
            assert_eq!(repeat.stats.executed_ops, 0);
            let RuntimeValue::Seq(previous) = engine.fiber().frame.env.get(accumulator).unwrap()
            else {
                panic!("retained failed accumulator")
            };
            assert_eq!(previous.len(), 1);
            assert_eq!(previous.value_at(0), after);
        }
    }

    #[test]
    fn source_map_batch_uses_the_exact_existing_loop_budget() {
        use arcweft_core::plan::FlowOp;
        use arcweft_core::value::RuntimeExprKind;
        let selected = authored(&source(false));
        fn at_loop(
            selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
            backend: &mut RuntimePureAccelerator,
        ) -> Engine {
            let mut engine = Engine::for_program_invocation(
                Arc::clone(selected.plan()),
                selected.program(),
                inputs(),
            )
            .unwrap();
            for _ in 0..64 {
                if matches!(
                    engine.active_flow_operations().next(),
                    Some(FlowOp::WhileLet { .. })
                ) {
                    return engine;
                }
                let step = engine.step_with_pure_backend(
                    Default::default(),
                    RuntimeStepOptions {
                        mode: RuntimeStepMode::OneOp,
                        budget: RuntimeStepBudget { max_ops: 1 },
                        ..Default::default()
                    },
                    backend,
                );
                assert_eq!(step.stats.executed_ops, 1);
                assert!(matches!(step.fiber_status, FlowFiberStatus::Running));
            }
            panic!("accepted Map must expose its actual loop owner");
        }
        fn coordinates(
            engine: &Engine,
        ) -> (
            arcweft_core::runtime_id::RuntimeLocalDeclarationId,
            arcweft_core::runtime_id::RuntimeLocalDeclarationId,
        ) {
            let Some(FlowOp::WhileLet { expr, body, .. }) = engine.active_flow_operations().next()
            else {
                panic!("actual Map loop")
            };
            let RuntimeExprKind::Call { args, .. } = expr.kind() else {
                panic!("checked iterator operation")
            };
            let RuntimeExprKind::Local(iterator) = args[0].value().kind() else {
                panic!("iterator local")
            };
            let FlowOp::Let { expr, .. } = &body[2] else {
                panic!("accepted append operation")
            };
            let RuntimeExprKind::SequencePush { place, .. } = expr.kind() else {
                panic!("owned sequence append")
            };
            (iterator.local(), place.local())
        }
        let mut ordinary = accelerator(RuntimePureBackendMode::Aot, selected.plan());
        let mut reference = at_loop(&selected, &mut ordinary);
        let (iterator, accumulator) = coordinates(&reference);
        let mut actual_cost = 0;
        for _ in 0..128 {
            let step = reference.step_with_pure_backend(
                Default::default(),
                RuntimeStepOptions {
                    mode: RuntimeStepMode::OneOp,
                    budget: RuntimeStepBudget { max_ops: 1 },
                    ..Default::default()
                },
                &mut ordinary,
            );
            actual_cost += step.stats.executed_ops;
            assert_eq!(step.stats.executed_ops, 1);
            let completed = reference.fiber().frame.env.get(iterator).is_none()
                && !reference.fiber().frame.pending_work().any(|work| {
                    matches!(
                        work,
                        Ok(arcweft_core::engine::NativePendingWorkView::Resume(
                            arcweft_core::engine::NativeRuntimeContinuationKind::WhileLetNext
                        ))
                    )
                })
                && matches!(reference.fiber().frame.env.get(accumulator), Some(RuntimeValue::Seq(seq)) if seq.len() == 3);
            if completed {
                break;
            }
        }
        assert_eq!(ordinary.stats().batch_calls, 0);
        assert!(
            actual_cost > 3,
            "scope/bind/next operations must be charged"
        );
        let mut physical = accelerator(RuntimePureBackendMode::Aot, selected.plan());
        let mut admitted = at_loop(&selected, &mut physical);
        let step = admitted.step_with_pure_backend(
            Default::default(),
            RuntimeStepOptions {
                mode: RuntimeStepMode::Drain,
                budget: RuntimeStepBudget {
                    max_ops: actual_cost,
                },
                ..Default::default()
            },
            &mut physical,
        );
        assert_eq!(step.stats.executed_ops, actual_cost);
        assert_eq!(physical.stats().batch_calls, 1);
        assert!(admitted.fiber().frame.env.get(iterator).is_none());
        let RuntimeValue::Seq(result) = admitted.fiber().frame.env.get(accumulator).unwrap() else {
            panic!("same accumulator owner")
        };
        assert_eq!(result.len(), 3);
        assert!(admitted.take_program_result().unwrap().is_none());
        let mut limited = accelerator(RuntimePureBackendMode::Aot, selected.plan());
        let mut declined = at_loop(&selected, &mut limited);
        let step = declined.step_with_pure_backend(
            Default::default(),
            RuntimeStepOptions {
                mode: RuntimeStepMode::Drain,
                budget: RuntimeStepBudget {
                    max_ops: actual_cost - 1,
                },
                ..Default::default()
            },
            &mut limited,
        );
        assert_eq!(step.stats.executed_ops, actual_cost - 1);
        assert_eq!(limited.stats().batch_calls, 0);
        assert!(declined.take_program_result().unwrap().is_none());
    }

    #[test]
    fn source_map_wide_output_retains_batch_and_the_checked_sum_failure() {
        let selected = authored(
            "fn score(value: u64, bonus: u64, unused: u64) -> u64 { return value + bonus }\npub fn root(values: Vec<u64>, bonus: u64, unused: u64) -> i64 { values.map(|item| score(item, bonus, unused)).sum() }\nflow main() -> String { return \"ok\" }\n",
        );
        let values =
            runtime_sequence_values(vec![RuntimeValue::u64(u64::MAX), RuntimeValue::u64(2)]);
        let mut backend = accelerator(RuntimePureBackendMode::Jit, selected.plan());
        let mut engine = Engine::for_program_invocation(
            Arc::clone(selected.plan()),
            selected.program(),
            vec![values, RuntimeValue::u64(0), RuntimeValue::u64(71)],
        )
        .unwrap();
        let step = engine.step_with_pure_backend(
            Default::default(),
            RuntimeStepOptions {
                mode: RuntimeStepMode::Drain,
                budget: RuntimeStepBudget { max_ops: 4096 },
                ..Default::default()
            },
            &mut backend,
        );
        assert!(
            matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
            "wide Core Sum must reject rather than narrow: {step:?}"
        );
        assert!(!step.output.diagnostics.is_empty());
        assert!(engine.take_program_result().unwrap().is_none());
        assert_eq!(backend.stats().batch_calls, 1);
        assert_eq!(backend.stats().flat_batch_items, 2);
        assert_eq!(backend.stats().jit_calls, 2);
        assert_eq!(backend.stats().result_bytes_copied, 16);
        assert!(
            arcweft_core::value::RuntimeSeq::dense_u64(vec![u64::MAX])
                .sum_as_i64()
                .is_none()
        );
    }

    fn array_source(length: usize, sum: bool) -> String {
        let result = if sum {
            "i64".to_owned()
        } else {
            format!("Array<i64, {length}>")
        };
        let returned = if sum { "scores.sum()" } else { "scores" };
        format!(
            "fn score(value: i64, bonus: i64, unused: i64) -> i64 {{ return value * (bonus + 2i64) }}\npub fn root(values: Array<i64, {length}>, bonus: i64, unused: i64) -> {result} {{ let scores: Array<i64, {length}> = values.map(|item| score(item, bonus, unused))\nreturn {returned} }}\nflow main() -> String {{ return \"ok\" }}\n"
        )
    }
    fn numeric_inputs(values: &[i64]) -> Vec<RuntimeValue> {
        vec![
            runtime_sequence_values(values.iter().copied().map(RuntimeValue::i64).collect()),
            RuntimeValue::i64(2),
            RuntimeValue::i64(71),
        ]
    }
    fn finish_native_inputs(
        selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
        backend: &mut RuntimePureAccelerator,
        values: Vec<RuntimeValue>,
        mode: RuntimeStepMode,
        budget: usize,
    ) -> RuntimeValue {
        let mut engine =
            Engine::for_program_invocation(Arc::clone(selected.plan()), selected.program(), values)
                .unwrap();
        for _ in 0..4096 {
            let step = engine.step_with_pure_backend(
                Default::default(),
                RuntimeStepOptions {
                    mode,
                    budget: RuntimeStepBudget { max_ops: budget },
                    ..Default::default()
                },
                backend,
            );
            assert!(step.stats.executed_ops <= budget);
            assert!(
                !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
                "{:?}",
                step.output.diagnostics
            );
            if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
                return engine.take_program_result().unwrap().unwrap().1;
            }
            assert!(engine.take_program_result().unwrap().is_none());
        }
        panic!("actual Array continuation must finish within the bounded test schedule");
    }
    // A test completion bound, independent of numeric physical admission. It
    // borrows the accepted bytecode call/CFG inventory: every reachable call
    // has a closed typed target, callbacks are acyclic, and the root's single
    // owning iterator decreases once per source row for Array and sequence alike.
    struct AwbcFiniteMapSchedule<'a> {
        product: &'a arcweft_core::awbc::schema::AwbcProgram,
        root: arcweft_core::awbc::schema::AwbcFunctionId,
        root_visits: usize,
        visiting: std::collections::BTreeSet<arcweft_core::awbc::schema::AwbcFunctionId>,
        bounds: std::collections::BTreeMap<arcweft_core::awbc::schema::AwbcFunctionId, usize>,
    }
    impl AwbcFiniteMapSchedule<'_> {
        fn state_targets(
            &self,
            state: arcweft_core::runtime_id::RuntimeCallableStateId,
        ) -> Vec<arcweft_core::awbc::schema::AwbcFunctionId> {
            use arcweft_core::plan::{RuntimeCallableAttachedContract, RuntimeCallableTransition};
            let state = &self.product.callable_states[state.index()];
            assert!(
                matches!(state.attached, RuntimeCallableAttachedContract::None),
                "fixture has no default body to schedule"
            );
            match state.transition {
                RuntimeCallableTransition::Invoke { function, .. } => vec![function],
                RuntimeCallableTransition::Retain { .. } => Vec::new(),
                RuntimeCallableTransition::RequiresSpecialization => {
                    panic!("the fixture must own an admitted concrete target")
                }
            }
        }
        fn value_targets(
            &self,
            function: arcweft_core::awbc::schema::AwbcFunctionId,
            callee: arcweft_core::awbc::schema::AwbcRegisterId,
        ) -> Vec<arcweft_core::awbc::schema::AwbcFunctionId> {
            let function = &self.product.functions[function.index()];
            let ty =
                self.product.frame_layouts[function.frame_layout.index()].slots[callee.index()].ty;
            let mut targets = std::collections::BTreeSet::new();
            let mut matched = false;
            for (index, state) in self.product.callable_states.iter().enumerate() {
                if state.function_type != ty {
                    continue;
                }
                matched = true;
                targets.extend(
                    self.state_targets(
                        arcweft_core::runtime_id::RuntimeCallableStateId::from_zero_based(index)
                            .unwrap(),
                    ),
                );
            }
            assert!(
                matched,
                "callee register has an exact admitted callable-state type"
            );
            targets.into_iter().collect()
        }
        fn successors(
            &self,
            terminator: &arcweft_core::awbc::schema::AwbcTerminator,
        ) -> Vec<arcweft_core::awbc::schema::AwbcBlockId> {
            use arcweft_core::awbc::schema::AwbcTerminator;
            match terminator {
                AwbcTerminator::Jump { target } => vec![*target],
                AwbcTerminator::Branch {
                    then_block,
                    else_block,
                    ..
                } => vec![*then_block, *else_block],
                AwbcTerminator::SequenceNext {
                    some_block,
                    none_block,
                    ..
                } => vec![*some_block, *none_block],
                AwbcTerminator::Match { arms, default, .. } => {
                    let mut targets = self.product.match_arms
                        [arms.start as usize..arms.checked_end().unwrap() as usize]
                        .iter()
                        .map(|arm| {
                            assert!(
                                arm.guard.is_none(),
                                "fixture has no separately scheduled Match guard"
                            );
                            arm.target
                        })
                        .collect::<Vec<_>>();
                    targets.push(*default);
                    targets
                }
                AwbcTerminator::CallFunction { resume, .. }
                | AwbcTerminator::BudgetYield { resume } => {
                    vec![self.product.resume_points[resume.index()].block]
                }
                AwbcTerminator::ProjectCall { call } => {
                    vec![self.product.resume_points[call.resume.index()].block]
                }
                AwbcTerminator::Complete
                | AwbcTerminator::Return { .. }
                | AwbcTerminator::Trap { .. }
                | AwbcTerminator::Unreachable => Vec::new(),
                _ => panic!(
                    "the finite Map fixture cannot suspend, jump to another entry or issue host/child work"
                ),
            }
        }
        fn visit_blocks(
            &self,
            function: arcweft_core::awbc::schema::AwbcFunctionId,
            block: arcweft_core::awbc::schema::AwbcBlockId,
            iterator_gate: Option<arcweft_core::awbc::schema::AwbcBlockId>,
            active: &mut std::collections::BTreeSet<arcweft_core::awbc::schema::AwbcBlockId>,
            done: &mut std::collections::BTreeSet<arcweft_core::awbc::schema::AwbcBlockId>,
        ) {
            if done.contains(&block) {
                return;
            }
            assert!(
                active.insert(block),
                "a callback/root path has an unbounded CFG cycle"
            );
            let row = &self.product.blocks[block.index()];
            assert_eq!(row.owner, function);
            // Cutting the sole decreasing iterator gate must remove all root
            // cycles. No callback loop or extra root cycle is admitted here.
            if Some(block) != iterator_gate {
                for target in self.successors(&row.terminator) {
                    self.visit_blocks(function, target, iterator_gate, active, done);
                }
            }
            active.remove(&block);
            done.insert(block);
        }
        fn bound(&mut self, function: arcweft_core::awbc::schema::AwbcFunctionId) -> usize {
            use arcweft_core::awbc::schema::{AwbcInstruction, AwbcTerminator};
            if let Some(bound) = self.bounds.get(&function) {
                return *bound;
            }
            assert!(
                self.visiting.insert(function),
                "the fixture call/frame graph is recursive"
            );
            let range = self.product.functions[function.index()].blocks;
            let blocks = range.start as usize..range.checked_end().unwrap() as usize;
            let mut gates = Vec::new();
            let mut own_ops = 0_usize;
            let mut calls = Vec::new();
            for index in blocks.clone() {
                let block = &self.product.blocks[index];
                assert_eq!(block.owner, function);
                own_ops = own_ops
                    .checked_add(block.instructions.len as usize)
                    .unwrap()
                    .checked_add(1)
                    .unwrap();
                for instruction in &self.product.instructions[block.instructions.start as usize
                    ..block.instructions.checked_end().unwrap() as usize]
                {
                    match instruction {
                        AwbcInstruction::ApplyGroup { callee, .. } => {
                            calls.push(self.value_targets(function, *callee))
                        }
                        AwbcInstruction::CallIntrinsic { intrinsic, .. }
                            if self.product.intrinsics[intrinsic.index()]
                                .identity
                                .as_intrinsic()
                                == Some(arcweft_core::value::RuntimeIntrinsic::CoreIterNext) =>
                        {
                            gates.push(arcweft_core::awbc::schema::AwbcBlockId(index as u32))
                        }
                        AwbcInstruction::CallPureHelper { .. }
                        | AwbcInstruction::CallTraitMethod { .. }
                        | AwbcInstruction::StartProgram { .. }
                        | AwbcInstruction::StartNeed { .. }
                        | AwbcInstruction::FormatContent { .. }
                        | AwbcInstruction::RegisterDefer { .. } => {
                            panic!("the fixture has an additional independently scheduled body")
                        }
                        _ => {}
                    }
                }
                match &block.terminator {
                    AwbcTerminator::CallFunction { function, .. } => calls.push(vec![*function]),
                    AwbcTerminator::ProjectCall { call } => {
                        calls.push(self.state_targets(call.state))
                    }
                    AwbcTerminator::SequenceNext { .. } => {
                        gates.push(arcweft_core::awbc::schema::AwbcBlockId(index as u32))
                    }
                    _ => {}
                }
                // Validate every emitted successor, including dead table blocks.
                self.successors(&block.terminator);
            }
            let iterator_gate = if function == self.root {
                let [gate] = gates.as_slice() else {
                    panic!("one decreasing root iterator gate: {gates:?}")
                };
                Some(*gate)
            } else {
                assert!(
                    gates.is_empty(),
                    "callback body has no independently scheduled iterator loop"
                );
                None
            };
            let mut done = std::collections::BTreeSet::new();
            for index in blocks {
                self.visit_blocks(
                    function,
                    arcweft_core::awbc::schema::AwbcBlockId(index as u32),
                    iterator_gate,
                    &mut std::collections::BTreeSet::new(),
                    &mut done,
                );
            }
            // Both branches may be counted; each static call site contributes
            // its worst exact typed target. Original full-formal prologues are
            // already part of each target's admitted instruction inventory.
            let mut bound = own_ops.checked_add(2).unwrap(); // frame enter/return delivery
            for targets in calls {
                let mut maximum = 0;
                for target in targets {
                    maximum = maximum.max(self.bound(target));
                }
                bound = bound.checked_add(maximum).unwrap();
            }
            if function == self.root {
                bound = bound.checked_mul(self.root_visits).unwrap();
            }
            self.visiting.remove(&function);
            self.bounds.insert(function, bound);
            bound
        }
    }
    fn finish_awbc_inputs(
        selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
        values: Vec<RuntimeValue>,
        mode: RuntimeStepMode,
        budget: usize,
    ) -> RuntimeValue {
        let mut plan = selected.plan().as_ref().clone();
        plan.bind_artifact(
            arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([90; 32]).unwrap(),
        )
        .unwrap();
        let product = Arc::new(
            arcweft_runtime_plan::awbc_lower::AwbcLowerer::new(
                &plan,
                &selected.lowering_report().dialogue_content_catalog,
                "numeric-array-map-budget.arcw",
            )
            .lower()
            .unwrap()
            .program,
        );
        // This fixture owns one finite Map and closed acyclic callbacks. That
        // structural schedule is distinct from optional numeric totality: a
        // forwarding callback and a callback with two calls are both finite.
        let RuntimeValue::Seq(input_values) = values.first().unwrap() else {
            panic!("checked Map source collection")
        };
        let rows = input_values.len();
        let root_site = selected
            .plan()
            .function_sites()
            .get(selected.function_site().unwrap())
            .unwrap();
        let first = root_site.parameter_inputs().next().unwrap();
        let input_ty = selected
            .plan()
            .local_declarations()
            .get(first.input_local())
            .unwrap()
            .ty();
        let into_iterator = match selected
            .plan()
            .type_table()
            .get(input_ty)
            .unwrap()
            .projection()
        {
            arcweft_core::plan::RuntimePlanTypeProjection::Array { length, .. } => {
                assert_eq!(length.constant(), Some(rows as u64));
                arcweft_core::value::RuntimeIntrinsic::CoreArrayIntoIter
            }
            arcweft_core::plan::RuntimePlanTypeProjection::Sequence { kind, .. } => match kind {
                arcweft_core::plan::RuntimePlanSequenceKind::Vec => {
                    arcweft_core::value::RuntimeIntrinsic::CoreVecIntoIter
                }
                arcweft_core::plan::RuntimePlanSequenceKind::Seq => {
                    arcweft_core::value::RuntimeIntrinsic::CoreSeqIntoIter
                }
                arcweft_core::plan::RuntimePlanSequenceKind::Slice => {
                    arcweft_core::value::RuntimeIntrinsic::CoreSliceIntoIter
                }
                arcweft_core::plan::RuntimePlanSequenceKind::Array => {
                    panic!("Array input must retain its exact length projection")
                }
            },
            _ => panic!("finite Array/Vec Map input authority"),
        };
        let root_visits = rows.checked_add(1).unwrap();
        let root_function = product.pure_program_function(selected.program()).unwrap();
        {
            use arcweft_core::pattern::RuntimePatternKind;
            use arcweft_core::plan::FlowOp;
            use arcweft_core::value::{RuntimeExprKind, RuntimeIntrinsic, RuntimeLocalReadMode};
            let preparation = root_site.body().executable().unwrap().ops();
            let maps = preparation
                .iter()
                .filter_map(|op| match op {
                    FlowOp::StandardTransform(control) => Some(control),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let [map] = maps.as_slice() else {
                panic!("one typed source Map owner")
            };
            let ops = map.body();
            let loops = ops
                .iter()
                .filter_map(|op| {
                    if let FlowOp::WhileLet {
                        pattern,
                        expr,
                        guard,
                        body,
                    } = op
                    {
                        Some((pattern, expr, guard, body))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let [(pattern, next, guard, body)] = loops.as_slice() else {
                panic!("one source-owned iterator loop")
            };
            assert!(guard.is_none());
            let RuntimeExprKind::Call { callee, args } = next.kind() else {
                panic!("iterator gate")
            };
            assert_eq!(callee.as_intrinsic(), Some(RuntimeIntrinsic::CoreIterNext));
            let [argument] = args.as_slice() else {
                panic!("one owned iterator")
            };
            let RuntimeExprKind::Local(iterator) = argument.value().kind() else {
                panic!("exact iterator place")
            };
            assert_eq!(iterator.mode(), RuntimeLocalReadMode::Move);
            assert!(iterator.fields().is_empty());
            let RuntimePatternKind::Tuple(parts) = pattern.kind() else {
                panic!("next iterator plus Option item")
            };
            let [returned_iterator, _] = parts.as_ref() else {
                panic!("owning next pair")
            };
            let RuntimePatternKind::Bind { binding, .. } = returned_iterator.kind() else {
                panic!("returned iterator binding")
            };
            let Some(FlowOp::Assign { place, value }) = body.first() else {
                panic!("next iteration retains only the returned iterator")
            };
            assert_eq!(place.place().local(), iterator.local());
            assert!(place.place().fields().is_empty());
            let RuntimeExprKind::Local(returned) = value.kind() else {
                panic!("exact returned iterator")
            };
            assert_eq!(returned.local(), binding.local());
            assert_eq!(returned.mode(), RuntimeLocalReadMode::Move);
            assert!(body.iter().skip(1).all(|op| !matches!(op, FlowOp::Assign { place, .. } if place.place().local() == iterator.local())));
            // The single iterator originates in the supplied sequence, through
            // actual owned local transfers; no reset or invented length enters
            // the bound. Each gate consumes one row or the final None.
            let RuntimePatternKind::Bind { binding: input, .. } = first.pattern().kind() else {
                panic!("source parameter binding")
            };
            let mut sources = std::collections::BTreeMap::from([(input.local(), input.local())]);
            let mut initialized = false;
            for op in preparation.iter().chain(ops) {
                let FlowOp::Let { pattern, expr } = op else {
                    continue;
                };
                let RuntimePatternKind::Bind { binding, .. } = pattern.kind() else {
                    continue;
                };
                if let RuntimeExprKind::Local(read) = expr.kind()
                    && let Some(source) = sources.get(&read.local()).copied()
                {
                    sources.insert(binding.local(), source);
                }
                if binding.local() != iterator.local() {
                    continue;
                }
                assert!(!initialized, "the iterator is created once");
                let RuntimeExprKind::Call { callee, args } = expr.kind() else {
                    panic!("collection into iterator")
                };
                assert_eq!(callee.as_intrinsic(), Some(into_iterator));
                let [argument] = args.as_slice() else {
                    panic!("one source sequence")
                };
                let RuntimeExprKind::Local(source) = argument.value().kind() else {
                    panic!("source owned place")
                };
                assert_eq!(source.mode(), RuntimeLocalReadMode::Move);
                assert!(source.fields().is_empty());
                assert_eq!(sources.get(&source.local()), Some(&input.local()));
                initialized = true;
            }
            assert!(
                initialized,
                "the emitted iterator belongs to the actual supplied sequence"
            );
        }
        let turn_bound = AwbcFiniteMapSchedule {
            product: &product,
            root: root_function,
            root_visits,
            visiting: Default::default(),
            bounds: Default::default(),
        }
        .bound(root_function)
        .checked_add(1)
        .unwrap();
        let mut executed_ops = 0_usize;
        let mut awbc =
            arcweft_core::awbc::product_step::AwbcProductStepExecutor::for_program_invocation(
                product,
                selected.program(),
                values,
                arcweft_core::task::GenerationId::new(0),
                1,
            )
            .unwrap();
        let mut backend = arcweft_core::pure::VmRuntimePureCallBackend::default();
        for _ in 0..turn_bound {
            let step = awbc.step_with_pure_backend(
                Default::default(),
                RuntimeStepOptions {
                    mode,
                    budget: RuntimeStepBudget { max_ops: budget },
                    ..Default::default()
                },
                &mut backend,
            );
            assert!(step.stats.executed_ops <= budget);
            executed_ops = executed_ops.checked_add(step.stats.executed_ops).unwrap();
            assert!(executed_ops <= turn_bound);
            assert!(
                !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
                "{:?}",
                step.output.diagnostics
            );
            if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
                return awbc.take_program_result().unwrap().unwrap().1;
            }
            assert!(awbc.take_program_result().unwrap().is_none());
        }
        panic!(
            "AWBC finite Map exceeded admitted bound {turn_bound} after {executed_ops} operations; rows={rows}, root_visits={root_visits}, cursor={:?}, status={:?}",
            awbc.compact_fiber().cursor,
            awbc.compact_fiber().status
        );
    }

    #[test]
    fn source_array_map_batches_the_admitted_apply_span_and_consuming_sum() {
        for sum in [false, true] {
            let selected = authored(&array_source(3, sum));
            let root = selected
                .plan()
                .function_sites()
                .get(selected.function_site().unwrap())
                .unwrap();
            assert_eq!(root.parameter_inputs().count(), 3);
            if !sum {
                assert!(
                    matches!(selected.plan().type_table().get(root.result()).unwrap().projection(),
                    arcweft_core::plan::RuntimePlanTypeProjection::Array { length, .. } if length.constant() == Some(3))
                );
            }
            for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
                let mut backend = accelerator(mode, selected.plan());
                let value = finish_native_inputs(
                    &selected,
                    &mut backend,
                    numeric_inputs(&[1, 2, 3]),
                    RuntimeStepMode::Drain,
                    4096,
                );
                if sum {
                    assert_eq!(value, RuntimeValue::i64(24))
                } else {
                    assert_values(value)
                }
                assert_eq!(backend.stats().batch_calls, 1);
                assert_eq!(backend.stats().flat_batch_items, 3);
                assert_eq!(backend.stats().aot_calls + backend.stats().jit_calls, 3);
                assert_eq!(backend.stats().arg_bytes_borrowed, 72);
                assert_eq!(backend.stats().arg_bytes_copied, 0);
                assert_eq!(backend.stats().arg_vec_allocations, 0);
                assert_eq!(
                    backend.stats().result_bytes_copied,
                    if sum { 0 } else { 24 }
                );
            }
        }
    }

    #[test]
    fn source_array_map_original_low_and_one_op_budgets_keep_native_awbc_parity() {
        let selected = authored(&array_source(128, true));
        let values = (1_i64..=128).collect::<Vec<_>>();
        let expected = RuntimeValue::i64(
            values
                .iter()
                .copied()
                .fold(0_i64, i64::wrapping_add)
                .wrapping_mul(4),
        );
        for (mode, budget) in [
            (RuntimeStepMode::Drain, 64),
            (RuntimeStepMode::Drain, 1),
            (RuntimeStepMode::OneOp, 64),
        ] {
            let mut backend = accelerator(RuntimePureBackendMode::Jit, selected.plan());
            assert_eq!(
                finish_native_inputs(
                    &selected,
                    &mut backend,
                    numeric_inputs(&values),
                    mode,
                    budget
                ),
                expected
            );
            let stats = backend.stats();
            assert_eq!(stats.batch_calls, 0);
            assert_eq!(stats.pure_calls, 128);
            assert_eq!(stats.vm_calls + stats.aot_calls + stats.jit_calls, 128);
            if mode == RuntimeStepMode::OneOp || budget == 1 {
                assert_eq!(stats.vm_calls, 128);
                assert_eq!(stats.aot_calls, 0);
                assert_eq!(stats.jit_calls, 0);
            }
            assert_eq!(
                finish_awbc_inputs(&selected, numeric_inputs(&values), mode, budget),
                expected
            );
        }
    }

    #[test]
    fn source_array_map_charges_its_exact_existing_apply_span() {
        use arcweft_core::plan::FlowOp;
        use arcweft_core::value::RuntimeExprKind;
        let selected = authored(&array_source(3, false));
        fn at_iteration(
            selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
            backend: &mut RuntimePureAccelerator,
        ) -> Engine {
            let mut engine = Engine::for_program_invocation(
                Arc::clone(selected.plan()),
                selected.program(),
                numeric_inputs(&[1, 2, 3]),
            )
            .unwrap();
            for _ in 0..64 {
                if matches!(
                    engine.active_flow_operations().next(),
                    Some(FlowOp::WhileLet { .. })
                ) {
                    return engine;
                }
                let step = engine.step_with_pure_backend(
                    Default::default(),
                    RuntimeStepOptions {
                        mode: RuntimeStepMode::OneOp,
                        budget: RuntimeStepBudget { max_ops: 1 },
                        ..Default::default()
                    },
                    backend,
                );
                assert_eq!(step.stats.executed_ops, 1);
                assert!(matches!(step.fiber_status, FlowFiberStatus::Running));
            }
            panic!("Array Map must expose its accepted iteration owner");
        }
        let at_aggregate = |engine: &Engine| {
            matches!(engine.active_flow_operations().next(),
            Some(FlowOp::Let { expr, .. }) if matches!(expr.kind(), RuntimeExprKind::ArrayFromVec { .. }))
        };
        let mut ordinary = accelerator(RuntimePureBackendMode::Aot, selected.plan());
        let mut reference = at_iteration(&selected, &mut ordinary);
        let mut actual_cost = 0;
        for _ in 0..128 {
            if at_aggregate(&reference) {
                break;
            }
            let step = reference.step_with_pure_backend(
                Default::default(),
                RuntimeStepOptions {
                    mode: RuntimeStepMode::OneOp,
                    budget: RuntimeStepBudget { max_ops: 1 },
                    ..Default::default()
                },
                &mut ordinary,
            );
            assert_eq!(step.stats.executed_ops, 1);
            actual_cost += step.stats.executed_ops;
        }
        assert!(at_aggregate(&reference));
        assert!(actual_cost > 3, "actual forwarding control must be charged");
        assert_eq!(ordinary.stats().batch_calls, 0);
        let mut physical = accelerator(RuntimePureBackendMode::Aot, selected.plan());
        let mut admitted = at_iteration(&selected, &mut physical);
        let step = admitted.step_with_pure_backend(
            Default::default(),
            RuntimeStepOptions {
                mode: RuntimeStepMode::Drain,
                budget: RuntimeStepBudget {
                    max_ops: actual_cost,
                },
                ..Default::default()
            },
            &mut physical,
        );
        assert_eq!(step.stats.executed_ops, actual_cost);
        assert!(at_aggregate(&admitted));
        assert_eq!(physical.stats().batch_calls, 1);
        assert!(admitted.take_program_result().unwrap().is_none());
        let mut limited = accelerator(RuntimePureBackendMode::Aot, selected.plan());
        let mut declined = at_iteration(&selected, &mut limited);
        let step = declined.step_with_pure_backend(
            Default::default(),
            RuntimeStepOptions {
                mode: RuntimeStepMode::Drain,
                budget: RuntimeStepBudget {
                    max_ops: actual_cost - 1,
                },
                ..Default::default()
            },
            &mut limited,
        );
        assert_eq!(step.stats.executed_ops, actual_cost - 1);
        assert_eq!(limited.stats().batch_calls, 0);
        assert!(!at_aggregate(&declined));
        assert!(declined.take_program_result().unwrap().is_none());
    }

    #[test]
    fn source_repeated_i64_sum_uses_core_wrapping_reduction() {
        let selected = authored(
            "fn score(value: i64, bonus: i64, unused: i64) -> i64 { return value }\npub fn root(values: Array<i64, 2>, bonus: i64, unused: i64) -> i64 { let scores: Array<i64, 2> = values.map(|item| score(item, bonus, unused))\nreturn scores.sum() }\nflow main() -> String { return \"ok\" }\n",
        );
        let expected = arcweft_core::value::RuntimeSeq::dense_i64(vec![i64::MAX, i64::MAX])
            .sum_as_i64()
            .unwrap();
        assert_eq!(expected, -2);
        for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
            let mut backend = accelerator(mode, selected.plan());
            assert_eq!(
                finish_native_inputs(
                    &selected,
                    &mut backend,
                    numeric_inputs(&[i64::MAX, i64::MAX]),
                    RuntimeStepMode::Drain,
                    4096
                ),
                RuntimeValue::i64(expected)
            );
            assert_eq!(backend.stats().batch_calls, 1);
            assert_eq!(backend.stats().flat_batch_items, 2);
            assert_eq!(backend.stats().aot_calls + backend.stats().jit_calls, 2);
            assert_eq!(
                backend.stats().arg_bytes_borrowed,
                24,
                "one original whole repeated row"
            );
            assert_eq!(backend.stats().result_bytes_copied, 0);
        }
        let mut vm = accelerator(RuntimePureBackendMode::Vm, selected.plan());
        assert_eq!(
            finish_native_inputs(
                &selected,
                &mut vm,
                numeric_inputs(&[i64::MAX, i64::MAX]),
                RuntimeStepMode::OneOp,
                1
            ),
            RuntimeValue::i64(expected)
        );
        assert_eq!(vm.stats().batch_calls, 0);
        assert_eq!(
            finish_awbc_inputs(
                &selected,
                numeric_inputs(&[i64::MAX, i64::MAX]),
                RuntimeStepMode::OneOp,
                1
            ),
            RuntimeValue::i64(expected)
        );
    }
    #[test]
    fn source_map_copy_sum_elision_declines_later_reuse_and_capture() {
        for tail in [
            "return total + scores.sum()",
            "let observer = || scores.sum()\nreturn total + observer()",
        ] {
            let source = format!(
                "fn score(value: i64, bonus: i64, unused: i64) -> i64 {{ return value * (bonus + 2i64) }}\npub fn root(values: Array<i64, 3>, bonus: i64, unused: i64) -> i64 {{ let scores: Array<i64, 3> = values.map(|item| score(item, bonus, unused))\nlet total: i64 = scores.sum()\n{tail} }}\nflow main() -> String {{ return \"ok\" }}\n"
            );
            let selected = authored(&source);
            for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
                let mut backend = accelerator(mode, selected.plan());
                assert_eq!(
                    finish_native_inputs(
                        &selected,
                        &mut backend,
                        numeric_inputs(&[1, 2, 3]),
                        RuntimeStepMode::Drain,
                        4096
                    ),
                    RuntimeValue::i64(48)
                );
                assert_eq!(
                    backend.stats().batch_calls,
                    1,
                    "the map itself may still batch"
                );
                assert_eq!(
                    backend.stats().result_bytes_copied,
                    24,
                    "live checked scores must be retained"
                );
                assert_eq!(
                    finish_awbc_inputs(
                        &selected,
                        numeric_inputs(&[1, 2, 3]),
                        RuntimeStepMode::OneOp,
                        1
                    ),
                    RuntimeValue::i64(48)
                );
            }
        }
    }

    #[test]
    fn source_map_lexical_aliases_preserve_original_cost_and_full_formals() {
        let source = source(false).replace(
            "values.map(|item| score(item, bonus, unused))",
            "values.map(|item| { let forwarded = item\nlet zero = ()\nscope forwarding { score(forwarded, bonus, unused) } })",
        );
        let selected = authored(&source);
        fn execute(
            selected: &arcweft_compiler::lower::CompiledDeterministicProgram,
            backend: &mut impl arcweft_core::pure::RuntimeCallBackend,
        ) -> (RuntimeValue, usize) {
            let mut engine = Engine::for_program_invocation(
                Arc::clone(selected.plan()),
                selected.program(),
                inputs(),
            )
            .unwrap();
            let mut ops = 0_usize;
            for _ in 0..512 {
                let step = engine.step_with_pure_backend(
                    Default::default(),
                    RuntimeStepOptions {
                        mode: RuntimeStepMode::Drain,
                        budget: RuntimeStepBudget { max_ops: 4096 },
                        ..Default::default()
                    },
                    backend,
                );
                ops = ops.checked_add(step.stats.executed_ops).unwrap();
                assert!(
                    !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
                    "{:?}",
                    step.output.diagnostics
                );
                if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
                    return (engine.take_program_result().unwrap().unwrap().1, ops);
                }
                assert!(engine.take_program_result().unwrap().is_none());
            }
            panic!("the closed lexical forwarding fixture must finish");
        }
        let (expected, expected_ops) = execute(
            &selected,
            &mut arcweft_core::pure::VmRuntimePureCallBackend::default(),
        );
        assert_values(expected.clone());
        for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
            let mut backend = accelerator(mode, selected.plan());
            let (actual, actual_ops) = execute(&selected, &mut backend);
            assert_eq!(actual, expected);
            assert_eq!(actual_ops, expected_ops);
            assert_eq!(backend.stats().batch_calls, 1);
            assert_eq!(backend.stats().pure_calls, 3);
            assert_eq!(backend.stats().aot_calls + backend.stats().jit_calls, 3);
            assert_eq!(backend.stats().vm_calls, 0);
            assert_eq!(backend.stats().arg_bytes_borrowed, 72);
            assert_eq!(backend.stats().arg_bytes_copied, 0);
            assert_eq!(backend.stats().arg_vec_allocations, 0);
        }
        assert_values(finish_awbc_inputs(
            &selected,
            inputs(),
            RuntimeStepMode::OneOp,
            1,
        ));
    }

    #[test]
    fn source_map_hidden_second_call_declines_batch_and_executes_each_original_call_once() {
        let source = source(false).replace(
            "values.map(|item| score(item, bonus, unused))",
            "values.map(|item| { let first = score(item, bonus, unused)\nscore(first, bonus, unused) })",
        );
        let selected = authored(&source);
        let expected = runtime_sequence_values(vec![
            RuntimeValue::i64(16),
            RuntimeValue::i64(32),
            RuntimeValue::i64(48),
        ]);
        for mode in [RuntimePureBackendMode::Aot, RuntimePureBackendMode::Jit] {
            let mut backend = accelerator(mode, selected.plan());
            assert_eq!(
                finish_native(&selected, &mut backend, RuntimeStepMode::Drain, 4096),
                expected
            );
            assert_eq!(backend.stats().batch_calls, 0);
            assert_eq!(backend.stats().pure_calls, 6);
            assert_eq!(backend.stats().aot_calls + backend.stats().jit_calls, 6);
            assert_eq!(backend.stats().vm_calls, 0);
        }
        assert_eq!(
            finish_awbc_inputs(&selected, inputs(), RuntimeStepMode::OneOp, 1),
            expected
        );
    }
}

#[test]
fn verify_json_accepts_inferred_effect_row_without_source_upper_bound() {
    let path = temp_arcw(
        "verify-inferred-effect-row",
        "signal current_flow: Watch<Ref<Flow>>\nflow signal_writer { signal.set(@signal.current_flow, @flow.signal_writer) }\n",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--json"])
        .arg(&path)
        .output()
        .expect("arcw verify infers an omitted effect row");
    assert!(
        output.status.success(),
        "omitted effects infer the body row: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("accepted verifier JSON");
    assert!(json.get("policy").is_some());
    assert!(json.get("obligations").is_some());
    assert!(
        json.get("status").is_none(),
        "the accepted verifier report keeps its established grammar"
    );
}

#[test]
fn verify_json_reports_semantic_denial_before_solver_or_artifact_output() {
    let path = temp_arcw(
        "verify-semantic-json-denial",
        "flow main() -> i64 { return true }\n",
    );
    let artifacts = tempfile::tempdir().unwrap();
    let obligations = artifacts.path().join("obligations.json");
    let smt = artifacts.path().join("denied-smt");
    fs::write(&obligations, "existing artifact").unwrap();
    assert!(
        !smt.exists(),
        "the owned denial fixture has no SMT directory"
    );
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "test", "--backend", "z3", "--json"])
        .arg(&path)
        .arg("--solver-command")
        .arg("arcweft-denied-analysis-must-not-start-a-solver")
        .arg("--emit-obligations")
        .arg(&obligations)
        .arg("--emit-smt")
        .arg(&smt)
        .output()
        .expect("arcw verify reports the compiler-owned semantic denial");
    assert!(!output.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("complete denied-analysis JSON");
    assert_eq!(json["version"], 1);
    assert_eq!(json["status"], "denied");
    assert_eq!(json["stage"], "type-check");
    assert!(
        json["diagnostics"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    );
    assert!(
        json.get("rejected_obligation_kind").is_none(),
        "a return mismatch is not an effect rejection"
    );
    for field in ["obligations", "solver_checks", "runtime", "lines", "proofs"] {
        assert!(
            json.get(field).is_none(),
            "denied analysis cannot publish {field}"
        );
    }
    assert_eq!(
        fs::read_to_string(&obligations).unwrap(),
        "existing artifact"
    );
    assert!(
        !smt.exists(),
        "denied compilation does not emit solver inputs"
    );
}

#[test]
fn plan_json_reports_syntax_denial_with_exact_source_spans() {
    let source =
        "pub view Card() {\n    export part as card.heading\n    Panel().part(header)\n}\n";
    let path = temp_arcw("plan-syntax-json-denial", source);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["plan", "--json"])
        .arg(&path)
        .output()
        .expect("arcw plan uses the shared compiler rejection output");
    assert!(!output.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("syntax rejection JSON");
    assert_eq!(json["version"], 1);
    assert_eq!(json["status"], "denied");
    assert_eq!(json["stage"], "readiness");
    assert!(
        json.get("lines").is_none(),
        "syntax recovery is not an executable runtime plan"
    );
    let rows = json["diagnostics"]
        .as_array()
        .expect("compiler diagnostic rows");
    let row = rows
        .iter()
        .find(|row| row["diagnostic"]["code"] == "syntax.view.export_missing_local")
        .expect("the original typed missing-local parser diagnostic");
    assert_eq!(row["stage"], "parse");
    let span: arcweft_source::SourceCoordinate =
        serde_json::from_value(row["diagnostic"]["span"].clone()).unwrap();
    let document = arcweft_source::SourceDocument::try_new(
        span.source().id().clone(),
        arcweft_source::SourceName::path(path.display().to_string()),
        source,
    )
    .unwrap();
    span.resolve(&document).unwrap();
    assert!(!row["diagnostic"]["labels"].as_array().unwrap().is_empty());
}
