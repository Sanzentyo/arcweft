use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
        let rendered = player
            .images()
            .unwrap()
            .render_images(&player.session().presentation().images, 0, viewport)
            .unwrap();
        assert_eq!(rendered.len(), 1);
        assert_eq!(rendered[0].frame.rgba, rgba);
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
