use super::*;
use arcweft_bundle::resource_codec::SourceMapSection;
use arcweft_bundle::{BundleManifest, BundleRuntimeBinding};
use arcweft_character::id::CharacterId;
use arcweft_core::effect::RuntimeArtifactFingerprint;
use arcweft_core::entry::{
    EntryBindingIdentity, FlowContractHash, RuntimeEntryRoles, RuntimeFlowExecutable,
    RuntimeFlowSchema,
};
use arcweft_core::entry::{RuntimeCommandConstructorId, RuntimeCommandTargetId};
use arcweft_core::pattern::{RuntimeCheckedType, RuntimeSemanticTypeId};
use arcweft_core::plan::{
    EntryRuntimeId, FlowRuntimeId, RuntimeEntryKind, RuntimeEntrySpec, RuntimeEntryTarget,
    RuntimeFlowOpSeed, RuntimeFlowSeed, RuntimePlanBuilder,
};
use arcweft_core::program_types::RuntimeProgramTypeError;
use arcweft_core::step::{HostCallContractDigest, RuntimeHostCallMode};
use arcweft_dialogue::InlineFailurePolicy;
use arcweft_id::TextKey;
use arcweft_id::view::ViewId;
use arcweft_presentation::input::{InputEpoch, InputEvent};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::{
    CharacterDialoguePresentationConfig, DialoguePresentationCharacter, LineDisplayFrame,
    RichTextDisplayMap,
};
use arcweft_view::{
    DialogueEntryId, DialogueInstanceId, DialoguePresentationId, DialogueRevision,
    DialogueStageIndex,
};

#[test]
fn action_receive_distinguishes_missing_payloads_from_empty_or_present_text() {
    let action = "action.inspect";
    assert_eq!(
        action_receive_payload(action, None).unwrap_err().kind,
        RuntimeHostCallErrorKind::Rejected
    );
    for text in ["", "選択"] {
        let payload = action_receive_payload(action, Some(text)).unwrap();
        let expected = RuntimeValue::try_record(vec![
            ("action".into(), RuntimeValue::String(action.into())),
            ("value".into(), RuntimeValue::String(text.into())),
        ])
        .unwrap();
        assert_eq!(payload.value(), &expected);
    }
}

fn command_options(
    result: RuntimeSemanticTypeId,
    route: RootCommandHostResultRoute,
) -> BundleSessionOptions {
    let endpoint = RootCommandHostCallEndpoint::try_new(
        "test.set",
        "test",
        "set",
        HostCallContractDigest::from_bytes([0x34; 32]),
        RuntimeHostCallMode::Immediate,
        true,
    )
    .unwrap();
    let binding = RootCommandHostCallBinding::new(
        RuntimeCommandConstructorId::try_new("set").unwrap(),
        RuntimeCommandTargetId::try_new("output").unwrap(),
        endpoint,
        [RootCommandHostArgument::Payload],
        result,
        route,
    );
    BundleSessionOptions {
        root_command_host_calls: RootCommandHostCallCatalog::try_new([binding]).unwrap(),
        ..BundleSessionOptions::default()
    }
}

#[test]
fn root_command_bindings_require_the_selected_program_type_and_event_role() {
    let bundle = session_bundle();
    let result = RuntimeCheckedType::String.semantic_identity_digest();
    let ignored = command_options(result, RootCommandHostResultRoute::Ignore);
    BundleSession::new(&bundle, ignored).expect("the product declares a string result");

    let event = command_options(result, RootCommandHostResultRoute::RootEventPayload);
    assert!(matches!(
        BundleSession::new(&bundle, event),
        Err(BundleSessionError::RootCommandHostCatalog(
            RootCommandHostCallCatalogError::RootEventRouteWithoutEventRole { result_type, .. }
        )) if result_type == result
    ));

    let missing = RuntimeSemanticTypeId::from_bytes([0xbd; 32]);
    let invalid = command_options(missing, RootCommandHostResultRoute::Ignore);
    let Err(BundleSessionError::RootCommandHostCatalog(
        RootCommandHostCallCatalogError::UnresolvedResultType {
            constructor,
            target,
            semantic_type,
            source,
        },
    )) = BundleSession::new(&bundle, invalid)
    else {
        panic!("the binding must fail at product type resolution");
    };
    assert_eq!((constructor.as_str(), target.as_str()), ("set", "output"));
    assert_eq!(semantic_type, missing);
    assert_eq!(
        *source,
        RuntimeProgramTypeError::Missing {
            semantic_type: missing
        }
    );
}

