fn failed_measurement(
    output: &std::process::Output,
    section_index: usize,
    code: &str,
) -> serde_json::Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = cli_report(output);
    let bench = &report["benches"][0];
    assert_eq!(bench["status"], "failed", "{report}");
    let section = &bench["sections"][section_index];
    assert_eq!(section["name"], "measure");
    assert_eq!(section["status"], "failed");
    assert!(section["measurement"].is_null());
    assert!(section["pure_helper"].is_null());
    for row in [bench, section] {
        let [diagnostic] = row["diagnostics"].as_array().unwrap().as_slice() else {
            panic!("a single failed measurement: {row}")
        };
        assert_eq!(diagnostic["code"], code, "{diagnostic}");
    }
    report
}

mod bench_completion {
    use super::*;

    const FINITE: &str = r#"
entry cli @entry.run { goto @flow.work }
entry bench @entry.measure { goto @flow.work }
bench @bench.completion { measure iterations = 2 { goto @flow.work } }
flow work() -> String {
    log.info("first")
    log.info("second")
    return "done"
}
"#;

    fn bench(path: &Path, iterations: usize, steps: usize, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("bench")
            .arg(path)
            .arg("--iterations")
            .arg(iterations.to_string())
            .args([
                "--samples",
                "1",
                "--pure-backend",
                "vm",
                "--json",
                "--steps",
            ])
            .arg(steps.to_string())
            .args(args)
            .output()
            .unwrap()
    }

    fn failed_iteration(
        output: &std::process::Output,
        phase: &str,
        iteration: usize,
    ) -> serde_json::Value {
        let report = failed_measurement(output, 0, "bench_iteration");
        let diagnostic = &report["benches"][0]["sections"][0]["diagnostics"][0];
        assert_eq!(diagnostic["phase"], phase);
        assert_eq!(diagnostic["iteration"], iteration);
        diagnostic["failure"].clone()
    }

    fn assert_step_limit(output: &std::process::Output, phase: &str, steps: usize) {
        let failure = failed_iteration(output, phase, 1);
        assert_eq!(failure["kind"], "step_limit");
        assert_eq!(failure["step_limit"], steps);
    }

    fn assert_division_failure(output: &std::process::Output, iteration: usize) {
        let failure = failed_iteration(output, "measured", iteration);
        assert_eq!(failure["kind"], "failed");
        assert_eq!(failure["diagnostic"]["reason"]["trap"], "division_by_zero");
        assert!(failure["steps_run"].as_u64().unwrap() > 0);
    }

    #[test]
    fn incomplete_warmup_never_publishes_a_measurement() {
        let path = temp_arcw("bench-incomplete-warmup", FINITE);
        let args = ["--warmup", "1", "--mode", "one-op", "--max-ops", "1"];
        for steps in [0, 1] {
            assert_step_limit(&bench(&path, 2, steps, &args), "warmup", steps);
        }
        let complete = bench(&path, 2, 64, &args);
        assert!(complete.status.success(), "{complete:?}");
        let report: serde_json::Value = serde_json::from_slice(&complete.stdout).unwrap();
        let measurement = &report["benches"][0]["sections"][0]["measurement"];
        assert_eq!(measurement["warmup"], 1);
        assert_eq!(measurement["iterations"], 2);
    }

    #[test]
    fn failed_runtime_never_publishes_a_measurement() {
        let path = temp_arcw(
            "bench-runtime-failed",
            r#"
entry bench @entry.measure { goto @flow.work }
bench @bench.completion { measure iterations = 2 { goto @flow.work } }
flow work(divisor: i64) -> String {
    log.info(7i64 / divisor)
    return "done"
}
"#,
        );
        let run = |binding: &str| {
            bench(
                &path,
                2,
                8,
                &[
                    "--warmup",
                    "0",
                    "--mode",
                    "drain",
                    "--max-ops",
                    "64",
                    "--value",
                    binding,
                ],
            )
        };
        let valid = run("divisor=1");
        assert!(valid.status.success(), "{valid:?}");
        assert_division_failure(&run("divisor=0"), 1);
    }

    #[test]
    fn zero_work_is_rejected_before_execution() {
        let path = temp_arcw("bench-zero-work", FINITE);
        for option in ["--iterations", "--samples"] {
            let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
                .arg("bench")
                .arg(&path)
                .args([option, "0", "--json"])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2), "{option}: {output:?}");
            assert!(output.stdout.is_empty());
        }
    }

    #[test]
    fn later_failure_discards_earlier_successful_samples() {
        let dir = temp_dir("bench-late-failure");
        let path = dir.path().join("bench.arcw");
        let save = dir.path().join(".arcweft").join("save");
        fs::create_dir_all(&save).unwrap();
        fs::write(save.join("state.txt"), "ready").unwrap();
        fs::write(
            &path,
            r#"
entry bench @entry.measure { goto @flow.work }
extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }
bench @bench.completion { measure iterations = 2 { goto @flow.work } }
flow work() -> String effects { fs.read(save), fs.write(save), log.write } {
    let text = match (await fs.read_text(path.save("state.txt"))) {
        .Ok(text) => text, .Err(_) => "read_failed"
    }
    let divisor = match (await fs.write_text(path.save("state.txt"), "spent")) {
        .Ok(_) => if text == "ready" { 1i64 } else { 0i64 }, .Err(_) => 0i64
    }
    log.info(7i64 / divisor)
    return "done"
}
"#,
        )
        .unwrap();
        let args = ["--warmup", "0", "--mode", "drain", "--max-ops", "64"];
        let first = bench(&path, 1, 64, &args);
        assert!(first.status.success(), "{first:?}");
        let report: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
        assert_eq!(
            report["benches"][0]["sections"][0]["measurement"]["iterations"],
            1
        );
        assert_eq!(fs::read_to_string(save.join("state.txt")).unwrap(), "spent");

        fs::write(save.join("state.txt"), "ready").unwrap();
        let output = bench(&path, 2, 64, &args);
        assert_division_failure(&output, 2);
        assert_path_absent(&cli_report(&output), dir.path());
        assert_eq!(fs::read_to_string(save.join("state.txt")).unwrap(), "spent");
    }

    #[test]
    fn last_allowed_step_completes_but_one_step_less_cannot_measure() {
        let path = temp_arcw("bench-completion-boundary", FINITE);
        for executor in ["bytecode-vm", "aot"] {
            let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
                .arg("run")
                .arg(&path)
                .args([
                    "--entry",
                    "entry.run",
                    "--executor",
                    executor,
                    "--mode",
                    "one-op",
                    "--max-ops",
                    "1",
                    "--steps",
                    "64",
                    "--pure-backend",
                    "vm",
                    "--json",
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(json["outcome"], "completed", "{json}");
            let steps = json["steps"].as_array().unwrap().len();
            assert!(steps > 1);
            let args = [
                "--warmup",
                "0",
                "--executor",
                executor,
                "--mode",
                "one-op",
                "--max-ops",
                "1",
            ];
            let complete = bench(&path, 2, steps, &args);
            assert!(
                complete.status.success(),
                "{}",
                String::from_utf8_lossy(&complete.stderr)
            );
            let json: serde_json::Value = serde_json::from_slice(&complete.stdout).unwrap();
            assert_eq!(json["benches"][0]["status"], "measured", "{json}");
            assert_eq!(
                json["benches"][0]["sections"][0]["measurement"]["steps"],
                steps
            );
            let incomplete = bench(&path, 2, steps - 1, &args);
            assert_step_limit(&incomplete, "measured", steps - 1);
        }
    }
}
