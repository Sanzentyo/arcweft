use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[test]
fn profile_records_save_and_restore_without_changing_execution() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("profile.arcw");
    let checkpoint = directory.path().join("checkpoint.awfs");
    std::fs::write(
        &source,
        "flow main() -> i64 {\n let first = 6i64\n return first + 1i64\n}\n entry cli @entry.main { goto @flow.main }",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("profile")
            .arg(&source)
            .args([
                "--entry",
                "entry.main",
                "--mode",
                "one-op",
                "--max-ops",
                "1",
                "--json",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    let path = checkpoint.to_str().unwrap();
    let saved = run(&["--steps", "1", "--session-save-out", path]);
    assert_eq!(saved["profile"]["phases"]["session_capture"]["samples"], 1);
    let arguments = ["--steps", "32", "--session-load", path];
    let detailed = run(&arguments);
    let mut coarse_arguments = arguments.to_vec();
    coarse_arguments.push("--coarse-only");
    let coarse = run(&coarse_arguments);
    assert_eq!(
        detailed["profile"]["phases"]["session_restore"]["samples"],
        1
    );
    assert!(coarse.get("profile").is_none());
    assert_eq!(detailed["runtime"]["steps"], coarse["runtime"]["steps"]);
    assert_eq!(detailed["runtime"]["steps"][0]["index"], 1);
    assert_eq!(detailed["runtime"]["final_status"], "done Return(\"7\")");
}

#[test]
fn text_input_trace_rejects_headless_runner() {
    let fixture = fixture();
    assert_run_usage_error(
        &[
            "--runner",
            "headless",
            fixture.to_str().expect("fixture path is UTF-8"),
            "--text-input-trace-out",
            "target/unused-text-input-trace.json",
        ],
        "--text-input-trace-out requires --runner native",
    );
}

#[test]
fn session_io_requires_an_explicit_native_or_headless_runner() {
    let fixture = fixture();
    for runner in ["auto", "web"] {
        for (option, path) in session_options() {
            assert_run_usage_error(
                &[
                    "--runner",
                    runner,
                    fixture.to_str().expect("fixture path is UTF-8"),
                    option,
                    path,
                ],
                "--session-load and --session-save-out require --runner native or headless",
            );
        }
    }
}

#[test]
fn session_archives_require_a_native_save_load() {
    let source = fixture();
    let source = source.to_str().expect("fixture path is UTF-8");
    assert_run_usage_error(
        &[
            "--runner",
            "headless",
            source,
            "--session-load",
            "target/existing.awfs",
            "--session-archive",
            "target/archived.awfb",
        ],
        "--session-archive requires --runner native",
    );
    assert_run_usage_error(
        &[
            "--runner",
            "native",
            source,
            "--session-archive",
            "target/archived.awfb",
        ],
        "--session-load",
    );
}

#[test]
fn headless_native_session_preserves_restart_point_and_rejects_a_different_entry() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("checkpoint.arcw");
    let saved = directory.path().join("checkpoint.awfs");
    let completed = directory.path().join("completed.awfs");
    std::fs::write(
        &source,
        "flow main() -> i64 {
             let first = 6i64
             let second = first + 1i64
             return second
         }
         entry cli @entry.main { goto @flow.main }
         entry cli @entry.alias { goto @flow.main }",
    )
    .unwrap();
    let save = saved.to_str().unwrap();
    let finished_save = completed.to_str().unwrap();
    let capture = run_headless_entry(
        &source,
        "entry.main",
        &["--json", "--steps", "1", "--session-save-out", save],
    );
    assert!(capture.status.success(), "{capture:?}");
    let initial: serde_json::Value = serde_json::from_slice(&capture.stdout).unwrap();
    assert_eq!(initial["steps"][0]["index"], 0);
    assert_eq!(initial["final_status"], "running");
    let original = std::fs::read(&saved).unwrap();

    let wrong_entry = run_headless_entry(
        &source,
        "entry.alias",
        &["--session-load", save, "--session-save-out", save],
    );
    assert!(!wrong_entry.status.success(), "{wrong_entry:?}");
    assert!(String::from_utf8_lossy(&wrong_entry.stderr).contains("original invocation or entry"));
    assert_eq!(std::fs::read(&saved).unwrap(), original);

    std::fs::write(&completed, b"previous checkpoint").unwrap();
    let resumed = run_headless_entry(
        &source,
        "entry.main",
        &[
            "--executor",
            "aot",
            "--json",
            "--steps",
            "32",
            "--mode",
            "drain",
            "--max-ops",
            "64",
            "--session-load",
            save,
            "--session-save-out",
            finished_save,
        ],
    );
    assert!(resumed.status.success(), "{resumed:?}");
    let report: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(report["steps"][0]["index"], 1);
    assert_eq!(report["final_status"], "done Return(\"7\")");
    let finished = std::fs::read(&completed).unwrap();
    assert!(finished.starts_with(b"AWFS"));
    assert_ne!(finished, original);

    let observed = run_headless_entry(
        &source,
        "entry.main",
        &["--json", "--steps", "0", "--session-load", finished_save],
    );
    assert!(observed.status.success(), "{observed:?}");
    let observation: serde_json::Value = serde_json::from_slice(&observed.stdout).unwrap();
    assert_eq!(observation["steps"], serde_json::json!([]));
    assert_eq!(observation["final_status"], report["final_status"]);
    assert_eq!(std::fs::read(&completed).unwrap(), finished);

    let mut corrupt = finished;
    *corrupt.last_mut().unwrap() ^= 1;
    std::fs::write(&completed, &corrupt).unwrap();
    let corrupted = run_headless_entry(
        &source,
        "entry.main",
        &["--session-load", finished_save, "--session-save-out", save],
    );
    assert!(!corrupted.status.success(), "{corrupted:?}");
    assert!(String::from_utf8_lossy(&corrupted.stderr).contains("source session save codec error"));
    assert_eq!(std::fs::read(&saved).unwrap(), original);
}

#[test]
fn headless_native_session_requires_the_original_asset_before_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let (source, image) = asset_checkpoint_source(directory.path());
    let saved = directory.path().join("before-asset.awfs");
    let original_image = single_pixel_png([255, 0, 0, 255]);
    std::fs::write(&image, &original_image).unwrap();
    let save = saved.to_str().unwrap();
    let capture = run_headless_entry(
        &source,
        "entry.main",
        &["--steps", "1", "--session-save-out", save],
    );
    assert!(capture.status.success(), "{capture:?}");
    let original_save = std::fs::read(&saved).unwrap();

    std::fs::write(&image, single_pixel_png([0, 0, 255, 255])).unwrap();
    let changed = run_headless_entry(
        &source,
        "entry.main",
        &["--session-load", save, "--session-save-out", save],
    );
    assert!(!changed.status.success(), "{changed:?}");
    assert!(
        String::from_utf8_lossy(&changed.stderr).contains("source session bundle asset context")
    );
    assert_eq!(std::fs::read(&saved).unwrap(), original_save);

    std::fs::write(&image, original_image).unwrap();
    let resumed = run_headless_entry(
        &source,
        "entry.main",
        &[
            "--executor",
            "aot",
            "--json",
            "--steps",
            "8",
            "--mode",
            "drain",
            "--max-ops",
            "64",
            "--session-load",
            save,
        ],
    );
    assert!(resumed.status.success(), "{resumed:?}");
    let report: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(report["steps"][0]["index"], 1);
    assert_eq!(report["final_status"], "done Return(\"asset_ready\")");
    assert_eq!(report["native_io"]["completed_tasks"], 1);
}

#[test]
fn headless_native_session_reissues_an_in_flight_asset_across_processes() {
    let directory = tempfile::tempdir().unwrap();
    let (source, image) = asset_checkpoint_source(directory.path());
    std::fs::write(&image, single_pixel_png([255, 0, 0, 255])).unwrap();
    let first_save = directory.path().join("first.awfs");
    let next_save = directory.path().join("next.awfs");
    let first_path = first_save.to_str().unwrap();
    let next_path = next_save.to_str().unwrap();

    let first = run_headless_asset_steps(
        &source,
        "bytecode-vm",
        "1",
        &["--session-save-out", first_path],
    );
    let original_requests = first["steps"][0]["task_requests"].as_array().unwrap();
    assert_eq!(original_requests.len(), 1);
    assert_eq!(first["steps"][0]["index"], 0);
    assert_eq!(first["native_io"]["scheduler"]["in_flight"], 1);
    assert_eq!(first["native_io"]["completed_tasks"], 0);

    let resumed = run_headless_asset_steps(
        &source,
        "aot",
        "1",
        &[
            "--session-load",
            first_path,
            "--session-save-out",
            next_path,
        ],
    );
    assert_eq!(resumed["steps"][0]["index"], 1);
    assert_eq!(
        resumed["steps"][0]["task_requests"],
        first["steps"][0]["task_requests"]
    );
    assert_eq!(resumed["native_io"]["scheduler"]["in_flight"], 1);
    assert_eq!(resumed["native_io"]["completed_tasks"], 0);

    let completed = run_headless_asset_steps(&source, "aot", "8", &["--session-load", next_path]);
    assert_eq!(completed["steps"][0]["index"], 2);
    assert_eq!(completed["final_status"], "done Return(\"asset_ready\")");
    assert_eq!(completed["native_io"]["scheduler"]["dispatched"], 1);
    assert_eq!(completed["native_io"]["scheduler"]["in_flight"], 0);
    assert_eq!(completed["native_io"]["completed_tasks"], 1);
}

#[test]
fn native_program_checkpoint_restores_vm_issuance_and_retirement_in_aot() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let sources = root.join("src");
    let assets = root.join("assets");
    std::fs::create_dir(&sources).unwrap();
    std::fs::create_dir(&assets).unwrap();
    std::fs::write(assets.join("generation.txt"), "actual").unwrap();
    let manifest = root.join("arcw.toml");
    std::fs::write(
        &manifest,
        r#"schema = 1
[package]
id = "org.arcweft.test.program-direct-host"
version = "0.1.0"
[profiles.fixture]
kind = "cli"
source = "src/main.arcw"
entry = "@entry.main"
adapter = "native-file"
"#,
    )
    .unwrap();
    std::fs::write(
        sources.join("main.arcw"),
        r#"extern capability path { fn asset(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let child = thread {
        let selected = path.asset("generation.txt")
        log.info("child-path")
        return "child"
    }
    return "main"
}
"#,
    )
    .unwrap();
    let run = |tier: &str, steps: &str, arguments: &[&str]| -> serde_json::Value {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args([
                "run",
                "--manifest-path",
                manifest.to_str().unwrap(),
                "--profile",
                "fixture",
                "--runner",
                "headless",
                "--executor",
                tier,
                "--mode",
                "one-op",
                "--max-ops",
                "1",
                "--steps",
                steps,
                "--json",
            ])
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            report["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|step| { step["stats"]["executed_ops"].as_u64().unwrap() <= 1 })
        );
        report
    };
    for (index, before_retirement, expected_calls, expected_logs) in
        [(1, true, 1, 1), (6, true, 0, 0), (7, false, 0, 0)]
    {
        let path = root.join(format!("before-{index}.awfs"));
        let resaved = root.join(format!("immediate-{index}.awfs"));
        let checkpoint = path.to_str().unwrap();
        let resaved_path = resaved.to_str().unwrap();
        let stopped = run(
            "bytecode-vm",
            &index.to_string(),
            &["--session-save-out", checkpoint],
        );
        let original = &stopped["steps"][0]["task_requests"];
        assert_eq!(original.as_array().unwrap().len(), 1);
        assert_eq!(
            stopped["native_io"]["program_task_terminals"],
            usize::from(!before_retirement)
        );
        run(
            "aot",
            "0",
            &[
                "--session-load",
                checkpoint,
                "--session-save-out",
                resaved_path,
            ],
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            std::fs::read(&resaved).unwrap()
        );

        let resumed = run("aot", "16", &["--session-load", checkpoint]);
        let steps = resumed["steps"].as_array().unwrap();
        assert_eq!(steps[0]["index"], index);
        assert_eq!(resumed["final_status"], "done Return(\"main\")");
        if before_retirement {
            assert_eq!(&steps[0]["task_requests"], original);
        } else {
            assert_eq!(steps[0]["task_requests"], serde_json::json!([]));
        }
        assert!(
            steps[1..]
                .iter()
                .all(|step| step["task_requests"] == serde_json::json!([]))
        );
        let logs = steps
            .iter()
            .flat_map(|step| step["line_effects"].as_array().unwrap());
        assert_eq!(
            logs.filter(|effect| *effect == "log.info").count(),
            expected_logs
        );
        let diagnostics = steps
            .iter()
            .flat_map(|step| step["diagnostics"].as_array().unwrap());
        assert_eq!(
            diagnostics
                .filter(|diagnostic| diagnostic
                    .as_str()
                    .unwrap()
                    .ends_with("sequence 1 delivered"))
                .count(),
            usize::from(before_retirement)
        );
        assert_eq!(resumed["native_io"]["completed_host_calls"], expected_calls);
        assert_eq!(
            resumed["native_io"]["program_task_terminals"],
            usize::from(before_retirement)
        );
        assert_eq!(resumed["native_io"]["scheduler"]["in_flight"], 0);
    }
}

