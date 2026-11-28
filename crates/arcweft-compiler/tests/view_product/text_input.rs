use super::*;
#[path = "text_input/placeholder.rs"]
mod placeholder;
use arcweft_core::{pure::VmRuntimePureCallBackend, value::RuntimeFormatContext};
use arcweft_presentation::{
    input::InteractionTarget,
    text_input::{
        TextByteOffset, TextControlValue, TextControlWriteBack, TextInputSessionId, TextRange,
        TextRevision,
    },
};
use arcweft_runtime_driver::{
    clock::RuntimeClockStep,
    presentation_handles::{PresentationHandleRecord, PresentationResourceState},
    session::{
        BundleHotSwapError, BundleSession, BundleSessionError, BundleSessionOptions,
        BundleSessionStep, BundleStepInput,
    },
    view_runtime::{
        BundleViewFrame, BundleViewTextValue, ViewMountReconcileError, ViewProgramReplacementError,
    },
};

const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String { return "done" }
view Main() {
    local state mut caption: String = "first"
    local state mut submitted: String = "none"
    Column {
        TextField(caption, label = "Feedback").on_submit(|| { submitted = caption; () })
        Text(caption)
        Text(submitted)
    }
}
"#;

fn bundle(source: &str) -> ArcweftBundle {
    let fixture = project_view_fixture_with_entry(source, "arcweft-test://retained-text-input");
    let compiled = fixture.compile().expect("typed retained text input");
    let awbc = AwbcLowerer::new(
        &compiled.runtime_plan().plan,
        &compiled.runtime_plan().dialogue_content_catalog,
        "main.arcw",
    )
    .lower()
    .unwrap()
    .program;
    let bundle = ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            locale: compiled.locale().clone(),
            entry: Some("entry.main".to_owned()),
            adapter: None,
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeSummary {
                artifact_fingerprint: RuntimeArtifactFingerprint::try_from_bytes([0x8a; 32])
                    .unwrap(),
                entry_flow: Some("flow.main".to_owned()),
                flows: compiled.runtime_plan().plan.flows().len(),
                bytecode_instructions: awbc.instructions.len(),
                line_task_groups: 0,
                stream_plans: 0,
            },
        },
        SourceMapSection::try_from_documents(&[fixture.document.as_ref()]).unwrap(),
        awbc,
        compiled.runtime_plan().dialogue_content_catalog.clone(),
    )
    .unwrap()
    .try_with_validated_view_product(compiled.view_product().product())
    .unwrap();
    let bundle = bundle.with_view_text(compiled.view_product().text().unwrap().clone());
    let bundle = if let Some(generation) = &compiled.runtime_plan().character_dialogue_generation {
        bundle.with_character_dialogue_generation(generation.as_ref().clone())
    } else {
        bundle
    };
    let bytes = bundle
        .to_format_bytes(BundleFormat::Awfb)
        .expect("retained input encodes");
    let decoded = ArcweftBundle::from_format_slice(BundleFormat::Awfb, &bytes)
        .expect("retained input decodes");
    assert_eq!(
        decoded.to_format_bytes(BundleFormat::Awfb).unwrap(),
        bytes,
        "canonical input/field-access/handler encoding"
    );
    decoded
}

fn runtime(source: &str) -> (BundleViewRuntime, PresentationHandleRecord) {
    let bundle = bundle(source);
    let product = ValidatedViewProduct::try_new(
        Some(bundle.source_map.clone()),
        bundle.view_program.clone(),
        bundle.view_style.clone(),
        ViewProductValidationLimits::default(),
    )
    .unwrap();
    (
        BundleViewRuntime::try_new_with_awbc(
            product,
            bundle.view_text.clone(),
            bundle.product_awbc().program_lease(),
        )
        .unwrap(),
        PresentationHandleRecord::new(
            PresentationHandleId::try_new("view.text.first").unwrap(),
            PresentationResourceKind::View,
            "view.Main".to_owned(),
            None,
            PresentationResourceState::Mounted,
            None,
            0,
        ),
    )
}

fn frame(runtime: &mut BundleViewRuntime, handle: &PresentationHandleRecord) -> BundleViewFrame {
    let frame = runtime.evaluate(std::slice::from_ref(handle), &[], false);
    assert!(frame.diagnostics.is_empty(), "{frame:#?}");
    frame
}

fn write(
    control: &arcweft_bundle::resource_codec::ViewRuntimeTextControl,
    value: &str,
    revision: u64,
    submit: bool,
) -> TextControlWriteBack {
    let target = InteractionTarget::new(PublicId::try_new(&control.target).unwrap());
    let value = if control.kind.is_secure() {
        TextControlValue::sensitive(value)
    } else {
        TextControlValue::plain(value)
    };
    let range = TextRange::new(TextByteOffset(0), TextByteOffset(0));
    if submit {
        TextControlWriteBack::submit(
            target,
            TextInputSessionId(control.session),
            value,
            range,
            TextRevision(revision),
        )
    } else {
        TextControlWriteBack::change(
            target,
            TextInputSessionId(control.session),
            value,
            range,
            TextRevision(revision),
        )
    }
}

fn dispatch(
    runtime: &mut BundleViewRuntime,
    input: &TextControlWriteBack,
) -> Result<
    Option<arcweft_runtime_driver::dialogue::BundlePresentationInput>,
    arcweft_runtime_driver::view_runtime::BundleViewEventDispatchError,
> {
    runtime.dispatch_text_input_with_backend(
        input,
        &RuntimeFormatContext::default(),
        &mut VmRuntimePureCallBackend::default(),
    )
}

fn labels<F>(frame: &BundleViewFrame<F>) -> Vec<&str> {
    frame.mounts[0]
        .text
        .iter()
        .map(|text| match &text.value {
            BundleViewTextValue::Plain { value } => value.as_str(),
            _ => panic!("plain String"),
        })
        .collect()
}

