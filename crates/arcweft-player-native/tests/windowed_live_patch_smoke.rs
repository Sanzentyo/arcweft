mod character_support;
mod support;

use arcweft_bundle::patch::PatchCompatibility;
use support::windowed_live_patch_fixtures::{
    ImageProbeSnapshot, SmokeReport, all_smoke_reports, build_windowed_live_patch_fixtures,
    content_only_smoke_report, generated_fixture_files, restart_required_smoke_report,
    summarize_report, wrong_base_smoke_report,
};

#[test]
fn generated_awfb_patch_fixtures_have_expected_compatibility_classes() {
    let fixtures = build_windowed_live_patch_fixtures();
    support::windowed_live_patch_fixtures::assert_fixture_compatibility(&fixtures);

    assert_ne!(
        fixtures.base.content_root,
        fixtures.content_target.content_root
    );
    assert_ne!(
        fixtures.base.content_root,
        fixtures.code_generational_target.content_root
    );
    assert_ne!(
        fixtures.base.content_root,
        fixtures.restart_required_target.content_root
    );
    assert_ne!(fixtures.base.content_root, fixtures.wrong_base.content_root);
    assert_eq!(
        fixtures.content_patch.base_content_root,
        fixtures.base.content_root
    );
    assert_eq!(
        fixtures.content_patch.target_content_root,
        fixtures.content_target.content_root
    );
    assert_eq!(
        fixtures.content_patch.compatibility,
        PatchCompatibility::ContentOnly
    );
    assert_eq!(
        fixtures.code_generational_patch.compatibility,
        PatchCompatibility::CodeGenerational
    );
    assert_eq!(
        fixtures.restart_required_patch.compatibility,
        PatchCompatibility::RestartRequired
    );
}

#[test]
fn content_only_patch_refreshes_catalog_and_preserves_window_renderer_input_clock_shells() {
    let fixtures = build_windowed_live_patch_fixtures();
    let report = content_only_smoke_report(&fixtures).expect("content-only smoke passes");

    assert_shell_preserved(&report);
    assert_single_outcome(&report, "applied", Some("code-compatible"));
    assert_eq!(
        image_probe_rgba(&report.before.direct_image_probe),
        Some(&[255, 0, 0, 255][..])
    );
    assert_eq!(
        image_probe_rgba(&report.after_commit.direct_image_probe),
        Some(&[0, 0, 255, 255][..])
    );
    assert_eq!(
        report
            .after_observe
            .as_ref()
            .and_then(|snapshot| snapshot.runtime.presentation_text.as_deref()),
        Some("Windowed smoke: base")
    );
}

#[test]
fn code_generational_patch_commits_new_generation_and_keeps_old_foreground_state() {
    let fixtures = build_windowed_live_patch_fixtures();
    let report = support::windowed_live_patch_fixtures::code_generational_smoke_report(&fixtures)
        .expect("code-generational smoke passes");

    assert_shell_preserved(&report);
    assert_single_outcome(&report, "applied", Some("code-generational"));
    assert_ne!(
        report.before.runtime.active_generation,
        report.after_commit.runtime.active_generation
    );
    assert_eq!(
        report.after_commit.runtime.current_fiber_generation,
        Some(report.before.runtime.active_generation)
    );
    assert!(report.after_commit.runtime.retired_generation_count >= 1);
    let after_observe = report
        .after_observe
        .as_ref()
        .expect("new entry snapshot is recorded");
    assert_eq!(
        after_observe.runtime.active_generation,
        report.after_commit.runtime.active_generation
    );
    assert_eq!(after_observe.runtime.current_fiber_generation, None);
    assert_eq!(after_observe.runtime.last_step_finished, Some(true));
    assert!(report.observations.iter().any(|observation| {
        observation.key == "new_foreground_generation"
            && observation.value == report.after_commit.runtime.active_generation.to_string()
    }));
}

