//! End-to-end evidence for location-independent identity and content patch custody.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use super::CommandOutput;
use arcweft_bundle::{
    BundleArtifact,
    patch::{PatchCompatibility, decode_patch_bundle},
};
use arcweft_runtime_driver::{
    clock::RuntimeClockStep,
    session::{BundleSession, BundleSessionOptions, BundleStepInput},
};
use arcweft_save::SaveDecodeOptions;

fn project(root: &Path) {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/tests/fixtures/retained-surface");
    for file in ["arcw.toml", "src/main.arcw", "assets/checker.png"] {
        let target = root.join(file);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(fixture.join(file), target).unwrap();
    }
}

fn bundle(project: &Path, name: &str) -> PathBuf {
    let output = project.join(name);
    CommandOutput::run([
        OsStr::new("bundle"),
        OsStr::new("--manifest-path"),
        project.join("arcw.toml").as_os_str(),
        OsStr::new("--profile"),
        OsStr::new("main"),
        OsStr::new("--output"),
        output.as_os_str(),
    ])
    .unwrap()
    .assert_success();
    output
}

fn patch(base: &Path, next: &Path) -> Vec<u8> {
    let output = next.with_extension("patch.awfb");
    CommandOutput::run([
        OsStr::new("patch"),
        OsStr::new("--base"),
        base.as_os_str(),
        OsStr::new("--next"),
        next.as_os_str(),
        OsStr::new("--output"),
        output.as_os_str(),
    ])
    .unwrap()
    .assert_success();
    fs::read(output).unwrap()
}

fn replace_image(project: &Path, rgba: [u8; 4]) {
    let file = fs::File::create(project.join("assets/checker.png")).unwrap();
    let mut encoder = png::Encoder::new(file, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&rgba).unwrap();
    writer.finish().unwrap();
}

fn assert_relocation_and_edit(base: &Path, relocated: &Path, edited: &Path) {
    let original = fs::read(base).unwrap();
    let delta = decode_patch_bundle(&patch(base, relocated)).unwrap();
    assert_eq!(delta.plan.base_content_root, delta.plan.target_content_root);
    assert!(
        delta.plan.operations.is_empty(),
        "relocation changed sections: {:?}",
        delta.plan.operations
    );
    assert_eq!(original, fs::read(relocated).unwrap());

    let change = decode_patch_bundle(&patch(base, edited)).unwrap();
    assert_ne!(
        change.plan.base_content_root,
        change.plan.target_content_root
    );
    assert!(!change.plan.operations.is_empty());
    assert_ne!(original, fs::read(edited).unwrap());
}

#[test]
fn standalone_bundle_is_independent_of_parent_directories() {
    let dir = tempfile::tempdir().unwrap();
    let build = |parent: &str, source: &str| {
        let root = dir.path().join(parent);
        fs::create_dir_all(&root).unwrap();
        let input = root.join("story.arcw");
        let output = root.join("story.awfb");
        fs::write(&input, source).unwrap();
        // Both inputs are under the CLI's working directory. Reporting their
        // paths relative to it must have no effect on serialized source maps.
        let result = super::cli::arcw_command()
            .current_dir(dir.path())
            .arg("bundle")
            .arg(&input)
            .arg("--output")
            .arg(&output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        output
    };
    let source = r"entry cli @entry.main { goto @flow.main }
flow main() -> bf16 { return -0bf16 }
";
    let base = build("first", source);
    let relocated = build("別の場所/second", source);
    let edited = build("edited", &source.replace("-0bf16", "1bf16"));
    assert_relocation_and_edit(&base, &relocated, &edited);
}

#[test]
fn identical_projects_at_different_paths_have_no_artifact_delta() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A/demo");
    let b = dir.path().join("別のルート/demo");
    project(&a);
    project(&b);
    let base = bundle(&a, "base.awfb");
    let same = bundle(&b, "same.awfb");
    let path = b.join("src/main.arcw");
    let changed = fs::read_to_string(&path)
        .unwrap()
        .replace("ガラスを動かす", "ガラスをずらす");
    fs::write(path, changed).unwrap();
    let edited = bundle(&b, "edited.awfb");
    assert_relocation_and_edit(&base, &same, &edited);
}