#[test]
fn retained_text_input_updates_and_submits_the_current_value_across_cold_restore() {
    let (mut runtime, handle) = runtime(SOURCE);
    let first = frame(&mut runtime, &handle);
    let control = &first.mounts[0].text_inputs[0];
    assert_eq!(control.value, "first");
    assert_eq!(control.label.as_deref(), Some("Feedback"));
    assert_eq!(labels(&first), ["first", "none"]);
    dispatch(&mut runtime, &write(control, "東京", 1, false)).unwrap();
    let changed = frame(&mut runtime, &handle);
    assert_eq!(changed.mounts[0].text_inputs[0].value, "東京");
    assert_eq!(changed.mounts[0].text_inputs[0].selection.start, 0);
    assert_eq!(labels(&changed), ["東京", "none"]);
    let saved = runtime.snapshot().unwrap();
    runtime
        .restore(&saved, std::slice::from_ref(&handle))
        .unwrap();
    let restored = frame(&mut runtime, &handle);
    assert_eq!(labels(&restored), ["東京", "none"]);
    assert!(dispatch(&mut runtime, &write(control, "stale", 2, false)).is_err());
    dispatch(
        &mut runtime,
        &write(&restored.mounts[0].text_inputs[0], "京都", 1, true),
    )
    .unwrap();
    let submitted = frame(&mut runtime, &handle);
    assert_eq!(labels(&submitted), ["京都", "京都"]);
    assert_eq!(submitted.mounts[0].text_inputs[0].value, "京都");
}

#[test]
fn retained_text_input_handler_failure_keeps_value_routes_and_retry_intact() {
    let source = SOURCE.replace("submitted = caption; ()", "let divisor = match caption == \"bad\" { true => 0i64, false => 1i64 }; let quotient = 1i64 / divisor; submitted = caption; ()");
    let (mut runtime, handle) = runtime(&source);
    let initial = frame(&mut runtime, &handle);
    let control = &initial.mounts[0].text_inputs[0];
    let before = runtime.snapshot().unwrap();
    assert!(dispatch(&mut runtime, &write(control, "bad", 1, true)).is_err());
    assert_eq!(runtime.snapshot().unwrap(), before);
    // The original event seal and adapter revision remain usable after failure.
    dispatch(&mut runtime, &write(control, "good", 1, true)).unwrap();
    assert_eq!(labels(&frame(&mut runtime, &handle)), ["good", "good"]);
}

#[test]
fn retained_text_input_rejects_nonwritable_or_transient_value_sources() {
    for source in [
        SOURCE.replace("local state mut caption", "local state caption"),
        SOURCE.replace("local state mut caption", "let mut caption"),
        SOURCE.replace("TextField(caption,", "TextField(\"literal\","),
        SOURCE.replace("TextField(caption,", "Button(value = caption,"),
        SOURCE.replace("TextField(caption,", "TextField(caption, value = caption,"),
        SOURCE.replace(
            "TextField(caption, label = \"Feedback\")",
            "Button(\"not a text control\")",
        ),
    ] {
        assert!(
            project_view_fixture_with_entry(&source, "arcweft-test://invalid-text-input")
                .compile()
                .is_err(),
            "{source}"
        );
    }
}

#[test]
fn retained_text_input_keyed_occurrences_keep_distinct_targets_and_values() {
    use arcweft_core::value::{RuntimeBinding, RuntimeValue};
    let source = SOURCE.replace("view Main()", "view Main(items: Vec<String>)")
        .replace("local state mut caption: String = \"first\"", "")
        .replace("TextField(caption, label = \"Feedback\").on_submit(|| { submitted = caption; () })", "for item in items key = item { local state mut caption: String = item; TextField(caption, label = item, target = @input:.feedback) }")
        .replace("Text(caption)", "");
    let (mut runtime, handle) = runtime(&source);
    let evaluate = |runtime: &mut BundleViewRuntime, keys: &[&str]| {
        let inputs = [RuntimeBinding {
            name: "items".to_owned(),
            value: RuntimeValue::Seq(arcweft_core::value::RuntimeSeq::values(
                keys.iter()
                    .map(|value| RuntimeValue::String((*value).to_owned()))
                    .collect(),
            )),
        }];
        let frame = runtime.evaluate(std::slice::from_ref(&handle), &inputs, false);
        assert!(frame.diagnostics.is_empty(), "{frame:#?}");
        frame
    };
    let first = evaluate(&mut runtime, &["a", "b"]);
    let controls = &first.mounts[0].text_inputs;
    assert_eq!(controls.len(), 2);
    assert_ne!(controls[0].target, controls[1].target);
    dispatch(&mut runtime, &write(&controls[0], "edited a", 1, false)).unwrap();
    let reordered = evaluate(&mut runtime, &["b", "a"]);
    let controls = &reordered.mounts[0].text_inputs;
    assert_eq!(
        (controls[0].label.as_deref(), controls[0].value.as_str()),
        (Some("b"), "b")
    );
    assert_eq!(
        (controls[1].label.as_deref(), controls[1].value.as_str()),
        (Some("a"), "edited a")
    );
    let old = controls[1].clone();
    evaluate(&mut runtime, &["b"]);
    let reintroduced = evaluate(&mut runtime, &["b", "a"]);
    assert_eq!(reintroduced.mounts[0].text_inputs[1].value, "a");
    assert_ne!(reintroduced.mounts[0].text_inputs[1].session, old.session);
    assert!(dispatch(&mut runtime, &write(&old, "stale", 2, false)).is_err());
}

#[test]
fn retained_text_input_kinds_enforce_privacy_selection_revision_and_capacity() {
    use arcweft_bundle::resource_codec::view::ViewInputKind;
    for (widget, expected) in [
        ("TextField", ViewInputKind::TextField),
        ("TextArea", ViewInputKind::TextArea),
        ("SecureField", ViewInputKind::SecureField),
    ] {
        let (mut runtime, handle) = runtime(&SOURCE.replace("TextField", widget));
        let initial = frame(&mut runtime, &handle);
        let control = &initial.mounts[0].text_inputs[0];
        assert_eq!(control.kind, expected);
        assert_eq!(control.options.multiline, expected.is_multiline());
        let before = runtime.snapshot().unwrap();
        let wrong_privacy = TextControlWriteBack::change(
            InteractionTarget::new(PublicId::try_new(&control.target).unwrap()),
            TextInputSessionId(control.session),
            if expected.is_secure() {
                TextControlValue::plain("private")
            } else {
                TextControlValue::sensitive("private")
            },
            TextRange::new(TextByteOffset(0), TextByteOffset(0)),
            TextRevision(1),
        );
        assert!(dispatch(&mut runtime, &wrong_privacy).is_err());
        let bad_selection = TextControlWriteBack::change(
            InteractionTarget::new(PublicId::try_new(&control.target).unwrap()),
            TextInputSessionId(control.session),
            if expected.is_secure() {
                TextControlValue::sensitive("東京")
            } else {
                TextControlValue::plain("東京")
            },
            TextRange::new(TextByteOffset(1), TextByteOffset(1)),
            TextRevision(1),
        );
        assert!(dispatch(&mut runtime, &bad_selection).is_err());
        let huge = "x".repeat(
            arcweft_core::entry::RuntimeSchemaLimits::engine_default().max_encoded_bytes as usize
                + 1,
        );
        assert!(dispatch(&mut runtime, &write(control, &huge, 1, false)).is_err());
        assert_eq!(runtime.snapshot().unwrap(), before);
        dispatch(&mut runtime, &write(control, "accepted", 1, false)).unwrap();
        assert!(dispatch(&mut runtime, &write(control, "replay", 1, false)).is_err());
        assert_eq!(
            frame(&mut runtime, &handle).mounts[0].text_inputs[0].value,
            "accepted"
        );
    }
}

