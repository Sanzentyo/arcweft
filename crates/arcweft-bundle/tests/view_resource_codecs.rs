use arcweft_bundle::container::BundleSectionKind;
use arcweft_bundle::patch::PatchCompatibility;
use arcweft_bundle::resource_codec::view::{
    CompositionOnBlurPolicy, DialogueTextProjection, EventKind, SystemColorOverride,
    TextAssistPolicy, TextCapitalization, ViewCallArgumentBindingRef, ViewDefinitionRef,
    ViewDefinitionResource, ViewElementKind, ViewExportValidationError, ViewExportedPart,
    ViewFocusAutoScrollPolicy, ViewFxArgumentBindingRef, ViewFxArgumentSourceRef, ViewHandlerRef,
    ViewInputKind, ViewInputOptions, ViewInputResource, ViewInstructionSpan,
    ViewLayoutBoundsResource, ViewLocalizedTextResource, ViewLogicalRect,
    ViewObserveClassification, ViewOwnedPartRef, ViewParameterResource, ViewPartExportSourceRef,
    ViewProgramInstruction, ViewProgramResource, ViewProgramStyleResources, ViewResourceBudget,
    ViewResourceCompatibility, ViewScrollAxis, ViewScrollIndicatorsPolicy,
    ViewScrollOverflowPolicy, ViewScrollOverscrollPolicy, ViewScrollPolicy, ViewSecureInputPolicy,
    ViewSecureRedactionMetadata, ViewSemanticTarget, ViewStyleApplicationTarget, ViewStyleAssignOp,
    ViewStyleDeclaration, ViewStylePatch, ViewStylePatchId, ViewStyleProgram, ViewStyleResource,
    ViewStyleRule, ViewStyleSheet, ViewStyleSheetId, ViewStyleSourceId, ViewStyleToken,
    ViewStyleTokenId, ViewTextBlockBounds, ViewTextBlockResource, ViewTextResource,
    ViewTextSelectionPolicy, ViewTextShortcutPolicy, ViewTextSourceKind, ViewTextSourceRecord,
    ViewTextTabPolicy, ViewTextVerticalNavigationPolicy, ViewThemeResource,
    ViewValueInputNamespace, ViewValueInputResource, ViewValueInputSource,
    migrated_view_section_compatibility,
};
use arcweft_presentation::text_input::{EnterKeyHint, TextInputPurpose};
use arcweft_text_model::{RichTextDocument, RichTextNode};

use arcweft_bundle::resource_codec::{
    FieldId, ProductResourceEnvelope, ProductSectionCodecKind, PublicIdTable, ResourceField,
    ResourceWireType, SectionCodecBudget, SourceMapSection, SourceRangeRef, ValidatedViewProduct,
    ViewProductValidationError, ViewProductValidationLimits,
};
use arcweft_id::view::ViewId;
use arcweft_presentation::appearance::{
    PresentationColor, PresentationEnvironmentOverrides, SystemColor,
};
use arcweft_presentation::fx::{
    FiniteF32, FxDefinition, FxDefinitionParameter, FxDefinitionParameterType, FxGraph, FxId,
    FxRuntimeType, FxRuntimeValue, ValueInstruction, ValueProgramSchema,
};
use arcweft_source::{ProductSourceRef, SourceDocument, SourceDocumentId, SourceName};
use arcweft_view::style::{
    ViewColorValue, ViewElementState, ViewPropertyKind, ViewSpecifiedValue, ViewStylePredicate,
    ViewStyleSelector, ViewStyleSelectorSequence, ViewStyleValueKind,
};
use arcweft_view::{
    ViewHandlerProgramId, ViewHandlerResult, ViewHandlerResultRole, ViewHandlerValueTypeId,
    ViewParameterCoordinate, ViewPartLocalName, ViewPartName,
};
use arcweft_view::{ViewValueProgram, ViewValueProgramId};

const MALFORMED_RESOURCE_IDENTITIES: [&str; 4] =
    ["", "part shared", "part.\u{0007}shared", "#part.shared"];

#[test]
fn view_element_inventory_owns_codec_tags_and_round_trips() {
    for element in ViewElementKind::ALL {
        let authoritative: arcweft_view::ViewElementKind = element;
        let encoded = serde_json::to_string(&element).expect("element tag encodes");
        assert_eq!(encoded, format!("\"{}\"", authoritative.runtime_label()));
        assert_eq!(
            serde_json::from_str::<ViewElementKind>(&encoded).expect("element tag decodes"),
            element
        );
    }
}

#[test]
fn view_resource_compact_sections_round_trip_with_deterministic_bytes() {
    let program = fixture_program();
    assert_round_trip(
        ProductSectionCodecKind::ViewProgram,
        &program.encode_canonical_section().expect("program encodes"),
        ViewProgramResource::decode_canonical_section,
        &program,
    );

    let style = fixture_style();
    assert_round_trip(
        ProductSectionCodecKind::ViewStyle,
        &style.encode_canonical_section().expect("style encodes"),
        ViewStyleResource::decode_canonical_section,
        &style,
    );

    let text = fixture_text();
    assert_round_trip(
        ProductSectionCodecKind::ViewText,
        &text.encode_canonical_section().expect("text encodes"),
        ViewTextResource::decode_canonical_section,
        &text,
    );

    let input = fixture_input(ViewSecureInputPolicy::Plain);
    assert_round_trip(
        ProductSectionCodecKind::ViewInput,
        &input.encode_canonical_section().expect("input encodes"),
        ViewInputResource::decode_canonical_section,
        &input,
    );

    let theme = fixture_theme(PresentationColor::rgb(0x25, 0x63, 0xEB));
    assert_round_trip(
        ProductSectionCodecKind::ViewTheme,
        &theme.encode_canonical_section().expect("theme encodes"),
        ViewThemeResource::decode_canonical_section,
        &theme,
    );
}

#[test]
fn view_resource_value_program_codec_round_trips_u32_boundaries() {
    let mut program = fixture_program();
    program.value_programs.extend([
        constant_value_program(ViewValueProgramId(2), FxRuntimeValue::U32(0)),
        constant_value_program(ViewValueProgramId(3), FxRuntimeValue::U32(u32::MAX)),
    ]);
    let bytes = program
        .encode_canonical_section()
        .expect("U32 View value programs encode");
    let decoded = ViewProgramResource::decode_canonical_section(&bytes)
        .expect("U32 View value programs decode");
    assert_eq!(decoded, program);
}

#[test]
fn emit_text_requires_a_one_to_one_owned_text_block_graph() {
    let mut missing = fixture_program();
    let ViewProgramInstruction::EmitText { text_block, .. } = &mut missing.instructions[1] else {
        panic!("fixture instruction 1 emits text");
    };
    *text_block = "text.block.missing".to_owned();
    assert_eq!(
        missing
            .encode_canonical_section()
            .expect_err("EmitText must reference an existing text block"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_emit_text_block_refs",
        ),
    );

    let mut duplicate = fixture_program();
    let mut duplicate_emit = duplicate.instructions[1].clone();
    let ViewProgramInstruction::EmitText { part, .. } = &mut duplicate_emit else {
        panic!("fixture instruction 1 emits text");
    };
    *part = None;
    duplicate.instructions[3] = duplicate_emit;
    assert_eq!(
        duplicate
            .encode_canonical_section()
            .expect_err("one text block cannot be bound by multiple EmitText instructions"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_emit_text_block_duplicate_refs",
        ),
    );

    let mut unreferenced = fixture_program();
    unreferenced.text_blocks.push(ViewTextBlockResource::new(
        "text.block.dialogue.unreferenced",
        Some("view.dialogue".to_owned()),
        None,
        "text.dialogue.unreferenced",
        ViewTextBlockBounds::from_px(0, 0, 100, 20),
    ));
    assert_eq!(
        unreferenced
            .encode_canonical_section()
            .expect_err("every text block must have one EmitText owner"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_emit_text_block_coverage",
        ),
    );

    let mut wrong_source = fixture_program();
    wrong_source.text_blocks[0].text_source = "text.dialogue.other".to_owned();
    assert_eq!(
        wrong_source
            .encode_canonical_section()
            .expect_err("EmitText and its text block must share one text source"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_emit_text_block_sources",
        ),
    );

    let mut wrong_owner = fixture_program();
    wrong_owner.text_blocks[0].view = Some("view.other".to_owned());
    assert_eq!(
        wrong_owner
            .encode_canonical_section()
            .expect_err("EmitText and its text block must share one View owner"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_emit_text_block_owners",
        ),
    );
}

#[test]
fn emit_text_transcript_requires_the_text_block_reference() {
    let program = fixture_program();
    let mut value = serde_json::to_value(&program.instructions[1]).expect("instruction encodes");
    value
        .get_mut("emit_text")
        .and_then(serde_json::Value::as_object_mut)
        .expect("EmitText uses the canonical tagged payload")
        .remove("text_block");

    assert!(
        serde_json::from_value::<ViewProgramInstruction>(value).is_err(),
        "the unreleased canonical model has no missing-field default or dual reader",
    );
}

