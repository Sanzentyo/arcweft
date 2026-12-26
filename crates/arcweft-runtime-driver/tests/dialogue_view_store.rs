use arcweft_character::id::CharacterId;
use arcweft_core::{
    plan::RuntimeLineId,
    runtime_id::{DialogueActivationId, RuntimeDialogueContentPlanId, RuntimePersistentFiberId},
};
use arcweft_dialogue::InlineFailurePolicy;
use arcweft_id::TextKey;
use arcweft_render_text::{RuntimeLineContext, resolve_frame_with_template};
use arcweft_runtime_driver::dialogue::{DialoguePresentationOperation, DialoguePresentationStore};
use arcweft_source::{ProductSourceRef, SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::{
    CharacterDialoguePresentationConfig, DialogueContentFragmentTemplate, DialogueContentSpec,
    DialoguePresentationCharacter, LineDisplayFrame, RichTextDocument, RichTextNode,
};

mod support;

fn line_id(value: &str) -> RuntimeLineId {
    RuntimeLineId::from_runtime_line_value(value).expect("test line ID is valid")
}

fn activation(occurrence: u64) -> DialogueActivationId {
    activation_on(1, occurrence)
}

fn activation_on(fiber: u64, occurrence: u64) -> DialogueActivationId {
    DialogueActivationId::new(
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x47; 32])
            .expect("fixture artifact"),
        RuntimePersistentFiberId::from_allocated(fiber),
        serde_json::from_value::<RuntimeDialogueContentPlanId>(serde_json::json!(1))
            .expect("fixture content identity"),
        occurrence,
    )
}

fn source_ref() -> ProductSourceRef {
    let manifest = SourceDocument::try_new(
        SourceDocumentId::try_new("runtime-driver-dialogue-view-store-test").expect("document ID"),
        SourceName::Memory,
        "test manifest",
    )
    .expect("test document");
    ProductSourceRef::try_for_identity(manifest.identity()).expect("product source identity")
}

fn runtime_context(view: &str) -> RuntimeLineContext {
    RuntimeLineContext::new(
        Vec::new(),
        DialoguePresentationCharacter {
            id: CharacterId::try_new("character.narrator").expect("character identity"),
            display_name: "Narrator".to_owned(),
        },
        CharacterDialoguePresentationConfig::standalone(
            arcweft_id::view::ViewId::try_new(view).expect("test View ID is valid"),
            InlineFailurePolicy::FailLine,
        ),
        Vec::new(),
    )
}

fn resolved_frame(line: &str, view: &str, text: &str) -> LineDisplayFrame {
    let template = DialogueContentFragmentTemplate::try_new_canonical(
        arcweft_core::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0).unwrap(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        RichTextDocument::new(vec![RichTextNode::Text {
            text: text.to_owned(),
        }]),
    )
    .expect("dialogue template");
    let spec = DialogueContentSpec::try_new(
        line_id(line),
        arcweft_text_model::DialogueLineIdOrigin::ExplicitAbsolute,
        TextKey::try_new(line.replace("line.", "text.")).expect("text key"),
        &template,
        support::character_plan("character.narrator"),
        arcweft_text_model::DialoguePresentationSnapshot::new(
            support::dialogue_profile(),
            support::dialogue_profile_revision(),
        ),
        source_ref(),
    )
    .expect("dialogue spec");
    let content = arcweft_core::value::RuntimeDialogueContentValue::try_new(
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x71; 32])
            .expect("fixture artifact"),
        template.id(),
        template.digest(),
        [],
    )
    .expect("fixture Content envelope");
    resolve_frame_with_template(&spec, &template, &content, &runtime_context(view))
        .expect("final dialogue content resolves with explicit runtime context")
}

#[test]
fn same_view_history_mounts_only_its_active_occurrence() {
    let mut store = DialoguePresentationStore::default();
    store
        .apply_operations(&[
            DialoguePresentationOperation::append(
                activation(0),
                resolved_frame("line.first", "view.Dialogue", "first"),
            ),
            DialoguePresentationOperation::append(
                activation(1),
                resolved_frame("line.second", "view.Dialogue", "second"),
            ),
        ])
        .expect("ordered operations apply");

    let dialogue = store
        .get_by_owner(activation(0).owner_fiber())
        .expect("dialogue View presentation exists");
    assert_eq!(
        dialogue
            .entries()
            .iter()
            .map(|entry| entry.frame().text.as_str())
            .collect::<Vec<_>>(),
        vec!["first", "second"]
    );
    let inputs = store.view_inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].handle.as_str(), "dialogue.1");
    assert_eq!(inputs[0].view.as_str(), "view.Dialogue");
    assert!(inputs[0].state.primary_action.target.is_none());

    store
        .synchronize_waiting_activation(Some(&activation(0)))
        .expect("runtime waiting activation selects its retained entry");
    let dialogue = store
        .get_by_owner(activation(0).owner_fiber())
        .expect("dialogue View presentation remains retained");
    assert_eq!(dialogue.active_entry_id(), Some(dialogue.entries()[0].id()));
    assert!(dialogue.entries()[0].is_waiting_for_advance());
    assert!(!dialogue.entries()[1].is_waiting_for_advance());
    let inputs = store.view_inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].handle.as_str(), "dialogue.0");
    assert_eq!(
        inputs[0].state.primary_action.target,
        dialogue.advance_target()
    );
}