#[test]
fn code_generational_patch_keeps_pending_task_generation_until_task_completion() {
    let fixtures = build_windowed_live_patch_fixtures();
    let report =
        support::windowed_live_patch_fixtures::code_generational_task_smoke_report(&fixtures)
            .expect("code-generational task smoke passes");

    assert_shell_preserved(&report);
    assert_single_outcome(&report, "applied", Some("code-generational"));
    assert!(report.observations.iter().any(|observation| {
        observation.key == "task_generation_after_commit"
            && observation.value == report.before.runtime.active_generation.to_string()
    }));
    assert!(report.observations.iter().any(|observation| {
        observation.key == "task_generation_after_completion" && observation.value == "none"
    }));
    assert!(report.observations.iter().any(|observation| {
        observation.key == "old_foreground_completion" && observation.value == "done return ready"
    }));
    let replacement = report
        .after_observe
        .expect("replacement foreground is observed");
    assert_eq!(
        replacement.runtime.last_step_status.as_deref(),
        Some("done return changed")
    );
}

#[test]
fn cold_restore_reissues_the_retired_generations_original_task() {
    use arcweft_bundle::BundleArtifact;
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::value::{RuntimePayload, RuntimeValue};
    use arcweft_player_native::WindowedRuntimeOwner;
    use arcweft_player_native::windowed_patch::PatchEventSource;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{
        BundleEntryStart, BundleSessionOptions, BundleStepInput,
    };
    use support::windowed_live_patch_fixtures::WindowedSmokeHarness;

    let fixtures = build_windowed_live_patch_fixtures();
    let options = BundleSessionOptions::default();
    let base = BundleArtifact::from_awfb(&fixtures.await_base.awfb, &options.engine_resource_types)
        .unwrap();
    let next = BundleArtifact::from_awfb(
        &fixtures.await_code_generational_target.awfb,
        &options.engine_resource_types,
    )
    .unwrap();
    let mut live = WindowedSmokeHarness::from_awfb(&fixtures.await_base.awfb).unwrap();
    let waiting = live.step_runtime(BundleStepInput::default());
    let [original] = waiting.requested_tasks.as_slice() else {
        panic!("one admitted task must wait before replacement")
    };
    live.push_apply_patch(
        &fixtures.await_code_generational_patch,
        PatchEventSource::EmbeddingApi,
    );
    live.render_then_drain_patch_boundary().unwrap();
    let warm = live.runtime().session();
    let bytes = warm.export_session_save_bytes().unwrap();
    let mut cold_owner = WindowedRuntimeOwner::from_awfb_bytes_with_saved_session(
        fixtures.await_code_generational_target.awfb.clone(),
        &[&fixtures.await_base.awfb],
        options,
        &bytes,
        &arcweft_save::SaveDecodeOptions::default(),
    )
    .unwrap();
    let cold = cold_owner.session_mut();
    assert_eq!(cold.active_generation().id, warm.active_generation().id);
    assert_eq!(
        cold.active_generation().artifact_identity,
        next.artifact_identity()
    );
    let resumed = cold.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    let [reissued] = resumed.requested_tasks.as_slice() else {
        panic!("the restored task must be re-ensured exactly once")
    };
    assert_eq!(reissued.identity(), original.identity());
    assert_eq!(
        serde_json::to_vec(&reissued.task).unwrap(),
        serde_json::to_vec(&original.task).unwrap()
    );
    assert!(
        cold.product_program_owner_for_dispatch(reissued)
            .expect("the reissued result type has an executable owner")
            .same_program(&cold.program_owner())
    );
    assert_eq!(
        cold.artifact_identity_for_generation(reissued.task.handle().correlation.generation),
        Some(base.artifact_identity())
    );
    let completed = cold.step_with_clock(
        RuntimeClockStep::from_millis(3, 16).unwrap(),
        BundleStepInput {
            task_events: vec![
                reissued
                    .clone()
                    .ready(RuntimePayload::new(RuntimeValue::String(
                        "cold-windowed-smoke-handle".into(),
                    )))
                    .into(),
            ],
            ..BundleStepInput::default()
        },
    );
    assert_eq!(
        completed.fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("ready".into()))
    );
    assert_eq!(cold.task_generation(original.sequence), None);
    cold.start_foreground_entry_on_current_generation(BundleEntryStart::session_default())
        .unwrap();
    let replacement = cold.step_with_clock(
        RuntimeClockStep::from_millis(4, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert_eq!(
        replacement.fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("changed".into()))
    );
    assert!(replacement.diagnostics.is_empty());
}