#[test]
fn headless_native_session_restores_a_retained_asset_result_and_reissues_only_pending_work() {
    let directory = tempfile::tempdir().unwrap();
    let (source, image) = write_asset_checkpoint_source(
        directory.path(),
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { asset.read } {
    let background = @asset:.bg.room
    let first = await asset.image(background)
    let second = await asset.image(background)
    return match (first, second) {
        (.Ok(_), .Ok(_)) => "assets_ready"
        _ => "asset_error"
    }
}
"#,
    );
    std::fs::write(image, single_pixel_png([255, 0, 0, 255])).unwrap();
    let save = directory.path().join("retained-asset.awfs");
    let save = save.to_str().unwrap();

    let stopped =
        run_headless_asset_steps(&source, "bytecode-vm", "2", &["--session-save-out", save]);
    assert_eq!(stopped["native_io"]["completed_tasks"], 1);
    assert_eq!(stopped["native_io"]["scheduler"]["in_flight"], 1);
    let first_request = &stopped["steps"][0]["task_requests"];
    let pending_request = &stopped["steps"][1]["task_requests"];
    assert_eq!(first_request.as_array().unwrap().len(), 1);
    assert_eq!(pending_request.as_array().unwrap().len(), 1);
    assert_ne!(first_request, pending_request);

    let resumed = run_headless_asset_steps(&source, "aot", "8", &["--session-load", save]);
    assert_eq!(resumed["steps"][0]["index"], 2);
    assert_eq!(&resumed["steps"][0]["task_requests"], pending_request);
    assert_eq!(resumed["steps"][1]["task_requests"], serde_json::json!([]));
    assert_eq!(resumed["native_io"]["scheduler"]["dispatched"], 1);
    assert_eq!(resumed["native_io"]["completed_tasks"], 1);
    assert_eq!(resumed["final_status"], "done Return(\"assets_ready\")");
}

#[test]
fn authored_voice_load_restarts_native_and_resolves_the_same_awfb_resource() {
    assert_voice_load_survives_native_restart(
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { asset.read } {
    let recording = @voice.alice.001
    let loaded = await voice.load(recording)
    let missing = await voice.load(@voice:.alice.missing)
    return match (loaded, missing) {
        (.Ok(_), .Err(_)) => "voice_ready"
        _ => "voice_result_mismatch"
    }
}
"#,
    );
}

#[test]
fn retained_prefix_in_nested_voice_load_arguments_survives_native_restart() {
    assert_voice_load_survives_native_restart(
        r#"
entry cli @entry.main { goto @flow.main }
fn choose<A, B>(first: A)(second: B) -> B { second }
flow main() -> String effects { asset.read } {
    let prefix = choose(7i64)
    let before = prefix("kept")
    let loaded = await voice.load(prefix(@voice.alice.001))
    let missing = await voice.load(prefix(@voice:.alice.missing))
    let after = prefix(42i64)
    return match (loaded, missing, before == "kept", after == 42i64) {
        (.Ok(_), .Err(_), true, true) => "voice_ready"
        _ => "voice_result_mismatch"
    }
}
"#,
    );
}

fn assert_voice_load_survives_native_restart(source_text: &str) {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("voice-checkpoint.arcw");
    let assets = directory.path().join("assets/audio/voice/alice");
    std::fs::create_dir_all(&assets).unwrap();
    let samples = mono_voice_wav();
    std::fs::write(assets.join("001.wav"), &samples).unwrap();
    std::fs::write(&source, source_text).unwrap();

    let output_bundle = directory.path().join("voice.awfb");
    let packaged = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bundle")
        .arg(&source)
        .arg("--output")
        .arg(&output_bundle)
        .output()
        .unwrap();
    assert!(packaged.status.success(), "{packaged:?}");
    let bytes = std::fs::read(&output_bundle).unwrap();
    let bundle = arcweft_bundle::ArcweftBundle::from_product_path_slice(&output_bundle, &bytes)
        .expect("the published AWFB decodes");
    assert_eq!(
        bundle.audio_asset_bytes("asset.voice.alice.001").unwrap(),
        Some(samples.as_slice())
    );

    let save = directory.path().join("voice.awfs");
    let save = save.to_str().unwrap();
    let stopped =
        run_headless_asset_steps(&source, "bytecode-vm", "2", &["--session-save-out", save]);
    assert_eq!(stopped["native_io"]["completed_tasks"], 1);
    assert_eq!(stopped["native_io"]["scheduler"]["in_flight"], 1);
    let pending = &stopped["steps"][1]["task_requests"];
    assert_eq!(pending.as_array().unwrap().len(), 1);

    let resumed = run_headless_asset_steps(&source, "aot", "8", &["--session-load", save]);
    assert_eq!(resumed["steps"][0]["index"], 2);
    assert_eq!(&resumed["steps"][0]["task_requests"], pending);
    assert_eq!(resumed["native_io"]["completed_tasks"], 1);
    assert_eq!(resumed["final_status"], "done Return(\"voice_ready\")");

    let product = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run-bundle")
        .arg(&output_bundle)
        .args(["--entry", "entry.main", "--max-ops", "64", "--json"])
        .output()
        .unwrap();
    assert!(product.status.success(), "{product:?}");
    let report: serde_json::Value = serde_json::from_slice(&product.stdout).unwrap();
    assert_eq!(report["native_io"]["completed_tasks"], 2);
    assert_eq!(report["final_status"], "done return voice_ready");
}

#[test]
fn catalog_need_callables_execute_through_values_and_parallel_traversal() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("catalog-callables.arcw");
    let voices = directory.path().join("assets/audio/voice/alice");
    let images = directory.path().join("assets/bg");
    std::fs::create_dir_all(&voices).unwrap();
    std::fs::create_dir_all(&images).unwrap();
    for voice in 1..=7 {
        std::fs::write(voices.join(format!("{voice:03}.wav")), mono_voice_wav()).unwrap();
    }
    std::fs::write(images.join("blue.png"), single_pixel_png([0, 0, 255, 255])).unwrap();
    std::fs::write(images.join("red.png"), single_pixel_png([255, 0, 0, 255])).unwrap();
    std::fs::write(
        &source,
        r#"
fn load_voice(recording: Ref<Voice>) -> Need<Result<AudioHandle, VoiceError>> {
    voice.load(recording)
}
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { asset.read } {
    let load = voice.load
    let single = await load(@voice.alice.001)
    let named_argument = await load(voice = @voice.alice.007)
    let images = await [@asset.bg.blue, @asset.bg.red].traverse(asset.image).parallel(limit = 2u32)
    let voices = await [@voice.alice.002, @voice.alice.003].traverse(voice.load).parallel(limit = 2u32)
    let named = await [@voice.alice.004, @voice.alice.005].traverse(load_voice).parallel(limit = 2u32)
    let closure = await [@voice.alice.006, @voice.alice.missing].traverse(|item| voice.load(item)).parallel(limit = 2u32)
    return match (single, named_argument, images, voices, named, closure) {
        (.Ok(_), .Ok(_), .Ok(_), .Ok(_), .Ok(_), .Err(_)) => "catalog_ready"
        _ => "catalog_error"
    }
}
"#,
    )
    .unwrap();

    let native = run_headless_asset_steps(&source, "bytecode-vm", "32", &[]);
    assert_eq!(native["final_status"], "done Return(\"catalog_ready\")");
    assert_eq!(
        native["native_io"]["scheduler"]["dispatched_by_class"]["asset_decode"],
        10
    );

    let bundle = directory.path().join("catalog-callables.awfb");
    let packaged = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bundle")
        .arg(&source)
        .arg("--output")
        .arg(&bundle)
        .output()
        .unwrap();
    assert!(packaged.status.success(), "{packaged:?}");
    let product = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run-bundle")
        .arg(&bundle)
        .args([
            "--entry",
            "entry.main",
            "--steps",
            "32",
            "--max-ops",
            "64",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(product.status.success(), "{product:?}");
    let report: serde_json::Value = serde_json::from_slice(&product.stdout).unwrap();
    assert_eq!(report["final_status"], "done return catalog_ready");
    assert_eq!(
        report["native_io"]["scheduler"]["dispatched_by_class"]["asset_decode"],
        10
    );
}

#[cfg(feature = "native-player")]
#[test]
fn visual_novel_stage_applies_authored_looks_and_restores_the_original_actor() {
    use arcweft_bundle::patch::PatchCompatibility;
    use arcweft_core::step::RuntimeStepMode;
    use arcweft_player_native::{
        WindowedRuntimeOutcome, WindowedRuntimeOwner,
        windowed_patch::{FrameBoundary, PatchEventSource, WindowedPatchEvent},
    };
    use arcweft_render_wgpu::geometry::RenderViewport;
    use arcweft_runtime_driver::{
        clock::RuntimeClockStep,
        dialogue::BundlePresentationInput,
        line_stage::BundleLineStagePolicy,
        session::{BundleSessionOptions, BundleStepInput},
    };

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sample = workspace.join("samples/visual-novel-mini");
    let scratch = tempfile::tempdir().unwrap();
    let bundle = scratch.path().join("visual-novel-mini.awfb");
    let bytes = package_visual_novel_mini(&sample, &bundle);
    let (replacement, patch) =
        prepare_visual_novel_stage_asset_patch(&sample, &bundle, scratch.path());
    let mut patch = Some(patch);
    let options = BundleSessionOptions {
        mode: RuntimeStepMode::OneOp,
        max_ops: 1,
        line_stage: BundleLineStagePolicy::Retained,
        ..Default::default()
    };
    let mut host = WindowedRuntimeOwner::from_awfb_bytes(bytes.clone(), options.clone()).unwrap();
    let mut next_input = Vec::new();
    let mut initial_image = None;
    let mut restored_transition = false;
    let mut changed_look = false;
    let mut reached_choices = false;
    let rgba_fingerprint = |bytes: &[u8]| {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    };
    for tick in 1..=512 {
        let step = host
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, 16).unwrap(),
                BundleStepInput {
                    presentation_inputs: std::mem::take(&mut next_input),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(step.stats.executed_ops <= 1);
        assert!(
            step.diagnostics.is_empty(),
            "{tick}: {:?}",
            step.diagnostics
        );
        let stage = step.presentation.line_stage_actors();
        if let [actor] = stage {
            let images = host
                .images()
                .unwrap()
                .render_images(
                    &[],
                    stage,
                    tick * 16,
                    RenderViewport {
                        logical_width: 1280.0,
                        logical_height: 720.0,
                        physical_width: 1280,
                        physical_height: 720,
                        scale_factor: 1.0,
                    },
                )
                .unwrap();
            let [image] = images.as_slice() else {
                panic!("one authored expression layer")
            };
            assert_eq!(actor.character().as_str(), "character.alice");
            if initial_image.is_none() {
                assert_eq!(actor.look().as_str(), "smile");
                assert_eq!(rgba_fingerprint(&image.frame.rgba), 0x6ab7_f7f8_3423_98fd);
                initial_image = Some(image.frame.rgba.as_ref().clone());
                let save = host.export_session_save_bytes().unwrap();
                let resumed = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
                    bytes.clone(),
                    &[],
                    options.clone(),
                    &save,
                    &Default::default(),
                )
                .unwrap();
                assert_eq!(resumed.session().presentation().line_stage_actors(), stage);
                assert_eq!(resumed.export_session_save_bytes().unwrap(), save);
                host = resumed;
            } else if let Some(transition) = actor.transition()
                && (1..1000).contains(&transition.progress_milli())
                && !restored_transition
            {
                assert_eq!(transition.target().as_str(), "worried");
                assert_ne!(initial_image.as_deref(), Some(image.frame.rgba.as_slice()));
                let save = host.export_session_save_bytes().unwrap();
                let resumed = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
                    bytes.clone(),
                    &[],
                    options.clone(),
                    &save,
                    &Default::default(),
                )
                .unwrap();
                assert_eq!(resumed.session().presentation().line_stage_actors(), stage);
                assert_eq!(resumed.export_session_save_bytes().unwrap(), save);
                host = resumed;
                host.push_patch_event(WindowedPatchEvent::ApplyBundle {
                    bytes: patch.take().unwrap(),
                    source: PatchEventSource::EmbeddingApi,
                });
                let outcome = host
                    .process_patch_boundary(FrameBoundary::AfterRenderSubmitted)
                    .unwrap();
                assert!(
                    matches!(
                        outcome,
                        Some(WindowedRuntimeOutcome::Applied {
                            compatibility: PatchCompatibility::CodeGenerational,
                            ..
                        })
                    ),
                    "{outcome:?}"
                );
                assert_eq!(host.session().presentation().line_stage_actors(), stage);
                let archived_save = host.export_session_save_bytes().unwrap();
                host.import_session_save_bytes(&archived_save, &Default::default())
                    .expect("the original in-flight actor save restores in the current session");
                assert_eq!(host.export_session_save_bytes().unwrap(), archived_save);
                let envelope =
                    arcweft_save::SaveEnvelope::decode_bytes(&archived_save, &Default::default())
                        .unwrap();
                let mut payload: serde_json::Value =
                    serde_json::from_slice(&envelope.payload).unwrap();
                let actor_origin =
                    &mut payload["presentation"]["line_stage"]["actors"][0]["origin"];
                let replacement_origin =
                    serde_json::to_value(host.session().active_generation().bundle_asset_context())
                        .unwrap();
                assert!(actor_origin.is_object());
                assert_ne!(*actor_origin, replacement_origin);
                *actor_origin = replacement_origin;
                let substituted = arcweft_save::SaveEnvelope::new(
                    envelope.schema_id,
                    envelope.schema_version,
                    envelope.codec_id,
                    serde_json::to_vec(&payload).unwrap(),
                )
                .encode_bytes()
                .unwrap();
                let error = host
                    .import_session_save_bytes(&substituted, &Default::default())
                    .expect_err("a retained actor requires its original executable");
                assert!(
                    matches!(
                        &error,
                        arcweft_runtime_driver::session_save::BundleSessionSaveError::Presentation {
                            message,
                        } if message == "retained Character actor has no original visual manifest"
                    ),
                    "{error:?}"
                );
                assert_eq!(host.export_session_save_bytes().unwrap(), archived_save);
                let resumed = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
                    replacement.clone(),
                    &[bytes.as_slice()],
                    options.clone(),
                    &archived_save,
                    &Default::default(),
                )
                .unwrap();
                assert_eq!(resumed.session().presentation().line_stage_actors(), stage);
                assert_eq!(resumed.export_session_save_bytes().unwrap(), archived_save);
                host = resumed;
                restored_transition = true;
            } else if actor.look().as_str() == "worried" {
                assert_ne!(initial_image.as_deref(), Some(image.frame.rgba.as_slice()));
                assert_eq!(rgba_fingerprint(&image.frame.rgba), 0xd01d_4f37_2c61_b845);
                changed_look = true;
            }
        }
        if let Some((dialogue, entry)) = step.presentation.dialogue.latest_active()
            && (entry.id().get() < 2 || changed_look)
            && let Some(target) = dialogue.advance_target()
        {
            next_input.push(BundlePresentationInput::advance_dialogue(target));
        }
        if step.presentation.choices.len() == 2 {
            assert!(
                stage.is_empty(),
                "line scope releases its actor before entering the choice"
            );
            reached_choices = true;
            break;
        }
    }
    assert!(
        changed_look,
        "scheduled Source selects the second authored Look"
    );
    assert!(
        restored_transition,
        "an in-flight timed look survives a cold save"
    );
    assert!(
        reached_choices,
        "the game resumes after its line-scoped actor is released"
    );
    finish_visual_novel_while_look_is_pending(bytes);
}