#[test]
fn view_program_rejects_unknown_resource_fields() {
    let bytes = arcweft_bundle::standard_view::dialogue_program()
        .encode_canonical_section()
        .expect("standard View program encodes");
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::ViewProgram,
        SectionCodecBudget::default(),
    )
    .expect("View program envelope decodes");
    let transcript = envelope
        .fields
        .iter()
        .find(|field| field.id == FieldId(1))
        .expect("View transcript field exists");
    let canonical: serde_json::Value =
        serde_json::from_slice(&transcript.payload).expect("View transcript is JSON");

    for table in ["action_buttons", "text_blocks"] {
        let mut tampered = canonical.clone();
        tampered[table][0]
            .as_object_mut()
            .expect("standard View record is an object")
            .insert(
                "unexpected_resource_field".to_owned(),
                serde_json::Value::Bool(true),
            );
        let payload = serde_json::to_vec(&tampered).expect("tampered transcript encodes");
        let bytes = envelope_with_replaced_field_payload(&envelope, FieldId(1), &payload);

        assert_eq!(
            ViewProgramResource::decode_canonical_section(&bytes)
                .expect_err("unknown resource field must not disappear during decode"),
            arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable("view_program"),
            "unknown `{table}[0]` field must reject",
        );
    }
}

#[test]
fn view_style_codec_rejects_missing_and_ambiguous_inline_token_owners() {
    let bytes = fixture_style()
        .encode_canonical_section()
        .expect("Style encodes");
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::ViewStyle,
        SectionCodecBudget::default(),
    )
    .expect("Style envelope decodes");
    let transcript = envelope
        .fields
        .iter()
        .find(|field| field.id == FieldId(1))
        .expect("View transcript field exists");
    let canonical: serde_json::Value =
        serde_json::from_slice(&transcript.payload).expect("View transcript is JSON");

    let mut missing = canonical.clone();
    missing["program"]["patches"][0]["declarations"][0]["value"] = serde_json::json!({
        "kind": "token",
        "token": "token.missing",
        "value_kind": "ratio",
    });

    let mut ambiguous = canonical;
    let mut second_sheet = ambiguous["program"]["sheets"][0].clone();
    second_sheet["id"] = serde_json::json!("style.secondary");
    ambiguous["program"]["sheets"]
        .as_array_mut()
        .expect("sheet inventory")
        .push(second_sheet);
    ambiguous["program"]["patches"][0]["declarations"][0]["value"] = serde_json::json!({
        "kind": "token",
        "token": "token.accent",
        "value_kind": "ratio",
    });

    for (label, tampered) in [("missing", missing), ("ambiguous", ambiguous)] {
        let payload = serde_json::to_vec(&tampered).expect("tampered transcript encodes");
        let bytes = envelope_with_replaced_field_payload(&envelope, FieldId(1), &payload);
        assert_eq!(
            ViewStyleResource::decode_canonical_section(&bytes)
                .expect_err("invalid inline token ownership must reject during decode"),
            arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable("view_style"),
            "{label} inline token owner must reject",
        );
    }
}

#[test]
fn view_resource_merge_remaps_program_source_indexes() {
    let left = sourced_program("view.z_left");
    let right = sourced_program("view.a_right");
    let expected = vec![left.source_refs[0].clone(), right.source_refs[0].clone()];
    let merged = ViewProgramStyleResources::new(Some(left), None)
        .merge(ViewProgramStyleResources::new(Some(right), None))
        .expect("program resources merge atomically");
    let program = merged.program.expect("merged program is retained");
    let resolved = program
        .instructions
        .iter()
        .map(|instruction| {
            let ViewProgramInstruction::EmitCustom {
                source: Some(source),
                ..
            } = instruction
            else {
                panic!("sourced fixture contains only custom node producers");
            };
            program
                .source_refs
                .get(source.source().value() as usize)
                .cloned()
                .ok_or(source.source().value())
        })
        .collect::<Result<Vec<_>, _>>()
        .expect("merged source refs stay in bounds");

    assert_eq!(resolved, expected);
}

#[test]
fn view_resource_merge_does_not_publish_a_candidate_that_fails_canonical_validation() {
    let left = sourced_program("view.duplicate");
    let right = sourced_program("view.duplicate");
    left.encode_canonical_section()
        .expect("left program is independently canonical");
    right
        .encode_canonical_section()
        .expect("right program is independently canonical");

    assert!(
        ViewProgramStyleResources::new(Some(left.clone()), None)
            .merge(ViewProgramStyleResources::new(Some(right.clone()), None))
            .is_err(),
        "duplicate definition ownership must fail before a candidate is returned",
    );
    assert_eq!(
        left.encode_canonical_section()
            .expect("left remains canonical after failed merge"),
        sourced_program("view.duplicate")
            .encode_canonical_section()
            .expect("left snapshot encodes"),
    );
    assert_eq!(
        right
            .encode_canonical_section()
            .expect("right remains canonical after failed merge"),
        sourced_program("view.duplicate")
            .encode_canonical_section()
            .expect("right snapshot encodes"),
    );
}

#[test]
fn dialogue_parameter_rejects_a_forged_semantic_identity() {
    let mut program = arcweft_bundle::standard_view::dialogue_program();
    let mut awbc = arcweft_bundle::standard_view::install_dialogue_handler_awbc(
        arcweft_core::awbc::schema::AwbcProgram::default(),
    )
    .expect("standard handler installs");
    let exact = arcweft_core::value::RuntimeDialogueOpaqueRole::View.semantic_identity();
    let forged = arcweft_id::RuntimeSemanticTypeId::from_bytes([0xa7; 32]);
    let view_type = awbc
        .runtime_types
        .iter()
        .position(|row| row.semantic_identity() == exact)
        .expect("DialogueView runtime type");
    let shape = awbc.runtime_types[view_type].shape().clone();
    awbc.runtime_types[view_type] = arcweft_core::awbc::schema::AwbcRuntimeType::new(forged, shape);
    let binding = awbc
        .pure_programs
        .iter_mut()
        .find(|binding| {
            binding.program == arcweft_bundle::standard_view::dialogue_primary_action_program_id()
        })
        .expect("standard binding");
    binding.input_types[0] = forged;
    program.definitions[0].parameters[0].semantic_type = forged;
    program.handlers[0].captures[0] = arcweft_view::ViewParameterInput::new(
        arcweft_view::ViewParameterCoordinate::try_from_index(0).unwrap(),
        forged,
    )
    .into();

    let error = program
        .validate_awbc_programs(&awbc, Some(&arcweft_bundle::standard_view::dialogue_text()))
        .expect_err("same-producer forged DialogueView identity must reject");

    assert_eq!(
        error,
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_dialogue_parameter_owner"
        )
    );
}

#[test]
fn dialogue_action_result_rejects_a_same_producer_forged_semantic_identity() {
    let mut program = arcweft_bundle::standard_view::dialogue_program();
    let mut awbc = arcweft_bundle::standard_view::install_dialogue_handler_awbc(
        arcweft_core::awbc::schema::AwbcProgram::default(),
    )
    .expect("standard handler installs");
    let exact = arcweft_core::value::RuntimeDialogueOpaqueRole::Action.semantic_identity();
    let forged = arcweft_id::RuntimeSemanticTypeId::from_bytes([0xa8; 32]);
    let action_type = awbc
        .runtime_types
        .iter()
        .position(|row| row.semantic_identity() == exact)
        .expect("DialogueAction runtime type");
    let shape = awbc.runtime_types[action_type].shape().clone();
    awbc.runtime_types[action_type] =
        arcweft_core::awbc::schema::AwbcRuntimeType::new(forged, shape);
    awbc.pure_programs[0].result_type = forged;
    program.handlers[0].result =
        ViewHandlerResult::new(ViewHandlerResultRole::DialogueAction, forged);

    assert_eq!(
        program
            .validate_awbc_programs(&awbc, Some(&arcweft_bundle::standard_view::dialogue_text()))
            .expect_err("same-producer forged DialogueAction identity must reject"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_handler_result_owner"
        )
    );
}