#[test]
fn profiling_preserves_portable_step_results() {
    let bundle = session_bundle();
    let mut control = BundleSession::new(&bundle, BundleSessionOptions::default()).unwrap();
    let mut instrumented = BundleSession::new(&bundle, BundleSessionOptions::default()).unwrap();
    let wall = std::cell::Cell::new(0.0);
    let stopwatch = || {
        let time = wall.get() + 0.5;
        wall.set(time);
        time
    };
    let mut profile = arcweft_profile::Profile::default();
    let mut recorder = arcweft_profile::Recorder::new(&stopwatch, &mut profile);
    let mut executed = 0;
    for tick in 1..=4 {
        let clock = RuntimeClockStep::from_millis(tick, 16).unwrap();
        let plain = control.step_with_clock(clock, BundleStepInput::default());
        let measured = instrumented.step_with_clock_recording_profile(
            clock,
            BundleStepInput::default(),
            Some(&mut recorder),
        );
        assert_eq!(plain, measured);
        executed += u64::try_from(measured.stats.executed_ops).unwrap();
    }
    assert_eq!(
        profile
            .phases
            .timing(arcweft_profile::Phase::ViewEvaluation)
            .unwrap()
            .samples,
        4
    );
    assert_eq!(profile.runtime.steps, 4);
    assert_eq!(profile.runtime.executed_ops, executed);
    assert_eq!(
        profile
            .phases
            .timing(arcweft_profile::Phase::RuntimeExecution)
            .unwrap()
            .samples,
        4
    );
}

#[test]
fn session_runtime_and_executor_share_the_exact_awbc_generation_lease() {
    let session = BundleSession::new(&session_bundle(), BundleSessionOptions::default())
        .expect("valid product session");
    let runtime = session
        .runtime_images
        .get(GenerationId::new(0))
        .expect("initial generation")
        .runtime();
    assert!(
        session
            .program_owner()
            .same_program(&arcweft_core::task::RuntimeProgramOwner::Awbc(
                runtime.program.program_arc()
            ))
    );
}

#[test]
fn dialogue_input_action_uses_the_observed_activation_and_rejects_stale_revision() {
    let mut session = BundleSession::new(&session_bundle(), BundleSessionOptions::default())
        .expect("valid product session");
    let view = ViewId::standard_dialogue();
    let activation = arcweft_core::runtime_id::DialogueActivationId::new(
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x47; 32])
            .expect("fixture artifact"),
        arcweft_core::runtime_id::RuntimePersistentFiberId::from_allocated(1),
        serde_json::from_value(serde_json::json!(1)).expect("fixture content identity"),
        7,
    );
    session
        .presentation
        .dialogue
        .apply_operations(&[crate::dialogue::DialoguePresentationOperation::append(
            activation,
            dialogue_frame(view),
        )])
        .expect("retained dialogue occurrence");
    let dialogue = session
        .presentation
        .dialogue
        .get_by_owner(activation.owner_fiber())
        .expect("retained dialogue presentation");
    let entry = dialogue.active_entry().expect("active dialogue occurrence");
    assert!(!entry.is_waiting_for_advance());
    let observed = DialogueAdvanceTarget::new(
        dialogue.id(),
        entry.id(),
        entry.instance(),
        entry.stage_index(),
        dialogue.revision(),
    );
    let action = InputActionId::new("SkipLine").expect("action identity");
    assert_eq!(
        session
            .queue_dialogue_input_action(observed, action.clone())
            .expect("input identity remains available"),
        DialogueInputActionQueueOutcome::Queued
    );
    let [queued] = session.pending_dialogue_input_actions.as_slice() else {
        panic!("one activation-bound action is queued");
    };
    assert_eq!(queued.activation(), &activation);
    assert_eq!(queued.action(), &action);
    assert_eq!(queued.sequence(), InputSequence::new(0));
    assert_eq!(
        session
            .queue_dialogue_input_action(observed, action.clone())
            .expect("next input identity remains available"),
        DialogueInputActionQueueOutcome::Queued
    );
    assert_eq!(
        session.pending_dialogue_input_actions[1].sequence(),
        InputSequence::new(1)
    );
    let stale = DialogueAdvanceTarget::new(
        observed.dialogue,
        observed.entry,
        observed.instance,
        observed.stage,
        observed.revision.next().expect("fixture revision advances"),
    );
    assert_eq!(
        session
            .queue_dialogue_input_action(stale, action)
            .expect("stale input is not a session failure"),
        DialogueInputActionQueueOutcome::Rejected(DialogueAdvanceRejection::StaleRevision)
    );
    assert_eq!(session.pending_dialogue_input_actions.len(), 2);
    assert_eq!(session.next_dialogue_input_sequence, 2);
}