#[cfg(feature = "native-player")]
fn package_visual_novel_mini(sample: &Path, output: &Path) -> Vec<u8> {
    let result = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["bundle", "--manifest-path"])
        .arg(sample.join("arcw.toml"))
        .args(["--profile", "game.main", "--output"])
        .arg(output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::read(output).unwrap()
}

#[cfg(feature = "native-player")]
fn prepare_visual_novel_stage_asset_patch(
    sample: &Path,
    base: &Path,
    scratch: &Path,
) -> (Vec<u8>, Vec<u8>) {
    let next_sample = scratch.join("replacement");
    for relative in [
        "arcw.toml",
        "src/game.arcw",
        "src/server.arcw",
        "src/tool.arcw",
        "benches/opening.arcw",
        "tests/opening.arcw",
        "assets/alice.awchar/character.awchar.json",
        "assets/alice.awchar/layers/smile.png",
    ] {
        let target = next_sample.join(relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(sample.join(relative), target).unwrap();
    }
    // The new bank aliases the worried image to smile. Only the archived
    // bank can finish the original transition with the authored worried pixels.
    std::fs::copy(
        sample.join("assets/alice.awchar/layers/smile.png"),
        next_sample.join("assets/alice.awchar/layers/worried.png"),
    )
    .unwrap();
    let next = scratch.join("replacement.awfb");
    let replacement = package_visual_novel_mini(&next_sample, &next);
    let patch = scratch.join("stage-patch.awfb");
    let result = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["patch", "--base"])
        .arg(base)
        .arg("--next")
        .arg(next)
        .arg("--output")
        .arg(&patch)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    (replacement, std::fs::read(patch).unwrap())
}

#[cfg(feature = "native-player")]
fn finish_visual_novel_while_look_is_pending(bytes: Vec<u8>) {
    use arcweft_core::{
        presentation::{
            RuntimeLineHostCommand, RuntimeLineHostOutcome, RuntimeStageCommand,
            RuntimeStageCommandOutcome,
        },
        step::RuntimeStepMode,
    };
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::{
        clock::RuntimeClockStep,
        dialogue::BundlePresentationInput,
        session::{BundleSessionOptions, BundleStepInput},
    };

    let options = BundleSessionOptions {
        mode: RuntimeStepMode::OneOp,
        max_ops: 1,
        ..Default::default()
    };
    let mut host = WindowedRuntimeOwner::from_awfb_bytes(bytes.clone(), options.clone()).unwrap();
    let mut input = BundleStepInput::default();
    let mut pending = None;
    let mut actor = None;
    let mut cue = None;
    let mut advanced = None;
    let mut cancelled = false;
    let mut released = false;
    let mut dialogue_frontiers = Vec::new();
    for tick in 1..=512 {
        if advanced.is_some_and(|start| tick == start + 3) {
            let save = host.export_session_save_bytes().unwrap();
            host = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
                bytes.clone(),
                &[],
                options.clone(),
                &save,
                &Default::default(),
            )
            .unwrap();
            assert_eq!(host.export_session_save_bytes().unwrap(), save);
            input.line_outcomes.push(
                pending
                    .take()
                    .expect("the scheduled look is still waiting for its exact host acceptance"),
            );
        }
        let step = host
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, 16).unwrap(),
                std::mem::take(&mut input),
            )
            .unwrap();
        assert!(step.stats.executed_ops <= 1);
        assert!(
            step.diagnostics.is_empty(),
            "{tick}: {:?}",
            step.diagnostics
        );
        for command in step.line_commands {
            let outcome = match command {
                RuntimeLineHostCommand::Stage(RuntimeStageCommand::AcquireActor {
                    command,
                    actor: token,
                    ..
                }) => {
                    retain_visual_novel_stage_acquire_with_no_runtime_ops(
                        &bytes,
                        &host.export_session_save_bytes().unwrap(),
                        tick,
                        &token,
                    );
                    assert!(actor.replace(token.clone()).is_none());
                    RuntimeStageCommandOutcome::Acquired {
                        command,
                        actor: token,
                    }
                }
                RuntimeLineHostCommand::Stage(RuntimeStageCommand::SetCharacterLook {
                    command,
                    actor: borrowed,
                    cue: token,
                    ..
                }) => {
                    assert_eq!(actor.as_ref(), Some(&borrowed));
                    assert!(cue.replace(token.clone()).is_none());
                    pending = Some(RuntimeLineHostOutcome::Stage(
                        RuntimeStageCommandOutcome::Accepted {
                            command,
                            cue: token,
                        },
                    ));
                    continue;
                }
                RuntimeLineHostCommand::Stage(RuntimeStageCommand::CancelCue {
                    command,
                    cue: token,
                }) => {
                    assert_eq!(cue.as_ref(), Some(&token));
                    assert!(!cancelled && pending.is_none());
                    cancelled = true;
                    RuntimeStageCommandOutcome::Cancelled {
                        command,
                        cue: token,
                    }
                }
                RuntimeLineHostCommand::Stage(RuntimeStageCommand::ReleaseActor {
                    command,
                    actor: token,
                }) => {
                    assert_eq!(actor.take(), Some(token.clone()));
                    assert!(!released);
                    released = true;
                    RuntimeStageCommandOutcome::ReleasedActor {
                        command,
                        actor: token,
                    }
                }
                other => {
                    panic!("unexpected command while closing the original Stage line: {other:?}")
                }
            };
            input
                .line_outcomes
                .push(RuntimeLineHostOutcome::Stage(outcome));
        }
        let latest = step.presentation.dialogue.latest_active();
        let frontier = latest.map(|(dialogue, entry)| {
            (
                entry.id().get(),
                entry.stage_index().get(),
                entry.frame().stage_count(),
                dialogue.advance_target().is_some(),
                pending.is_some(),
            )
        });
        if dialogue_frontiers
            .last()
            .is_none_or(|(_, previous)| *previous != frontier)
        {
            dialogue_frontiers.push((tick, frontier));
        }
        if let Some((dialogue, entry)) = latest
            && let Some(target) = dialogue.advance_target()
            && (entry.id().get() < 2 || pending.is_some() || advanced.is_some())
        {
            if entry.id().get() == 2 && advanced.is_none() {
                advanced = Some(tick);
            }
            input
                .presentation_inputs
                .push(BundlePresentationInput::advance_dialogue(target));
        }
        if step.presentation.choices.len() == 2 {
            assert!(advanced.is_some() && cancelled && released && actor.is_none());
            return;
        }
    }
    panic!(
        "the original line did not close: pending look page advanced at {advanced:?}, pending acceptance={}, cancelled={cancelled}, released={released}, dialogue={dialogue_frontiers:?}",
        pending.is_some(),
    );
}

#[cfg(feature = "native-player")]
fn retain_visual_novel_stage_acquire_with_no_runtime_ops(
    awfb: &[u8],
    saved: &[u8],
    issuing_tick: u64,
    actor: &arcweft_core::runtime_id::RuntimeLineHandleToken,
) {
    use arcweft_core::step::RuntimeStepMode;
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::{
        clock::RuntimeClockStep, line_stage::BundleLineStagePolicy, session::BundleSessionOptions,
    };

    let mut options = BundleSessionOptions {
        mode: RuntimeStepMode::OneOp,
        max_ops: 0,
        line_stage: BundleLineStagePolicy::Retained,
        ..Default::default()
    };
    let restore = |options: BundleSessionOptions, save: &[u8]| {
        WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
            awfb.to_vec(),
            &[],
            options,
            save,
            &Default::default(),
        )
        .unwrap()
    };
    let mut host = restore(options.clone(), saved);
    for tick in issuing_tick + 1..=issuing_tick + 3 {
        let step = host
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, 16).unwrap(),
                Default::default(),
            )
            .unwrap();
        assert_eq!(step.stats.executed_ops, 0);
        assert!(
            step.diagnostics.is_empty(),
            "{tick}: {:?}",
            step.diagnostics
        );
        let [staged] = step.presentation.line_stage_actors() else {
            panic!("the retained Stage applied the issued acquire exactly once");
        };
        assert_eq!(staged.token(), actor);
        let save = host.export_session_save_bytes().unwrap();
        if tick == issuing_tick + 3 {
            options.max_ops = 1;
        }
        host = restore(options.clone(), &save);
        assert_eq!(host.export_session_save_bytes().unwrap(), save);
    }
    let resumed = host
        .step_with_clock(
            RuntimeClockStep::from_millis(issuing_tick + 4, 16).unwrap(),
            Default::default(),
        )
        .unwrap();
    assert_eq!(resumed.stats.executed_ops, 1);
    assert!(resumed.diagnostics.is_empty(), "{:?}", resumed.diagnostics);
    let [staged] = resumed.presentation.line_stage_actors() else {
        panic!("the resumed line retains the same Stage actor");
    };
    assert_eq!(staged.token(), actor);
}