#[test]
fn view_handler_cross_section_rejects_missing_binding_and_nonempty_effects() {
    let program = arcweft_bundle::standard_view::dialogue_program();
    let awbc = arcweft_bundle::standard_view::install_dialogue_handler_awbc(
        arcweft_core::awbc::schema::AwbcProgram::default(),
    )
    .expect("standard handler installs");
    let mut missing = awbc.clone();
    missing.pure_programs.clear();
    assert_eq!(
        program
            .validate_awbc_programs(
                &missing,
                Some(&arcweft_bundle::standard_view::dialogue_text())
            )
            .expect_err("missing pure-program binding must reject"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_handler_pure_program_binding"
        )
    );

    let mut effectful = awbc;
    let effect_name = arcweft_core::awbc::schema::AwbcStringId(
        u32::try_from(effectful.strings.len()).expect("string table index"),
    );
    effectful.strings.push("effect.test".to_owned());
    let effects = arcweft_core::awbc::schema::AwbcEffectSetId(
        u32::try_from(effectful.effect_sets.len()).expect("effect table index"),
    );
    effectful
        .effect_sets
        .push(arcweft_core::awbc::schema::AwbcEffectSet {
            effects: vec![effect_name],
        });
    let function = &effectful.functions[effectful.pure_programs[0].function.index()];
    effectful.signatures[function.signature.index()].effects = effects;
    assert_eq!(
        program
            .validate_awbc_programs(
                &effectful,
                Some(&arcweft_bundle::standard_view::dialogue_text())
            )
            .expect_err("effectful handler helper must reject"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_handler_pure_program_signature"
        )
    );
}

#[test]
fn view_fx_bindings_are_canonical_bounded_and_unique() {
    let definition = FxDefinition::new(
        FxId::try_new("game", "ui.effects.notice").unwrap(),
        vec![
            FxDefinitionParameter::try_new(
                0,
                "amplitude",
                FxDefinitionParameterType::Runtime(FxRuntimeType::F32),
                None,
            )
            .unwrap(),
            FxDefinitionParameter::try_new(
                1,
                "speed",
                FxDefinitionParameterType::Runtime(FxRuntimeType::F32),
                None,
            )
            .unwrap(),
        ],
        FxGraph::default(),
    )
    .unwrap();
    let binding = |parameter| ViewFxArgumentBindingRef {
        parameter,
        source: ViewFxArgumentSourceRef::Reactive(ViewValueProgramId(1)),
    };
    let instruction = |arguments| ViewProgramInstruction::ApplyFx {
        fx: FxId::try_new("game", "ui.effects.notice").expect("valid Fx id"),
        parameter_layout: definition.parameter_layout().digest(),
        arguments,
        key_program: None,
        application_ordinal: 0,
        source: None,
    };

    let mut first = fixture_program();
    first.instructions.push(instruction(vec![
        binding(definition.parameters()[1].index()),
        binding(definition.parameters()[0].index()),
    ]));
    first.definitions[0].body.end_instruction = first.instructions.len().try_into().unwrap();
    let mut second = fixture_program();
    second.instructions.push(instruction(vec![
        binding(definition.parameters()[0].index()),
        binding(definition.parameters()[1].index()),
    ]));
    second.definitions[0].body.end_instruction = second.instructions.len().try_into().unwrap();
    assert_eq!(
        first.encode_canonical_section().expect("first encodes"),
        second.encode_canonical_section().expect("second encodes")
    );

    let mut duplicate = fixture_program();
    duplicate.instructions.push(instruction(vec![
        binding(definition.parameters()[1].index()),
        binding(definition.parameters()[1].index()),
    ]));
    duplicate.definitions[0].body.end_instruction =
        duplicate.instructions.len().try_into().unwrap();
    assert!(duplicate.encode_canonical_section().is_err());

    let bytes = first
        .encode_canonical_section()
        .expect("Fx program encodes");
    let budget = ViewResourceBudget {
        fx_arguments: 1,
        ..ViewResourceBudget::default()
    };
    assert!(ViewProgramResource::decode_canonical_section_with_budget(&bytes, budget).is_err());
}

#[test]
fn nested_view_calls_preserve_authored_order_and_require_typed_bindings() {
    let binding = |ordinal, name: &str, value_program| ViewCallArgumentBindingRef {
        ordinal,
        name: Some(name.to_owned()),
        value: arcweft_view::ViewExpressionProgram {
            program: arcweft_id::runtime_program::RuntimePureProgramId::from_checked_digest(
                [value_program; 32],
            ),
            inputs: Box::new([]),
            result_type: if value_program == 0 {
                arcweft_core::pattern::RuntimeCheckedType::Signed(
                    arcweft_core::value::RuntimeSignedIntWidth::I32,
                )
                .semantic_identity_digest()
            } else {
                arcweft_core::pattern::RuntimeCheckedType::F32.semantic_identity_digest()
            },
        },
    };
    let value_program = |id, value: FxRuntimeValue| {
        ViewValueProgram::validate(
            ViewValueProgramId(id),
            ValueProgramSchema::new(
                vec![FxRuntimeType::I32, FxRuntimeType::F32],
                vec![],
                value.value_type(),
            ),
            vec![
                ValueInstruction::Constant { value },
                ValueInstruction::Return,
            ],
        )
        .unwrap()
    };
    let program = |arguments| ViewProgramResource {
        program_id: arcweft_view::ViewProgramId::try_new("view.program.nested").unwrap(),
        definitions: vec![
            ViewDefinitionResource {
                public_id: view_ref("view.Caller"),
                body: ViewInstructionSpan::new(0, 1),
                styles: Vec::new(),
                parameters: Vec::new(),
                construction_identity: None,
                parameter_contract: None,
                state_schema_hash: 1,
            },
            ViewDefinitionResource {
                public_id: view_ref("view.Child"),
                body: ViewInstructionSpan::new(1, 1),
                styles: Vec::new(),
                parameters: vec![
                    ViewParameterResource {
                        ordinal: 0,
                        name: "count".to_owned(),
                        role: arcweft_bundle::resource_codec::view::ViewParameterRole::Value,
                        semantic_type: arcweft_core::pattern::RuntimeCheckedType::Signed(
                            arcweft_core::value::RuntimeSignedIntWidth::I32,
                        )
                        .semantic_identity_digest(),
                        value_type: Some(FxRuntimeType::I32),
                        value_slot: Some(0),
                        default_program: None,
                    },
                    ViewParameterResource {
                        ordinal: 1,
                        name: "opacity".to_owned(),
                        role: arcweft_bundle::resource_codec::view::ViewParameterRole::Value,
                        semantic_type: arcweft_core::pattern::RuntimeCheckedType::F32
                            .semantic_identity_digest(),
                        value_type: Some(FxRuntimeType::F32),
                        value_slot: Some(1),
                        default_program: None,
                    },
                ],
                construction_identity: None,
                parameter_contract: None,
                state_schema_hash: 2,
            },
        ],
        value_programs: vec![
            value_program(0, FxRuntimeValue::I32(2)),
            value_program(1, FxRuntimeValue::F32(FiniteF32::try_new(0.5).unwrap())),
        ],
        value_inputs: vec![
            ViewValueInputResource {
                namespace: ViewValueInputNamespace::Parameter,
                slot: 0,
                value_type: FxRuntimeType::I32,
                source: ViewValueInputSource::DefinitionParameter {
                    view: view_ref("view.Child"),
                    parameter: ViewParameterCoordinate::try_from_index(0).unwrap(),
                },
            },
            ViewValueInputResource {
                namespace: ViewValueInputNamespace::Parameter,
                slot: 1,
                value_type: FxRuntimeType::F32,
                source: ViewValueInputSource::DefinitionParameter {
                    view: view_ref("view.Child"),
                    parameter: ViewParameterCoordinate::try_from_index(1).unwrap(),
                },
            },
        ],
        instructions: vec![ViewProgramInstruction::CallView {
            site: arcweft_view::ViewEvaluationSiteId::from_bytes([1; 32]),
            view: view_ref("view.Child"),
            arguments,
            styles: Vec::new(),
            part: None,
            key: None,
            source: None,
        }],
        ..ViewProgramResource::default()
    };

    let authored_reverse = program(vec![binding(1, "opacity", 1), binding(0, "count", 0)]);
    let authored_forward = program(vec![binding(0, "count", 0), binding(1, "opacity", 1)]);
    assert_ne!(
        authored_reverse.encode_canonical_section().unwrap(),
        authored_forward.encode_canonical_section().unwrap()
    );

    let missing_required = program(vec![binding(0, "count", 0)]);
    assert!(missing_required.encode_canonical_section().is_err());

    let wrong_type = program(vec![binding(0, "count", 1), binding(1, "opacity", 1)]);
    assert!(wrong_type.encode_canonical_section().is_err());

    let mut mismatched_parameter = program(vec![binding(0, "count", 0), binding(1, "opacity", 1)]);
    mismatched_parameter.value_inputs[0].source = ViewValueInputSource::DefinitionParameter {
        view: view_ref("view.Child"),
        parameter: ViewParameterCoordinate::try_from_index(1).unwrap(),
    };
    assert!(mismatched_parameter.encode_canonical_section().is_err());

    let mut duplicate_site = authored_forward.clone();
    duplicate_site
        .instructions
        .push(duplicate_site.instructions[0].clone());
    duplicate_site.definitions[0].body = ViewInstructionSpan::new(0, 2);
    duplicate_site.definitions[1].body = ViewInstructionSpan::new(2, 2);
    assert!(matches!(
        duplicate_site.encode_canonical_section(),
        Err(
            arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
                "view_evaluation_sites"
            )
        )
    ));

    let mut missing_site = authored_forward;
    let ViewProgramInstruction::CallView { site, .. } = &mut missing_site.instructions[0] else {
        unreachable!("fixture contains a retained call");
    };
    *site = arcweft_view::ViewEvaluationSiteId::from_bytes([0; 32]);
    assert!(matches!(
        missing_site.encode_canonical_section(),
        Err(
            arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
                "view_evaluation_sites"
            )
        )
    ));
}