#[test]
fn retained_text_input_bundle_rejects_redirecting_writes_to_readonly_state() {
    let source = SOURCE.replace(
        "Column {",
        "local state protected: String = \"protected\"; Column {",
    );
    let compiled = project_view_fixture_with_entry(&source, "arcweft-test://text-input-authority")
        .compile()
        .unwrap();
    let product = compiled.view_product().product();
    let mut changed = product.program().unwrap().resource().clone();
    let readonly = changed
        .instructions
        .iter()
        .filter_map(|instruction| match instruction {
            ViewProgramInstruction::BindLocal { program, .. } => {
                program.outputs.first().map(|output| output.coordinate)
            }
            _ => None,
        })
        .nth(2)
        .unwrap();
    let ViewProgramInstruction::BindTextInput { value, .. } = changed
        .instructions
        .iter_mut()
        .find(|instruction| matches!(instruction, ViewProgramInstruction::BindTextInput { .. }))
        .unwrap()
    else {
        unreachable!()
    };
    value.source = arcweft_view::ViewExecutionInputSource::Local(readonly);
    let accepted = ValidatedViewProduct::try_new(
        Some(product.source_map().clone()),
        Some(changed),
        product.style().map(|style| style.resource().clone()),
        ViewProductValidationLimits::default(),
    );
    let awbc = Arc::new(
        arcweft_bundle::standard_view::install_dialogue_handler_awbc(
            AwbcLowerer::new(
                &compiled.runtime_plan().plan,
                &compiled.runtime_plan().dialogue_content_catalog,
                "main.arcw",
            )
            .lower()
            .unwrap()
            .program,
        )
        .unwrap(),
    );
    assert!(
        accepted.map_or(true, |product| BundleViewRuntime::try_new_with_awbc(
            product,
            compiled.view_product().text().cloned(),
            awbc
        )
        .is_err()),
        "a typed input must not acquire write authority over readonly state"
    );
}

#[test]
fn retained_text_input_player_batch_changes_then_submits_without_losing_the_handler() {
    let (mut session, initial) = player_session(SOURCE);
    assert_eq!(initial.presentation.text_inputs.len(), 1);
    let control = &initial.presentation.text_inputs[0];
    session
        .queue_text_control_write_backs([
            write(control, "東京", 1, false),
            write(control, "京都", 2, true),
        ])
        .expect("player edit and submit batch");
    let updated = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(updated.diagnostics.is_empty(), "{:?}", updated.diagnostics);
    assert_eq!(labels(&updated.presentation.view), ["京都", "京都"]);
    assert_eq!(updated.text_control_write_backs.len(), 2);
}

fn player_session(source: &str) -> (BundleSession, BundleSessionStep) {
    let bundle = player_bundle(source);
    let mut session = BundleSession::new(&bundle, BundleSessionOptions::default()).unwrap();
    let initial = session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(initial.diagnostics.is_empty(), "{:?}", initial.diagnostics);
    (session, initial)
}

fn player_bundle(source: &str) -> ArcweftBundle {
    let source = source.replace("flow main() -> String { return \"done\" }", "pub action hold(value: String)\nflow main() -> String { let panel = mount(Main()); let event = await receive(hold); return event.value }");
    bundle(&source)
}

const REPLACEMENT_SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
fn input_label(value: String) -> String {
    if value == "start" { "Original" } else { "Edited" }
}
view Main() {
    local state mut draft: String = "start"
    local state mut submitted: String = "none"
    local state count: i64 = 7i64
    local state removed: String = "removed field"
    let label = input_label(draft)
    Column {
        TextField(draft, label = label, target = @input:.stable_field)
            .on_submit(|| { submitted = label; () })
        Button("Finish").on_click(|| hold(value = draft))
        Text(submitted)
        Text(removed)
    }
}
flow main() -> String { return "done" }
"#;

fn compatible_replacement_source() -> String {
    REPLACEMENT_SOURCE
        .replace("Original", "Updated")
        .replace("Edited", "Updated edit")
        .replace("= 7i64", "= 19i64")
        .replace(
            "removed: String = \"removed field\"",
            "added: String = \"new field\"",
        )
        .replace("Text(removed)", "Text(added)")
}

#[test]
fn session_view_replacement_preserves_fields_and_installs_new_handler_capture() {
    let (mut session, initial) = player_session(REPLACEMENT_SOURCE);
    let old_control = &initial.presentation.text_inputs[0];
    assert_eq!(old_control.label.as_deref(), Some("Original"));
    assert_eq!(
        labels(&initial.presentation.view),
        ["none", "removed field"]
    );
    session
        .queue_text_control_write_back(&write(old_control, "京都", 1, true))
        .unwrap();
    let before = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(before.diagnostics.is_empty(), "{:?}", before.diagnostics);
    assert_eq!(
        labels(&before.presentation.view),
        ["Original", "removed field"]
    );

    let next = player_bundle(&compatible_replacement_source());
    let original_fiber = session.current_fiber_generation().unwrap();
    let report = session.hot_swap_bundle(&next).unwrap();
    assert_ne!(report.generation, original_fiber);
    assert_eq!(session.current_fiber_generation(), Some(original_fiber));
    let view = session.presentation();
    assert_eq!(labels(&view.view), ["Original", "new field"]);
    let new_control = view.text_inputs[0].clone();
    assert_eq!(new_control.value, "京都");
    assert_eq!(new_control.label.as_deref(), Some("Updated edit"));
    assert_ne!(old_control.session, new_control.session);
    let replaced = session.presentation().clone();
    assert!(matches!(
        session.queue_text_control_write_back(&write(old_control, "stale", 2, true)),
        Err(BundleSessionError::UnknownTextControlWriteBackTarget { .. })
    ));
    assert_eq!(session.presentation(), &replaced);
    session
        .queue_text_control_write_back(&write(&new_control, "京都", 1, true))
        .unwrap();
    assert_eq!(
        labels(&session.presentation().view),
        ["Updated edit", "new field"]
    );
    let finish = session.presentation().view.mounts[0]
        .events
        .iter()
        .find(|event| event.event() == EventKind::Activate)
        .unwrap();
    session
        .queue_view_handler_invocation(&retained_transition_invocation(finish))
        .unwrap();
    assert_named_action_finishes(&mut session, 3);
}