#[test]
fn session_queues_the_exact_token_selected_by_the_player_invocation() {
    let bundle = session_bundle();
    let mut session = BundleSession::new(&bundle, BundleSessionOptions::default())
        .expect("handler-capable bundle session");
    let view = ViewId::standard_dialogue();
    let frame = dialogue_frame(view.clone());
    let target = DialogueAdvanceTarget::new(
        DialoguePresentationId::new(31),
        DialogueEntryId::new(32),
        DialogueInstanceId::new(33),
        DialogueStageIndex::new(0),
        DialogueRevision::new(1),
    );
    let input = crate::dialogue::DialogueViewInput {
        handle: arcweft_id::presentation::PresentationHandleId::try_new("dialogue.session.handler")
            .expect("dialogue handle"),
        view: &view,
        frame: &frame,
        state: crate::dialogue::DialogueViewState {
            read: false,
            occurrence: crate::dialogue::DialogueViewOccurrence {
                presentation: DialoguePresentationId::new(31),
                entry: DialogueEntryId::new(32),
                instance: DialogueInstanceId::new(33),
            },
            stage: crate::dialogue::DialogueViewStage {
                index: DialogueStageIndex::new(0),
                page: crate::dialogue::DialoguePageIndex::new(0),
                stage_count: 1,
                page_count: 1,
            },
            reveal: crate::dialogue::DialogueViewReveal::complete(),
            primary_action: crate::dialogue::DialogueViewPrimaryAction {
                target: Some(target),
            },
        },
    };
    let view_frame = session
        .view_runtime
        .evaluate_with_dialogue(&[], &[input], &[], false);
    assert!(view_frame.diagnostics.is_empty(), "{view_frame:#?}");
    let binding = &view_frame.mounts[0].events[0];
    let invocation = ViewHandlerInvocation::from_input(
        &InputEvent::activate(InputEpoch(1), binding.target().clone()),
        binding.event(),
        binding.route(),
    )
    .expect("player semantic Activate invocation");

    session
        .queue_view_handler_invocation(&invocation)
        .expect("exact mounted token queues");

    assert_eq!(
        session.pending_presentation_inputs,
        vec![BundlePresentationInput::advance_dialogue(target)]
    );
}

fn session_bundle() -> ArcweftBundle {
    let mut builder = RuntimePlanBuilder::new();
    let flow = FlowRuntimeId::from_checked_declaration_digest([0x61; 32], "flow.main")
        .expect("checked Flow identity");
    builder
        .admit_type_batch(
            [arcweft_core::plan::RuntimePlanTypeSeed::new(
                RuntimeCheckedType::String.semantic_identity_digest(),
                arcweft_core::plan::RuntimePlanTypeProjection::String,
            )],
            [],
        )
        .expect("Flow result type admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                RuntimeCheckedType::String.semantic_identity_digest(),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::Return("done".to_owned())]).into_boxed_slice(),
            },
        ))
        .expect("Flow admits");
    builder
        .push_flow_schema(RuntimeFlowSchema {
            flow: flow.clone(),
            parameters: Vec::new(),
        })
        .expect("Flow schema admits");
    builder
        .push_flow_executable(RuntimeFlowExecutable {
            flow: flow.clone(),
            contract: FlowContractHash::from_bytes([0x62; 32]),
            controller: None,
        })
        .expect("Flow executable admits");
    builder
        .push_entry(RuntimeEntrySpec {
            id: EntryRuntimeId::from_source_entity_body("entry.main").expect("Entry identity"),
            kind: RuntimeEntryKind::Cli,
            binding: EntryBindingIdentity::from_bytes([0x63; 32]),
            target: RuntimeEntryTarget::Flow(flow),
            roles: RuntimeEntryRoles::None,
        })
        .expect("Entry admits");
    let plan = builder.finish().expect("runtime plan seals");
    let dialogue = arcweft_text_model::DialogueContentCatalog::new();
    let awbc = AwbcLowerer::new(&plan, &dialogue, "session-view-handler.arcw")
        .lower()
        .expect("runtime plan lowers")
        .program;
    let source = SourceDocument::try_new(
        SourceDocumentId::try_new("runtime-driver-session-view-handler").expect("source ID"),
        SourceName::Memory,
        "flow main { return \"done\" }",
    )
    .expect("source document");
    ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            entry: Some("entry.main".to_owned()),
            adapter: None,
            locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeBinding {
                artifact_fingerprint: RuntimeArtifactFingerprint::try_from_bytes([0x64; 32])
                    .expect("artifact fingerprint"),
                entry_flow: Some("flow.main".to_owned()),
            },
        },
        SourceMapSection::try_from_documents(&[&source]).expect("source map"),
        awbc,
        dialogue,
    )
    .expect("standard handler bundle")
}

fn dialogue_frame(view: ViewId) -> LineDisplayFrame {
    LineDisplayFrame {
        line: arcweft_core::plan::RuntimeLineId::from_runtime_line_value(
            "say.session.view.handler",
        )
        .expect("line identity"),
        character: DialoguePresentationCharacter {
            id: CharacterId::try_new("character.session").expect("character identity"),
            display_name: "Session".to_owned(),
        },
        text_key: TextKey::try_new("text.session.view.handler").expect("text key"),
        effective: CharacterDialoguePresentationConfig::standalone(
            view,
            InlineFailurePolicy::FailLine,
        ),
        text: String::new(),
        base_styles: Vec::new(),
        nodes: Vec::new(),
        display_map: RichTextDisplayMap::default(),
        host_events: Vec::new(),
        inline_failures: Vec::new(),
        unresolved: Vec::new(),
        content: arcweft_core::value::RuntimeDialogueContentValue::try_new(
            arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x71; 32])
                .expect("fixture artifact"),
            arcweft_core::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
                .expect("fixture template"),
            arcweft_core::entry::RuntimeDialogueContentTemplateDigest::from_bytes([0x72; 32]),
            [],
        )
        .expect("fixture Content envelope"),
    }
}