#[cfg(feature = "native-player")]
#[test]
fn awfb_line_voice_selects_locale_and_waits_for_the_exact_playback_outcome() {
    use arcweft_core::{
        engine::{FlowExit, FlowFiberStatus},
        plan::EntryRuntimeId,
        step::RuntimeStepMode,
    };
    use arcweft_interaction_model::audio::{
        AudioCommand, AudioEvent, AudioPlaybackEndReason, AudioResourceId,
    };
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::{
        clock::RuntimeClockStep,
        line_voice::LineVoiceAudio,
        session::{BundleSessionOptions, BundleStepInput},
    };
    use std::collections::BTreeMap;

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("main.arcw");
    let bundle = directory.path().join("main.awfb");
    std::fs::write(
        &source,
        r#"
pub character alice { display = "Alice" }
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    alice(id=@.greeting, voice=auto)[Automatic[p]]
    alice(id=@.explicit, voice=@voice.alice.recorded)[Explicit[p]]
    alice(id=@.silent, voice=auto)[Silent[p]]
    return "recordings completed"
}
"#,
    )
    .unwrap();
    let samples = mono_voice_wav();
    for file in [
        "ja-JP/alice/main/greeting.wav",
        "alice/main/greeting.wav",
        "alice/recorded.wav",
    ] {
        let path = directory.path().join("assets/audio/voice").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &samples).unwrap();
    }
    let bytes = bundle_from_source_path(&source, &bundle);
    let decoded = arcweft_bundle::ArcweftBundle::from_product_path_slice(&bundle, &bytes).unwrap();
    let bus = &decoded.audio.as_ref().unwrap().master_bus;
    let options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        mode: RuntimeStepMode::OneOp,
        max_ops: 1,
        ..Default::default()
    };
    let mut host = WindowedRuntimeOwner::from_awfb_bytes(bytes.clone(), options.clone()).unwrap();
    let bundle_context = host.session().active_generation().bundle_asset_context();
    let mut mixer = LineVoiceAudio::default();
    let mut pending_outcomes = Vec::new();
    let mut playing = BTreeMap::new();
    let mut selections = Vec::new();
    let mut stopped = 0;
    let mut restored = 0;
    for tick in 1..=256 {
        let step = host
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, 16).unwrap(),
                BundleStepInput {
                    line_outcomes: std::mem::take(&mut pending_outcomes),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(step.stats.executed_ops <= 1);
        assert!(step.diagnostics.is_empty(), "{:?}", step.diagnostics);
        let mut line_commands = step.line_commands;
        if !line_commands.is_empty() {
            let save = host.export_session_save_bytes().unwrap();
            let mut resumed =
                WindowedRuntimeOwner::from_awfb_bytes(bytes.clone(), options.clone()).unwrap();
            resumed
                .import_session_save_bytes(&save, &Default::default())
                .unwrap();
            assert_eq!(resumed.export_session_save_bytes().unwrap(), save);
            let recovery_commands = resumed.session().pending_voice_commands();
            assert_eq!(recovery_commands, line_commands);
            if restored == 0 {
                let decode = arcweft_save::SaveDecodeOptions::default();
                let schema = arcweft_save::SaveSchemaId::new(
                    arcweft_runtime_driver::session_save::BUNDLE_SESSION_SAVE_SCHEMA_ID,
                );
                let version =
                    arcweft_runtime_driver::session_save::BUNDLE_SESSION_SAVE_SCHEMA_VERSION;
                let mut payload = arcweft_save::decode_strict_typed_json_save::<serde_json::Value>(
                    &save, &schema, version, &decode,
                )
                .unwrap();
                assert_eq!(
                    replace_saved_voice_bundle(&mut payload["executor"]["state"]["dialogues"]),
                    2
                );
                let forged =
                    arcweft_save::encode_typed_json_save(&payload, schema, version).unwrap();
                let error = resumed
                    .import_session_save_bytes(&forged, &decode)
                    .unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("original executable audio catalog"),
                    "{error:?}"
                );
                assert_eq!(resumed.export_session_save_bytes().unwrap(), save);
            }
            line_commands = recovery_commands;
            host = resumed;
            restored += 1;
        }
        let mut envelopes = step.audio_commands;
        mixer.prepare(
            line_commands,
            |expected| {
                assert_eq!(expected, bundle_context);
                Some(bus.clone())
            },
            &mut envelopes,
            &mut pending_outcomes,
        );
        for envelope in envelopes {
            assert!(envelope.dispatch.line.is_some());
            assert_eq!(
                mixer.output_context(envelope.dispatch),
                Some(bundle_context)
            );
            let event = match envelope.command {
                AudioCommand::Play {
                    voice, resource, ..
                } => {
                    assert_eq!(
                        decoded.audio_asset_bytes(resource.as_str()).unwrap(),
                        Some(samples.as_slice())
                    );
                    assert!(playing.insert(voice.clone(), envelope.dispatch).is_none());
                    selections.push(resource.as_str().to_owned());
                    let wrong = AudioEvent::PlaybackStarted {
                        playback: envelope.dispatch,
                        voice: voice.clone(),
                        resource: AudioResourceId::new("asset.voice.forged").unwrap(),
                    };
                    mixer.observe(&[wrong], &mut pending_outcomes);
                    assert!(pending_outcomes.is_empty());
                    AudioEvent::PlaybackStarted {
                        playback: envelope.dispatch,
                        voice,
                        resource,
                    }
                }
                AudioCommand::Stop { voice, .. } => {
                    stopped += 1;
                    AudioEvent::PlaybackEnded {
                        playback: playing.remove(&voice).unwrap(),
                        voice,
                        reason: AudioPlaybackEndReason::Stopped,
                    }
                }
                other => panic!("unexpected audio command {other:?}"),
            };
            mixer.observe(std::slice::from_ref(&event), &mut pending_outcomes);
            assert_eq!(pending_outcomes.len(), 1);
            mixer.observe(&[event], &mut pending_outcomes);
            assert_eq!(
                pending_outcomes.len(),
                1,
                "duplicate physical event must not complete twice"
            );
        }
        if let Some((dialogue, _)) = step.presentation.dialogue.waiting_entries().next() {
            host.session_mut()
                .queue_dialogue_advance(dialogue.advance_target().unwrap());
        }
        match step.fiber_status {
            FlowFiberStatus::Done(exit) => {
                assert_eq!(exit, FlowExit::Return("recordings completed".into()));
                assert_eq!(
                    selections,
                    [
                        "asset.voice.ja_jp.alice.main.greeting",
                        "asset.voice.alice.recorded"
                    ]
                );
                assert_eq!(stopped, 2);
                assert_eq!(restored, 4);
                assert!(playing.is_empty() && pending_outcomes.is_empty());
                return;
            }
            FlowFiberStatus::Failed(error) => panic!("{error}"),
            _ => {}
        }
    }
    panic!("dialogue voice never reached its final continuation");
}

#[cfg(feature = "native-player")]
fn replace_saved_voice_bundle(value: &mut serde_json::Value) -> usize {
    match value {
        serde_json::Value::Object(fields) => {
            if let Some(ticket) = fields.get_mut("ticket") {
                let artifact = ticket["bundle"]["artifact"].as_array_mut().unwrap();
                let first = artifact[0].as_u64().unwrap();
                artifact[0] = serde_json::Value::from(first ^ 1);
                return 1;
            }
            fields.values_mut().map(replace_saved_voice_bundle).sum()
        }
        serde_json::Value::Array(values) => values.iter_mut().map(replace_saved_voice_bundle).sum(),
        _ => 0,
    }
}

fn mono_voice_wav() -> Vec<u8> {
    let mut bytes = b"RIFF\xc4\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00".to_vec();
    bytes.extend_from_slice(&8_000_u32.to_le_bytes());
    bytes.extend_from_slice(&16_000_u32.to_le_bytes());
    bytes.extend_from_slice(b"\x02\x00\x10\x00data");
    bytes.extend_from_slice(&160_u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 160]);
    bytes
}

fn run_headless_asset_steps(
    source: &Path,
    executor: &str,
    steps: &str,
    options: &[&str],
) -> serde_json::Value {
    let mut arguments = vec![
        "--executor",
        executor,
        "--json",
        "--steps",
        steps,
        "--mode",
        "drain",
        "--max-ops",
        "64",
    ];
    arguments.extend_from_slice(options);
    let output = run_headless_entry(source, "entry.main", &arguments);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn timeout_wrappers_share_one_asset_request_and_keep_its_nested_domain_error() {
    let directory = tempfile::tempdir().unwrap();
    let (source, _) = write_asset_checkpoint_source(
        directory.path(),
        r#"
entry cli @entry.main { goto @flow.main }
fn image_for(background: Ref<Asset>) -> Need<Result<ImageHandle, AssetError>> effects { asset.read } {
    asset.image(background)
}
flow main() -> String effects { asset.read } {
    let background = @asset:.bg.room
    let brief = timeout(image_for(background), 0s)
    let long = timeout(image_for(background), 5s)
    let first = await brief
    let second = await long
    let already_ready = await timeout(image_for(background), 0s)
    return match (first, second, already_ready) {
        (.Err(_), .Ok(.Err(_)), .Ok(.Err(_))) => "joined asset domain error"
        _ => "unexpected timeout or asset result"
    }
}
"#,
    );
    for tier in ["bytecode-vm", "aot"] {
        let run = run_headless_asset_steps(&source, tier, "20", &[]);
        assert_eq!(
            run["final_status"], "done Return(\"joined asset domain error\")",
            "{tier}"
        );
        assert_eq!(
            run["native_io"]["scheduler"]["dispatched_by_class"]["asset_decode"],
            1
        );
        assert_eq!(run["native_io"]["completed_tasks"], 1);
        assert_eq!(run["native_io"]["failed_tasks"], 0);
    }
    let save = directory.path().join("pending-joined-timeouts.awfs");
    let save = save.to_str().unwrap();
    let stopped =
        run_headless_asset_steps(&source, "bytecode-vm", "1", &["--session-save-out", save]);
    assert_eq!(stopped["native_io"]["scheduler"]["in_flight"], 1);
    assert_eq!(stopped["native_io"]["completed_tasks"], 0);
    assert!(
        stopped["final_status"]
            .as_str()
            .unwrap()
            .starts_with("need_waiting")
    );
    let resumed = run_headless_asset_steps(&source, "aot", "20", &["--session-load", save]);
    assert_eq!(resumed["steps"][0]["index"], 1);
    assert_eq!(
        resumed["steps"][0]["task_requests"],
        stopped["steps"][0]["task_requests"]
    );
    assert_eq!(
        resumed["native_io"]["scheduler"]["dispatched_by_class"]["asset_decode"],
        1
    );
    assert_eq!(
        resumed["final_status"],
        "done Return(\"joined asset domain error\")"
    );
    let bundle = directory.path().join("joined-timeouts.awfb");
    let cmd = || Command::new(env!("CARGO_BIN_EXE_arcw"));
    let packaged = cmd()
        .arg("bundle")
        .arg(source)
        .arg("--output")
        .arg(&bundle)
        .output()
        .unwrap();
    assert!(packaged.status.success(), "{packaged:?}");
    let run = cmd()
        .arg("run-bundle")
        .arg(bundle)
        .args([
            "--entry",
            "entry.main",
            "--steps",
            "20",
            "--max-ops",
            "64",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let run: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(run["final_status"], "done return joined asset domain error");
    assert_eq!(
        run["native_io"]["scheduler"]["dispatched_by_class"]["asset_decode"],
        1
    );
    assert_eq!(run["native_io"]["completed_tasks"], 1);
    assert_eq!(run["native_io"]["failed_tasks"], 0);
}

fn asset_checkpoint_source(directory: &Path) -> (PathBuf, PathBuf) {
    write_asset_checkpoint_source(
        directory,
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { asset.read } {
    let background = @asset:.bg.room
    return match (await asset.image(background)) {
        .Ok(_) => "asset_ready"
        .Err(_) => "asset_error"
    }
}
"#,
    )
}

#[cfg(all(feature = "native-player", feature = "native-capture"))]
#[test]
fn native_retained_image_uses_its_original_bundle_after_patch_and_cold_restore() {
    use arcweft_bundle::container::{BundleView, ReadBudget};
    use arcweft_bundle::patch::{BundlePatchArtifact, PatchCompatibility, encode_patch_bundle};
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_player_native::windowed_patch::{
        FrameBoundary, PatchEventSource, WindowedPatchEvent,
    };
    use arcweft_player_native::{WindowedRuntimeOutcome, WindowedRuntimeOwner};
    use arcweft_render_wgpu::geometry::RenderViewport;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{
        BundleEntryStart, BundleSessionOptions, BundleStepInput,
    };
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    let directory = tempfile::tempdir().unwrap();
    let original = bundle_retained_image(directory.path(), "original", RED);
    let replacement = bundle_retained_image(directory.path(), "replacement", BLUE);
    let patch = BundlePatchArtifact::from_views(
        &BundleView::parse(&original, ReadBudget::default()).unwrap(),
        &BundleView::parse(&replacement, ReadBudget::default()).unwrap(),
    )
    .unwrap();
    let options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        ..BundleSessionOptions::default()
    };
    let mut live =
        WindowedRuntimeOwner::from_awfb_bytes(original.clone(), options.clone()).unwrap();
    let viewport = RenderViewport {
        logical_width: 128.0,
        logical_height: 72.0,
        physical_width: 128,
        physical_height: 72,
        scale_factor: 1.0,
    };
    let assert_image = |player: &WindowedRuntimeOwner, rgba: [u8; 4]| {
        let presentation = player.session().presentation();
        let rendered = player
            .images()
            .unwrap()
            .render_images(
                &presentation.images,
                presentation.line_stage_actors(),
                0,
                viewport,
            )
            .unwrap();
        assert_eq!(rendered.len(), 1);
        assert_eq!(rendered[0].frame.rgba.as_ref(), &rgba);
    };
    let step = |player: &mut WindowedRuntimeOwner, tick, elapsed_ms| {
        player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, elapsed_ms).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap()
    };
    let initial = step(&mut live, 1, 16);
    assert!(matches!(
        initial.fiber_status,
        FlowFiberStatus::DurationWaiting(_)
    ));
    let original_generation = live.session().presentation_generation().id;
    assert_image(&live, RED);

    live.push_patch_event(WindowedPatchEvent::ApplyBundle {
        bytes: encode_patch_bundle(&patch).unwrap(),
        source: PatchEventSource::EmbeddingApi,
    });
    let [applied]: [WindowedRuntimeOutcome; 1] = live
        .drain_patch_boundary(FrameBoundary::AfterRenderSubmitted)
        .unwrap()
        .try_into()
        .expect("one patch outcome");
    let replacement_generation = live.session().active_generation().id;
    assert!(matches!(
        applied,
        WindowedRuntimeOutcome::Applied { generation, compatibility: PatchCompatibility::CodeGenerational, .. }
            if generation == replacement_generation
    ));
    assert_ne!(replacement_generation, original_generation);
    assert_eq!(
        live.session().presentation_generation().id,
        original_generation
    );
    assert_image(&live, RED);

    let saved = live.session().export_session_save_bytes().unwrap();
    let mut restored = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
        replacement,
        &[&original],
        options,
        &saved,
        &arcweft_save::SaveDecodeOptions::default(),
    )
    .unwrap();
    assert_eq!(
        restored.session().presentation_generation().id,
        original_generation
    );
    assert_image(&restored, RED);
    assert_eq!(
        step(&mut restored, 2, 8_000).fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("original".to_owned()))
    );

    restored
        .session_mut()
        .start_foreground_entry_on_current_generation(BundleEntryStart::session_default())
        .unwrap();
    let started = step(&mut restored, 3, 16);
    assert!(matches!(
        started.fiber_status,
        FlowFiberStatus::DurationWaiting(_)
    ));
    assert_eq!(
        restored.session().presentation_generation().id,
        replacement_generation
    );
    assert_image(&restored, BLUE);
    assert_eq!(
        step(&mut restored, 4, 8_000).fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("replacement".to_owned()))
    );
}