#[test]
fn session_view_replacement_rejects_changed_live_field_type_atomically() {
    let (mut session, initial) = player_session(REPLACEMENT_SOURCE);
    let control = &initial.presentation.text_inputs[0];
    let before = session.snapshot_session().unwrap();
    let next = player_bundle(
        &compatible_replacement_source()
            .replace("count: i64 = 19i64", "count: String = \"different type\""),
    );
    let error = session.hot_swap_bundle(&next).unwrap_err();
    assert!(
        matches!(error, BundleHotSwapError::ViewReplacement(ref view) if matches!(view.as_ref(),
            ViewProgramReplacementError::Reconcile(ViewMountReconcileError::LocalStateTypeChanged)
        )),
        "{error:?}"
    );
    assert_eq!(session.snapshot_session().unwrap(), before);
    session
        .queue_text_control_write_back(&write(control, "京都", 1, true))
        .unwrap();
    assert_eq!(
        labels(&session.presentation().view),
        ["Original", "removed field"]
    );
}

#[test]
fn session_view_replacement_rejects_changed_construction_abi_atomically() {
    let (mut session, initial) = player_session(REPLACEMENT_SOURCE);
    let before = session.snapshot_session().unwrap();
    let next = player_bundle(
        &compatible_replacement_source()
            .replace("view Main()", "view Main(seed: String = \"seed\")"),
    );
    let error = session.hot_swap_bundle(&next).unwrap_err();
    assert!(
        matches!(error, BundleHotSwapError::ViewFrame { ref diagnostic }
        if diagnostic.code == arcweft_runtime_driver::view_runtime::BundleViewDiagnosticCode::InputType),
        "{error:?}"
    );
    assert_eq!(session.snapshot_session().unwrap(), before);
    let control = &initial.presentation.text_inputs[0];
    session
        .queue_text_control_write_back(&write(control, "京都", 1, true))
        .unwrap();
    assert_eq!(
        labels(&session.presentation().view),
        ["Original", "removed field"]
    );
}