fn build_project(root: &Path, target: &Path, profile: Option<&str>) -> serde_json::Value {
    let mut command = super::cli::arcw_command();
    command
        .current_dir(root.parent().unwrap())
        .arg("build")
        .arg("--manifest-path")
        .arg(root.join("arcw.toml"))
        .arg("--target-dir")
        .arg(target)
        .arg("--json");
    if let Some(profile) = profile {
        command.arg("--profile").arg(profile);
    }
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn bundle_record(build: &serde_json::Value) -> &serde_json::Value {
    build["cache"]["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["logical_item"] == "program-awfb")
        .expect("bundle cache record")
}

#[test]
fn build_cache_reuses_only_the_same_project_and_captured_asset_bytes() {
    for profile in [None, Some("main")] {
        let work = tempfile::tempdir().unwrap();
        let first = work.path().join("first");
        let second = work.path().join("移動後");
        for root in [&first, &second] {
            if profile.is_some() {
                project(root);
            } else {
                fs::create_dir_all(root.join("src")).unwrap();
                fs::write(
                    root.join("arcw.toml"),
                    "schema = 1\n[package]\nid = \"test.portable\"\nversion = \"0.1.0\"\n",
                )
                .unwrap();
                fs::write(root.join("src/main.arcw"),
                    "entry cli @entry.main { goto @flow.main }\nflow main() -> bf16 { return -0bf16 }\n",
                ).unwrap();
            }
        }
        let shared = work.path().join("shared");
        let initial = build_project(&first, &shared, profile);
        let relocated = build_project(&second, &work.path().join("clean"), profile);
        let report = &initial["report"];
        assert_eq!(report["manifest"], "arcw.toml");
        assert_eq!(report["selected_source"], "src/main.arcw");
        assert_eq!(report["modules"][0]["source"], "src/main.arcw");
        assert_eq!(report, &relocated["report"]);
        assert_eq!(initial["cache"]["records"], relocated["cache"]["records"]);
        let warm = build_project(&second, &shared, profile);
        let reused = bundle_record(&warm);
        assert_eq!(reused["status"], "hit");
        assert_eq!(
            reused["object_digest"],
            bundle_record(&initial)["object_digest"]
        );

        if profile.is_some() {
            replace_image(&second, [77, 64, 99, 255]);
            let edited = build_project(&second, &shared, profile);
            let changed = bundle_record(&edited);
            assert_eq!(changed["status"], "stored");
            assert_ne!(changed["key"], reused["key"]);
            assert_ne!(changed["object_digest"], reused["object_digest"]);
        }
    }
}

fn step(session: &mut BundleSession, tick: u64) {
    let report = session.step_with_clock(
        RuntimeClockStep::from_millis(tick, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert!(!report.finished);
}

#[test]
fn visible_images_survive_content_patches_and_saved_executors_keep_their_issuer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    let base_path = bundle(root, "base.awfb");
    replace_image(root, [128, 192, 255, 255]);
    let next = bundle(root, "next.awfb");
    replace_image(root, [160, 192, 16, 255]);
    let last = bundle(root, "last.awfb");
    let first = patch(&base_path, &next);
    let second = patch(&next, &last);
    let base = fs::read(base_path).unwrap();
    let decode = SaveDecodeOptions::default();
    let options = BundleSessionOptions::for_player();
    for tick in [0, 1, 2, 8] {
        let mut session = BundleSession::from_awfb_bytes(&base, options.clone()).unwrap();
        for t in 1..=tick {
            step(&mut session, t);
        }
        let original = session.program_owner();
        let before = session.export_session_save_bytes().unwrap();
        let images = session.presentation().images.clone();
        if tick != 0 {
            assert!(!images.is_empty());
        }
        let candidate = session.prepare_hot_swap_patch_bytes(&base, &first).unwrap();
        assert_eq!(candidate.compatibility(), PatchCompatibility::ContentOnly);
        assert!(session.hot_swap_patch_bytes(&base, &second).is_err());
        assert_eq!(session.export_session_save_bytes().unwrap(), before);
        session.hot_swap_prepared_patch(&candidate).unwrap();
        assert!(original.same_program(&session.program_owner()));
        assert_eq!(session.presentation_generation().id.get(), 1);
        assert_eq!(session.presentation().images, images);
        let saved = session.export_session_save_bytes().unwrap();
        assert!(session.hot_swap_prepared_patch(&candidate).is_err());
        assert_eq!(session.export_session_save_bytes().unwrap(), saved);
        session.import_session_save_bytes(&saved, &decode).unwrap();
        let next_patch = session
            .prepare_hot_swap_patch_bytes(candidate.target_awfb_bytes(), &second)
            .unwrap();
        assert_eq!(next_patch.compatibility(), PatchCompatibility::ContentOnly);
        session.hot_swap_prepared_patch(&next_patch).unwrap();
        assert!(original.same_program(&session.program_owner()));
        assert_eq!(session.presentation_generation().id.get(), 2);
        assert_eq!(
            session
                .snapshot_session()
                .unwrap()
                .executor
                .generation
                .get(),
            0
        );
        let saved = session.export_session_save_bytes().unwrap();
        drop(session);
        // Decode the artifacts afresh. The restore must not depend on process-local pointers.
        let active = BundleArtifact::from_awfb(
            next_patch.target_awfb_bytes(),
            &options.engine_resource_types,
        )
        .unwrap();
        let archived = BundleArtifact::from_awfb(&base, &options.engine_resource_types).unwrap();
        assert!(
            BundleSession::prepare_session_save_artifacts(&active, &[], &saved, &decode).is_err()
        );
        let mut restored = BundleSession::from_session_save_artifacts(
            &active,
            &[&archived],
            options.clone(),
            &saved,
            &decode,
        )
        .unwrap();
        assert_eq!(restored.presentation_generation().id.get(), 2);
        assert_eq!(restored.presentation().images, images);
        step(&mut restored, tick + 1);
        assert!(!restored.presentation().images.is_empty());
        restored.export_session_save_bytes().unwrap();
    }
}