#[cfg(all(feature = "native-player", feature = "native-capture"))]
fn bundle_retained_image(directory: &Path, outcome: &str, rgba: [u8; 4]) -> Vec<u8> {
    let project = directory.join(outcome);
    let (source, asset) = write_asset_checkpoint_source(
        &project,
        &format!(
            r#"
entry cli @entry.main {{ goto @flow.main }}
fn outcome() -> String {{ "{outcome}" }}
flow main() -> String {{
    let picture = image(asset = @asset:.bg.room, id = "image.retained",
                        x = 0px, y = 0px, width = 128px, height = 72px,
                        fit = "stretch", visible = true, opacity = 1.0)
    wait(8s)
    return outcome()
}}
"#,
        ),
    );
    std::fs::write(asset, single_pixel_png(rgba)).unwrap();
    let bundle = directory.join(format!("{outcome}.awfb"));
    bundle_from_source_path(&source, &bundle)
}

#[cfg(feature = "native-player")]
#[test]
fn native_restores_an_issued_asset_need_with_a_fresh_worker_and_the_same_dispatch() {
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::value::{RuntimePayload, RuntimeValue};
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{BundleSessionOptions, BundleStepInput};

    let directory = tempfile::tempdir().unwrap();
    let (source, asset) = write_asset_checkpoint_source(
        directory.path(),
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let picture = await asset.image(@asset.bg.room)
    wait(5s)
    return match picture { .Ok(_) => "restored", .Err(_) => "asset-error" }
}
"#,
    );
    std::fs::write(asset, single_pixel_png([255, 0, 0, 255])).unwrap();
    let bytes = bundle_from_source_path(&source, &directory.path().join("original.awfb"));
    let options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        ..BundleSessionOptions::default()
    };
    let step = |player: &mut WindowedRuntimeOwner, tick, millis| {
        player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, millis).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap()
    };
    let decode = arcweft_save::SaveDecodeOptions::default();
    for complete_original in [false, true] {
        let mut warm =
            WindowedRuntimeOwner::from_awfb_bytes(bytes.clone(), options.clone()).unwrap();
        let original = step(&mut warm, 1, 16);
        assert_eq!(original.requested_tasks.len(), 1);
        let saved = warm.export_session_save_bytes().unwrap();

        if complete_original {
            let mut damaged = saved.clone();
            *damaged.last_mut().unwrap() ^= 1;
            assert!(warm.import_session_save_bytes(&damaged, &decode).is_err());
            assert!(warm.export_session_save_bytes().unwrap() == saved);
            let dispatch = &original.requested_tasks[0];
            let records = warm.session().runtime_tasks(Default::default());
            let generation = warm.session().task_generation(dispatch.sequence);
            assert_eq!(generation, Some(dispatch.task.spec().generation));
            let rejected = warm
                .step_with_clock(
                    RuntimeClockStep::from_millis(2, 16).unwrap(),
                    BundleStepInput {
                        task_events: vec![
                            dispatch
                                .clone()
                                .ready(RuntimePayload::from(RuntimeValue::Unit))
                                .into(),
                        ],
                        ..BundleStepInput::default()
                    },
                )
                .unwrap();
            assert!(rejected.diagnostics.iter().any(|diagnostic| {
                diagnostic.contains("publication is outside its admitted contract")
            }));
            assert!(matches!(
                rejected.fiber_status,
                FlowFiberStatus::NeedWaiting(_)
            ));
            assert_eq!(warm.session().runtime_tasks(Default::default()), records);
            assert_eq!(
                warm.session().task_generation(dispatch.sequence),
                generation
            );
            assert_eq!(warm.pump_main_thread().unwrap(), 1);
            assert!(matches!(
                step(&mut warm, 3, 16).fiber_status,
                FlowFiberStatus::DurationWaiting(_)
            ));
            assert_eq!(warm.session().task_generation(dispatch.sequence), None);
        }

        warm.import_session_save_bytes(&saved, &decode).unwrap();
        let mut cold = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
            bytes.clone(),
            &[],
            options.clone(),
            &saved,
            &decode,
        )
        .unwrap();
        for player in [&mut warm, &mut cold] {
            assert!(player.export_session_save_bytes().unwrap() == saved);
            // Old adapter ingress takes place before the newly restored attempt.
            assert_eq!(player.pump_main_thread().unwrap(), 0);
            let restored = step(player, 2, 16);
            assert_eq!(restored.requested_tasks, original.requested_tasks);
            assert_eq!(player.pump_main_thread().unwrap(), 1);
            assert!(matches!(
                step(player, 3, 16).fiber_status,
                FlowFiberStatus::DurationWaiting(_)
            ));
            assert_eq!(
                step(player, 4, 5000).fiber_status,
                FlowFiberStatus::Done(FlowExit::Return("restored".to_owned())),
            );
        }
    }
}

#[cfg(feature = "native-player")]
#[test]
fn native_program_cancellation_abandons_its_dialogue_before_releasing_the_child() {
    use arcweft_core::effect::LineEffectRequest;
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::task::RuntimeTaskCancelTarget;
    use arcweft_interaction_model::input::InputActionId;
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{
        BundleSessionOptions, BundleStepInput, DialogueInputActionQueueOutcome,
    };
    use arcweft_runtime_driver::task::{RuntimeTaskListOptions, RuntimeTaskStatus};
    use arcweft_view::DialogueAdvanceTarget;

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("main.arcw");
    std::fs::write(
        &source,
        r#"
pub character alice { display = "Alice" }
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let child = thread {
        defer on cancelled { log.info("child-cleanup") }
        alice["child-owned dialogue"] with {
            defer on cancelled { log.info("line-cleanup") }
            defer on completed { log.info("wrong-outcome") }
        }
        log.info("after-dialogue")
        return "child"
    }
    wait(5s)
    return "main"
}
"#,
    )
    .unwrap();
    let bytes = bundle_from_source_path(&source, &directory.path().join("main.awfb"));
    let options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        ..BundleSessionOptions::default()
    };
    let mut player = WindowedRuntimeOwner::from_awfb_bytes(bytes.clone(), options.clone()).unwrap();
    let step = |player: &mut WindowedRuntimeOwner, tick, millis| {
        player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, millis).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap()
    };
    let mut next_tick = 1;
    let mut tasks = Vec::new();
    let observed = loop {
        assert!(next_tick < 24, "the actual child displays its dialogue");
        let result = step(&mut player, next_tick, 16);
        next_tick += 1;
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        tasks.extend(result.requested_tasks);
        let target = result.presentation.dialogue.iter().find_map(|dialogue| {
            let entry = dialogue.active_entry()?;
            Some(DialogueAdvanceTarget::new(
                dialogue.id(),
                entry.id(),
                entry.instance(),
                entry.stage_index(),
                dialogue.revision(),
            ))
        });
        if let Some(target) = target {
            break target;
        }
    };
    let [dispatch] = tasks.as_slice() else {
        panic!("one original Program task")
    };
    assert_eq!(
        player
            .session_mut()
            .cancel_runtime_tasks(&RuntimeTaskCancelTarget::Task(dispatch.task.task_id()),)
            .cancelled,
        1
    );
    let mut logs = Vec::new();
    let mut trace = Vec::new();
    let mut complete = false;
    for tick in next_tick..next_tick + 12 {
        let result = step(&mut player, tick, 1000);
        assert!(
            !matches!(result.fiber_status, FlowFiberStatus::Failed(_)),
            "{:?}",
            result.diagnostics
        );
        trace.push(format!(
            "{tick}: {} {:?}",
            result.status_label, result.diagnostics
        ));
        logs.extend(
            result
                .line_effects
                .into_iter()
                .filter_map(|effect| match effect {
                    LineEffectRequest::Log(log) => Some(log.message),
                    _ => None,
                }),
        );
        if result.finished {
            assert_eq!(
                result.fiber_status,
                FlowFiberStatus::Done(FlowExit::Return("main".to_owned()))
            );
            assert!(
                result
                    .presentation
                    .dialogue
                    .iter()
                    .all(|dialogue| dialogue.active_entry().is_none())
            );
            complete = true;
            break;
        }
    }
    assert!(complete, "{trace:?}; effects: {logs:?}");
    assert_eq!(logs, ["line-cleanup", "child-cleanup"]);
    let status = player
        .session()
        .runtime_tasks(RuntimeTaskListOptions {
            include_completed: true,
        })
        .into_iter()
        .find(|record| record.dispatch == dispatch.identity())
        .unwrap()
        .status;
    assert_eq!(status, RuntimeTaskStatus::Cancelled);
    assert!(matches!(
        player
            .session_mut()
            .queue_dialogue_input_action(observed, InputActionId::new("SkipLine").unwrap())
            .unwrap(),
        DialogueInputActionQueueOutcome::Rejected(_),
    ));
    let saved = player.export_session_save_bytes().unwrap();
    let restored = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
        bytes,
        &[],
        options,
        &saved,
        &arcweft_save::SaveDecodeOptions::default(),
    )
    .unwrap();
    assert!(restored.export_session_save_bytes().unwrap() == saved);
}

#[cfg(feature = "native-player")]
#[test]
fn native_program_task_cancellation_unwinds_the_actual_child() {
    use arcweft_core::effect::LineEffectRequest;
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::task::{
        ProgramTaskTerminal, RuntimeTaskCancelTarget, TaskEvent, TaskEventKind, TaskExecutionKind,
        TaskPublicationRevision,
    };
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{BundleSessionOptions, BundleStepInput};
    use arcweft_runtime_driver::task::{RuntimeTaskListOptions, RuntimeTaskStatus};

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("main.arcw");
    std::fs::write(
        &source,
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let child = thread {
        defer { log.info("cleanup") }
        wait(10s)
        log.info("body-after-cancel")
        return "child"
    }
    wait(5s)
    return "main"
}
"#,
    )
    .unwrap();
    let bytes = bundle_from_source_path(&source, &directory.path().join("main.awfb"));
    let mut player = WindowedRuntimeOwner::from_awfb_bytes(
        bytes,
        BundleSessionOptions {
            entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
            ..BundleSessionOptions::default()
        },
    )
    .unwrap();
    let step = |player: &mut WindowedRuntimeOwner, tick, millis| {
        player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, millis).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap()
    };
    let issued = step(&mut player, 1, 16);
    let [dispatch] = issued.requested_tasks.as_slice() else {
        panic!("one authored Thread")
    };
    assert_eq!(
        dispatch.task.spec().request.kind(),
        TaskExecutionKind::Program
    );
    let id = dispatch.task.task_id();
    let pin = player.session().task_generation(dispatch.sequence).unwrap();
    let pending = player
        .session()
        .runtime_tasks(RuntimeTaskListOptions::default());
    let forged = TaskEvent::from_dispatch(
        dispatch.identity(),
        TaskPublicationRevision::FIRST,
        TaskEventKind::ProgramTerminal(ProgramTaskTerminal::Cancelled),
    );
    let rejected = player
        .step_with_clock(
            RuntimeClockStep::from_millis(2, 16).unwrap(),
            BundleStepInput {
                task_events: vec![forged.into()],
                ..BundleStepInput::default()
            },
        )
        .unwrap();
    assert!(matches!(
        rejected.fiber_status,
        FlowFiberStatus::DurationWaiting(_)
    ));
    assert!(
        rejected
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("task publication batch was rejected")),
        "{:?}",
        rejected.diagnostics
    );
    assert_eq!(
        player
            .session()
            .runtime_tasks(RuntimeTaskListOptions::default()),
        pending
    );
    assert_eq!(
        player.session().task_generation(dispatch.sequence),
        Some(pin)
    );
    let target = RuntimeTaskCancelTarget::Task(id);
    assert_eq!(
        player.session_mut().cancel_runtime_tasks(&target).cancelled,
        1
    );
    assert_eq!(
        player.session_mut().cancel_runtime_tasks(&target).cancelled,
        0
    );

    let mut messages = Vec::new();
    let mut finished = false;
    for tick in 3..=11 {
        let result = step(&mut player, tick, 1000);
        assert!(
            !matches!(result.fiber_status, FlowFiberStatus::Failed(_)),
            "{:?}",
            result.diagnostics
        );
        messages.extend(result.line_effects.into_iter().filter_map(|effect| {
            if let LineEffectRequest::Log(log) = effect {
                Some(log.message)
            } else {
                None
            }
        }));
        if result.finished {
            assert_eq!(
                result.fiber_status,
                FlowFiberStatus::Done(FlowExit::Return("main".to_owned()))
            );
            finished = true;
            break;
        }
    }
    assert!(finished);
    assert_eq!(messages, ["cleanup"]);
    let records = player.session().runtime_tasks(RuntimeTaskListOptions {
        include_completed: true,
    });
    let task = records
        .iter()
        .find(|row| row.dispatch == dispatch.identity())
        .unwrap();
    assert_eq!(task.status, RuntimeTaskStatus::Cancelled);
    assert_eq!(task.cursor.unwrap().sequence.0, 1);
    assert_eq!(player.session().task_generation(dispatch.sequence), None);
}