#[test]
fn exported_part_identity_is_scoped_to_its_owning_view() {
    let program = exported_part_program();
    program
        .validate_style_contract(None)
        .expect("each exported part resolves inside its owning View");
    let canonical = program
        .encode_canonical_section()
        .expect("different Views may export the same local and public part names");
    let mut reversed = program.clone();
    reversed.exported_parts.reverse();
    assert_eq!(
        reversed
            .encode_canonical_section()
            .expect("reordered exported parts encode"),
        canonical,
        "canonical bytes must not depend on authored cross-View export order",
    );

    let mut duplicate_local = program.clone();
    let mut duplicate = duplicate_local.exported_parts[0].clone();
    duplicate.public_name = part_public("part.other-public");
    duplicate_local.exported_parts.push(duplicate);
    assert!(
        duplicate_local.encode_canonical_section().is_err(),
        "one View may not export the same local part twice",
    );

    let mut duplicate_public = program;
    let mut duplicate = duplicate_public.exported_parts[0].clone();
    duplicate.target.part = local_part("part.other");
    duplicate_public.exported_parts.push(duplicate);
    assert!(
        duplicate_public.encode_canonical_section().is_err(),
        "one View may not bind one public part name to multiple local parts",
    );
}

#[test]
fn exported_part_references_are_validated_by_the_program_codec() {
    let mut missing_view = exported_part_program();
    missing_view.exported_parts[0].target.view = view_ref("view.Missing");
    assert_eq!(
        missing_view
            .encode_canonical_section()
            .expect_err("an exported part must name an owning View"),
        arcweft_bundle::resource_codec::SectionCodecError::ViewExport(
            ViewExportValidationError::UnknownOwner,
        ),
    );

    let mut missing_target = exported_part_program();
    missing_target.exported_parts[0].target.part = local_part("part.missing");
    assert_eq!(
        missing_target
            .encode_canonical_section()
            .expect_err("an exported part must name a part inside its owning View"),
        arcweft_bundle::resource_codec::SectionCodecError::ViewExport(
            ViewExportValidationError::MissingTarget,
        ),
    );
}

#[test]
fn exported_part_source_provenance_is_validated_as_a_complete_product() {
    let sources = source_map("main.arcw", &"x".repeat(128));
    ValidatedViewProduct::try_new(
        Some(sources.clone()),
        Some(exported_part_program()),
        None,
        ViewProductValidationLimits::default(),
    )
    .expect("canonical export ranges fit their exact source revision");

    let mut unknown = exported_part_program();
    let other_sources = source_map("other.arcw", &"x".repeat(128));
    unknown.source_refs = source_refs(&other_sources);
    assert!(matches!(
        ValidatedViewProduct::try_new(
            Some(sources.clone()),
            Some(unknown),
            None,
            ViewProductValidationLimits::default(),
        )
        .expect_err("unknown encoded source identity must fail"),
        ViewProductValidationError::MissingSource { .. }
    ));

    let mut out_of_bounds = exported_part_program();
    let source = out_of_bounds.source_refs[0].clone();
    out_of_bounds.exported_parts[0].source.declaration =
        SourceRangeRef::try_for_source(&out_of_bounds.source_refs, &source, 0, 129)
            .expect("range source");
    assert_eq!(
        ValidatedViewProduct::try_new(
            Some(sources),
            Some(out_of_bounds),
            None,
            ViewProductValidationLimits::default(),
        )
        .expect_err("range outside encoded normalized extent must fail"),
        ViewProductValidationError::OutOfBoundsRange,
    );
}

#[test]
fn exported_part_source_ranges_reject_structural_tampering() {
    let mut empty = exported_part_program();
    let source = empty.source_refs[0].clone();
    let start = empty.exported_parts[0].source.local_name.start_byte();
    empty.exported_parts[0].source.local_name =
        SourceRangeRef::try_for_source(&empty.source_refs, &source, start, start)
            .expect("range source");
    assert_eq!(
        empty
            .encode_canonical_section()
            .expect_err("empty source range must fail"),
        arcweft_bundle::resource_codec::SectionCodecError::ViewExport(
            ViewExportValidationError::InvalidSourceRange,
        ),
    );

    let mut outside = exported_part_program();
    let source = outside.source_refs[0].clone();
    let declaration_end = outside.exported_parts[0].source.declaration.end_byte();
    outside.exported_parts[0].source.local_name = SourceRangeRef::try_for_source(
        &outside.source_refs,
        &source,
        declaration_end,
        declaration_end + 1,
    )
    .expect("range source");
    assert_eq!(
        outside
            .encode_canonical_section()
            .expect_err("name outside declaration must fail"),
        arcweft_bundle::resource_codec::SectionCodecError::ViewExport(
            ViewExportValidationError::SourceNotContained,
        ),
    );

    let mut overlap = exported_part_program();
    let source = overlap.source_refs[0].clone();
    let start = overlap.exported_parts[0].source.local_name.end_byte() - 1;
    let end = overlap.exported_parts[0].source.public_name.end_byte();
    overlap.exported_parts[0].source.public_name =
        SourceRangeRef::try_for_source(&overlap.source_refs, &source, start, end)
            .expect("range source");
    assert_eq!(
        overlap
            .encode_canonical_section()
            .expect_err("local and public ranges must not overlap"),
        arcweft_bundle::resource_codec::SectionCodecError::ViewExport(
            ViewExportValidationError::SourceOverlap,
        ),
    );

    let mut cross_source = exported_part_program();
    let other_sources = source_map("other.arcw", &"y".repeat(128));
    let other = source_refs(&other_sources).remove(0);
    cross_source.source_refs.push(other.clone());
    cross_source.exported_parts[0].source.public_name =
        SourceRangeRef::try_for_source(&cross_source.source_refs, &other, 24, 31)
            .expect("other source range");
    assert_eq!(
        cross_source
            .encode_canonical_section()
            .expect_err("all provenance ranges must resolve to one source"),
        arcweft_bundle::resource_codec::SectionCodecError::ViewExport(
            ViewExportValidationError::UnknownSource,
        ),
    );
}

#[test]
fn view_program_identities_reject_malformed_resource_ids() {
    for malformed in MALFORMED_RESOURCE_IDENTITIES {
        assert!(arcweft_view::ViewProgramId::try_new(malformed).is_err());
        assert!(ViewId::try_new(malformed).is_err());
    }
}