#[test]
fn session_awfb_patch_retires_the_original_view_body_without_restarting() {
    use arcweft_bundle::{
        BundleArtifact,
        container::{BundleSectionKind, BundleView, ReadBudget},
        patch::{BundlePatchArtifact, PatchCompatibility, encode_patch_bundle},
    };
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_runtime_driver::session_save::BundleSessionSaveError;

    let source = r#"
entry cli @entry.main { goto @flow.main }
view Main() {
    local state mut caption: String = "start"
    Column {
        Text("version one")
        TextField(caption, label = "Input", target = @input:.edit)
        Text(caption)
    }
}
flow main() -> String {
    let panel = mount(Main())
    wait(8s)
    return "done"
}
"#;
    let base = bundle(source).to_format_bytes(BundleFormat::Awfb).unwrap();
    let next = bundle(&source.replace("version one", "version two"))
        .to_format_bytes(BundleFormat::Awfb)
        .unwrap();
    let base_view = BundleView::parse(&base, ReadBudget::default()).unwrap();
    let next_view = BundleView::parse(&next, ReadBudget::default()).unwrap();
    let patch = BundlePatchArtifact::from_views(&base_view, &next_view).unwrap();
    let runtime_types = patch
        .manifest
        .compatibility_fingerprints
        .iter()
        .find(|row| row.known_kind == Some(BundleSectionKind::RuntimeTypes))
        .expect("the revised View owns a different retained body type");
    assert_eq!(
        runtime_types.compatibility,
        PatchCompatibility::CodeGenerational
    );
    assert_eq!(
        patch.manifest.compatibility,
        PatchCompatibility::CodeGenerational
    );

    let mut session =
        BundleSession::from_awfb_bytes(&base, BundleSessionOptions::default()).unwrap();
    let step = |session: &mut BundleSession, tick| {
        let output = session.step_with_clock(
            RuntimeClockStep::from_millis(tick, 16).unwrap(),
            BundleStepInput::default(),
        );
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        assert!(!output.finished);
        output
    };
    let initial = step(&mut session, 1);
    let old_control = &initial.presentation.text_inputs[0];
    let old_mount = initial.presentation.view.mounts[0].mount;
    session
        .queue_text_control_write_back(&write(old_control, "京都", 1, false))
        .unwrap();
    assert_eq!(
        labels(&step(&mut session, 2).presentation.view),
        ["version one", "京都"]
    );

    let original = session.current_fiber_generation().unwrap();
    let report = session
        .hot_swap_patch_bytes(&base, &encode_patch_bundle(&patch).unwrap())
        .unwrap();
    assert_ne!(report.generation, original);
    assert_eq!(session.current_fiber_generation(), Some(original));
    assert_eq!(
        session
            .artifact_identity_for_generation(original)
            .unwrap()
            .awfb_container(),
        Some(base_view.artifact_identity())
    );
    assert_eq!(
        session.active_container_artifact_identity(),
        Some(next_view.artifact_identity())
    );
    assert_eq!(session.presentation().view.mounts[0].mount, old_mount);
    assert_eq!(
        labels(&session.presentation().view),
        ["version two", "京都"]
    );
    assert_ne!(
        session.presentation().text_inputs[0].session,
        old_control.session
    );
    assert!(matches!(
        session.queue_text_control_write_back(&write(old_control, "stale", 2, false)),
        Err(BundleSessionError::UnknownTextControlWriteBackTarget { .. })
    ));

    let save = session.export_session_save_bytes().unwrap();
    let current_control = session.presentation().text_inputs[0].clone();
    session
        .queue_text_control_write_back(&write(&current_control, "大阪", 2, false))
        .unwrap();
    assert_eq!(
        labels(&step(&mut session, 3).presentation.view),
        ["version two", "大阪"]
    );
    session
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .unwrap();
    assert_eq!(session.current_fiber_generation(), Some(original));
    assert_eq!(session.presentation().view.mounts[0].mount, old_mount);
    assert_eq!(
        labels(&session.presentation().view),
        ["version two", "京都"]
    );
    assert_eq!(session.export_session_save_bytes().unwrap(), save);

    let options = BundleSessionOptions::default();
    let base_artifact =
        BundleArtifact::from_awfb_view(&base_view, &options.engine_resource_types).unwrap();
    let next_artifact =
        BundleArtifact::from_awfb_view(&next_view, &options.engine_resource_types).unwrap();
    let save_options = arcweft_save::SaveDecodeOptions::default();
    let mut visited = false;
    let missing = BundleSession::from_session_save_artifacts_with_value_validator(
        &next_artifact,
        &[],
        options.clone(),
        &save,
        &save_options,
        |_| {
            visited = true;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(
        matches!(missing, BundleSessionSaveError::MissingGenerationArtifact { generation, artifact }
        if generation == original && artifact == base_artifact.artifact_identity())
    );
    assert!(!visited);

    let wire = arcweft_save::SaveEnvelope::decode_bytes(&save, &save_options).unwrap();
    let mut payload: serde_json::Value = serde_json::from_slice(&wire.payload).unwrap();
    payload["generation"]["retired_artifacts"][0]["artifact"] =
        payload["generation"]["artifact"].clone();
    let forged = arcweft_save::SaveEnvelope::new(
        wire.schema_id,
        wire.schema_version,
        wire.codec_id,
        serde_json::to_vec(&payload).unwrap(),
    )
    .encode_bytes()
    .unwrap();
    assert!(matches!(
        session.import_session_save_bytes_with_value_validator(&forged, &save_options, |_| {
            visited = true;
            Ok(())
        }),
        Err(BundleSessionSaveError::GenerationMismatch {
            field: "retired_artifacts",
            ..
        })
    ));
    assert!(!visited);
    assert_eq!(session.export_session_save_bytes().unwrap(), save);

    let mut cold = BundleSession::from_session_save_artifacts(
        &next_artifact,
        &[&base_artifact],
        options,
        &save,
        &save_options,
    )
    .unwrap();
    assert_eq!(cold.export_session_save_bytes().unwrap(), save);
    assert_eq!(cold.current_fiber_generation(), Some(original));
    assert_eq!(cold.presentation().view.mounts[0].mount, old_mount);
    assert_eq!(labels(&cold.presentation().view), ["version two", "京都"]);
    let resumed = cold.step_with_clock(
        RuntimeClockStep::from_millis(3, 8_000).unwrap(),
        BundleStepInput::default(),
    );
    assert!(resumed.diagnostics.is_empty(), "{:?}", resumed.diagnostics);
    assert_eq!(
        resumed.fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("done".into()))
    );
    assert!(resumed.presentation.view.mounts.is_empty());
}

#[test]
fn session_view_replacement_preserves_nested_mount_after_unrelated_insert() {
    let source = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String { return "done" }
view Child(initial: String) {
    local state mut caption: String = initial
    Column {
        TextField(caption, label = "Nested", target = @input:.nested)
        Text(caption)
    }
}
view Main() {
    Column {
        Child("start")
    }
}
"#;
    let (mut session, initial) = player_session(source);
    let child = initial
        .presentation
        .view
        .mounts
        .iter()
        .find(|mount| mount.view.as_str() == "view.Child")
        .unwrap();
    let control = &child.text_inputs[0];
    session
        .queue_text_control_write_back(&write(control, "京都", 1, false))
        .unwrap();
    let before_swap = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(
        before_swap.diagnostics.is_empty(),
        "{:?}",
        before_swap.diagnostics
    );
    let save_options = arcweft_save::SaveDecodeOptions::default();
    let original_save = session.export_session_save_bytes().unwrap();
    let wire = arcweft_save::SaveEnvelope::decode_bytes(&original_save, &save_options).unwrap();
    let mut payload: serde_json::Value = serde_json::from_slice(&wire.payload).unwrap();
    let child_row = payload["view_runtime"]["mounts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["owner"]["view"] == "view.Child")
        .unwrap();
    child_row["path"][0]["site"] = serde_json::to_value([0x7f_u8; 32]).unwrap();
    let tampered = arcweft_save::SaveEnvelope::new(
        wire.schema_id,
        wire.schema_version,
        wire.codec_id,
        serde_json::to_vec(&payload).unwrap(),
    );
    let mut visited = false;
    let error = session
        .import_session_save_bytes_with_value_validator(
            &tampered.encode_bytes().unwrap(),
            &save_options,
            |_| {
                visited = true;
                Ok(())
            },
        )
        .unwrap_err();
    assert!(
        matches!(error, arcweft_runtime_driver::session_save::BundleSessionSaveError::ViewRuntime { ref message }
        if message.contains("has no accepted occurrence at path")),
        "{error:?}"
    );
    assert!(
        !visited,
        "invalid occurrence was rejected while all values were inert"
    );
    assert_eq!(session.export_session_save_bytes().unwrap(), original_save);
    let next = player_bundle(&source.replace(
        "Child(\"start\")",
        "Text(\"prefix\")\n        Child(\"start\")",
    ));
    session.hot_swap_bundle(&next).unwrap();
    let current = session
        .presentation()
        .view
        .mounts
        .iter()
        .find(|mount| mount.view == child.view)
        .unwrap();
    assert_eq!(current.text_inputs[0].value, "京都");
    assert_eq!(current.mount, child.mount);
    assert_ne!(current.text_inputs[0].session, control.session);
}

#[test]
fn session_view_replacement_preserves_repeat_fields_after_reorder_and_offset_change() {
    let source = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String { return "done" }
view Main() {
    let values = ["left", "right"]
    Column {
        Column { Text("header") }
        for item in values key = item {
            local state mut caption: String = item
            TextField(caption, label = item, target = @input:.cell)
        }
    }
}
"#;
    let (mut session, initial) = player_session(source);
    let [left, right] = initial.presentation.text_inputs.as_slice() else {
        panic!("two keyed controls");
    };
    assert_eq!(left.label.as_deref(), Some("left"));
    assert_eq!(right.label.as_deref(), Some("right"));
    session
        .queue_text_control_write_back(&write(right, "京都", 1, false))
        .unwrap();
    let before_swap = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(
        before_swap.diagnostics.is_empty(),
        "{:?}",
        before_swap.diagnostics
    );
    let replacement = source
        .replace("[\"left\", \"right\"]", "[\"right\", \"left\"]")
        .replace(
            "Column { Text(\"header\") }",
            "Column { Text(\"header\"); Text(\"prefix\") }",
        );
    session
        .hot_swap_bundle(&player_bundle(&replacement))
        .unwrap();
    let [new_right, new_left] = session.presentation().text_inputs.as_slice() else {
        panic!("two keyed controls after replacement");
    };
    assert_eq!(new_right.label.as_deref(), Some("right"));
    assert_eq!(new_right.value, "京都");
    assert_eq!(new_right.target, right.target);
    assert_ne!(new_right.session, right.session);
    assert_eq!(new_left.label.as_deref(), Some("left"));
    assert_eq!(new_left.value, "left");
    assert_eq!(new_left.target, left.target);
}

#[test]
fn retained_text_input_player_orders_click_change_and_submit_before_the_next_step() {
    let source = SOURCE.replace("Column {", "Column { Button(\"click\").on_click(|| { submitted = \"clicked\"; () })")
        .replace(".on_submit(|| { submitted = caption; () })", ".on_change(|| { submitted = match submitted == \"clicked\" { true => \"changed\", false => \"missing click\" }; () }).on_submit(|| { submitted = match submitted == \"changed\" { true => \"both\", false => \"missing change\" }; () })");
    let (mut session, initial) = player_session(&source);
    let before_click = session.snapshot_session().unwrap();
    let click = initial.presentation.view.mounts[0]
        .events
        .iter()
        .find(|event| event.event() == EventKind::Activate)
        .unwrap();
    session
        .queue_view_handler_invocation(&retained_transition_invocation(click))
        .unwrap();
    let after_click = session.snapshot_session().unwrap();
    assert_eq!(
        after_click.runtime, before_click.runtime,
        "UI refresh does not advance session clocks or sequences"
    );
    assert_eq!(
        after_click.executor, before_click.executor,
        "UI refresh executes no flow operations"
    );
    assert_eq!(labels(&after_click.presentation.view), ["first", "clicked"]);
    let control = &initial.presentation.text_inputs[0];
    session
        .queue_text_control_write_backs([
            write(control, "東京", 1, false),
            write(control, "京都", 2, true),
        ])
        .unwrap();
    let updated = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(updated.diagnostics.is_empty(), "{:?}", updated.diagnostics);
    assert_eq!(labels(&updated.presentation.view), ["京都", "both"]);
    assert_eq!(updated.text_control_write_backs.len(), 2);
}

#[test]
fn retained_text_input_player_handler_failure_preserves_the_complete_session() {
    let source = SOURCE.replace("submitted = caption; ()", "let divisor = match caption == \"bad\" { true => 0i64, false => 1i64 }; let quotient = 1i64 / divisor; submitted = caption; ()");
    let (mut session, initial) = player_session(&source);
    let control = &initial.presentation.text_inputs[0];
    let before = session.snapshot_session().unwrap();
    assert!(
        session
            .queue_text_control_write_back(&write(control, "bad", 1, true))
            .is_err()
    );
    assert_eq!(
        session.snapshot_session().unwrap(),
        before,
        "rejected input changes no executor, View, presentation, queue, or clock"
    );
    session
        .queue_text_control_write_back(&write(control, "good", 1, true))
        .unwrap();
    let updated = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(updated.diagnostics.is_empty(), "{:?}", updated.diagnostics);
    assert_eq!(labels(&updated.presentation.view), ["good", "good"]);
    assert_eq!(updated.text_control_write_backs.len(), 1);
}

#[test]
fn retained_text_input_publishes_a_named_action_with_state() {
    let source = SOURCE.replace(
        "submitted = caption; ()",
        "submitted = caption; hold(value = caption)",
    );
    let (mut session, initial) = player_session(&source);
    let control = &initial.presentation.text_inputs[0];
    session
        .queue_text_control_write_back(&write(control, "京都", 1, true))
        .unwrap();
    assert_eq!(labels(&session.presentation().view), ["京都", "京都"]);
    assert!(matches!(
        session.export_session_save_bytes(),
        Err(arcweft_runtime_driver::session_save::BundleSessionSaveError::NonQuiescent { .. })
    ));
    assert_named_action_finishes(&mut session, 2);
}

#[test]
fn retained_text_input_click_action_mailbox_survives_session_wire_restore() {
    let source = SOURCE.replace(
        "Column {",
        "Column { Button(\"Send\").on_click(|| { submitted = caption; hold(value = caption) })",
    );
    let (mut session, initial) = player_session(&source);
    session
        .queue_text_control_write_back(&write(
            &initial.presentation.text_inputs[0],
            "京都",
            1,
            false,
        ))
        .unwrap();
    let changed = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(changed.diagnostics.is_empty(), "{:?}", changed.diagnostics);
    let before = session.snapshot_session().unwrap();
    let click = changed.presentation.view.mounts[0]
        .events
        .iter()
        .find(|event| event.event() == EventKind::Activate)
        .unwrap();
    session
        .queue_view_handler_invocation(&retained_transition_invocation(click))
        .unwrap();
    let after = session.snapshot_session().unwrap();
    assert_eq!(
        after.runtime, before.runtime,
        "Action ingress does not advance the session clock"
    );
    assert_eq!(labels(&after.presentation.view), ["京都", "京都"]);
    let bytes = session.export_session_save_bytes().unwrap();
    session
        .import_session_save_bytes(&bytes, &Default::default())
        .unwrap();
    assert_named_action_finishes(&mut session, 3);
}

fn assert_named_action_finishes(session: &mut BundleSession, first_tick: u64) {
    for tick in first_tick..first_tick + 64 {
        let step = session.step_with_clock(
            RuntimeClockStep::from_millis(tick, 16).unwrap(),
            BundleStepInput::default(),
        );
        assert!(step.diagnostics.is_empty(), "{:?}", step.diagnostics);
        assert!(step.requested_host_calls.is_empty());
        if step.finished {
            assert_eq!(
                step.fiber_status,
                arcweft_core::engine::FlowFiberStatus::Done(
                    arcweft_core::engine::FlowExit::Return("京都".into())
                )
            );
            return;
        }
    }
    panic!("the typed mailbox must resume the waiting receive");
}

#[test]
fn named_action_without_an_execution_session_keeps_view_state_and_leases() {
    let source = SOURCE
        .replace("entry cli", "pub action submit(value: String)\nentry cli")
        .replace(
            "submitted = caption; ()",
            "submitted = caption; submit(value = caption)",
        );
    let (mut runtime, handle) = runtime(&source);
    let initial = frame(&mut runtime, &handle);
    let before = runtime.snapshot().unwrap();
    let rejected = dispatch(
        &mut runtime,
        &write(&initial.mounts[0].text_inputs[0], "京都", 1, true),
    );
    assert_eq!(
        rejected.unwrap_err(),
        arcweft_runtime_driver::view_runtime::BundleViewEventDispatchError::ActionContextRequired
    );
    assert_eq!(runtime.snapshot().unwrap(), before);
    let retry = frame(&mut runtime, &handle);
    assert_eq!(labels(&retry), ["first", "none"]);
    assert_eq!(retry.mounts[0].text_inputs, initial.mounts[0].text_inputs);
}

#[test]
fn named_action_bundle_rejects_a_substituted_payload_role() {
    let source = SOURCE
        .replace("entry cli", "pub action submit(value: String)\nentry cli")
        .replace(
            "submitted = caption; ()",
            "submitted = caption; submit(value = caption)",
        );
    let mut artifact = bundle(&source);
    let program = artifact.view_program.as_mut().unwrap();
    let main = program
        .definitions
        .iter()
        .find(|definition| definition.public_id.as_str() == "view.Main")
        .expect("the original authored View");
    let body = &program.instructions[usize::try_from(main.body.start_instruction).unwrap()
        ..usize::try_from(main.body.end_instruction).unwrap()];
    let handlers = body
        .iter()
        .filter_map(|instruction| match instruction {
            ViewProgramInstruction::BindHandler { handler, .. } => Some(handler.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [original_handler] = handlers.as_slice() else {
        panic!("the original View binds exactly its submit handler");
    };
    let handler = program
        .handlers
        .iter_mut()
        .find(|handler| &handler.program == original_handler)
        .expect("the originally bound event-time handler");
    let arcweft_view::ViewHandlerResultRole::StateTransition { writes, .. } = handler.result.role()
    else {
        panic!("event-time Action")
    };
    handler.result = arcweft_view::ViewHandlerResult::new(
        arcweft_view::ViewHandlerResultRole::StateTransition {
            value: arcweft_view::ViewHandlerTransitionValueRole::Action {
                payload_type: arcweft_view::ViewHandlerValueTypeId::from_semantic_digest(
                    [0xa5; 32],
                ),
            },
            writes: writes.clone(),
        },
        handler.result.value_type(),
    );
    assert!(
        artifact
            .to_format_bytes(BundleFormat::Awfb)
            .map_or(true, |bytes| ArcweftBundle::from_format_slice(
                BundleFormat::Awfb,
                &bytes
            )
            .is_err()),
        "the role cannot substitute the verified result's original Action type"
    );
}

#[test]
fn named_action_core_capacity_refusal_keeps_the_complete_session_and_retry() {
    let source = SOURCE
        .replace("entry cli", "pub action huge(value: String, a: String, b: String, c: String)\nentry cli")
        .replace("Column {", "local state mut count: i64 = 0i64; Column { Button(\"Queue\").on_click(|| { count = count + 1i64; huge(value = caption, a = caption, b = caption, c = caption) })")
        .replace("Text(caption)", "Text(match count { 0i64 => \"zero\", 1i64 => \"one\", 2i64 => \"two\", _ => \"unexpected\" })");
    let (mut session, initial) = player_session(&source);
    let text = "x".repeat(
        arcweft_core::entry::RuntimeSchemaLimits::engine_default().max_string_bytes as usize,
    );
    session
        .queue_text_control_write_back(&write(
            &initial.presentation.text_inputs[0],
            &text,
            1,
            false,
        ))
        .unwrap();
    let changed = session.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(changed.diagnostics.is_empty(), "{:?}", changed.diagnostics);
    let click = retained_transition_invocation(
        changed.presentation.view.mounts[0]
            .events
            .iter()
            .find(|event| event.event() == EventKind::Activate)
            .unwrap(),
    );
    session.queue_view_handler_invocation(&click).unwrap();
    let before = session.snapshot_session().unwrap();
    assert_eq!(labels(&before.presentation.view), ["one", "none"]);
    let refused = retained_transition_invocation(
        session.presentation().view.mounts[0]
            .events
            .iter()
            .find(|event| event.event() == EventKind::Activate)
            .unwrap(),
    );
    let error = session.queue_view_handler_invocation(&refused).unwrap_err();
    assert!(matches!(error,
        arcweft_runtime_driver::view_runtime::BundleViewEventDispatchError::ActionEmission {
            source: arcweft_core::executor::RuntimeActionEmissionError::Value(source),
        } if matches!(*source, arcweft_core::value::AwbcRuntimeValueSnapshotError::Resource(
            arcweft_core::entry::RuntimeSchemaError::BudgetExceeded { budget: "encoded_bytes" }
        ))
    ));
    assert_eq!(
        session.snapshot_session().unwrap(),
        before,
        "Core refusal changes neither mailbox, View state, leases, projection nor session clocks"
    );
    let retry = write(&session.presentation().text_inputs[0], "retry", 2, false);
    session.queue_text_control_write_back(&retry).unwrap();
    let changed = session.step_with_clock(
        RuntimeClockStep::from_millis(3, 16).unwrap(),
        BundleStepInput::default(),
    );
    assert!(changed.diagnostics.is_empty(), "{:?}", changed.diagnostics);
    let click = retained_transition_invocation(
        changed.presentation.view.mounts[0]
            .events
            .iter()
            .find(|event| event.event() == EventKind::Activate)
            .unwrap(),
    );
    session.queue_view_handler_invocation(&click).unwrap();
    assert_eq!(labels(&session.presentation().view), ["two", "none"]);
}

#[test]
fn authored_target_ids_reach_text_controls_style_nodes_and_event_routes() {
    let source = SOURCE.replace("Column {", "Column(target = @view:.feedback_panel) { Button(\"Send\", target = @button:.send).on_click(|| { submitted = caption; () })")
        .replace("TextField(caption, label = \"Feedback\")", "TextField(caption, label = \"Feedback\", target = @input:.feedback)");
    let (mut runtime, handle) = runtime(&source);
    let initial = frame(&mut runtime, &handle);
    let mount = &initial.mounts[0];
    let input_target = mount.scoped_id("input.feedback");
    let button_target = mount.scoped_id("button.send");
    assert_eq!(mount.text_inputs[0].target, input_target);
    for target in ["view.feedback_panel", "input.feedback", "button.send"] {
        assert_eq!(
            mount
                .style_nodes
                .iter()
                .filter(|node| matches!(
                    &node.kind,
                    arcweft_runtime_driver::view_runtime::BundleViewStyleNodeKind::Element {
                        target: Some(id), ..
                    } if id == target
                ))
                .count(),
            1,
            "the authored target must identify exactly one style node: {target}"
        );
    }
    let click = mount
        .events
        .iter()
        .find(|event| event.event() == EventKind::Activate)
        .unwrap();
    assert_eq!(click.target().id().as_str(), button_target);
    dispatch(
        &mut runtime,
        &write(&mount.text_inputs[0], "東京", 1, false),
    )
    .unwrap();
    let changed = frame(&mut runtime, &handle);
    let click = changed.mounts[0]
        .events
        .iter()
        .find(|event| event.event() == EventKind::Activate)
        .unwrap();
    runtime
        .dispatch_invocation(&retained_transition_invocation(click))
        .unwrap();
    let submitted = frame(&mut runtime, &handle);
    assert_eq!(labels(&submitted), ["東京", "東京"]);
}

#[test]
fn authored_target_ids_reject_dynamic_wrong_typed_and_repeated_arguments() {
    for target in [
        "target = caption",
        "target = 42",
        "target = true",
        "target = @input:.one, target = @input:.two",
    ] {
        let source = SOURCE.replace(
            "TextField(caption, label = \"Feedback\")",
            &format!("TextField(caption, label = \"Feedback\", {target})"),
        );
        let error = project_view_fixture_with_entry(&source, "arcweft-test://target-rejection")
            .compile()
            .expect_err("invalid target must not publish a product");
        assert!(!error.diagnostics().is_empty(), "{target}: {error:?}");
    }
}

#[test]
fn authored_target_ids_reject_colliding_elements_before_publication() {
    let source = SOURCE
        .replace("Column {", "Column(target = @input:.feedback) {")
        .replace(
            "TextField(caption, label = \"Feedback\")",
            "TextField(caption, label = \"Feedback\", target = @input:.feedback)",
        );
    assert!(
        project_view_fixture_with_entry(&source, "arcweft-test://target-collision")
            .compile()
            .is_err(),
        "a container and input cannot publish the same target"
    );
}

#[test]
fn authored_target_ids_reject_a_forged_collision_in_bundle_admission() {
    let compiled =
        project_view_fixture_with_entry(SOURCE, "arcweft-test://target-bundle-collision")
            .compile()
            .unwrap();
    let product = compiled.view_product().product();
    let mut forged = product.program().unwrap().resource().clone();
    let mut original = None;
    for instruction in &mut forged.instructions {
        if let ViewProgramInstruction::OpenElement {
            target: Some(target),
            ..
        } = instruction
        {
            match &original {
                None => original = Some(target.clone()),
                Some(original) => {
                    target.clone_from(original);
                    break;
                }
            }
        }
    }
    assert!(forged.encode_canonical_section().is_err());
    assert!(
        ValidatedViewProduct::try_new(
            Some(product.source_map().clone()),
            Some(forged),
            product.style().map(|style| style.resource().clone()),
            ViewProductValidationLimits::default(),
        )
        .is_err()
    );
}

#[test]
fn authored_input_policies_reach_decoded_controls_and_cold_restore() {
    use arcweft_presentation::text_input::{EnterKeyHint, TextInputPurpose};
    let cases = TextInputPurpose::ALL
        .into_iter()
        .map(|purpose| (purpose, EnterKeyHint::Send))
        .chain(
            EnterKeyHint::ALL
                .into_iter()
                .filter(|hint| *hint != EnterKeyHint::Send)
                .map(|hint| (TextInputPurpose::Search, hint)),
        );
    for (purpose, hint) in cases {
        let source = SOURCE.replace(
            "TextField(caption, label = \"Feedback\")",
            &format!(
                "TextField(caption, label = \"Feedback\", purpose = .{}, enter_key = .{})",
                purpose.source_name(),
                hint.source_name()
            ),
        );
        let (mut runtime, handle) = runtime(&source);
        let initial = frame(&mut runtime, &handle);
        assert_eq!(initial.mounts[0].text_inputs[0].options.purpose, purpose);
        assert_eq!(initial.mounts[0].text_inputs[0].options.enter_key, hint);
        let saved = runtime.snapshot().unwrap();
        runtime
            .restore(&saved, std::slice::from_ref(&handle))
            .unwrap();
        let restored = frame(&mut runtime, &handle);
        assert_eq!(restored.mounts[0].text_inputs[0].options.purpose, purpose);
        assert_eq!(restored.mounts[0].text_inputs[0].options.enter_key, hint);
    }
}

#[test]
fn authored_input_policies_reject_wrong_domains_dynamic_values_and_unknown_members() {
    for arguments in [
        "purpose = .done",
        "purpose = .serch",
        "purpose = .Search",
        "purpose = caption",
        "purpose = \"search\"",
        "enter_key = .email",
        "enter_key = .snd",
        "enter_key = caption",
        "enter_key = 42",
        "enter_key = .send, enter_key = .done",
    ] {
        let source = SOURCE.replace(
            "TextField(caption, label = \"Feedback\")",
            &format!("TextField(caption, label = \"Feedback\", {arguments})"),
        );
        assert!(
            project_view_fixture_with_entry(&source, "arcweft-test://input-policy-rejection")
                .compile()
                .is_err(),
            "{arguments}"
        );
    }
    let source = SOURCE.replace(
        "TextField(caption, label = \"Feedback\")",
        "Button(\"Send\", purpose = .search)",
    );
    assert!(
        project_view_fixture_with_entry(&source, "arcweft-test://input-policy-kind")
            .compile()
            .is_err()
    );
}

#[test]
fn authored_input_policy_hints_preserve_kind_privacy_and_atomic_submit() {
    use arcweft_presentation::text_input::{EnterKeyHint, TextInputPurpose};
    for (widget, purpose) in [
        ("TextField", TextInputPurpose::Password),
        ("SecureField", TextInputPurpose::Pin),
    ] {
        let source = SOURCE.replace(
            "TextField(caption, label = \"Feedback\")",
            &format!(
                "{widget}(caption, label = \"Feedback\", purpose = .{}, enter_key = .send)",
                purpose.source_name()
            ),
        );
        let (mut runtime, handle) = runtime(&source);
        let initial = frame(&mut runtime, &handle);
        let control = &initial.mounts[0].text_inputs[0];
        assert_eq!(control.options.purpose, purpose);
        assert_eq!(control.options.enter_key, EnterKeyHint::Send);
        assert_eq!(
            control.options.secure_policy.is_secure(),
            widget == "SecureField"
        );
        let before = runtime.snapshot().unwrap();
        let wrong = TextControlWriteBack::submit(
            InteractionTarget::new(PublicId::try_new(&control.target).unwrap()),
            TextInputSessionId(control.session),
            if control.kind.is_secure() {
                TextControlValue::plain("東京")
            } else {
                TextControlValue::sensitive("東京")
            },
            TextRange::new(TextByteOffset(0), TextByteOffset(0)),
            TextRevision(1),
        );
        assert!(dispatch(&mut runtime, &wrong).is_err());
        assert_eq!(runtime.snapshot().unwrap(), before);
        dispatch(&mut runtime, &write(control, "京都", 1, true)).unwrap();
        assert_eq!(labels(&frame(&mut runtime, &handle)), ["京都", "京都"]);
    }
}