#[cfg(feature = "native-player")]
#[test]
fn native_cancellation_preserves_independent_bundle_asset_completion() {
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::task::{HostTaskRequest, RuntimeTaskCancelTarget};
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{BundleSessionOptions, BundleStepInput};
    use arcweft_runtime_driver::task::{RuntimeTaskListOptions, RuntimeTaskStatus};
    use std::collections::BTreeMap;

    let directory = tempfile::tempdir().unwrap();
    let (source, asset) = write_asset_checkpoint_source(
        directory.path(),
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { asset.read, control.spawn } {
    let red = thread {
        let loaded = await asset.image(@asset.bg.red)
        return match loaded { .Ok(_) => "red", .Err(_) => "red-error" }
    }
    let blue = thread {
        let loaded = await asset.image(@asset.bg.blue)
        return match loaded { .Ok(_) => "blue", .Err(_) => "blue-error" }
    }
    let independent = await blue
    let settled = await red
    return independent
}
"#,
    );
    std::fs::write(
        asset.with_file_name("red.png"),
        single_pixel_png([255, 0, 0, 255]),
    )
    .unwrap();
    std::fs::write(
        asset.with_file_name("blue.png"),
        single_pixel_png([0, 0, 255, 255]),
    )
    .unwrap();
    let bundle = bundle_from_source_path(&source, &directory.path().join("assets.awfb"));
    let options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        ..BundleSessionOptions::default()
    };

    for drain_before_cancel in [false, true] {
        let mut player =
            WindowedRuntimeOwner::from_awfb_bytes(bundle.clone(), options.clone()).unwrap();
        let mut tasks = BTreeMap::new();
        let mut tick = 1;
        while tick < 30 && tasks.len() < 2 {
            let step = player
                .step_with_clock(
                    RuntimeClockStep::from_millis(tick, 16).unwrap(),
                    BundleStepInput::default(),
                )
                .unwrap();
            for dispatch in step.requested_tasks {
                if let Some(HostTaskRequest::AssetLoad(load)) =
                    dispatch.task.spec().request.as_host()
                {
                    assert!(
                        tasks
                            .insert(load.id.as_str().to_owned(), dispatch.task.task_id())
                            .is_none()
                    );
                }
            }
            tick += 1;
        }
        assert_eq!(tasks.len(), 2);
        if drain_before_cancel {
            assert_eq!(player.pump_main_thread().unwrap(), 2);
        }
        let selected = tasks["asset.bg.red"];
        let independent = tasks["asset.bg.blue"];
        let target = RuntimeTaskCancelTarget::Task(selected);
        assert_eq!(
            player.session_mut().cancel_runtime_tasks(&target).cancelled,
            1
        );
        assert_eq!(
            player.session_mut().cancel_runtime_tasks(&target).cancelled,
            0
        );
        if !drain_before_cancel {
            assert_eq!(player.pump_main_thread().unwrap(), 1);
        }
        let step = player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, 16).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap();
        assert!(
            !step
                .diagnostics
                .iter()
                .any(|message| message.contains("publication batch was rejected"))
        );
        let records = player.session().runtime_tasks(RuntimeTaskListOptions {
            include_completed: true,
        });
        for (task_id, status) in [
            (selected, RuntimeTaskStatus::Cancelled),
            (independent, RuntimeTaskStatus::Completed),
        ] {
            let record = records
                .iter()
                .find(|record| record.dispatch.correlation.task_id == task_id)
                .unwrap();
            assert_eq!(record.status, status, "{:?}", step.diagnostics);
            assert_eq!(record.cursor.unwrap().sequence.0, 1);
        }
    }
}

#[cfg(feature = "native-player")]
#[test]
fn native_compatible_patch_keeps_asset_origin_without_the_original_executor() {
    use arcweft_bundle::container::{BundleView, ReadBudget};
    use arcweft_bundle::patch::{BundlePatchArtifact, PatchCompatibility, encode_patch_bundle};
    use arcweft_bundle::{BundleArtifact, BundleFormat};
    use arcweft_core::awbc::schema::AwbcConstant;
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_player_native::windowed_patch::{
        FrameBoundary, PatchEventSource, WindowedPatchEvent,
    };
    use arcweft_player_native::{WindowedRuntimeOutcome, WindowedRuntimeOwner};
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{BundleSession, BundleSessionOptions, BundleStepInput};
    use arcweft_runtime_driver::session_save::BundleSessionSaveError;
    use arcweft_runtime_host::BundleAssetAdapter;
    use std::sync::Arc;

    let directory = tempfile::tempdir().unwrap();
    let (source, asset) = write_asset_checkpoint_source(
        directory.path(),
        r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let receipt = await asset.image(@asset:.bg.room)
    wait(8s)
    return match receipt {
        .Ok(_) => "original"
        .Err(_) => "asset_error"
    }
}
"#,
    );
    let original_png = single_pixel_png([255, 0, 0, 255]);
    std::fs::write(asset, &original_png).unwrap();
    let original_bytes = bundle_from_source_path(&source, &directory.path().join("original.awfb"));
    let options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        ..BundleSessionOptions::default()
    };
    let original =
        BundleArtifact::from_awfb(&original_bytes, &options.engine_resource_types).unwrap();
    let mut owner =
        WindowedRuntimeOwner::from_awfb_bytes(original_bytes.clone(), options.clone()).unwrap();
    let original_generation = owner.session().active_generation().id;
    let mut replacement = original.bundle().clone();
    let [image] = replacement.virtual_files.as_mut_slice() else {
        panic!("exactly one image resource")
    };
    image.bytes = single_pixel_png([0, 0, 255, 255]);
    // Change only the canonical executable's data digest and preserve every
    // frame layout, so the real replacement takes the CodeCompatible branch.
    Arc::make_mut(&mut replacement.product_awbc.program)
        .constants
        .push(AwbcConstant::DurationNanos(123_456));
    let replacement_bytes = replacement.to_format_bytes(BundleFormat::Awfb).unwrap();
    let replacement =
        BundleArtifact::from_awfb(&replacement_bytes, &options.engine_resource_types).unwrap();
    let patch = BundlePatchArtifact::from_views(
        &BundleView::parse(&original_bytes, ReadBudget::default()).unwrap(),
        &BundleView::parse(&replacement_bytes, ReadBudget::default()).unwrap(),
    )
    .unwrap();
    let tick = (1..=8)
        .find(|tick| {
            owner.pump_main_thread().unwrap();
            let report = owner
                .step_with_clock(
                    RuntimeClockStep::from_millis(*tick, 16).unwrap(),
                    BundleStepInput::default(),
                )
                .unwrap();
            assert!(!report.finished, "{:?}", report.diagnostics);
            matches!(report.fiber_status, FlowFiberStatus::DurationWaiting(_))
        })
        .expect("real native asset delivery reaches the authored wait");
    owner.push_patch_event(WindowedPatchEvent::ApplyBundle {
        bytes: encode_patch_bundle(&patch).unwrap(),
        source: PatchEventSource::EmbeddingApi,
    });
    let outcomes = owner
        .drain_patch_boundary(FrameBoundary::AfterRenderSubmitted)
        .unwrap();
    let [
        WindowedRuntimeOutcome::Applied {
            generation,
            compatibility: PatchCompatibility::CodeCompatible,
            ..
        },
    ] = outcomes.as_slice()
    else {
        panic!("the AWFB patch must rebind the original Flow: {outcomes:?}");
    };
    assert_eq!(
        owner.session().current_fiber_generation(),
        Some(*generation)
    );
    assert!(!owner.session().has_runtime_image(original_generation));
    let saved = owner.session().export_session_save_bytes().unwrap();
    let decode = arcweft_save::SaveDecodeOptions::default();
    let restored_native = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
        replacement_bytes,
        &[&original_bytes],
        options.clone(),
        &saved,
        &decode,
    )
    .unwrap();
    assert!(
        !restored_native
            .session()
            .has_runtime_image(original_generation)
    );
    assert_eq!(
        restored_native
            .session()
            .export_session_save_bytes()
            .unwrap(),
        saved
    );
    assert!(matches!(
        BundleSession::prepare_session_save_artifacts(&replacement, &[], &saved, &decode),
        Err(BundleSessionSaveError::MissingGenerationArtifact { generation, artifact })
            if generation == original_generation && artifact == original.artifact_identity()
    ));
    let envelope = arcweft_save::SaveEnvelope::decode_bytes(&saved, &decode).unwrap();
    let mut payload: serde_json::Value = serde_json::from_slice(&envelope.payload).unwrap();
    assert_eq!(
        payload["generation"]["retired_artifacts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    payload["generation"]["retired_artifacts"] = serde_json::json!([]);
    let omitted = arcweft_save::SaveEnvelope::new(
        envelope.schema_id,
        envelope.schema_version,
        envelope.codec_id,
        serde_json::to_vec(&payload).unwrap(),
    )
    .encode_bytes()
    .unwrap();
    assert!(matches!(
        BundleSession::from_session_save_artifacts_with_value_validator(
            &replacement,
            &[&original],
            options.clone(),
            &omitted,
            &decode,
            |_| panic!("the omitted origin must fail before host validation"),
        ),
        Err(BundleSessionSaveError::RuntimeValueValidation { .. })
    ));
    let prepared =
        BundleSession::prepare_session_save_artifacts(&replacement, &[&original], &saved, &decode)
            .unwrap();
    let adapter = BundleAssetAdapter::new();
    for (id, artifact) in prepared.artifacts() {
        adapter
            .bind_generation(
                artifact
                    .artifact_identity()
                    .bundle_asset_context(id)
                    .unwrap(),
                artifact.clone(),
            )
            .unwrap();
    }
    let resolver = adapter.resolver();
    let mut validated_image = false;
    let mut cold = prepared
        .restore_with_value_validator(options, |value| {
            use arcweft_core::value::{
                RuntimeBundleAssetContext, RuntimeBundleAssetOpaqueRole, RuntimeImageHandleValue,
            };
            resolver
                .validate_owned_value(value)
                .map_err(|error| error.to_string())?;
            if let Some((RuntimeBundleAssetOpaqueRole::ImageHandle, context)) =
                RuntimeBundleAssetContext::from_retained_value(value)
                    .map_err(|error| error.to_string())?
            {
                assert_eq!(context.generation(), original_generation);
                let image = RuntimeImageHandleValue::try_from_runtime_value(value).unwrap();
                assert_eq!(
                    &*resolver.resolve_image_handle(&image).unwrap(),
                    original_png.as_slice()
                );
                validated_image = true;
            }
            Ok(())
        })
        .unwrap();
    assert!(validated_image);
    assert!(!cold.has_runtime_image(original_generation));
    assert_eq!(cold.export_session_save_bytes().unwrap(), saved);
    let resumed = cold.step_with_clock(
        RuntimeClockStep::from_millis(tick + 1, 8_000).unwrap(),
        BundleStepInput::default(),
    );
    assert_eq!(
        resumed.fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("original".to_owned()))
    );
}