#[test]
fn view_definition_reference_preserves_the_nominal_view_identity() {
    let view = ViewId::try_new("view.nominal-owner").expect("View identity");
    let definition = ViewDefinitionRef::new(view.clone());

    assert_eq!(definition.view_id(), &view);
    assert_eq!(definition.into_view_id(), view);
    assert!(serde_json::from_str::<ViewDefinitionRef>(r#""style.not-a-view""#).is_err());
}

#[test]
fn exported_part_identities_reject_malformed_resource_ids() {
    for malformed in MALFORMED_RESOURCE_IDENTITIES {
        assert!(ViewId::try_new(malformed).is_err());
        assert!(ViewPartLocalName::try_new(malformed).is_err());
        assert!(ViewPartName::try_new(malformed).is_err());
    }
}

#[test]
fn exported_part_old_flat_record_has_no_compatibility_reader() {
    let old = serde_json::json!({
        "view": "view.Card",
        "part_id": "part.header",
        "public_name": "card.heading"
    });

    assert!(
        serde_json::from_value::<ViewExportedPart>(old).is_err(),
        "the provisional flat string record must not remain decodable",
    );
}

#[test]
fn instruction_parts_reject_malformed_resource_ids() {
    for malformed in MALFORMED_RESOURCE_IDENTITIES {
        assert!(
            ViewPartLocalName::try_new(malformed).is_err(),
            "node-producing instructions accept only typed local part identities",
        );
    }
}

#[test]
fn scalar_branch_record_has_no_compatibility_reader() {
    let old = serde_json::json!({"branch": {"condition_program": 0, "then_span": 0, "else_span": null, "source": null}});
    assert!(serde_json::from_value::<ViewProgramInstruction>(old).is_err());
}

#[test]
fn scalar_await_record_is_rejected_at_instruction_and_section_ingress() {
    let old = serde_json::json!({"await": {
        "source_program": 0,
        "pending_branch": {"start_offset": 0, "body_span": 0},
        "ready_branch": {"start_offset": 0, "body_span": 0},
        "error_branch": null,
        "denied_branch": null,
        "source": null
    }});
    assert!(serde_json::from_value::<ViewProgramInstruction>(old.clone()).is_err());

    let bytes = fixture_program()
        .encode_canonical_section()
        .expect("View encodes");
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::ViewProgram,
        SectionCodecBudget::default(),
    )
    .expect("View envelope decodes");
    let transcript = envelope
        .fields
        .iter()
        .find(|field| field.id == FieldId(1))
        .expect("View transcript exists");
    let mut payload: serde_json::Value =
        serde_json::from_slice(&transcript.payload).expect("View transcript is JSON");
    payload["instructions"][3] = old;
    let payload = serde_json::to_vec(&payload).expect("tampered transcript encodes");
    let bytes = envelope_with_replaced_field_payload(&envelope, FieldId(1), &payload);
    assert_eq!(
        ViewProgramResource::decode_canonical_section(&bytes).expect_err("retired Await rejects"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable("view_program"),
    );
}

#[test]
fn view_value_program_references_require_existing_programs_and_result_types() {
    let definition = FxDefinition::new(
        FxId::try_new("game", "ui.effects.notice").unwrap(),
        Vec::new(),
        FxGraph::default(),
    )
    .unwrap();
    for key_program in [ViewValueProgramId(99), ViewValueProgramId(1)] {
        let mut invalid = fixture_program();
        invalid.instructions.push(ViewProgramInstruction::ApplyFx {
            fx: definition.id().clone(),
            parameter_layout: definition.parameter_layout().digest(),
            arguments: Vec::new(),
            key_program: Some(key_program),
            application_ordinal: 0,
            source: None,
        });
        invalid.definitions[0].body.end_instruction =
            invalid.instructions.len().try_into().unwrap();
        assert!(invalid.encode_canonical_section().is_err());
    }

    let mut malformed_input = fixture_program();
    malformed_input.value_inputs.push(
        arcweft_bundle::resource_codec::view::ViewValueInputResource {
            namespace: arcweft_bundle::resource_codec::view::ViewValueInputNamespace::State,
            slot: 0,
            value_type: arcweft_presentation::fx::FxRuntimeType::I32,
            source: arcweft_bundle::resource_codec::view::ViewValueInputSource::Projection {
                path: vec!["state".to_owned(), String::new()],
            },
        },
    );
    assert!(malformed_input.encode_canonical_section().is_err());
}

#[test]
fn view_resource_unknown_optional_fields_skip_and_unknown_required_reject() {
    let style = fixture_style();
    let bytes = style.encode_canonical_section().expect("style encodes");
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::ViewStyle,
        SectionCodecBudget::default(),
    )
    .expect("envelope decodes");

    let optional_bytes = envelope_with_extra_field(
        &envelope,
        ResourceField::optional(
            FieldId(30_000),
            ResourceWireType::Bytes,
            b"future-view-style",
        ),
    );
    assert_eq!(
        ViewStyleResource::decode_canonical_section(&optional_bytes)
            .expect("unknown optional field skips"),
        style,
    );

    let required_bytes = envelope_with_extra_field(
        &envelope,
        ResourceField::required(
            FieldId(30_001),
            ResourceWireType::Bytes,
            b"future-view-style",
        ),
    );
    assert!(
        ViewStyleResource::decode_canonical_section(&required_bytes).is_err(),
        "unknown required fields must reject for migrated View resources",
    );
}

#[test]
fn view_envelope_declared_inventory_must_match_the_typed_transcript() {
    let bytes = fixture_style()
        .encode_canonical_section()
        .expect("fixture Style encodes");
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::ViewStyle,
        SectionCodecBudget::default(),
    )
    .expect("Style envelope decodes");

    let mut tampered_ids = envelope.public_ids.values().to_vec();
    tampered_ids[0].push_str(".tampered");
    let tampered_public_ids =
        PublicIdTable::new(tampered_ids).expect("tampered IDs remain canonical");
    let public_id_bytes = ProductResourceEnvelope::new(
        envelope.header.codec,
        envelope.strings.clone(),
        tampered_public_ids,
        envelope.enums.clone(),
        envelope.fields.clone(),
        envelope.header.record_count,
    )
    .expect("tampered envelope rebuilds")
    .encode_canonical()
    .expect("tampered envelope encodes");
    assert_eq!(
        ViewStyleResource::decode_canonical_section(&public_id_bytes)
            .expect_err("declared public IDs must match the transcript"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_envelope_public_ids",
        ),
    );

    let record_count_bytes = ProductResourceEnvelope::new(
        envelope.header.codec,
        envelope.strings,
        envelope.public_ids,
        envelope.enums,
        envelope.fields,
        envelope.header.record_count.saturating_add(1),
    )
    .expect("record-count envelope rebuilds")
    .encode_canonical()
    .expect("record-count envelope encodes");
    assert_eq!(
        ViewStyleResource::decode_canonical_section(&record_count_bytes)
            .expect_err("declared record count must match the transcript"),
        arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable(
            "view_envelope_record_count",
        ),
    );
}

#[test]
fn view_resource_budget_failures_are_reported() {
    let program_bytes = fixture_program()
        .encode_canonical_section()
        .expect("program encodes");
    assert!(
        ViewProgramResource::decode_canonical_section_with_budget(
            &program_bytes,
            ViewResourceBudget {
                program_instructions: 0,
                ..ViewResourceBudget::default()
            },
        )
        .is_err()
    );
    assert!(
        ViewProgramResource::decode_canonical_section_with_budget(
            &program_bytes,
            ViewResourceBudget {
                text_blocks: 0,
                ..ViewResourceBudget::default()
            },
        )
        .is_err()
    );

    let style_bytes = fixture_style()
        .encode_canonical_section()
        .expect("style encodes");
    assert!(
        ViewStyleResource::decode_canonical_section_with_budget(
            &style_bytes,
            ViewResourceBudget {
                selector_depth: 0,
                ..ViewResourceBudget::default()
            },
        )
        .is_err()
    );
    for budget in [
        ViewResourceBudget {
            style_sheets: 0,
            ..ViewResourceBudget::default()
        },
        ViewResourceBudget {
            style_patches: 0,
            ..ViewResourceBudget::default()
        },
        ViewResourceBudget {
            style_declarations: 1,
            ..ViewResourceBudget::default()
        },
        ViewResourceBudget {
            style_token_depth: 0,
            ..ViewResourceBudget::default()
        },
    ] {
        assert!(
            ViewStyleResource::decode_canonical_section_with_budget(&style_bytes, budget).is_err(),
            "each owned Style inventory must enforce its decode budget",
        );
    }
    assert!(
        ViewStyleResource::decode_canonical_section_with_budget(
            &style_bytes,
            ViewResourceBudget {
                style_tokens: 0,
                ..ViewResourceBudget::default()
            },
        )
        .is_err()
    );

    let text_bytes = fixture_text()
        .encode_canonical_section()
        .expect("text encodes");
    assert!(
        ViewTextResource::decode_canonical_section_with_budget(
            &text_bytes,
            ViewResourceBudget {
                text_sources: 0,
                ..ViewResourceBudget::default()
            },
        )
        .is_err()
    );
}

#[test]
fn view_program_layout_bounds_reject_zero_size_rects() {
    let mut program = fixture_program();
    program
        .layout_bounds
        .push(ViewLayoutBoundsResource::text_control(
            "input.dialogue.invalid",
            ViewLogicalRect::new(48_000, 48_000, 0, 48_000),
        ));

    assert!(
        program.encode_canonical_section().is_err(),
        "zero-width layout bounds are not canonical View resources",
    );
}

#[test]
fn view_scroll_instruction_round_trips_default_and_explicit_policies() {
    for policy in [
        ViewScrollPolicy::default(),
        ViewScrollPolicy {
            axis: ViewScrollAxis::Horizontal,
            overflow: ViewScrollOverflowPolicy::Hidden,
            indicators: ViewScrollIndicatorsPolicy::Visible,
            overscroll: ViewScrollOverscrollPolicy::Elastic,
            auto_scroll_focus: ViewFocusAutoScrollPolicy::End,
        },
    ] {
        let program = fixture_scroll_program(policy);
        let bytes = program
            .encode_canonical_section()
            .expect("Scroll program encodes");
        let decoded =
            ViewProgramResource::decode_canonical_section(&bytes).expect("Scroll program decodes");
        assert_eq!(decoded.instructions, program.instructions);
        assert_eq!(decoded.encode_canonical_section().unwrap(), bytes);
    }
}