#[test]
fn restart_required_patch_restarts_session_but_preserves_shell_state() {
    let fixtures = build_windowed_live_patch_fixtures();
    let report = restart_required_smoke_report(&fixtures).expect("restart-required smoke passes");

    assert_shell_preserved(&report);
    assert_single_outcome(&report, "restarted", Some("restart-required"));
    assert_ne!(
        report.before.runtime.active_content_root,
        report.after_commit.runtime.active_content_root
    );
    assert_eq!(
        report.outcomes[0].content_root,
        report.after_commit.runtime.active_content_root
    );
}

#[test]
fn wrong_base_patch_rejects_without_mutating_active_session_or_catalog() {
    let fixtures = build_windowed_live_patch_fixtures();
    let report = wrong_base_smoke_report(&fixtures).expect("wrong-base smoke passes");

    assert_shell_preserved(&report);
    assert_single_outcome(&report, "rejected", None);
    assert_eq!(
        report.before.runtime.active_content_root,
        report.after_commit.runtime.active_content_root
    );
    assert_eq!(
        report.before.direct_image_probe,
        report.after_commit.direct_image_probe
    );
    assert_eq!(report.after_commit.patch_report.state, "rejected");
}

#[test]
fn malformed_patch_rejects_without_mutating_active_session_or_catalog() {
    let fixtures = build_windowed_live_patch_fixtures();
    let report = support::windowed_live_patch_fixtures::malformed_smoke_report(&fixtures)
        .expect("malformed smoke passes");

    assert_shell_preserved(&report);
    assert_single_outcome(&report, "rejected", None);
    assert_eq!(
        report.before.runtime.active_content_root,
        report.after_commit.runtime.active_content_root
    );
    assert_eq!(
        report.before.direct_image_probe,
        report.after_commit.direct_image_probe
    );
    assert_eq!(report.after_commit.patch_report.state, "rejected");
}

#[test]
fn fixture_regeneration_set_contains_all_binary_patches_and_reports() {
    let fixtures = build_windowed_live_patch_fixtures();
    let reports = all_smoke_reports(&fixtures).expect("reports generate");
    let files = generated_fixture_files(&fixtures, &reports).expect("generated files serialize");

    for required in [
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/base.awfb",
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/content_target.awfb",
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/patches/base_to_content.awfb.patch",
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/patches/base_to_code_generational.awfb.patch",
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/patches/base_to_restart_required.awfb.patch",
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/patches/wrong_base_to_content.awfb.patch",
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/patches/malformed.awfb.patch",
        "crates/arcweft-player-native/tests/fixtures/windowed_live_patch/generated/reports/fixture-manifest.json",
    ] {
        assert!(
            files.iter().any(|file| file.relative_path == required),
            "missing generated fixture file {required}"
        );
    }
    assert!(reports.iter().all(|report| {
        let summary = summarize_report(report);
        summary.contains("shell_preserved=true")
    }));
}

fn assert_shell_preserved(report: &SmokeReport) {
    assert!(
        report
            .before
            .shell
            .has_same_shell_identities(&report.after_commit.shell),
        "shell identities changed for {}",
        report.case_name
    );
}

fn image_probe_rgba(snapshot: &ImageProbeSnapshot) -> Option<&[u8]> {
    match snapshot {
        ImageProbeSnapshot::Rgba { rgba, .. } => Some(rgba.as_slice()),
        ImageProbeSnapshot::UnexpectedCount { .. } | ImageProbeSnapshot::Unavailable { .. } => None,
    }
}

fn assert_single_outcome(
    report: &SmokeReport,
    expected_kind: &str,
    expected_compatibility: Option<&str>,
) {
    assert_eq!(report.outcomes.len(), 1, "{report:?}");
    assert_eq!(report.outcomes[0].kind, expected_kind);
    assert_eq!(
        report.outcomes[0].compatibility.as_deref(),
        expected_compatibility
    );
}