#[test]
fn unknown_waiting_activation_is_rejected_without_mutating_the_store() {
    let mut store = DialoguePresentationStore::default();
    store
        .apply_operations(&[DialoguePresentationOperation::append(
            activation(10),
            resolved_frame("line.only", "view.Dialogue", "only"),
        )])
        .expect("dialogue append applies");
    let retained = activation(10);
    store
        .synchronize_waiting_activation(Some(&retained))
        .expect("retained activation selects its entry");
    let before = store.clone();
    let unknown = activation(11);

    let error = store
        .synchronize_waiting_activation(Some(&unknown))
        .expect_err("unknown activation must fail closed");

    assert_eq!(
        error,
        arcweft_runtime_driver::dialogue::DialoguePresentationStoreError::UnknownActivation {
            activation: unknown,
        }
    );
    assert_eq!(store, before);
}

#[test]
fn changing_view_retires_the_old_mount_without_discarding_fiber_history() {
    let mut store = DialoguePresentationStore::default();
    let first = activation(0);
    let second = activation(1);
    store
        .apply_operations(&[DialoguePresentationOperation::append(
            first,
            resolved_frame("line.first", "view.MainDialogue", "first"),
        )])
        .unwrap();
    store.synchronize_waiting_activation(Some(&first)).unwrap();
    let first_dialogue = store.get_by_owner(first.owner_fiber()).unwrap();
    let presentation_id = first_dialogue.id();
    let first_target = first_dialogue.advance_target().unwrap();

    store
        .apply_operations(&[
            DialoguePresentationOperation::append(
                second,
                resolved_frame("line.second", "view.SideDialogue", "second"),
            ),
            DialoguePresentationOperation::append(
                activation_on(2, 0),
                resolved_frame("line.third", "view.SideDialogue", "independent"),
            ),
        ])
        .unwrap();
    store.synchronize_waiting_activation(Some(&second)).unwrap();
    let dialogue = store.get_by_owner(first.owner_fiber()).unwrap();
    assert_eq!(dialogue.id(), presentation_id);
    assert_eq!(dialogue.entries().len(), 2);
    assert_eq!(dialogue.entries()[0].frame().text, "first");
    assert!(!dialogue.entries()[0].is_waiting_for_advance());
    assert_eq!(dialogue.active_entry().unwrap().frame().text, "second");
    assert_ne!(dialogue.advance_target().unwrap(), first_target);
    let inputs = store.view_inputs();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].handle.as_str(), "dialogue.1");
    assert_eq!(inputs[1].handle.as_str(), "dialogue.2");
    assert!(
        inputs
            .iter()
            .all(|input| input.view.as_str() == "view.SideDialogue")
    );

    let snapshot =
        DialoguePresentationStore::<arcweft_text_model::LineDisplayFrameSnapshot>::from_live(
            &store, None, None,
        )
        .unwrap();
    let encoded = serde_json::to_vec(&snapshot).unwrap();
    let restored: DialoguePresentationStore<arcweft_text_model::LineDisplayFrameSnapshot> =
        serde_json::from_slice(&encoded).unwrap();
    assert_eq!(restored.into_live(None, None).unwrap(), store);
    let mut forged = serde_json::to_value(snapshot).unwrap();
    forged["owners"]["1"] = serde_json::json!(1);
    assert!(
        serde_json::from_value::<
            DialoguePresentationStore<arcweft_text_model::LineDisplayFrameSnapshot>,
        >(forged)
        .unwrap()
        .into_live(None, None)
        .is_err()
    );
}