#[test]
fn view_scroll_rejects_unowned_geometry_and_enforces_the_instruction_budget() {
    let mut program = fixture_scroll_program(ViewScrollPolicy::default());
    let bytes = program
        .encode_canonical_section()
        .expect("Scroll program encodes");
    assert!(
        ViewProgramResource::decode_canonical_section_with_budget(
            &bytes,
            ViewResourceBudget {
                scroll_regions: 0,
                ..ViewResourceBudget::default()
            },
        )
        .is_err()
    );

    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::ViewProgram,
        SectionCodecBudget::default(),
    )
    .expect("envelope decodes");
    let transcript = envelope
        .fields
        .iter()
        .find(|field| field.id == FieldId(1))
        .expect("view transcript field exists");
    let mut json: serde_json::Value = serde_json::from_slice(&transcript.payload).unwrap();
    json["scroll_regions"] = serde_json::json!([{
        "public_id": "scroll.dialogue.body",
        "view": "view.dialogue",
        "bounds": {"x_milli": 0, "y_milli": 0, "width_milli": 1000, "height_milli": 1000},
        "content_width_milli": 1000,
        "content_height_milli": 2000,
        "axis": "vertical"
    }]);
    let removed_table = envelope_with_replaced_field_payload(
        &envelope,
        FieldId(1),
        &serde_json::to_vec(&json).unwrap(),
    );
    assert!(ViewProgramResource::decode_canonical_section(&removed_table).is_err());

    program.instructions[0] = ViewProgramInstruction::OpenElement {
        element: ViewElementKind::Scroll,
        target: Some("scroll.dialogue.body".to_owned()),
        styles: Vec::new(),
        part: None,
        key: None,
        source: None,
    };
    assert!(program.encode_canonical_section().is_err());
}

fn fixture_scroll_program(policy: ViewScrollPolicy) -> ViewProgramResource {
    let mut definition = fixture_program().definitions.remove(0);
    definition.body = ViewInstructionSpan::new(0, 2);
    definition.styles.clear();
    ViewProgramResource {
        definitions: vec![definition],
        instructions: vec![
            ViewProgramInstruction::OpenScroll {
                target: "scroll.dialogue.body".to_owned(),
                policy,
                styles: Vec::new(),
                part: None,
                source: None,
            },
            ViewProgramInstruction::CloseElement,
        ],
        ..ViewProgramResource::default()
    }
}

#[test]
fn view_surface_budget_counts_painted_elements_and_decoder_rejects_the_removed_table() {
    let program = arcweft_bundle::standard_view::dialogue_program();
    let bytes = program.encode_canonical_section().unwrap();
    assert_eq!(
        ViewProgramResource::decode_canonical_section(&bytes).unwrap(),
        program
    );
    assert!(
        ViewProgramResource::decode_canonical_section_with_budget(
            &bytes,
            ViewResourceBudget {
                surfaces: 0,
                ..ViewResourceBudget::default()
            },
        )
        .is_err()
    );
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::ViewProgram,
        SectionCodecBudget::default(),
    )
    .unwrap();
    let transcript = envelope
        .fields
        .iter()
        .find(|field| field.id == FieldId(1))
        .unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&transcript.payload).unwrap();
    json["surfaces"] = serde_json::json!([]);
    let legacy = envelope_with_replaced_field_payload(
        &envelope,
        FieldId(1),
        &serde_json::to_vec(&json).unwrap(),
    );
    assert_eq!(
        ViewProgramResource::decode_canonical_section(&legacy),
        Err(arcweft_bundle::resource_codec::SectionCodecError::NonCanonicalTable("view_program"))
    );
}

#[test]
fn view_theme_palette_changes_are_content_only() {
    let old = fixture_theme(PresentationColor::rgb(0x25, 0x63, 0xEB));
    let new = fixture_theme(PresentationColor::rgb(0x58, 0xA6, 0xFF));

    assert_eq!(
        old.compatibility_with(&new),
        ViewResourceCompatibility::ContentOnly
    );
    assert_eq!(
        migrated_view_section_compatibility(
            BundleSectionKind::ViewTheme,
            &old.encode_canonical_section().expect("old encodes"),
            &new.encode_canonical_section().expect("new encodes"),
        )
        .expect("compatibility decodes"),
        Some(PatchCompatibility::ContentOnly),
    );
}

#[test]
fn view_input_secure_policy_changes_are_restart_required() {
    let old = fixture_input(ViewSecureInputPolicy::Plain);
    let new = fixture_input(ViewSecureInputPolicy::Password);

    assert_eq!(
        old.compatibility_with(&new),
        ViewResourceCompatibility::RestartRequired,
    );
    assert_eq!(
        migrated_view_section_compatibility(
            BundleSectionKind::ViewInput,
            &old.encode_canonical_section().expect("old encodes"),
            &new.encode_canonical_section().expect("new encodes"),
        )
        .expect("compatibility decodes"),
        Some(PatchCompatibility::RestartRequired),
    );
}

#[test]
fn view_resource_rejects_json_fallback() {
    let json = br#"{"style_program_id":"style.dialogue","tokens":[]}"#;

    assert!(
        ViewStyleResource::decode_canonical_section(json).is_err(),
        "migrated View resource decode must require compact AWFB section magic",
    );
}

fn assert_round_trip<T>(
    codec: ProductSectionCodecKind,
    bytes: &[u8],
    decode: fn(&[u8]) -> Result<T, arcweft_bundle::resource_codec::SectionCodecError>,
    expected: &T,
) where
    T: EncodeAgain + std::fmt::Debug + PartialEq,
{
    assert_ne!(bytes.first(), Some(&b'{'), "{codec:?} must not be JSON");
    assert_eq!(bytes[..8], codec.magic(), "{codec:?} compact magic");
    let decoded = decode(bytes).expect("compact section decodes");
    assert_eq!(&decoded, expected);
    assert_eq!(
        bytes,
        decoded.encode_again(codec).as_slice(),
        "{codec:?} bytes must be deterministic",
    );
}

trait EncodeAgain {
    fn encode_again(&self, codec: ProductSectionCodecKind) -> Vec<u8>;
}

impl EncodeAgain for ViewProgramResource {
    fn encode_again(&self, codec: ProductSectionCodecKind) -> Vec<u8> {
        assert_eq!(codec, ProductSectionCodecKind::ViewProgram);
        self.encode_canonical_section().expect("program re-encodes")
    }
}

impl EncodeAgain for ViewStyleResource {
    fn encode_again(&self, codec: ProductSectionCodecKind) -> Vec<u8> {
        assert_eq!(codec, ProductSectionCodecKind::ViewStyle);
        self.encode_canonical_section().expect("style re-encodes")
    }
}

impl EncodeAgain for ViewTextResource {
    fn encode_again(&self, codec: ProductSectionCodecKind) -> Vec<u8> {
        assert_eq!(codec, ProductSectionCodecKind::ViewText);
        self.encode_canonical_section().expect("text re-encodes")
    }
}

impl EncodeAgain for ViewInputResource {
    fn encode_again(&self, codec: ProductSectionCodecKind) -> Vec<u8> {
        assert_eq!(codec, ProductSectionCodecKind::ViewInput);
        self.encode_canonical_section().expect("input re-encodes")
    }
}

impl EncodeAgain for ViewThemeResource {
    fn encode_again(&self, codec: ProductSectionCodecKind) -> Vec<u8> {
        assert_eq!(codec, ProductSectionCodecKind::ViewTheme);
        self.encode_canonical_section().expect("theme re-encodes")
    }
}

fn envelope_with_extra_field(envelope: &ProductResourceEnvelope, field: ResourceField) -> Vec<u8> {
    let mut fields = envelope.fields.clone();
    fields.push(field);
    ProductResourceEnvelope::new(
        envelope.header.codec,
        envelope.strings.clone(),
        envelope.public_ids.clone(),
        envelope.enums.clone(),
        fields,
        envelope.header.record_count,
    )
    .expect("envelope rebuilds")
    .encode_canonical()
    .expect("envelope re-encodes")
}

fn envelope_with_replaced_field_payload(
    envelope: &ProductResourceEnvelope,
    field_id: FieldId,
    payload: &[u8],
) -> Vec<u8> {
    let fields: Vec<ResourceField> = envelope
        .fields
        .iter()
        .map(|field| {
            if field.id == field_id {
                ResourceField::new(
                    field.id,
                    field.requirement,
                    field.wire_type,
                    field.nesting_depth,
                    field.reference_count,
                    payload.to_vec(),
                )
            } else {
                field.clone()
            }
        })
        .collect();
    ProductResourceEnvelope::new(
        envelope.header.codec,
        envelope.strings.clone(),
        envelope.public_ids.clone(),
        envelope.enums.clone(),
        fields,
        envelope.header.record_count,
    )
    .expect("envelope rebuilds")
    .encode_canonical()
    .expect("envelope re-encodes")
}