#[cfg(feature = "native-player")]
#[test]
fn program_child_direct_host_call_uses_its_manifest_and_restores_its_receipt() {
    use arcweft_adapter_context::standard;
    use arcweft_bundle::{ArcweftBundle, BundleFormat};
    use arcweft_core::awbc::{product_step::AwbcProductExecutorSaveSnapshot, schema::AwbcEntryId};
    use arcweft_core::effect::LineEffectRequest;
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::executor::{
        ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot, RuntimeExecutor,
    };
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::step::{RuntimeStepBudget, RuntimeStepInput, RuntimeStepOptions};
    use arcweft_core::task::{GenerationId, LogicalEpoch, ProgramTaskTerminal};
    use arcweft_core::time::{LogicalDuration, TickId};
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{BundleSessionOptions, BundleStepInput};
    use arcweft_runtime_driver::session_save::{
        BUNDLE_SESSION_SAVE_SCHEMA_ID, BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
    };
    use arcweft_runtime_driver::task::{RuntimeTaskListOptions, RuntimeTaskStatus};
    use arcweft_runtime_host::{
        NativeFileRoots, NativeTaskBridge, native_task::standard_cli_registry_builder,
    };

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("main.arcw");
    let assets = directory.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    std::fs::write(assets.join("generation.txt"), "actual").unwrap();
    std::fs::write(
        &source,
        r#"
extern capability path { fn asset(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let child = thread {
        let selected = path.asset("generation.txt")
        log.info("child-path")
        wait(10s)
        return "child"
    }
    wait(5s)
    return "main"
}
"#,
    )
    .unwrap();
    let bytes = bundle_from_source_path(&source, &directory.path().join("main.awfb"));
    let bundle = ArcweftBundle::from_format_slice(BundleFormat::Awfb, &bytes).unwrap();
    assert_eq!(bundle.manifest.required_host_calls, ["path.asset"]);
    assert_eq!(
        bundle.manifest.adapter_manifest_ids,
        ["native-file", "sans-io"]
    );
    assert_eq!(
        bundle
            .adapter_manifests
            .iter()
            .map(|manifest| manifest.id.as_str())
            .collect::<Vec<_>>(),
        bundle.manifest.adapter_manifest_ids
    );

    let messages = |effects: Vec<LineEffectRequest>| {
        effects.into_iter().filter_map(|effect| match effect {
            LineEffectRequest::Log(log) => Some(log.message),
            _ => None,
        })
    };
    let session_options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        max_ops: 1,
        ..BundleSessionOptions::default()
    };
    let decode = arcweft_save::SaveDecodeOptions::default();
    let schema = arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID);
    let decode_save = |saved: &[u8]| {
        arcweft_save::decode_strict_typed_json_save::<serde_json::Value>(
            saved,
            &schema,
            BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
            &decode,
        )
        .unwrap()
    };
    let mut player =
        WindowedRuntimeOwner::from_awfb_bytes(bytes.clone(), session_options.clone()).unwrap();
    let mut logs = Vec::new();
    let mut calls = Vec::new();
    let mut finished = false;
    let mut launch_dispatch = None;
    let mut checkpoints = Vec::new();
    let mut observed_unacknowledged = false;
    for tick in 1..40 {
        player.pump_main_thread().unwrap();
        let step = player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, 1000).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap();
        assert!(
            step.diagnostics
                .iter()
                .all(|diagnostic| diagnostic.ends_with("sequence 1 delivered")),
            "{:?}",
            step.diagnostics
        );
        calls.extend(
            step.requested_host_calls
                .iter()
                .map(|call| call.public_id()),
        );
        logs.extend(messages(step.line_effects));
        let issued = !step.requested_tasks.is_empty();
        for dispatch in step.requested_tasks {
            assert!(launch_dispatch.replace(dispatch).is_none());
        }
        if let Some(dispatch) = &launch_dispatch
            && player
                .session()
                .task_generation(dispatch.sequence)
                .is_some()
        {
            let save = player.export_session_save_bytes().unwrap();
            let payload = decode_save(&save);
            let rows = payload["executor"]["state"]["need_producers"]["launches"]
                .as_array()
                .unwrap();
            let [row] = rows.as_slice() else {
                panic!("one saved Program launch");
            };
            let unacknowledged = row["origin"]["Program"]["retirement"] == "Unacknowledged";
            if unacknowledged {
                assert!(!std::mem::replace(&mut observed_unacknowledged, true));
                for (field, value) in [
                    ("sequence", payload["runtime"]["next_task_sequence"].clone()),
                    ("last_publication_revision", 1.into()),
                ] {
                    let mut altered = payload.clone();
                    altered["runtime"]["recoverable_tasks"][0][field] = value;
                    let altered = arcweft_save::encode_typed_json_save(
                        &altered,
                        schema.clone(),
                        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
                    )
                    .unwrap();
                    assert!(player.import_session_save_bytes(&altered, &decode).is_err());
                    assert_eq!(player.export_session_save_bytes().unwrap(), save);
                }
            }
            if issued || !step.requested_host_calls.is_empty() || unacknowledged {
                checkpoints.push((tick, calls.len(), logs.len(), save));
            }
        }
        if step.finished {
            assert_eq!(
                step.fiber_status,
                FlowFiberStatus::Done(FlowExit::Return("main".to_owned()))
            );
            finished = true;
            break;
        }
    }
    assert!(finished);
    assert_eq!(calls, ["path.asset"]);
    assert_eq!(logs, ["child-path"]);
    let tasks = player.session().runtime_tasks(RuntimeTaskListOptions {
        include_completed: true,
    });
    let [task] = tasks.as_slice() else {
        panic!("one original Program dispatch")
    };
    assert_eq!(task.status, RuntimeTaskStatus::Completed);
    assert_eq!(checkpoints.len(), 3);
    assert!(observed_unacknowledged);
    let launch_dispatch = launch_dispatch.unwrap();
    for (tick, calls_before, logs_before, saved) in checkpoints {
        player.import_session_save_bytes(&saved, &decode).unwrap();
        let mut cold = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
            bytes.clone(),
            &[],
            session_options.clone(),
            &saved,
            &decode,
        )
        .unwrap();
        for restored in [&mut player, &mut cold] {
            assert_eq!(restored.export_session_save_bytes().unwrap(), saved);
            let mut calls = Vec::new();
            let mut logs = Vec::new();
            let mut delivered = 0;
            let mut finished = false;
            for next in tick + 1..40 {
                restored.pump_main_thread().unwrap();
                let step = restored
                    .step_with_clock(
                        RuntimeClockStep::from_millis(next, 1000).unwrap(),
                        BundleStepInput::default(),
                    )
                    .unwrap();
                if next == tick + 1 {
                    let [dispatch] = step.requested_tasks.as_slice() else {
                        panic!("restore presents the original dispatch once");
                    };
                    assert_eq!(dispatch.dispatch_start(), launch_dispatch.dispatch_start());
                    assert_eq!(
                        dispatch.bundle_asset_context(),
                        launch_dispatch.bundle_asset_context()
                    );
                    assert_eq!(
                        serde_json::to_vec(&dispatch.task).unwrap(),
                        serde_json::to_vec(&launch_dispatch.task).unwrap()
                    );
                    assert!(
                        restored
                            .session()
                            .product_program_owner_for_dispatch(dispatch)
                            .is_some()
                    );
                } else {
                    assert!(step.requested_tasks.is_empty());
                }
                for diagnostic in step.diagnostics {
                    assert!(diagnostic.ends_with("sequence 1 delivered"), "{diagnostic}");
                    delivered += 1;
                }
                calls.extend(
                    step.requested_host_calls
                        .iter()
                        .map(|call| call.public_id()),
                );
                logs.extend(messages(step.line_effects));
                if step.finished {
                    assert_eq!(
                        step.fiber_status,
                        FlowFiberStatus::Done(FlowExit::Return("main".into()))
                    );
                    finished = true;
                    break;
                }
            }
            assert!(finished);
            assert_eq!(calls, ["path.asset"][calls_before..]);
            assert_eq!(logs, ["child-path"][logs_before..]);
            assert_eq!(delivered, 1);
            let records = restored.session().runtime_tasks(RuntimeTaskListOptions {
                include_completed: true,
            });
            let [record] = records.as_slice() else {
                panic!("one Program dispatch after restore")
            };
            assert_eq!(record.dispatch, launch_dispatch.identity());
            assert_eq!(record.status, RuntimeTaskStatus::Completed);
            assert_eq!(record.cursor.unwrap().sequence.0, 1);
            assert_eq!(
                restored.session().task_generation(launch_dispatch.sequence),
                None
            );
        }
    }

    let mut product = ArcweftRuntimeExecutor::from_admitted_awbc_product(
        bundle.admit_runtime_program().unwrap(),
        AwbcEntryId(0),
        GenerationId::new(0),
    )
    .unwrap();
    let mut host = NativeTaskBridge::try_with_registry(
        NativeTaskBridge::policy_from_manifest(&standard::native_file_manifest()),
        standard_cli_registry_builder(NativeFileRoots::for_bundle_workspace(&source), &[])
            .unwrap()
            .build(),
    )
    .unwrap();
    let input = |tick| RuntimeStepInput {
        tick: TickId(tick),
        dt: LogicalDuration::from_nanos(1_000_000_000),
        ..RuntimeStepInput::default()
    };
    let options = RuntimeStepOptions {
        budget: RuntimeStepBudget { max_ops: 1 },
        ..RuntimeStepOptions::default()
    };
    let mut launches = Vec::new();
    let (tick, call) = (1..40)
        .find_map(|tick| {
            let step = product.step(input(tick), options);
            assert!(
                step.output.diagnostics.is_empty(),
                "{:?}",
                step.output.diagnostics
            );
            assert!(step.stats.executed_ops <= 1);
            launches.extend(step.output.requests.tasks);
            let mut calls = step.output.requests.host_calls.into_iter();
            let call = calls.next();
            assert!(calls.next().is_none());
            call.map(|call| (tick, call))
        })
        .expect("the actual child has a pending direct call");
    assert_eq!(call.public_id(), "path.asset");
    let original_id = call.id.clone();
    let snapshot = product.snapshot_product_for_save().unwrap();
    assert!(snapshot.has_unanswered_host_calls());
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &snapshot,
        product.admitted_product_awbc_program().unwrap(),
    )
    .unwrap();
    let decoded = product
        .bind_product_save_snapshot(
            serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap(),
        )
        .unwrap();
    product = product
        .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(decoded))
        .unwrap();

    let reply = host.complete_host_calls(product.program_owner(), LogicalEpoch(tick), vec![call]);
    let [outcome] = reply.as_slice() else {
        panic!("one native adapter result")
    };
    assert_eq!(outcome.id, original_id);
    assert!(outcome.outcome.is_ok(), "{outcome:?}");
    let mut reply = Some(reply);
    let mut logs = Vec::new();
    let mut terminals = Vec::new();
    let mut finished = false;
    for following in tick + 1..tick + 40 {
        let step = product.step(
            RuntimeStepInput {
                host_call_results: reply.take().unwrap_or_default(),
                ..input(following)
            },
            options,
        );
        assert!(
            step.output.diagnostics.is_empty(),
            "{:?}",
            step.output.diagnostics
        );
        assert!(step.stats.executed_ops <= 1);
        assert!(step.output.requests.host_calls.is_empty());
        assert_eq!(
            step.output.requests.tasks,
            if following == tick + 1 {
                launches.as_slice()
            } else {
                &[]
            }
        );
        logs.extend(messages(step.output.effects.line));
        terminals.extend(step.output.requests.program_task_completions);
        if matches!(&step.fiber_status, FlowFiberStatus::Done(FlowExit::Return(value)) if value == "main")
        {
            finished = true;
            break;
        }
    }
    assert!(finished);
    assert_eq!(logs, ["child-path"]);
    let [launch] = launches.as_slice() else {
        panic!("one accepted Program launch")
    };
    let [terminal] = terminals.as_slice() else {
        panic!("one Program retirement")
    };
    assert_eq!(terminal.handle(), launch.handle());
    assert_eq!(terminal.terminal(), &ProgramTaskTerminal::Completed);
}