#[test]
fn authored_view_definitions_keep_independent_order_and_revisions() {
    let mut store = DialoguePresentationStore::default();
    store
        .apply_operations(&[
            DialoguePresentationOperation::append(
                activation(2),
                resolved_frame("line.main.first", "view.MainDialogue", "main-1"),
            ),
            DialoguePresentationOperation::append(
                activation_on(2, 3),
                resolved_frame("line.side.first", "view.SideDialogue", "side-1"),
            ),
            DialoguePresentationOperation::append(
                activation(4),
                resolved_frame("line.main.second", "view.MainDialogue", "main-2"),
            ),
        ])
        .expect("initial operations apply");

    let main_target = RuntimePersistentFiberId::from_allocated(1);
    let side_target = RuntimePersistentFiberId::from_allocated(2);
    let main = store.get_by_owner(main_target).expect("main dialogue View");
    let side = store.get_by_owner(side_target).expect("side dialogue View");
    let main_id = main.id();
    let side_id = side.id();
    assert_eq!(main.revision().get(), 2);
    assert_eq!(side.revision().get(), 1);
    assert_eq!(
        main.entries()
            .iter()
            .map(|entry| entry.id().get())
            .collect::<Vec<_>>(),
        vec![0, 2]
    );
    assert_eq!(side.entries()[0].id().get(), 1);
    let inputs = store.view_inputs();
    assert_eq!(inputs.len(), 2);
    assert_ne!(inputs[0].handle, inputs[1].handle);

    store
        .apply_operations(&[
            DialoguePresentationOperation::replace(
                activation_on(2, 5),
                resolved_frame("line.side.second", "view.SideDialogue", "side-2"),
            ),
            DialoguePresentationOperation::clear(main_target),
            DialoguePresentationOperation::append(
                activation(6),
                resolved_frame("line.main.third", "view.MainDialogue", "main-3"),
            ),
        ])
        .expect("replace, clear, and append apply in order");

    let main = store.get_by_owner(main_target).expect("main dialogue View");
    let side = store.get_by_owner(side_target).expect("side dialogue View");
    assert_eq!(main.id(), main_id);
    assert_eq!(main.revision().get(), 4);
    assert_eq!(main.entries()[0].id().get(), 4);
    assert_eq!(main.entries()[0].frame().text, "main-3");
    assert_eq!(side.id(), side_id);
    assert_eq!(side.revision().get(), 2);
    assert_eq!(side.entries()[0].id().get(), 3);
    assert_eq!(side.entries()[0].frame().text, "side-2");
}

#[test]
fn store_round_trip_does_not_reuse_occurrence_identity() {
    let mut store = DialoguePresentationStore::default();
    store
        .apply_operations(&[DialoguePresentationOperation::append(
            activation(7),
            resolved_frame("line.before", "view.MainDialogue", "before"),
        )])
        .expect("initial append applies");
    let inert =
        DialoguePresentationStore::<arcweft_text_model::LineDisplayFrameSnapshot>::from_live(
            &store, None, None,
        )
        .unwrap();
    let bytes = serde_json::to_vec(&inert).expect("snapshot encodes");
    let restored: DialoguePresentationStore<arcweft_text_model::LineDisplayFrameSnapshot> =
        serde_json::from_slice(&bytes).expect("snapshot decodes");
    let mut restored = restored.into_live(None, None).unwrap();
    restored.validate().expect("restored store validates");

    restored
        .apply_operations(&[DialoguePresentationOperation::append(
            activation_on(2, 8),
            resolved_frame("line.after", "view.SideDialogue", "after"),
        )])
        .expect("post-restore append applies");

    let inputs = restored.view_inputs();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].handle.as_str(), "dialogue.0");
    assert_eq!(inputs[1].handle.as_str(), "dialogue.1");
}

#[test]
fn snapshot_with_retained_entries_but_no_active_entry_is_rejected() {
    let mut store = DialoguePresentationStore::default();
    store
        .apply_operations(&[DialoguePresentationOperation::append(
            activation(9),
            resolved_frame("line.invalid.active", "view.Dialogue", "retained"),
        )])
        .expect("fixture append applies");
    let mut value = serde_json::to_value(
        DialoguePresentationStore::<arcweft_text_model::LineDisplayFrameSnapshot>::from_live(
            &store, None, None,
        )
        .unwrap(),
    )
    .expect("store serializes");
    let dialogue = value["presentations"]
        .as_object_mut()
        .and_then(|presentations| presentations.values_mut().next())
        .expect("serialized store contains one dialogue presentation");
    dialogue["active"] = serde_json::Value::Null;
    let tampered: DialoguePresentationStore<arcweft_text_model::LineDisplayFrameSnapshot> =
        serde_json::from_value(value).expect("private snapshot shape still decodes");

    assert!(tampered.into_live(None, None).is_err());
}