fn exported_part_program() -> ViewProgramResource {
    let sources = source_map("main.arcw", &"x".repeat(128));
    let source_refs = source_refs(&sources);
    let source = source_refs[0].clone();
    ViewProgramResource {
        program_id: arcweft_view::ViewProgramId::try_new("program.exported-parts").unwrap(),
        source_refs: source_refs.clone(),
        definitions: vec![
            ViewDefinitionResource {
                public_id: view_ref("view.Left"),
                body: ViewInstructionSpan::new(0, 2),
                styles: Vec::new(),
                parameters: Vec::new(),
                construction_identity: None,
                parameter_contract: None,
                state_schema_hash: 0,
            },
            ViewDefinitionResource {
                public_id: view_ref("view.Right"),
                body: ViewInstructionSpan::new(2, 3),
                styles: Vec::new(),
                parameters: Vec::new(),
                construction_identity: None,
                parameter_contract: None,
                state_schema_hash: 0,
            },
        ],
        instructions: vec![
            ViewProgramInstruction::EmitCustom {
                element: "element.left.shared".to_owned(),
                styles: Vec::new(),
                part: Some(local_part("part.shared")),
                source: None,
            },
            ViewProgramInstruction::EmitCustom {
                element: "element.left.other".to_owned(),
                styles: Vec::new(),
                part: Some(local_part("part.other")),
                source: None,
            },
            ViewProgramInstruction::EmitCustom {
                element: "element.right.shared".to_owned(),
                styles: Vec::new(),
                part: Some(local_part("part.shared")),
                source: None,
            },
        ],
        exported_parts: vec![
            exported_part(
                "view.Left",
                "part.shared",
                "part.public",
                &source_refs,
                &source,
                0,
            ),
            exported_part(
                "view.Right",
                "part.shared",
                "part.public",
                &source_refs,
                &source,
                40,
            ),
        ],
        ..ViewProgramResource::default()
    }
}

fn exported_part(
    owner: &str,
    local: &str,
    public: &str,
    source_refs: &[ProductSourceRef],
    source: &ProductSourceRef,
    start: u32,
) -> ViewExportedPart {
    ViewExportedPart {
        target: ViewOwnedPartRef::new(view_ref(owner), local_part(local)),
        public_name: part_public(public),
        source: ViewPartExportSourceRef {
            declaration: source_range(source_refs, source, start, start + 32),
            local_name: source_range(source_refs, source, start + 12, start + 20),
            public_name: source_range(source_refs, source, start + 24, start + 31),
        },
    }
}

fn view_ref(value: &str) -> ViewDefinitionRef {
    ViewDefinitionRef::new(ViewId::try_new(value).expect("valid View definition identity"))
}

fn local_part(value: &str) -> ViewPartLocalName {
    ViewPartLocalName::try_new(value).expect("valid local part identity")
}

fn part_public(value: &str) -> ViewPartName {
    ViewPartName::try_new(value).expect("valid public part identity")
}

fn sourced_program(view_id: &str) -> ViewProgramResource {
    let sources = source_map(&format!("{view_id}.arcw"), "x");
    let source_refs = source_refs(&sources);
    let source = source_refs[0].clone();
    ViewProgramResource {
        program_id: arcweft_view::ViewProgramId::try_new(format!("program.{view_id}")).unwrap(),
        source_refs: source_refs.clone(),
        definitions: vec![ViewDefinitionResource {
            public_id: view_ref(view_id),
            body: ViewInstructionSpan::new(0, 1),
            styles: Vec::new(),
            parameters: Vec::new(),
            construction_identity: None,
            parameter_contract: None,
            state_schema_hash: 0,
        }],
        instructions: vec![ViewProgramInstruction::EmitCustom {
            element: format!("{view_id}.element"),
            styles: Vec::new(),
            part: None,
            source: Some(source_range(&source_refs, &source, 0, 1)),
        }],
        ..ViewProgramResource::default()
    }
}

fn fixture_program() -> ViewProgramResource {
    ViewProgramResource {
        task_plan_bindings: arcweft_bundle::resource_codec::view::ViewTaskPlanAssertions::default(),
        program_id: arcweft_view::ViewProgramId::try_new("view.program.dialogue").unwrap(),
        source_refs: Vec::new(),
        definitions: vec![ViewDefinitionResource {
            public_id: view_ref("view.dialogue"),
            body: ViewInstructionSpan::new(0, 5),
            styles: vec![named_style("style.dialogue")],
            parameters: Vec::new(),
            construction_identity: None,
            parameter_contract: None,
            state_schema_hash: 0xD1A1_06A0_0000_0001,
        }],
        value_programs: vec![
            constant_value_program(ViewValueProgramId(0), FxRuntimeValue::I32(1)),
            constant_value_program(
                ViewValueProgramId(1),
                FxRuntimeValue::F32(FiniteF32::try_new(1.0).unwrap()),
            ),
        ],
        value_inputs: vec![],
        instructions: vec![
            ViewProgramInstruction::OpenElement {
                element: ViewElementKind::Column,
                target: None,
                styles: vec![ViewStyleApplicationTarget::inline(ViewStylePatchId::new(7))],
                part: Some(local_part("part.root")),
                key: Some(7),
                source: None,
            },
            ViewProgramInstruction::EmitText {
                text_source: "text.dialogue.title".to_owned(),
                text_block: "text.block.dialogue.title".to_owned(),
                styles: vec![named_style("style.dialogue.secondary")],
                part: Some(local_part("part.title")),
                source: None,
            },
            ViewProgramInstruction::BindHandler {
                event: EventKind::Activate,
                handler: ViewHandlerProgramId::from_checked_digest([7; 32]),
                source: None,
            },
            ViewProgramInstruction::EmitCustom {
                element: "Spacer".to_owned(),
                styles: Vec::new(),
                part: None,
                source: None,
            },
            ViewProgramInstruction::CloseElement,
        ],
        handlers: vec![ViewHandlerRef {
            program: ViewHandlerProgramId::from_checked_digest([7; 32]),
            captures: Vec::new(),
            result: ViewHandlerResult::new(
                ViewHandlerResultRole::DialogueAction,
                ViewHandlerValueTypeId::from_semantic_digest([8; 32]),
            ),
        }],
        exported_parts: vec![],
        semantic_targets: vec![ViewSemanticTarget {
            public_id: "semantic.dialogue.title".to_owned(),
            target: "heading".to_owned(),
            view: None,
            label_text_source: Some("text.dialogue.title".to_owned()),
            source: None,
        }],
        layout_bounds: vec![
            ViewLayoutBoundsResource::text_control(
                "input.dialogue.name",
                ViewLogicalRect::from_px(48, 48, 420, 48),
            ),
            ViewLayoutBoundsResource::semantic_target(
                "input.dialogue.name",
                ViewLogicalRect::from_px(48, 48, 420, 48),
            ),
        ],
        text_blocks: vec![ViewTextBlockResource::new(
            "text.block.dialogue.title",
            Some("view.dialogue".to_owned()),
            Some("scroll.dialogue.body".to_owned()),
            "text.dialogue.title",
            ViewTextBlockBounds::from_px(48, 112, 420, 24),
        )],
        action_buttons: Vec::new(),
        focus_groups: Vec::new(),
        focus_navigation: Vec::new(),
        adapter_requirements: vec![],
    }
}

fn constant_value_program(id: ViewValueProgramId, value: FxRuntimeValue) -> ViewValueProgram {
    ViewValueProgram::validate(
        id,
        ValueProgramSchema::new(vec![], vec![], value.value_type()),
        vec![
            ValueInstruction::Constant { value },
            ValueInstruction::Return,
        ],
    )
    .unwrap()
}