#[cfg(feature = "native-player")]
#[test]
fn windowed_native_dispatches_direct_calls_and_reads_the_issuing_bundle() {
    use arcweft_bundle::container::{BundleView, ReadBudget};
    use arcweft_bundle::patch::{BundlePatchArtifact, PatchCompatibility, encode_patch_bundle};
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::task::GenerationId;
    use arcweft_player_native::windowed_patch::{
        FrameBoundary, PatchEventSource, WindowedPatchEvent,
    };
    use arcweft_player_native::{WindowedRuntimeOutcome, WindowedRuntimeOwner};
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{
        BundleEntryStart, BundleSessionOptions, BundleStepInput,
    };
    use arcweft_runtime_driver::session_save::{
        BUNDLE_SESSION_SAVE_SCHEMA_ID, BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
    };

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let source = root.join("file-generation.arcw");
    let assets = root.join("assets");
    std::fs::create_dir(&assets).unwrap();
    let bundle = |content: &str| {
        std::fs::write(assets.join("generation.txt"), content).unwrap();
        std::fs::write(
            &source,
            format!(
                r#"
extern capability path {{ fn asset(path: String) -> VirtualPath }}
extern capability fs {{
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects {{ fs.read }}
}}
entry cli @entry.main {{ goto @flow.main }}
fn missing() -> String {{ "missing-{content}" }}
flow main() -> String effects {{ fs.read(asset) }} {{
    wait(8s)
    let text = match (await fs.read_text(path.asset("generation.txt"))) {{
        .Ok(contents) => contents
        .Err(_) => missing()
    }}
    return text
}}
"#
            ),
        )
        .unwrap();
        bundle_from_source_path(&source, &root.join(format!("{content}.awfb")))
    };
    let original = bundle("original");
    let replacement = bundle("replacement");
    let patch = BundlePatchArtifact::from_views(
        &BundleView::parse(&original, ReadBudget::default()).unwrap(),
        &BundleView::parse(&replacement, ReadBudget::default()).unwrap(),
    )
    .unwrap();
    let options = BundleSessionOptions {
        entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
        ..BundleSessionOptions::default()
    };
    let mut live =
        WindowedRuntimeOwner::from_awfb_bytes(original.clone(), options.clone()).unwrap();
    let step = |player: &mut WindowedRuntimeOwner, tick, elapsed| {
        player.pump_main_thread().unwrap();
        player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, elapsed).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap()
    };
    assert!(matches!(
        step(&mut live, 1, 16).fiber_status,
        FlowFiberStatus::DurationWaiting(_)
    ));
    live.push_patch_event(WindowedPatchEvent::ApplyBundle {
        bytes: encode_patch_bundle(&patch).unwrap(),
        source: PatchEventSource::EmbeddingApi,
    });
    assert!(matches!(
        live.drain_patch_boundary(FrameBoundary::AfterRenderSubmitted)
            .unwrap()
            .as_slice(),
        [WindowedRuntimeOutcome::Applied {
            compatibility: PatchCompatibility::CodeGenerational,
            ..
        }]
    ));
    let decode = arcweft_save::SaveDecodeOptions::default();
    let load = |save: &[u8]| {
        WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
            replacement.clone(),
            &[&original],
            options.clone(),
            save,
            &decode,
        )
    };
    let restore = |source: &WindowedRuntimeOwner| {
        let save = source.export_session_save_bytes().unwrap();
        let restored = load(&save).unwrap();
        assert_eq!(restored.export_session_save_bytes().unwrap(), save);
        restored
    };
    let mut cold = restore(&live);
    let mut replied = restore(&live);
    let replied_step = step(&mut replied, 2, 8_000);
    let [replied_call] = replied_step.requested_host_calls.as_slice() else {
        panic!("exactly one direct call should be awaiting its latched result");
    };
    let replied_save = replied.export_session_save_bytes().unwrap();
    let mut restored_reply = load(&replied_save).unwrap();
    assert_eq!(
        restored_reply.export_session_save_bytes().unwrap(),
        replied_save
    );
    let accepted = step(&mut restored_reply, 3, 16);
    let [accepted_file] = accepted.requested_tasks.as_slice() else {
        panic!("the saved result should advance straight to the retained file Need");
    };
    assert_eq!(
        accepted_file.task.handle().correlation.generation,
        GenerationId::new(0)
    );
    assert!(accepted.requested_host_calls.is_empty());
    assert_eq!(
        step(&mut restored_reply, 4, 16).fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("original".into()))
    );

    let schema = arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID);
    let payload = arcweft_save::decode_strict_typed_json_save::<serde_json::Value>(
        &replied_save,
        &schema,
        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        &decode,
    )
    .unwrap();
    let mutate = |edit: &dyn Fn(&mut Vec<serde_json::Value>)| {
        let mut candidate = payload.clone();
        let rows = candidate["executor"]["state"]["queued_host_call_replies"]
            .as_array_mut()
            .expect("one inert response under the Product owner");
        assert_eq!(rows.len(), 1);
        edit(rows);
        arcweft_save::encode_typed_json_save(
            &candidate,
            schema.clone(),
            BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        )
        .unwrap()
    };
    let wrong_receipt = mutate(&|rows| rows[0]["receipt"]["sequence"] = 99.into());
    let duplicate = mutate(&|rows| rows.push(rows[0].clone()));
    let unanswered = mutate(&|rows| rows.clear());
    let wrong_type = mutate(&|rows| {
        rows[0]["outcome"] = serde_json::json!({
            "Ok": arcweft_core::value::AwbcRuntimeValueSnapshot::String("not a VirtualPath".into())
        })
    });
    for altered in [&wrong_receipt, &duplicate, &wrong_type, &unanswered] {
        assert!(load(altered).is_err());
        assert!(replied.import_session_save_bytes(altered, &decode).is_err());
        assert_eq!(replied.export_session_save_bytes().unwrap(), replied_save);
    }
    replied
        .import_session_save_bytes(&replied_save, &decode)
        .unwrap();
    assert_eq!(replied.export_session_save_bytes().unwrap(), replied_save);
    let finish = |player: &mut WindowedRuntimeOwner, start, generation, expected: &str| {
        let direct = step(player, start, 8_000);
        let [call] = direct.requested_host_calls.as_slice() else {
            panic!("expected one path constructor, got {direct:?}");
        };
        assert_eq!(call.public_id(), "path.asset");
        assert_eq!(
            call.submission().handle().correlation.generation,
            generation
        );
        let read = step(player, start + 1, 16);
        let [dispatch] = read.requested_tasks.as_slice() else {
            panic!("expected one read, got {read:?}");
        };
        assert_eq!(dispatch.task.handle().correlation.generation, generation);
        let done = step(player, start + 2, 16);
        assert_eq!(
            done.fiber_status,
            FlowFiberStatus::Done(FlowExit::Return(expected.into()))
        );
        call.id.clone()
    };
    let old_id = finish(&mut live, 2, GenerationId::new(0), "original");
    assert_eq!(replied_call.id, old_id);
    assert_eq!(
        finish(&mut cold, 2, GenerationId::new(0), "original"),
        old_id
    );
    live.session_mut()
        .start_foreground_entry_on_current_generation(BundleEntryStart::session_default())
        .unwrap();
    assert!(matches!(
        step(&mut live, 5, 16).fiber_status,
        FlowFiberStatus::DurationWaiting(_)
    ));
    let new_id = finish(&mut live, 6, GenerationId::new(1), "replacement");
    assert_ne!(old_id, new_id);
}

#[cfg(feature = "native-player")]
#[test]
fn native_program_cancellation_retires_a_queued_direct_host_reply() {
    use arcweft_core::effect::{LineEffectRequest, RuntimeWaitTarget};
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::step::{
        RuntimeHostCallError, RuntimeHostCallErrorKind, RuntimeHostCallResult,
    };
    use arcweft_core::task::RuntimeTaskCancelTarget;
    use arcweft_core::time::LogicalDuration;
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{BundleSessionOptions, BundleStepInput};
    use arcweft_runtime_driver::session_save::{
        BUNDLE_SESSION_SAVE_SCHEMA_ID, BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
    };
    use arcweft_runtime_driver::task::{RuntimeTaskListOptions, RuntimeTaskStatus};

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("main.arcw");
    let assets = directory.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    std::fs::write(assets.join("generation.txt"), "actual").unwrap();
    std::fs::write(
        &source,
        r#"
extern capability path { fn asset(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let child = thread {
        defer on cancelled { log.info("cancelled-cleanup") }
        defer on completed { log.info("completed-cleanup") }
        let selected = path.asset("generation.txt")
        log.info("body-after-host-call")
        return "child"
    }
    wait(5s)
    return "main"
}
"#,
    )
    .unwrap();
    let bytes = bundle_from_source_path(&source, &directory.path().join("main.awfb"));
    let new_player = || {
        WindowedRuntimeOwner::from_awfb_bytes(
            bytes.clone(),
            BundleSessionOptions {
                entry: Some(EntryRuntimeId::from_source_entity_body("entry.main").unwrap()),
                max_ops: 1,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let step = |player: &mut WindowedRuntimeOwner, tick, millis| {
        player.pump_main_thread().unwrap();
        let result = player
            .step_with_clock(
                RuntimeClockStep::from_millis(tick, millis).unwrap(),
                BundleStepInput::default(),
            )
            .unwrap();
        assert!(result.stats.executed_ops <= 1);
        result
    };
    let mut live = new_player();
    let mut launch = None;
    let mut observed_wait = false;
    let (tick, direct) = (1..40)
        .find_map(|tick| {
            let result = step(&mut live, tick, 16);
            assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
            for effect in result.line_effects {
                assert!(
                    matches!(
                        effect,
                        LineEffectRequest::Wait(RuntimeWaitTarget::Duration(duration))
                            if duration == LogicalDuration::from_nanos(5_000_000_000)
                    ),
                    "{tick}: {effect:?}"
                );
                assert!(!std::mem::replace(&mut observed_wait, true));
            }
            for dispatch in result.requested_tasks {
                assert!(launch.replace(dispatch).is_none());
            }
            let mut calls = result.requested_host_calls.into_iter();
            let call = calls.next();
            assert!(calls.next().is_none());
            call.map(|call| (tick, call))
        })
        .expect("the child must reach its real direct adapter");
    assert_eq!(direct.public_id(), "path.asset");
    assert!(observed_wait);
    let launch = launch.expect("the original Program issued exactly once");
    let pin = live.session().task_generation(launch.sequence).unwrap();
    assert!(!live.session().has_unanswered_product_host_calls());

    let duplicate = RuntimeHostCallResult {
        id: direct.id,
        outcome: Err(RuntimeHostCallError {
            kind: RuntimeHostCallErrorKind::Failed,
            message: "late duplicate reply".into(),
        }),
    };
    let before = live.export_session_save_bytes().unwrap();
    let payload = arcweft_save::decode_strict_typed_json_save::<serde_json::Value>(
        &before,
        &arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID),
        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        payload["executor"]["state"]["queued_host_call_replies"]
            .as_array()
            .unwrap()
            .len(),
        1,
    );
    let assert_atomic_rejection = |player: &mut WindowedRuntimeOwner, original: &[u8]| {
        let mut duplicate = vec![duplicate.clone()];
        assert!(
            player
                .session_mut()
                .queue_product_host_call_results(&mut duplicate)
                .is_err()
        );
        assert_eq!(duplicate.len(), 1);
        assert_eq!(player.export_session_save_bytes().unwrap(), original);
    };
    assert_atomic_rejection(&mut live, &before);

    let target = RuntimeTaskCancelTarget::Task(launch.task.task_id());
    assert_eq!(
        live.session_mut().cancel_runtime_tasks(&target).cancelled,
        1
    );
    assert_eq!(
        live.session_mut().cancel_runtime_tasks(&target).cancelled,
        0
    );
    assert_eq!(live.session().task_generation(launch.sequence), Some(pin));
    let cancelled = live.export_session_save_bytes().unwrap();
    let mut restored = new_player();
    restored
        .import_session_save_bytes(&cancelled, &Default::default())
        .unwrap();
    assert_eq!(restored.export_session_save_bytes().unwrap(), cancelled);

    for (player, expected_reissues) in [(&mut live, 0), (&mut restored, 1)] {
        let mut reissued = 0;
        let mut messages = Vec::new();
        let mut finished = false;
        for next in tick + 1..tick + 40 {
            let result = step(player, next, 1000);
            assert!(result.requested_host_calls.is_empty());
            assert!(
                result
                    .diagnostics
                    .iter()
                    .all(|diagnostic| diagnostic.ends_with("sequence 1 delivered")),
                "{:?}",
                result.diagnostics
            );
            for dispatch in result.requested_tasks {
                assert_eq!(dispatch.identity(), launch.identity());
                assert_eq!(dispatch.dispatch_start(), launch.dispatch_start());
                reissued += 1;
            }
            for effect in result.line_effects {
                if let LineEffectRequest::Log(log) = effect {
                    messages.push(log.message);
                }
            }
            if result.finished {
                assert_eq!(
                    result.fiber_status,
                    FlowFiberStatus::Done(FlowExit::Return("main".into()))
                );
                finished = true;
                break;
            }
            player.export_session_save_bytes().unwrap();
        }
        assert!(finished);
        assert_eq!(messages, ["cancelled-cleanup"]);
        assert_eq!(reissued, expected_reissues);
        let tasks = player.session().runtime_tasks(RuntimeTaskListOptions {
            include_completed: true,
        });
        let [record] = tasks.as_slice() else {
            panic!("one original Program dispatch must reach retirement");
        };
        assert_eq!(record.dispatch, launch.identity());
        assert_eq!(record.status, RuntimeTaskStatus::Cancelled);
        assert_eq!(record.cursor.unwrap().sequence.0, 1);
        assert_eq!(player.session().task_generation(launch.sequence), None);
        let saved = player.export_session_save_bytes().unwrap();
        assert_atomic_rejection(player, &saved);
    }
}

#[cfg(feature = "native-player")]
fn bundle_from_source_path(source: &Path, bundle: &Path) -> Vec<u8> {
    let packaged = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("bundle")
        .arg(source)
        .arg("--output")
        .arg(bundle)
        .output()
        .unwrap();
    assert!(packaged.status.success(), "{packaged:?}");
    std::fs::read(bundle).unwrap()
}

fn write_asset_checkpoint_source(directory: &Path, text: &str) -> (PathBuf, PathBuf) {
    let source = directory.join("asset-checkpoint.arcw");
    let assets = directory.join("assets/bg");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(&source, text).unwrap();
    (source, assets.join("room.png"))
}

fn single_pixel_png(pixel: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixel).unwrap();
    writer.finish().unwrap();
    bytes
}

#[test]
fn session_io_rejects_watch_mode() {
    let fixture = fixture();
    for (option, path) in session_options() {
        assert_run_usage_error(
            &[
                "--runner",
                "native",
                fixture.to_str().expect("fixture path is UTF-8"),
                "--watch",
                option,
                path,
            ],
            "--session-load and --session-save-out cannot be combined with --watch",
        );
    }
}

fn session_options() -> [(&'static str, &'static str); 2] {
    [
        ("--session-load", "target/missing-session-load.json"),
        ("--session-save-out", "target/unused-session-save.json"),
    ]
}

fn run_headless_entry(source: &Path, entry: &str, options: &[&str]) -> Output {
    let mut arguments = vec![
        "--runner",
        "headless",
        source.to_str().unwrap(),
        "--entry",
        entry,
    ];
    arguments.extend_from_slice(options);
    run(&arguments)
}

fn assert_run_usage_error(arguments: &[&str], expected: &str) {
    let output = run(arguments);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        stderr.contains(expected),
        "stderr did not contain {expected:?}: {stderr}"
    );
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("run")
        .args(arguments)
        .output()
        .expect("arcw run starts")
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/arcw/spec_should_pass/run/001_cli_stdout_entry.arcw")
}
