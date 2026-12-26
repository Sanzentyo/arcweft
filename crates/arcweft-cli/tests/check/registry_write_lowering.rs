#[test]
fn registry_writes_evaluate_only_the_selected_branch_and_pass_the_value_to_a_call() {
    let source = temp_arcw(
        "registry-write",
        r"
fn scale(value: i64) -> i64 {
    return 3i64 * value
}
flow registry(divisor: i64) -> i64 effects { state.write('flow) } {
    'flow.scores.base <- if divisor == 0i64 { 7i64 } else { 42i64 / divisor }
    let base = 'flow.scores.base
    'flow.scores.total <- scale(base)
    return 'flow.scores.total
}
",
    );
    // A zero divisor would trap if the unselected branch ran eagerly.
    for (divisor, expected) in [(0, "21"), (3, "42")] {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("run")
            .arg(&source)
            .args(["--flow", "flow.registry", "--value"])
            .arg(format!("divisor={divisor}"))
            .args([
                "--steps",
                "32",
                "--mode",
                "drain",
                "--max-ops",
                "128",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["outcome"], "completed");
        assert_eq!(report["return_value"], expected);
    }
}