fn fixture_style() -> ViewStyleResource {
    let sheet_source = ViewStyleSourceId::new(0);
    let patch_source = ViewStyleSourceId::new(1);
    let sheet_id = ViewStyleSheetId::try_new("style.dialogue").expect("valid sheet ID");
    let token_id = ViewStyleTokenId::try_new("token.accent").expect("valid token ID");
    let token = ViewStyleToken::new(
        token_id.clone(),
        ViewStyleValueKind::Color,
        ViewSpecifiedValue::Color {
            value: ViewColorValue::Literal {
                color: PresentationColor::rgb(0x25, 0x63, 0xEB),
            },
        },
        sheet_source,
    )
    .expect("valid token");
    let selector = ViewStyleSelector::new(vec![
        ViewStyleSelectorSequence::new(
            None,
            Some(arcweft_view::ViewStyleTargetKind::Element(
                ViewElementKind::Column,
            )),
            None,
            Vec::new(),
        )
        .expect("valid ancestor selector"),
        ViewStyleSelectorSequence::new(
            Some(arcweft_view::ViewStyleCombinator::Child),
            Some(arcweft_view::ViewStyleTargetKind::Element(
                ViewElementKind::Button,
            )),
            None,
            vec![ViewStylePredicate::ElementState(
                ViewElementState::FocusVisible,
            )],
        )
        .expect("valid target selector"),
    ])
    .expect("valid selector");
    let declaration = ViewStyleDeclaration::new(
        ViewPropertyKind::BackgroundColor,
        ViewSpecifiedValue::Token {
            token: token_id,
            value_kind: ViewStyleValueKind::Color,
        },
        ViewStyleAssignOp::Replace,
        sheet_source,
    )
    .expect("valid declaration");
    let rule =
        ViewStyleRule::new(selector, None, vec![declaration], 0, sheet_source).expect("valid rule");
    let sheet =
        ViewStyleSheet::new(sheet_id.clone(), vec![token], vec![rule]).expect("valid sheet");
    let patch = ViewStylePatch::new(
        ViewStylePatchId::new(7),
        vec![
            ViewStyleDeclaration::new(
                ViewPropertyKind::Opacity,
                ViewSpecifiedValue::Ratio {
                    value: arcweft_view::ViewRatioMilli::new(750).expect("valid ratio"),
                },
                ViewStyleAssignOp::Replace,
                patch_source,
            )
            .expect("valid patch declaration"),
        ],
    );
    let sources = source_map("style.arcw", "abcd");
    let source_refs = source_refs(&sources);
    let source = source_refs[0].clone();
    ViewStyleResource {
        style_program_id: "view.style.program".to_owned(),
        source_refs: source_refs.clone(),
        program: ViewStyleProgram::try_new(vec![sheet], vec![patch]).expect("valid Style program"),
        source_map_refs: vec![
            source_range(&source_refs, &source, 0, 1),
            source_range(&source_refs, &source, 2, 3),
        ],
        adapter_requirements: Vec::new(),
    }
}

fn source_map(label: &str, text: &str) -> SourceMapSection {
    let document = SourceDocument::try_new(
        SourceDocumentId::try_new(label).expect("source ID"),
        SourceName::path(label),
        text,
    )
    .expect("source document");
    SourceMapSection::try_from_documents(&[&document]).expect("source map")
}

fn source_refs(source_map: &SourceMapSection) -> Vec<ProductSourceRef> {
    source_map
        .documents()
        .map(arcweft_bundle::resource_codec::SourceMapDocument::product_source_ref)
        .collect()
}

fn source_range(
    source_refs: &[ProductSourceRef],
    source: &ProductSourceRef,
    start_byte: u32,
    end_byte: u32,
) -> SourceRangeRef {
    SourceRangeRef::try_for_source(source_refs, source, start_byte, end_byte)
        .expect("source is present")
}

fn named_style(id: &str) -> ViewStyleApplicationTarget {
    ViewStyleApplicationTarget::named(
        ViewStyleSheetId::try_new(id).expect("valid fixture sheet ID"),
    )
}

fn fixture_text() -> ViewTextResource {
    ViewTextResource {
        sources: vec![
            ViewTextSourceRecord {
                public_id: "text.dialogue.content".to_owned(),
                kind: ViewTextSourceKind::Dialogue {
                    parameter: "dialogue".to_owned(),
                    projection: DialogueTextProjection::Content,
                },
                source: None,
            },
            ViewTextSourceRecord {
                public_id: "text.dialogue.name".to_owned(),
                kind: ViewTextSourceKind::Localized {
                    key: "view.dialogue.name".to_owned(),
                    locale: Some("en-US".to_owned()),
                },
                source: None,
            },
            ViewTextSourceRecord {
                public_id: "text.dialogue.title".to_owned(),
                kind: ViewTextSourceKind::Literal {
                    value: "Hello".to_owned(),
                },
                source: None,
            },
        ],
        localized: vec![ViewLocalizedTextResource {
            key: "view.dialogue.name".to_owned(),
            locale: Some("en-US".to_owned()),
            document: RichTextDocument::new(vec![RichTextNode::Text {
                text: "Guest".to_owned(),
            }]),
        }],
        rich_text_documents: vec![],
        display_frames: vec![],
        source_ranges: vec![],
        reveal_policies: vec![],
        cursor_policies: vec![],
        redactions: vec![ViewSecureRedactionMetadata {
            text_source: "text.dialogue.name".to_owned(),
            classification: ViewObserveClassification::AgentMasked,
            replacement: Some("[redacted]".to_owned()),
        }],
    }
}

fn fixture_input(secure_policy: ViewSecureInputPolicy) -> ViewInputResource {
    ViewInputResource {
        options: vec![ViewInputOptions {
            public_id: "input.dialogue.name".to_owned(),
            view: None,
            containing_scroll_region: None,
            kind: ViewInputKind::TextField,
            value_text_source: "text.dialogue.name".to_owned(),
            placeholder_text_source: Some("text.dialogue.placeholder".to_owned()),
            purpose: TextInputPurpose::Name,
            autocorrect: TextAssistPolicy::Enabled,
            spellcheck: TextAssistPolicy::Enabled,
            capitalization: TextCapitalization::Words,
            enter_key: EnterKeyHint::Done,
            multiline: false,
            selection_policy: ViewTextSelectionPolicy::Enabled,
            shortcut_policy: ViewTextShortcutPolicy::Enabled,
            tab_policy: ViewTextTabPolicy::FocusNavigation,
            vertical_navigation_policy: ViewTextVerticalNavigationPolicy::LogicalLine,
            secure_policy,
            composition_on_blur: CompositionOnBlurPolicy::Commit,
            submit_handler: Some(ViewHandlerProgramId::from_checked_digest([7; 32])),
            change_handler: Some(ViewHandlerProgramId::from_checked_digest([9; 32])),
            adapter_requirements: vec![],
        }],
        adapter_requirements: vec![],
    }
}

fn fixture_theme(accent: PresentationColor) -> ViewThemeResource {
    ViewThemeResource {
        palette_overrides: vec![SystemColorOverride {
            color: SystemColor::Accent,
            light: Some(accent),
            dark: Some(PresentationColor::rgb(0x58, 0xA6, 0xFF)),
            source: None,
        }],
        environment: PresentationEnvironmentOverrides::empty(),
        dark_mode_visual_golden_ids: vec!["golden.view.dialogue.dark".to_owned()],
    }
}

#[test]
fn scalar_repeat_and_ordinal_input_have_no_compatibility_reader() {
    let repeat = serde_json::json!({"repeat_keyed": {"source_program": 0, "key_program": 0, "body_span": 0, "source": null}});
    assert!(serde_json::from_value::<ViewProgramInstruction>(repeat).is_err());
    let input = serde_json::json!({"repeat_ordinal": {"view": "view.Main", "binding": "item"}});
    assert!(serde_json::from_value::<ViewValueInputSource>(input).is_err());
}

#[test]
fn text_control_handler_owners_are_authenticated_with_the_complete_input_catalog() {
    use arcweft_view::{ViewHandlerResult, ViewHandlerResultRole, ViewHandlerTransitionValueRole};
    let id = ViewHandlerProgramId::from_checked_digest([0x71; 32]);
    let mut program = ViewProgramResource {
        handlers: vec![ViewHandlerRef {
            program: id,
            captures: Vec::new(),
            result: ViewHandlerResult::new(
                ViewHandlerResultRole::StateTransition {
                    value: ViewHandlerTransitionValueRole::Unit,
                    writes: Box::new([]),
                },
                arcweft_core::pattern::RuntimeCheckedType::Tuple(vec![
                    arcweft_core::pattern::RuntimeCheckedType::Unit,
                ])
                .semantic_identity_digest(),
            ),
        }],
        ..ViewProgramResource::default()
    };
    // A structural program candidate is serializable before ViewInput joins it;
    // complete product admission still rejects an unowned callback.
    program.encode_canonical_section().unwrap();
    assert!(program.validate_handler_owners(None).is_err());
    let mut input = fixture_input(ViewSecureInputPolicy::Plain);
    input.options[0].change_handler = Some(id);
    input.options[0].submit_handler = None;
    program.validate_handler_owners(Some(&input)).unwrap();
    input.options[0].change_handler = Some(ViewHandlerProgramId::from_checked_digest([0x72; 32]));
    assert!(program.validate_handler_owners(Some(&input)).is_err());
    input.options[0].change_handler = Some(id);
    program.handlers[0].captures.push(
        arcweft_view::ViewParameterInput::new(
            arcweft_view::ViewParameterCoordinate::try_from_index(0).unwrap(),
            arcweft_core::pattern::RuntimeCheckedType::Unit.semantic_identity_digest(),
        )
        .into(),
    );
    assert!(
        program.validate_handler_owners(Some(&input)).is_err(),
        "text write-back has no lexical capture packet"
    );
}
