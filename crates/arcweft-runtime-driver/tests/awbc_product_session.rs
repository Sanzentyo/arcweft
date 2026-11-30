use arcweft_bundle::container::{BundleView, ReadBudget};
use arcweft_bundle::fx_definitions::FxDefinitions;
use arcweft_bundle::resource_codec::SourceMapSection;
use arcweft_bundle::resource_codec::{
    ViewRuntimeActionButton, ViewRuntimeActionButtonAction, ViewRuntimeButtonBounds,
    ViewRuntimeControlVisualStyle,
};
use arcweft_bundle::{ArcweftBundle, BundleFormat, BundleManifest, BundleRuntimeSummary};
use arcweft_core::task::GenerationId;
use arcweft_core::{
    awbc::{
        fiber::{AwbcFiberStateSnapshot, FiberScopeCleanup, FiberState},
        schema::{
            AwbcBlock, AwbcBlockId, AwbcConstant, AwbcConstantId, AwbcEffectPlan, AwbcEffectPlanId,
            AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget, AwbcFlowBinding,
            AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFrameSlot,
            AwbcFrameSlotRole, AwbcFunction, AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId,
            AwbcFunctionKind, AwbcProgram, AwbcRuntimeType, AwbcRuntimeTypeShape,
            AwbcSafePointKind, AwbcScopeId, AwbcSignature, AwbcSignatureId, AwbcStringId,
            AwbcTableRange, AwbcTerminator, AwbcTypeId,
        },
    },
    effect::{RuntimeAssertionGuardId, RuntimeAssertionProfile},
    entry::{
        EntryBindingIdentity, FlowContractHash, RuntimeEntryRoles, RuntimeFlowExecutable,
        RuntimeFlowSchema,
    },
    pattern::{
        RuntimeCheckedType, RuntimeOpaqueTypeOwner, RuntimeOpaqueTypeProducerId,
        RuntimeSemanticTypeId,
    },
    plan::{
        EntryRuntimeId, FlowRuntimeId, RuntimeCallableAttachedContract, RuntimeCallableInputSource,
        RuntimeCallablePosition, RuntimeCallableRetainedInput, RuntimeCallableRetainedRole,
        RuntimeCallableStateDefinition, RuntimeCallableTransition, RuntimeEntryKind,
        RuntimeEntrySpec, RuntimeEntryTarget, RuntimeEvaluatedEffectSeed, RuntimeExprSeed,
        RuntimeExprSeedKind, RuntimeFlowOpSeed, RuntimeFlowSeed, RuntimeFunctionTypeContract,
        RuntimePlanBuilder, RuntimePlanTypeProjection, RuntimePlanTypeSeed,
    },
    runtime_id::RuntimeCallableStateId,
    task::{
        AssetLoadKind, CancelScopeId, HostRestartPolicy, NeedProducerContractDigest,
        NeedProducerRequestProjection, NeedProducerSiteDigest, NeedProducerTaskPlan,
        RuntimeProgramOwner, TaskClass, TaskPolicy, TaskPriority,
    },
    value::{
        RuntimeAssetContentDigest, RuntimeBundleAssetBinding, RuntimeBundleAssetOpaqueRole,
        RuntimeBundleAssetResourceId, RuntimeCallableValue, RuntimeEntityReference,
        RuntimeImageHandleValue, RuntimeLocalReadMode, RuntimeValue,
    },
};
use arcweft_id::presentation::PresentationHandleId;
use arcweft_id::{AssetId, AssetVirtualPath, DeclarationIdentityFamily, LocaleTag};
use arcweft_interaction_model::input::{
    InputEpoch, InputEventKind, InputSequence, InteractionTarget, RoutedInputEvent,
};
use arcweft_interaction_model::presentation::PresentationResourceKind;
use arcweft_presentation::fx::{
    FiniteF32, FxAbiHash, FxDefinition, FxDefinitionParameter, FxDefinitionParameterType,
    FxDiagnosticCode, FxGraph, FxGraphChildPath, FxId, FxInstanceIdentity, FxInstanceOwnerKey,
    FxRuntimeType, FxRuntimeValue,
};
use arcweft_runtime_driver::{
    clock::RuntimeClockStep,
    presentation_handles::{PresentationHandleRecord, PresentationResourceState},
    session::{
        BundleEntryStart, BundleHotSwapError, BundleSession, BundleSessionError,
        BundleSessionOptions, BundleStepInput,
    },
    session_save::{
        BUNDLE_SESSION_SAVE_SCHEMA_ID, BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        BundleSessionArtifactIdentity, BundleSessionPendingBlocker, BundleSessionSaveError,
        BundleSessionSnapshot,
    },
};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::DialogueContentCatalog;
use arcweft_view::ViewMountId;

fn live_snapshot_fiber(
    owner: &RuntimeProgramOwner,
    snapshot: &BundleSessionSnapshot,
) -> FiberState {
    snapshot
        .executor
        .state
        .fiber
        .clone()
        .into_live_for_program(owner)
        .expect("program-bound fiber snapshot reconstructs for inspection")
}

fn save_snapshot_fiber(
    snapshot: &mut BundleSessionSnapshot,
    fiber: &FiberState,
    owner: &RuntimeProgramOwner,
) {
    snapshot.executor.state.fiber = AwbcFiberStateSnapshot::from_live(
        fiber,
        &mut arcweft_core::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
        ),
    )
    .expect("live fiber projects to its inert snapshot");
}

fn fixture_runtime_artifact_fingerprint() -> arcweft_core::effect::RuntimeArtifactFingerprint {
    arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
        .expect("fixture runtime artifact fingerprint is non-zero")
}

#[test]
fn awbc_product_bundle_session_from_awfb_requires_and_uses_product_awbc() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    let step = session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    assert!(
        step.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        step.diagnostics
    );
}

#[test]
fn typed_entry_override_precedes_bundle_default_and_is_catalog_checked() {
    let bundle = entry_selection_product_bundle();

    let default_session = BundleSession::new(&bundle, BundleSessionOptions::default())
        .expect("bundle default entry starts");
    assert_eq!(
        default_session
            .snapshot_session()
            .expect("default session snapshots")
            .active_entry
            .id,
        EntryRuntimeId::from_source_entity_body("entry.main").expect("default entry ID")
    );

    let alternate_id =
        EntryRuntimeId::from_source_entity_body("entry.secondary").expect("alternate entry ID");
    let override_session = BundleSession::new(
        &bundle,
        BundleSessionOptions {
            entry: Some(alternate_id.clone()),
            ..BundleSessionOptions::default()
        },
    )
    .expect("typed override entry starts");
    assert_eq!(
        override_session
            .snapshot_session()
            .expect("override session snapshots")
            .active_entry
            .id,
        alternate_id
    );

    let unknown = EntryRuntimeId::from_source_entity_body("entry.missing")
        .expect("unknown but canonical entry ID");
    let error = BundleSession::new(
        &bundle,
        BundleSessionOptions {
            entry: Some(unknown.clone()),
            ..BundleSessionOptions::default()
        },
    )
    .expect_err("unknown typed override must fail closed");
    assert!(matches!(
        error,
        BundleSessionError::ProductAwbcEntry { entry }
            if entry == unknown.public_label().into_string()
    ));
}

fn entry_selection_product_bundle() -> ArcweftBundle {
    let mut builder = RuntimePlanBuilder::new();
    for (ordinal, (entry_label, flow_label)) in [
        ("entry.main", "flow.main"),
        ("entry.secondary", "flow.secondary"),
    ]
    .into_iter()
    .enumerate()
    {
        let byte = u8::try_from(ordinal + 1).expect("fixture ordinal fits u8");
        let flow = FlowRuntimeId::from_checked_declaration_digest([byte; 32], flow_label)
            .expect("fixture checked Flow identity");
        builder
            .admit_type_batch(
                [arcweft_core::plan::RuntimePlanTypeSeed::new(
                    arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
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
                    arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
                    arcweft_core::plan::RuntimeEffectSet::empty(),
                ),
                arcweft_core::plan::RuntimeExecutableBodySeed {
                    effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                    ops: (vec![RuntimeFlowOpSeed::Return(entry_label.to_owned())])
                        .into_boxed_slice(),
                },
            ))
            .expect("fixture Flow admits");
        builder
            .push_flow_schema(RuntimeFlowSchema {
                flow: flow.clone(),
                parameters: Vec::new(),
            })
            .expect("fixture Flow schema admits");
        builder
            .push_flow_executable(RuntimeFlowExecutable {
                flow: flow.clone(),
                contract: FlowContractHash::from_bytes([byte; 32]),
                controller: None,
            })
            .expect("fixture Flow executable admits");
        builder
            .push_entry(RuntimeEntrySpec {
                id: EntryRuntimeId::from_source_entity_body(entry_label)
                    .expect("fixture Entry identity"),
                kind: RuntimeEntryKind::Cli,
                binding: EntryBindingIdentity::from_bytes([byte; 32]),
                target: RuntimeEntryTarget::Flow(flow),
                roles: RuntimeEntryRoles::None,
            })
            .expect("fixture Entry admits");
    }
    let plan = builder.finish().expect("entry selection plan seals");
    let dialogue_content = DialogueContentCatalog::new();
    let product_awbc = AwbcLowerer::new(&plan, &dialogue_content, "entry-selection.arcw")
        .lower()
        .expect("entry selection AWBC lowers")
        .program;
    ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            entry: Some("entry.main".to_owned()),
            adapter: None,
            locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeSummary {
                artifact_fingerprint: fixture_runtime_artifact_fingerprint(),
                entry_flow: None,
                flows: 2,
                bytecode_instructions: 2,
                line_task_groups: 0,
                stream_plans: 0,
            },
        },
        source_map("entry-selection.arcw", ""),
        product_awbc,
        dialogue_content,
    )
    .expect("entry selection bundle is valid")
}

#[test]
fn bundle_session_omits_successful_runtime_assertion() {
    let bundle = assertion_product_bundle(true);
    let mut session = BundleSession::new(&bundle, BundleSessionOptions::default())
        .expect("assertion session starts");

    let step = session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );

    assert!(step.assertion_failures.is_empty());
    assert!(step.line_effects.is_empty());
    assert!(step.diagnostics.is_empty());
}

#[test]
fn bundle_session_returns_failed_runtime_assertion_as_typed_core_data() {
    let bundle = assertion_product_bundle(false);
    let mut session = BundleSession::new(&bundle, BundleSessionOptions::default())
        .expect("assertion session starts");

    let step = session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );

    let [failure] = step.assertion_failures.as_slice() else {
        panic!("false assertion must produce exactly one typed failure");
    };
    assert_eq!(
        failure.assertion().guard(),
        RuntimeAssertionGuardId::try_from_bytes([7; 16]).expect("fixture guard")
    );
    assert_eq!(failure.assertion().condition(), "false");
    assert_eq!(failure.assertion().message(), "must be ready");
    assert_eq!(step.line_effects.len(), 1);
    assert!(step.diagnostics.is_empty());
}

#[test]
fn awbc_product_bundle_session_save_bytes_round_trip_restore() {
    let bytes = product_awfb_bytes("entry.main");
    let (mut session, decoded) =
        BundleSession::from_awfb_bytes_with_bundle(&bytes, BundleSessionOptions::default())
            .expect("session and host product open together");
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );

    let identity = BundleView::parse(&bytes, ReadBudget::default())
        .expect("source AWFB parses")
        .artifact_identity();
    assert_eq!(
        decoded.artifact_identity(),
        BundleSessionArtifactIdentity::AwfbContainer { identity }
    );
    assert_eq!(
        decoded.bundle().manifest.entry.as_deref(),
        Some("entry.main")
    );
    assert_eq!(
        session
            .snapshot_session()
            .expect("session snapshot exports")
            .generation
            .artifact,
        BundleSessionArtifactIdentity::AwfbContainer { identity }
    );

    let save = session
        .export_session_save_bytes()
        .expect("session save exports");
    let mut restored = BundleSession::from_awfb_bytes(&bytes, BundleSessionOptions::default())
        .expect("AWBC product session restarts");
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("session save imports");

    let restored_save = restored
        .export_session_save_bytes()
        .expect("restored session save exports");
    assert_eq!(save, restored_save);
}

#[test]
fn session_save_restores_host_selected_locale_into_default_session() {
    let bytes = product_awfb_bytes("entry.main");
    let selected = LocaleTag::try_new("de-DE").expect("canonical locale");
    let mut session = BundleSession::from_awfb_bytes(
        &bytes,
        BundleSessionOptions {
            active_locale: Some(selected.clone()),
            ..BundleSessionOptions::default()
        },
    )
    .expect("host-selected session starts");
    assert_eq!(session.active_locale(), &selected);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let save = session
        .export_session_save_bytes()
        .expect("session exports");

    let mut restored = BundleSession::from_awfb_bytes(&bytes, BundleSessionOptions::default())
        .expect("default session starts");
    assert_ne!(restored.active_locale(), &selected);
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("selected locale restores atomically");
    assert_eq!(restored.active_locale(), &selected);
    assert_eq!(
        restored
            .export_session_save_bytes()
            .expect("restored session exports"),
        save
    );
}

#[test]
fn content_swap_preserves_active_locale_when_project_default_changes() {
    let base = product_bundle_with_label("entry.main", "locale-swap.arcw");
    let selected = LocaleTag::try_new("de-DE").expect("canonical active locale");
    let mut session = BundleSession::new(
        &base,
        BundleSessionOptions {
            active_locale: Some(selected.clone()),
            ..BundleSessionOptions::default()
        },
    )
    .expect("selected session starts");
    let mut target = base.clone();
    target.manifest.locale = arcweft_manifest_model::ProjectLocaleSpec::try_new(
        LocaleTag::try_new("ja-JP").expect("canonical source locale"),
        LocaleTag::try_new("fr-FR").expect("canonical next default"),
        [],
    )
    .expect("accepted project locale");

    session
        .hot_swap_bundle(&target)
        .expect("content swap succeeds");
    assert_eq!(session.active_locale(), &selected);
    session
        .start_foreground_entry_on_current_generation(BundleEntryStart::SessionDefault)
        .expect("active generation starts after content swap");
    assert_eq!(session.active_locale(), &selected);
    assert_eq!(
        session
            .snapshot_session()
            .expect("session snapshots")
            .active_locale,
        selected
    );
}

#[test]
fn default_session_import_requires_catalog_validator_for_asset_handles() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let before = session.snapshot_session().expect("live snapshot exports");
    let save = session_save_with_view_binding(
        &session,
        &image_handle_for_bytes(&session, b"saved image bytes"),
    );

    let error = session
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("standard bundle-owned handles require catalog validation");

    assert!(matches!(
        error,
        BundleSessionSaveError::BundleAssetCatalogValidatorRequired {
            role: RuntimeBundleAssetOpaqueRole::ImageHandle
        }
    ));
    assert_eq!(
        session
            .snapshot_session()
            .expect("rejected import leaves session valid"),
        before
    );
}

#[test]
fn supplied_session_value_validator_rejects_forged_asset_digest_before_commit() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let before = session.snapshot_session().expect("live snapshot exports");
    let save = session_save_with_view_binding(
        &session,
        &image_handle_for_bytes(&session, b"forged image bytes"),
    );
    let catalog_digest = RuntimeAssetContentDigest::try_for_bytes(b"catalog image bytes")
        .expect("catalog digest fits");
    let mut saw_image = false;

    let error = session
        .import_session_save_bytes_with_value_validator(
            &save,
            &arcweft_save::SaveDecodeOptions::default(),
            |value| match arcweft_core::value::runtime_bundle_asset_opaque_role(value) {
                Some(RuntimeBundleAssetOpaqueRole::ImageHandle) => {
                    saw_image = true;
                    let image = RuntimeImageHandleValue::try_from_runtime_value(value)
                        .map_err(|error| error.to_string())?;
                    if image.binding().content_digest() == catalog_digest {
                        Ok(())
                    } else {
                        Err("saved image content digest differs from the accepted catalog".into())
                    }
                }
                Some(role) => Err(format!("unexpected bundle asset role {role:?}")),
                None => Ok(()),
            },
        )
        .expect_err("catalog validator rejects a forged content digest");

    assert!(
        saw_image,
        "the typed callback receives the retained image handle"
    );
    assert!(matches!(
        error,
        BundleSessionSaveError::RuntimeValueValidation { message }
            if message.contains("content digest differs")
    ));
    assert_eq!(
        session
            .snapshot_session()
            .expect("rejected import leaves session valid"),
        before
    );
}

#[test]
fn awbc_product_session_save_preserves_exact_same_label_flow_identity() {
    let first = FlowRuntimeId::from_checked_declaration_digest([0x81; 32], "flow.main")
        .expect("first checked Flow identity");
    let second = FlowRuntimeId::from_checked_declaration_digest([0x82; 32], "flow.main")
        .expect("second checked Flow identity");
    let mut program = minimal_awbc_program("entry.main");
    program.flow_bindings[0].flow = first.clone();
    program.flow_executables[0].metadata.flow = first.clone();
    let mut second_function = program.functions[0].clone();
    second_function.blocks = AwbcTableRange::new(2, 1);
    second_function.entry_block = AwbcBlockId(2);
    program.functions.push(second_function);
    let mut second_block = program.blocks[0].clone();
    second_block.owner = AwbcFunctionId(2);
    program.blocks.push(second_block);
    program.flow_bindings.push(AwbcFlowBinding {
        flow: second.clone(),
        function: AwbcFunctionId(2),
    });
    let bytes = product_bundle_with_program("entry.main", "same-label-save.arcw", program)
        .to_format_bytes(BundleFormat::Awfb)
        .expect("same-label product AWFB encodes");
    let session = product_session_from_bytes(&bytes);
    let before = session
        .snapshot_session()
        .expect("session snapshot exports");
    assert_eq!(
        before.executor.state.live_flow_bindings,
        vec![AwbcFlowBinding {
            flow: first.clone(),
            function: AwbcFunctionId(0),
        }]
    );

    let save = session
        .export_session_save_bytes()
        .expect("same-label session save exports");
    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("same-label session save imports");
    assert_eq!(
        restored
            .snapshot_session()
            .expect("restored snapshot exports")
            .executor
            .state
            .live_flow_bindings,
        before.executor.state.live_flow_bindings
    );
    assert_eq!(
        restored
            .export_session_save_bytes()
            .expect("restored save exports"),
        save
    );

    let before_rejection = restored
        .snapshot_session()
        .expect("pre-rejection snapshot exports");
    let mut substituted = restored
        .snapshot_session()
        .expect("independent rejection candidate");
    substituted.executor.state.live_flow_bindings[0].flow = second;
    let error = restored
        .restore_session_snapshot(substituted)
        .expect_err("same-label semantic Flow substitution must be rejected");
    assert!(matches!(
        error,
        BundleSessionSaveError::Fiber { ref message }
            if message.contains("no longer owns AWBC function 0")
    ));
    assert_eq!(
        restored
            .snapshot_session()
            .expect("rejected restore leaves session unchanged"),
        before_rejection
    );
}

#[test]
fn fx_instances_and_logical_time_restore_atomically_with_the_session() {
    let definition = fx_definition();
    let bundle = product_bundle_with_label("entry.main", "fx-save.arcw")
        .with_fx_definitions(FxDefinitions::try_new([definition.clone()]).expect("Fx inventory"));
    let bytes = bundle
        .to_format_bytes(BundleFormat::Awfb)
        .expect("AWFB encodes");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 250).expect("clock"),
        BundleStepInput::default(),
    );
    let identity = FxInstanceIdentity::new(
        definition.id(),
        FxInstanceOwnerKey::from_view_canonical_bytes(b"view-node-fx"),
        0,
    );
    session
        .retain_fx_instance(
            identity,
            vec![FxRuntimeValue::F32(
                FiniteF32::try_new(1.5).expect("finite"),
            )],
            FxGraphChildPath::try_new(vec![2, 4]).expect("child path"),
            Some(arcweft_presentation::fx::FxAuthoredSeed::new(0xa17e_5eed)),
        )
        .expect("Fx activates");
    session.step_with_clock(
        RuntimeClockStep::from_millis(2, 750).expect("clock"),
        BundleStepInput::default(),
    );
    let expected = session.snapshot_session().expect("snapshot exports");
    assert_eq!(
        expected.presentation.fx.logical_time.seconds().value(),
        FiniteF32::ONE
    );
    assert_eq!(expected.presentation.fx.instances.len(), 1);

    let save = session
        .export_session_save_bytes()
        .expect("Fx session save exports");
    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("Fx session save imports");
    assert_eq!(restored.fx_runtime(), &expected.presentation.fx);

    let before_rejection = restored
        .snapshot_session()
        .expect("restored snapshot exports");
    let mut invalid = restored
        .snapshot_session()
        .expect("independent rejection candidate");
    invalid.runtime.source_label = "must not leak".to_owned();
    let mut invalid_fx = serde_json::to_value(&invalid.presentation.fx).expect("Fx snapshot JSON");
    invalid_fx["instances"][0]["abi_hash"] =
        serde_json::to_value(FxAbiHash::from_bytes([0xa5; 32])).expect("ABI hash JSON");
    invalid.presentation.fx =
        serde_json::from_value(invalid_fx).expect("intrinsically valid Fx snapshot");
    let error = restored
        .restore_session_snapshot(invalid)
        .expect_err("ABI mismatch is rejected");
    assert!(matches!(
        error,
        BundleSessionSaveError::Fx { diagnostic }
            if diagnostic.code == FxDiagnosticCode::AbiMismatch
    ));
    assert_eq!(
        restored
            .snapshot_session()
            .expect("rejected restore leaves state unchanged"),
        before_rejection
    );
}

#[test]
fn rejected_content_patch_keeps_active_fx_presentation_unchanged() {
    let definition = fx_definition();
    let base = product_bundle_with_label("entry.main", "fx-patch.arcw")
        .with_fx_definitions(FxDefinitions::try_new([definition.clone()]).expect("Fx inventory"));
    let mut session =
        BundleSession::new(&base, BundleSessionOptions::default()).expect("Product session starts");
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 250).expect("clock"),
        BundleStepInput::default(),
    );
    session
        .retain_fx_instance(
            FxInstanceIdentity::new(
                definition.id(),
                FxInstanceOwnerKey::from_view_canonical_bytes(b"view-node-fx-patch"),
                0,
            ),
            vec![FxRuntimeValue::F32(FiniteF32::ONE)],
            FxGraphChildPath::try_new(vec![2]).expect("child path"),
            None,
        )
        .expect("Fx activates");
    let before = session.presentation().clone();
    let before_generation = session.active_generation().id;
    let incompatible = FxDefinition::new(
        definition.id().clone(),
        vec![
            FxDefinitionParameter::try_new(
                0,
                "speed",
                FxDefinitionParameterType::Runtime(FxRuntimeType::I32),
                None,
            )
            .expect("incompatible Fx parameter"),
        ],
        FxGraph::default(),
    )
    .expect("incompatible Fx definition");
    let target = product_bundle_with_label("entry.main", "fx-patch.arcw")
        .with_fx_definitions(FxDefinitions::try_new([incompatible]).expect("target Fx inventory"));

    let error = session
        .hot_swap_bundle(&target)
        .expect_err("incompatible content patch is rejected");
    assert!(matches!(error, BundleHotSwapError::FxRuntime(_)));
    assert_eq!(session.active_generation().id, before_generation);
    assert_eq!(session.presentation(), &before);
}

#[test]
fn rejected_session_restore_does_not_partially_mutate_the_live_session() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let before = session.snapshot_session().expect("live snapshot exports");
    let mut invalid = session
        .snapshot_session()
        .expect("independent rejection candidate");
    invalid.runtime.source_label = "invalid restore must not leak".to_owned();
    invalid.runtime.next_step_index = invalid.runtime.next_step_index.saturating_add(99);
    invalid.runtime.runtime_generation_pin = Some(GenerationId::new(
        invalid.generation.active_generation.get().saturating_add(1),
    ));

    let error = session
        .restore_session_snapshot(invalid)
        .expect_err("mismatched generation pin is rejected");
    assert!(matches!(
        error,
        BundleSessionSaveError::GenerationMismatch {
            field: "runtime_generation_pin",
            ..
        }
    ));
    assert_eq!(
        session
            .snapshot_session()
            .expect("live session remains valid"),
        before
    );
}

#[test]
fn restored_dialogue_action_button_requires_sealed_mount_provenance() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let before = session.snapshot_session().expect("live snapshot exports");
    let mut forged = session
        .snapshot_session()
        .expect("independent rejection candidate");
    forged
        .presentation
        .action_buttons
        .push(ViewRuntimeActionButton {
            public_id: "button.forged-dialogue-action".to_owned(),
            target: "button.forged-dialogue-action".to_owned(),
            dialogue_mount: Some(ViewMountId::from_raw(44)),
            view: None,
            containing_scroll_region: None,
            label: "Skip".to_owned(),
            enabled: true,
            bounds: ViewRuntimeButtonBounds::new(0, 0, 1_000, 1_000),
            action: ViewRuntimeActionButtonAction::ActionInvoke {
                action: "SkipLine".to_owned(),
                payload: None,
            },
            style: ViewRuntimeControlVisualStyle::default(),
        });

    let error = session
        .restore_session_snapshot(forged)
        .expect_err("unprojected dialogue action provenance is rejected");
    assert!(matches!(error, BundleSessionSaveError::Presentation { .. }));
    assert_eq!(
        session
            .snapshot_session()
            .expect("rejected restore is atomic"),
        before
    );
}

#[test]
fn presentation_save_rejects_a_forged_resource_outside_execution_custody() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    for state in [
        PresentationResourceState::Mounted,
        PresentationResourceState::Hidden,
    ] {
        let before = session
            .snapshot_session()
            .expect("actual executor snapshot");
        let mut forged = session.snapshot_session().expect("candidate snapshot");
        forged.presentation.presentation_handles = vec![view_handle("handle.forged", state)];
        assert!(matches!(
            session.restore_session_snapshot(forged),
            Err(BundleSessionSaveError::Presentation { .. })
        ));
        assert_eq!(
            session.snapshot_session().unwrap(),
            before,
            "rejection keeps the original executor and presentation"
        );
    }
    let expected = session.snapshot_session().unwrap();
    let save = session.export_session_save_bytes().unwrap();
    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .unwrap();
    assert_eq!(restored.snapshot_session().unwrap(), expected);
}

#[test]
fn presentation_rollback_rejects_forged_tombstones_without_replacing_live_state() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    for state in [
        PresentationResourceState::Released,
        PresentationResourceState::Destroyed,
        PresentationResourceState::Unmounted,
    ] {
        let before = session
            .snapshot_session()
            .expect("actual executor snapshot");
        let mut forged = session.snapshot_session().expect("candidate snapshot");
        forged.presentation.presentation_handles = vec![view_handle("handle.forged", state)];
        assert!(matches!(
            session.restore_session_snapshot(forged),
            Err(BundleSessionSaveError::Presentation { .. })
        ));
        assert_eq!(session.snapshot_session().unwrap(), before);
    }
}
#[test]
fn awbc_save_load_preserves_cleanup_stacks() {
    let mut program = minimal_awbc_program("entry.main");
    program.frame_layouts[0].scopes = vec![arcweft_core::awbc::schema::AwbcScopeDefinition {
        kind: arcweft_core::scope::RuntimeScopeFrameKind::EmittedLexical,
        parent: None,
        identity: arcweft_core::scope::RuntimeScopeIdentity::Named(
            arcweft_id::DeclarationName::try_new("rain").unwrap(),
        ),
    }];
    program.frame_layouts[0].slots.push(AwbcFrameSlot {
        name: None,
        ty: AwbcTypeId(1),
        role: AwbcFrameSlotRole::Local,
        scope_depth: 0,
    });
    program
        .strings
        .extend(["handle.root".to_owned(), "handle.scope".to_owned()]);
    program.instructions = vec![
        arcweft_core::awbc::schema::AwbcInstruction::EnterScope {
            scope: AwbcScopeId(0),
        },
        arcweft_core::awbc::schema::AwbcInstruction::LoadConst {
            dst: arcweft_core::awbc::schema::AwbcRegisterId(0),
            constant: AwbcConstantId(1),
        },
        arcweft_core::awbc::schema::AwbcInstruction::RegisterCleanup {
            key: AwbcStringId(5),
            effect: AwbcEffectPlanId(0),
            args: vec![arcweft_core::awbc::schema::AwbcRegisterId(0)],
        },
        arcweft_core::awbc::schema::AwbcInstruction::ExitScope {
            scope: AwbcScopeId(0),
        },
        arcweft_core::awbc::schema::AwbcInstruction::LoadConst {
            dst: arcweft_core::awbc::schema::AwbcRegisterId(0),
            constant: AwbcConstantId(1),
        },
        arcweft_core::awbc::schema::AwbcInstruction::RegisterCleanup {
            key: AwbcStringId(4),
            effect: AwbcEffectPlanId(0),
            args: vec![arcweft_core::awbc::schema::AwbcRegisterId(0)],
        },
    ];
    program.blocks[0].instructions = AwbcTableRange::new(0, 6);
    program.blocks[1].instructions = AwbcTableRange::new(6, 0);
    program.canonicalize_string_table();
    let bytes = product_bundle_with_program("entry.main", "scoped-cleanup.arcw", program.clone())
        .to_format_bytes(BundleFormat::Awfb)
        .expect("scoped program encodes");
    let session = product_session_from_bytes(&bytes);
    let mut snapshot = session.snapshot_session().expect("snapshot exports");
    let owner = session.program_owner();
    drop(session);
    let mut fiber = live_snapshot_fiber(&owner, &snapshot);
    arcweft_core::awbc::vm::step(
        &program,
        &mut fiber,
        arcweft_core::awbc::vm::VmStepOptions {
            max_instructions: 1,
        },
    )
    .expect("declared lexical scope enters");
    let frame = fiber.active_frame_mut().expect("active frame");
    frame
        .root_cleanups
        .push(cleanup(&program, "handle.root", "root cleanup"));
    frame.scopes[0]
        .cleanups
        .push(cleanup(&program, "handle.scope", "scope cleanup"));
    save_snapshot_fiber(&mut snapshot, &fiber, &owner);
    drop(fiber);

    let mut session = product_session_from_bytes(&bytes);
    let expected = snapshot.executor.clone();
    session
        .restore_session_snapshot(snapshot)
        .expect("snapshot with cleanup stacks restores");
    let save = session
        .export_session_save_bytes()
        .expect("cleanup stack save exports");
    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("cleanup stack save imports");

    assert_eq!(
        restored
            .snapshot_session()
            .expect("restored snapshot")
            .executor,
        expected
    );
}

#[test]
fn session_view_wire_rejects_affine_leaf_before_catalog_validation_and_publication() {
    use arcweft_core::value::{
        AwbcRuntimeValueSnapshot, RuntimeHandleKind, RuntimeOpaquePersistence,
        RuntimeOpaqueValueClass,
    };
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    let before = session.snapshot_session().unwrap();
    let original = exported_session_json(&session);
    let mut invalid = original.clone();
    let AwbcRuntimeValueSnapshot::Opaque(mut opaque) =
        AwbcRuntimeValueSnapshot::from_runtime_value_for_program(
            &image_handle_for_bytes(&session, b"inert preflight fixture"),
            &session.program_owner(),
        )
        .unwrap()
    else {
        panic!("standard ImageHandle has the owning opaque wire grammar")
    };
    opaque.producer = RuntimeHandleKind::Cue.try_producer().unwrap();
    opaque.value_class = RuntimeOpaqueValueClass::AffineHandle(RuntimeHandleKind::Cue);
    opaque.persistence = RuntimeOpaquePersistence::SnapshotOnly;
    opaque.payload = Box::new(AwbcRuntimeValueSnapshot::Unit);
    invalid["view_runtime"]["view_root_bindings"] = serde_json::json!([
        { "name": "forged-handle", "value": AwbcRuntimeValueSnapshot::Opaque(opaque) }
    ]);
    let mut visited_catalog = false;
    let error = session
        .import_session_save_bytes_with_value_validator(
            &encode_session_json_value(&invalid),
            &arcweft_save::SaveDecodeOptions::default(),
            |_| {
                visited_catalog = true;
                Ok(())
            },
        )
        .expect_err("affine inert admission precedes producer/token construction");
    assert!(matches!(error, BundleSessionSaveError::Decode { message }
        if message.contains("unrestricted snapshot contains an affine value")));
    assert!(!visited_catalog);
    assert_eq!(session.snapshot_session().unwrap(), before);
    assert_eq!(exported_session_json(&session), original);
}

#[test]
fn session_view_wire_requires_strict_axis_seed_registry_atomically() {
    assert_eq!(BUNDLE_SESSION_SAVE_SCHEMA_VERSION, 1);
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    let before = session.snapshot_session().expect("live snapshot");
    let original = exported_session_json(&session);
    let mut missing = original.clone();
    missing["view_runtime"]
        .as_object_mut()
        .unwrap()
        .remove("axis_seeds");
    let mut unknown = original.clone();
    unknown["view_runtime"]["axis_seeds"]["unknown"] = serde_json::json!(true);
    for candidate in [missing, unknown] {
        let error = session
            .import_session_save_bytes(
                &encode_session_json_value(&candidate),
                &arcweft_save::SaveDecodeOptions::default(),
            )
            .expect_err("invalid inert View wire rejects");
        assert!(
            matches!(error, BundleSessionSaveError::Decode { .. }),
            "{error:?}"
        );
        assert_eq!(
            session.snapshot_session().expect("unchanged live state"),
            before
        );
        assert_eq!(exported_session_json(&session), original);
    }
}

#[test]
fn session_view_metadata_limits_precede_live_restore_and_preserve_executor() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    let before = session.snapshot_session().unwrap();
    let original = exported_session_json(&session);
    let limits = arcweft_core::entry::RuntimeSchemaLimits::engine_default();
    let oversized_name = "x".repeat(usize::try_from(limits.max_string_bytes).unwrap() + 1);
    let mut invalid = session
        .snapshot_session()
        .expect("independent rejection candidate");
    invalid
        .view_runtime
        .view_root_bindings
        .push(arcweft_core::value::RuntimeBinding {
            name: oversized_name,
            value: RuntimeValue::Unit,
        });
    let error = session.restore_session_snapshot(invalid).unwrap_err();
    assert!(
        matches!(error, BundleSessionSaveError::ViewRuntime { message }
        if message.contains("string_bytes"))
    );
    assert_eq!(session.snapshot_session().unwrap(), before);
    assert_eq!(exported_session_json(&session), original);

    let mut invalid = session
        .snapshot_session()
        .expect("independent rejection candidate");
    invalid.view_runtime.view_root_bindings = (0..=limits.max_sequence_items)
        .map(|_| arcweft_core::value::RuntimeBinding {
            name: String::new(),
            value: RuntimeValue::Unit,
        })
        .collect();
    let error = session.restore_session_snapshot(invalid).unwrap_err();
    assert!(
        matches!(error, BundleSessionSaveError::ViewRuntime { message }
        if message.contains("sequence_items"))
    );
    assert_eq!(session.snapshot_session().unwrap(), before);
    assert_eq!(exported_session_json(&session), original);
}

#[test]
fn session_restore_preflights_root_presence_and_preserves_executor() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    let before = session.snapshot_session().unwrap();
    let original = exported_session_json(&session);
    assert!(before.executor.state.root.is_none());
    let mut invalid = original.clone();
    invalid["executor"]["state"]["root"] =
        serde_json::to_value(arcweft_core::root::RootStateSaveSnapshotV1 {
            state_identity: arcweft_core::entry::RuntimeNominalTypeId::try_new("test.State")
                .unwrap(),
            state_layout: arcweft_core::entry::TypeLayoutHash::from_bytes([0; 32]),
            event_identity: arcweft_core::entry::RuntimeNominalTypeId::try_new("test.Event")
                .unwrap(),
            event_layout: arcweft_core::entry::TypeLayoutHash::from_bytes([0; 32]),
            phase: arcweft_core::root::RootPhase::Initialized {
                value: arcweft_core::value::AwbcRuntimeValueSnapshot::Unit,
                reducer: arcweft_core::root::RootReducerPhase::Ready,
            },
            next_sequence: arcweft_core::root::TransitionSequence::from_u64(0),
            failure: None,
        })
        .unwrap();
    let mut visited = false;
    let error = session
        .import_session_save_bytes_with_value_validator(
            &encode_session_json_value(&invalid),
            &arcweft_save::SaveDecodeOptions::default(),
            |_| {
                visited = true;
                Ok(())
            },
        )
        .unwrap_err();
    assert!(matches!(error, BundleSessionSaveError::Root { message }
        if message.contains("root presence")));
    assert!(!visited);
    assert_eq!(session.snapshot_session().unwrap(), before);
    assert_eq!(exported_session_json(&session), original);
}

#[test]
fn session_view_wire_rebinds_callable_capture_and_rejects_unknown_state_atomically() {
    let bytes = callable_product_awfb_bytes();
    let session = product_session_from_bytes(&bytes);
    let original_owner = session.program_owner();
    let save = session_save_with_view_binding(
        &session,
        &captured_awbc_runtime_callable_value(original_owner.clone()),
    );
    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("program-bound View capture imports");
    let before = restored.snapshot_session().expect("restored snapshot");
    let RuntimeValue::Callable(callable) = &before.view_runtime.view_root_bindings[0].value else {
        panic!("View binding retains the callable");
    };
    assert!(callable.owner().same_program(&restored.program_owner()));
    assert!(!callable.owner().same_program(&original_owner));
    assert_eq!(
        callable.retained(),
        &[RuntimeValue::String("saved value".to_owned())]
    );
    let original_wire = exported_session_json(&restored);
    let mut invalid = original_wire.clone();
    invalid["view_runtime"]["view_root_bindings"][0]["value"]["Callable"]["state"] =
        serde_json::to_value(RuntimeCallableStateId::from_zero_based(1).unwrap()).unwrap();
    restored
        .import_session_save_bytes(
            &encode_session_json_value(&invalid),
            &arcweft_save::SaveDecodeOptions::default(),
        )
        .expect_err("absent callable state rejects before publication");
    assert_eq!(
        restored.snapshot_session().expect("unchanged snapshot"),
        before
    );
    assert_eq!(exported_session_json(&restored), original_wire);
}

#[test]
fn session_save_round_trips_program_owned_awbc_callable_values() {
    let bytes = callable_product_awfb_bytes();
    let session = product_session_from_bytes(&bytes);
    let callable = captured_awbc_runtime_callable_value(session.program_owner());
    let mut snapshot = session.snapshot_session().expect("snapshot exports");
    let owner = session.program_owner();
    drop(session);
    let mut fiber = live_snapshot_fiber(&owner, &snapshot);
    fiber
        .active_frame_mut()
        .expect("active frame")
        .root_cleanups
        .push(FiberScopeCleanup {
            source: owner_cleanup_source(&owner, "handle.callable"),
            args: vec![callable],
        });
    save_snapshot_fiber(&mut snapshot, &fiber, &owner);
    drop(fiber);

    let mut session = product_session_from_bytes(&bytes);
    let expected = snapshot.executor.clone();
    session
        .restore_session_snapshot(snapshot)
        .expect("AWBC-backed callable state restores");
    let encoded = session
        .export_session_save_bytes()
        .expect("AWBC-backed callable state encodes");
    drop(session);
    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&encoded, &arcweft_save::SaveDecodeOptions::default())
        .expect("AWBC-backed callable state imports");

    let restored_snapshot = restored
        .snapshot_session()
        .expect("restored snapshot exports");
    let original_value = &expected.state.fiber.frames[0].root_cleanups[0].args[0];
    let restored_value = &restored_snapshot.executor.state.fiber.frames[0].root_cleanups[0].args[0];
    let (
        arcweft_core::value::AwbcRuntimeValueSnapshot::Callable(original),
        arcweft_core::value::AwbcRuntimeValueSnapshot::Callable(rebound),
    ) = (original_value, restored_value)
    else {
        panic!("both snapshots retain callable value DTOs");
    };
    assert_eq!(rebound.state, original.state);
    assert_eq!(rebound.retained, original.retained);
    assert!(!restored.program_owner().same_program(&owner));
    assert!(rebound.retained.iter().all(|value| matches!(
        value,
        arcweft_core::value::AwbcRuntimeValueSnapshot::String(_)
    )));
}

#[test]
fn session_save_round_trips_opaque_values_and_rejects_invalid_producer_atomically() {
    let program = with_root_cleanup(minimal_awbc_program("entry.main"), "handle.opaque");
    let bytes = product_bundle_with_program("entry.main", "awbc-session.arcw", program)
        .to_format_bytes(BundleFormat::Awfb)
        .unwrap();
    let session = product_session_from_bytes(&bytes);
    let mut snapshot = session.snapshot_session().expect("snapshot exports");
    let owner = session.program_owner();
    drop(session);
    let mut fiber = live_snapshot_fiber(&owner, &snapshot);
    fiber
        .active_frame_mut()
        .expect("active frame")
        .root_cleanups
        .push(FiberScopeCleanup {
            source: owner_cleanup_source(&owner, "handle.opaque"),
            args: vec![opaque_runtime_value()],
        });
    save_snapshot_fiber(&mut snapshot, &fiber, &owner);
    drop(fiber);

    let mut session = product_session_from_bytes(&bytes);
    let expected = snapshot.executor.clone();
    session
        .restore_session_snapshot(snapshot)
        .expect("opaque cleanup state restores");
    let encoded = session
        .export_session_save_bytes()
        .expect("opaque cleanup state encodes");
    let mut tampered = exported_session_json(&session);
    drop(session);
    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&encoded, &arcweft_save::SaveDecodeOptions::default())
        .expect("opaque cleanup state imports");
    assert_eq!(
        restored
            .snapshot_session()
            .expect("restored snapshot exports")
            .executor,
        expected
    );

    let producer = tampered
        .pointer_mut("/executor/state/fiber/frames/0/root_cleanups/0/args/0/Opaque/producer")
        .expect("opaque producer is explicit persisted evidence");
    *producer = serde_json::Value::String(String::new());
    let tampered = arcweft_save::encode_typed_json_save(
        &tampered,
        arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID),
        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
    )
    .expect("tampered payload enters only the outer save envelope");
    let before = restored.snapshot_session().expect("live snapshot exports");
    let error = restored
        .import_session_save_bytes(&tampered, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("invalid opaque producer must reject at decode");
    assert!(
        matches!(
            &error,
            BundleSessionSaveError::Decode { message }
                if message.contains("cannot be empty")
        ),
        "{error:?}"
    );
    assert_eq!(
        restored.snapshot_session().expect("live snapshot remains"),
        before
    );
}

#[test]
fn session_restore_rebinds_awbc_callable_to_selected_program_and_rejects_unknown_state() {
    let bytes = callable_product_awfb_bytes();
    let session = product_session_from_bytes(&bytes);
    let foreign_owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(with_root_cleanup(
        callable_awbc_program(),
        "handle.callable",
    )));
    let foreign = captured_awbc_runtime_callable_value(foreign_owner.clone());
    let mut snapshot = session.snapshot_session().expect("snapshot exports");
    let owner = session.program_owner();
    drop(session);
    let mut fiber = live_snapshot_fiber(&owner, &snapshot);
    fiber
        .active_frame_mut()
        .expect("active frame")
        .root_cleanups
        .push(FiberScopeCleanup {
            source: owner_cleanup_source(&owner, "handle.callable"),
            args: vec![foreign],
        });
    save_snapshot_fiber(&mut snapshot, &fiber, &foreign_owner);
    drop(fiber);

    let mut session = product_session_from_bytes(&bytes);
    session
        .restore_session_snapshot(snapshot)
        .expect("inert AWBC callable state rebinds to the selected program");
    let restored_snapshot = session.snapshot_session().expect("snapshot exports");
    let target_owner = session.program_owner();
    let restored_fiber = live_snapshot_fiber(&target_owner, &restored_snapshot);
    let RuntimeValue::Callable(rebound) = &restored_fiber
        .active_frame()
        .expect("restored active frame")
        .root_cleanups[0]
        .args[0]
    else {
        panic!("restored cleanup retains its AWBC callable");
    };
    assert!(rebound.owner().same_program(&target_owner));
    assert!(!rebound.owner().same_program(&owner));
    drop(restored_fiber);

    let mut invalid_snapshot = session
        .snapshot_session()
        .expect("admitted restored callable snapshot");
    let arcweft_core::value::AwbcRuntimeValueSnapshot::Callable(callable) =
        &mut invalid_snapshot.executor.state.fiber.frames[0].root_cleanups[0].args[0]
    else {
        panic!("saved cleanup is a callable value DTO");
    };
    callable.state = RuntimeCallableStateId::from_zero_based(1)
        .expect("unknown state identity is representable");
    let mut invalid_target = product_session_from_bytes(&bytes);
    let error = invalid_target
        .restore_session_snapshot(invalid_snapshot)
        .expect_err("unknown callable state rejects for the selected program");
    assert!(
        matches!(
            &error,
            BundleSessionSaveError::Fiber { message }
                if message.contains("callable state 2 is absent from its program")
        ),
        "{error:?}"
    );
}

#[test]
fn session_restore_rebuilds_facade_fiber() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    assert!(session.is_finished());
    let save = session
        .export_session_save_bytes()
        .expect("finished session save exports");

    let mut restored = product_session_from_bytes(&bytes);
    assert!(!restored.is_finished());
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("finished session save imports");

    assert!(restored.is_finished());
}

#[test]
fn save_decode_rejects_mismatched_bundle_generation() {
    let source_bytes = product_awfb_bytes("entry.main");
    let target_bytes = product_awfb_bytes("entry.other");
    let session = product_session_from_bytes(&source_bytes);
    let save = session
        .export_session_save_bytes()
        .expect("source save exports");
    let mut target = product_session_from_bytes(&target_bytes);

    let error = target
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("generation mismatch rejects restore");

    assert!(matches!(
        error,
        BundleSessionSaveError::GenerationMismatch { .. }
    ));
}

#[test]
fn save_decode_rejects_same_root_from_a_different_bundle_manifest() {
    let source_bytes = product_awfb_bytes_with_profile("entry.main", "profile.source");
    let target_bytes = product_awfb_bytes_with_profile("entry.main", "profile.target");
    let source_view =
        BundleView::parse(&source_bytes, ReadBudget::default()).expect("source AWFB parses");
    let target_view =
        BundleView::parse(&target_bytes, ReadBudget::default()).expect("target AWFB parses");
    assert_eq!(source_view.content_root(), target_view.content_root());
    assert_ne!(
        source_view.artifact_identity(),
        target_view.artifact_identity()
    );
    let session = product_session_from_bytes(&source_bytes);
    let save = session
        .export_session_save_bytes()
        .expect("source save exports");
    let mut target = product_session_from_bytes(&target_bytes);

    let error = target
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("manifest identity mismatch rejects restore");

    assert!(matches!(
        error,
        BundleSessionSaveError::GenerationMismatch {
            field: "artifact",
            ..
        }
    ));
}

#[test]
fn logical_session_save_rejects_a_different_bundle_manifest() {
    let source_bundle = product_bundle_with_label("entry.main", "source-session.arcw");
    let target_bundle = product_bundle_with_label("entry.main", "target-session.arcw");
    let source = BundleSession::new(&source_bundle, BundleSessionOptions::default())
        .expect("logical source session starts");
    let save = source
        .export_session_save_bytes()
        .expect("logical source save exports");
    let mut target = BundleSession::new(&target_bundle, BundleSessionOptions::default())
        .expect("logical target session starts");

    let error = target
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("logical manifest identity mismatch rejects restore");

    assert!(matches!(
        error,
        BundleSessionSaveError::GenerationMismatch {
            field: "artifact",
            ..
        }
    ));
}

#[test]
fn save_envelope_strict_decode_rejects_future_or_trailing_payloads() {
    let bytes = product_awfb_bytes("entry.main");
    let session = product_session_from_bytes(&bytes);
    let future = encode_session_save_with_version(&session, BUNDLE_SESSION_SAVE_SCHEMA_VERSION + 1);
    let mut target = product_session_from_bytes(&bytes);

    let future_error = target
        .import_session_save_bytes(&future, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("future session save version rejects");

    assert!(matches!(
        future_error,
        BundleSessionSaveError::Decode { message } if message.contains("newer than supported")
    ));

    let mut trailing = session
        .export_session_save_bytes()
        .expect("session save exports");
    trailing.push(0);
    let trailing_error = target
        .import_session_save_bytes(&trailing, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("trailing session save data rejects");

    assert!(matches!(
        trailing_error,
        BundleSessionSaveError::Decode { message } if message.contains("trailing data")
    ));
}

#[test]
fn save_007_predecessor_v1_missing_runtime_generation_pin_is_rejected() {
    let bytes = product_awfb_bytes("entry.main");
    let session = product_session_from_bytes(&bytes);
    let mut predecessor = exported_session_json(&session);
    predecessor
        .get_mut("runtime")
        .and_then(serde_json::Value::as_object_mut)
        .expect("runtime object")
        .remove("runtime_generation_pin");
    let encoded = encode_session_json_value(&predecessor);
    let mut target = product_session_from_bytes(&bytes);
    let before = target.snapshot_session().expect("live snapshot exports");

    let error = target
        .import_session_save_bytes(&encoded, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("missing required generation pin rejects");

    assert!(matches!(
        error,
        BundleSessionSaveError::Decode { message }
            if message.contains("missing field `runtime_generation_pin`")
    ));
    assert_eq!(
        target
            .snapshot_session()
            .expect("rejected decode leaves session valid"),
        before
    );
}

#[test]
fn save_007_unknown_nested_session_field_is_rejected() {
    let bytes = product_awfb_bytes("entry.main");
    let session = product_session_from_bytes(&bytes);
    let mut future = exported_session_json(&session);
    future
        .get_mut("runtime")
        .and_then(serde_json::Value::as_object_mut)
        .expect("runtime object")
        .insert(
            "predecessor_extension".to_owned(),
            serde_json::Value::Bool(true),
        );
    let encoded = encode_session_json_value(&future);
    let mut target = product_session_from_bytes(&bytes);
    let before = target.snapshot_session().expect("live snapshot exports");

    let error = target
        .import_session_save_bytes(&encoded, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("unknown nested field rejects");

    assert!(matches!(
        error,
        BundleSessionSaveError::Decode { message }
            if message.contains("runtime.predecessor_extension")
    ));
    assert_eq!(
        target
            .snapshot_session()
            .expect("rejected decode leaves session valid"),
        before
    );
}

#[test]
fn session_save_rejects_pending_input_events() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.queue_input(RoutedInputEvent::new(
        InputEpoch::new(1),
        InputSequence::new(1),
        InteractionTarget::new("runtime").expect("runtime target"),
        InputEventKind::FocusGained,
    ));

    let error = session
        .export_session_save_bytes()
        .expect_err("pending input blocks save");

    assert!(matches!(
        error,
        BundleSessionSaveError::NonQuiescent {
            blockers
        } if blockers == vec![BundleSessionPendingBlocker::PendingInputEvents { count: 1 }]
    ));
}

fn product_session_from_bytes(bytes: &[u8]) -> BundleSession {
    BundleSession::from_awfb_bytes(bytes, BundleSessionOptions::default())
        .expect("AWBC product session starts")
}

#[test]
fn native_executor_reensures_an_accepted_need_once_after_json_restore() {
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::executor::{
        ArcweftExecutionTier, ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot,
        RuntimeExecutor,
    };
    use arcweft_core::step::{
        RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions,
    };
    use arcweft_core::task::{
        LogicalEpoch, Progress, TaskDispatchIdentity, TaskEvent, TaskEventKind,
        TaskPublicationRevision, TaskSequence,
    };
    use std::num::NonZeroU64;
    let plan = std::sync::Arc::new(restartable_need_plan());
    let entry = &plan.entries()[0].id;
    for tier in [
        ArcweftExecutionTier::RuntimePlanVm,
        ArcweftExecutionTier::StructuredAot,
    ] {
        let new = || {
            let mut executor =
                ArcweftRuntimeExecutor::from_runtime_plan(std::sync::Arc::clone(&plan), tier)
                    .unwrap();
            executor.start_structured_entry(entry).unwrap();
            executor
        };
        let options = RuntimeStepOptions {
            mode: RuntimeStepMode::Drain,
            budget: RuntimeStepBudget { max_ops: 64 },
            max_new_task_requests: 1,
        };
        let mut executor = new();
        let issued = executor.step(RuntimeStepInput::default(), options);
        let [submission] = issued.output.requests.tasks.as_slice() else {
            panic!("the original step issues one Need");
        };
        let submission = submission.clone();
        let identity = TaskDispatchIdentity::new(
            submission.handle().correlation,
            LogicalEpoch(17),
            TaskSequence(52),
        );
        let event = |revision, kind| {
            TaskEvent::from_dispatch(
                identity.clone(),
                TaskPublicationRevision::new(NonZeroU64::new(revision).unwrap()),
                kind,
            )
        };
        let pending = executor.step(
            RuntimeStepInput {
                task_events: vec![
                    event(1, TaskEventKind::Progress(Progress::new(0.5).unwrap())).into(),
                ],
                ..Default::default()
            },
            options,
        );
        assert!(matches!(
            pending.fiber_status,
            FlowFiberStatus::NeedWaiting(_)
        ));
        let launches = executor.recoverable_dispatches();
        let [launch] = launches.as_slice() else {
            panic!("one Restartable Need is retained");
        };
        assert_eq!(launch.publication.unwrap().sequence, TaskSequence(1));
        assert!(!launch.needs_reensure);
        let ArcweftRuntimeExecutorSnapshot::Native(snapshot) = executor.snapshot().unwrap() else {
            panic!("Native Engine snapshot");
        };
        let bytes = serde_json::to_vec(snapshot.as_ref()).unwrap();
        drop(executor);
        let mut executor = new()
            .restore_snapshot(ArcweftRuntimeExecutorSnapshot::Native(
                serde_json::from_slice(&bytes).unwrap(),
            ))
            .unwrap();
        assert!(executor.recoverable_dispatches()[0].needs_reensure);
        let no_new_requests = RuntimeStepOptions {
            budget: RuntimeStepBudget { max_ops: 0 },
            max_new_task_requests: 0,
            ..options
        };
        let issued = executor.step(RuntimeStepInput::default(), no_new_requests);
        assert_eq!(issued.stats.executed_ops, 0);
        assert_eq!(issued.output.requests.tasks, vec![submission.clone()]);
        assert!(
            executor
                .step(RuntimeStepInput::default(), no_new_requests)
                .output
                .requests
                .tasks
                .is_empty()
        );
        let complete = executor.step(
            RuntimeStepInput {
                task_events: vec![
                    event(
                        2,
                        TaskEventKind::Ready(arcweft_core::value::RuntimePayload::from("ready")),
                    )
                    .into(),
                ],
                ..Default::default()
            },
            options,
        );
        assert_eq!(
            complete.fiber_status,
            FlowFiberStatus::Done(FlowExit::Return("done".into()))
        );
        assert!(executor.recoverable_dispatches().is_empty());
    }
}

#[test]
fn restartable_need_session_save_reensures_the_exact_dispatch_once() {
    let bytes = restartable_need_awfb_bytes();
    let mut original = product_session_from_bytes(&bytes);
    let first = original.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let [dispatch] = first.requested_tasks.as_slice() else {
        panic!(
            "Need producer emits one host task: {:?}",
            first.requested_tasks
        );
    };
    let dispatch = dispatch.clone();
    let owner = original
        .product_program_owner_for_dispatch(&dispatch)
        .expect("accepted dispatch retains its original executable lease");
    assert!(owner.same_program(&original.program_owner()));
    let mut foreign = dispatch.clone();
    foreign.sequence = arcweft_core::task::TaskSequence(dispatch.sequence.0 + 1);
    assert!(
        original
            .product_program_owner_for_dispatch(&foreign)
            .is_none()
    );
    let asset_context = dispatch
        .bundle_asset_context()
        .expect("AssetLoad dispatch has a complete artifact context");
    assert_eq!(asset_context.generation(), dispatch.task.spec().generation);
    let artifact = original
        .artifact_identity_for_generation(dispatch.task.spec().generation)
        .expect("dispatch generation image is retained");
    assert_eq!(
        asset_context.artifact().as_bytes(),
        &artifact.binding_digest().as_bytes()
    );
    let saved = original
        .snapshot_session()
        .expect("Restartable Need can be saved");
    assert_eq!(saved.runtime.recoverable_tasks.len(), 1);
    assert_eq!(
        saved.runtime.recoverable_tasks[0].sequence,
        dispatch.sequence
    );
    let encoded = original
        .export_session_save_bytes()
        .expect("session save encodes");

    let mut restored = product_session_from_bytes(&bytes);
    restored
        .import_session_save_bytes(&encoded, &arcweft_save::SaveDecodeOptions::default())
        .expect("exact pending Need restores");
    let reensure = restored.step_with_clock(
        RuntimeClockStep::from_millis(2, 16).expect("clock"),
        BundleStepInput::default(),
    );
    assert_eq!(reensure.requested_tasks, [dispatch.clone()]);
    assert_eq!(
        reensure.requested_tasks[0].bundle_asset_context(),
        Some(asset_context)
    );
    let once = restored.step_with_clock(
        RuntimeClockStep::from_millis(3, 16).expect("clock"),
        BundleStepInput::default(),
    );
    assert!(once.requested_tasks.is_empty());
    assert_eq!(
        restored
            .snapshot_session()
            .expect("pending Need remains saveable")
            .runtime
            .next_task_sequence,
        saved.runtime.next_task_sequence,
    );

    for (tick, ratio) in [(4, 0.25), (5, 0.75)] {
        restored.step_with_clock(
            RuntimeClockStep::from_millis(tick, 16).expect("clock"),
            BundleStepInput {
                task_events: vec![
                    dispatch
                        .clone()
                        .into_event_at_revision(
                            arcweft_core::task::TaskPublicationRevision::new(
                                std::num::NonZeroU64::new(tick - 3).expect("revision"),
                            ),
                            arcweft_core::task::TaskEventKind::Progress(
                                arcweft_core::value::Progress::new(ratio).expect("progress"),
                            ),
                        )
                        .into(),
                ],
                ..BundleStepInput::default()
            },
        );
    }
    let progressed = restored
        .snapshot_session()
        .expect("Progress frontier remains saveable");
    assert_eq!(
        progressed.runtime.recoverable_tasks[0]
            .last_publication_revision
            .expect("Progress has revision")
            .get(),
        2
    );
    let progressed_bytes = restored
        .export_session_save_bytes()
        .expect("Progress save encodes");
    let mut resumed = product_session_from_bytes(&bytes);
    resumed
        .import_session_save_bytes(
            &progressed_bytes,
            &arcweft_save::SaveDecodeOptions::default(),
        )
        .expect("Progress frontier restores");
    let reensure = resumed.step_with_clock(
        RuntimeClockStep::from_millis(6, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let [resumed_dispatch] = reensure.requested_tasks.as_slice() else {
        panic!("one exact Restartable Need re-ensure is required");
    };
    assert_eq!(resumed_dispatch.identity(), dispatch.identity());
    assert_eq!(resumed_dispatch.task, dispatch.task);
    let owner = resumed
        .product_program_owner_for_dispatch(resumed_dispatch)
        .expect("re-ensured dispatch retains its restored executable lease");
    assert!(owner.same_program(&resumed.program_owner()));
    assert!(
        resumed
            .product_program_owner_for_dispatch(&dispatch)
            .is_none()
    );
    assert_eq!(
        resumed_dispatch
            .dispatch_start()
            .last_publication_revision()
            .expect("Progress frontier is retained")
            .get(),
        2,
    );
    let tasks_before = resumed.runtime_tasks(Default::default());
    let checkpoints_before = resumed
        .snapshot_session()
        .unwrap()
        .runtime
        .recoverable_tasks;
    let generation_before = resumed.task_generation(resumed_dispatch.sequence);
    assert_eq!(
        generation_before,
        Some(resumed_dispatch.task.spec().generation)
    );
    for (tick, invalid) in [
        (7, RuntimeValue::Unit),
        (
            8,
            RuntimeValue::String(
                "x".repeat(
                    usize::try_from(
                        arcweft_core::entry::RuntimeSchemaLimits::engine_default()
                            .max_encoded_bytes,
                    )
                    .unwrap()
                        + 1,
                ),
            ),
        ),
    ] {
        let publication = |revision, kind| {
            resumed_dispatch.clone().into_event_at_revision(
                arcweft_core::task::TaskPublicationRevision::new(
                    std::num::NonZeroU64::new(revision).unwrap(),
                ),
                kind,
            )
        };
        let rejected = resumed.step_with_clock(
            RuntimeClockStep::from_millis(tick, 16).unwrap(),
            BundleStepInput {
                task_events: vec![
                    publication(
                        3,
                        arcweft_core::task::TaskEventKind::Progress(
                            arcweft_core::value::Progress::new(0.9).unwrap(),
                        ),
                    )
                    .into(),
                    publication(4, arcweft_core::task::TaskEventKind::Ready(invalid.into())).into(),
                ],
                ..BundleStepInput::default()
            },
        );
        assert!(rejected.diagnostics.iter().any(|diagnostic| {
            diagnostic.contains("publication is outside its admitted contract")
        }));
        assert!(matches!(
            rejected.fiber_status,
            arcweft_core::engine::FlowFiberStatus::NeedWaiting(_)
        ));
        assert_eq!(resumed.runtime_tasks(Default::default()), tasks_before);
        assert_eq!(
            resumed.task_generation(resumed_dispatch.sequence),
            generation_before
        );
        assert_eq!(
            resumed
                .snapshot_session()
                .unwrap()
                .runtime
                .recoverable_tasks,
            checkpoints_before,
        );
    }
    let ready = resumed_dispatch
        .clone()
        .into_event(arcweft_core::task::TaskEventKind::Ready(
            arcweft_core::value::RuntimePayload::new(RuntimeValue::String("ready".to_owned())),
        ));
    let completed = resumed.step_with_clock(
        RuntimeClockStep::from_millis(9, 16).expect("clock"),
        BundleStepInput {
            task_events: vec![ready.into()],
            ..BundleStepInput::default()
        },
    );
    assert_eq!(
        completed.diagnostics,
        [format!(
            "task {} sequence 3 delivered",
            resumed_dispatch.task.task_id()
        )],
    );
    assert!(
        resumed
            .product_program_owner_for_dispatch(resumed_dispatch)
            .is_none()
    );
    assert!(
        resumed
            .snapshot_session()
            .expect("terminal Need remains saveable")
            .runtime
            .recoverable_tasks
            .is_empty()
    );
}

#[test]
fn accepted_need_keeps_its_original_executable_after_content_replacement() {
    let bytes = restartable_need_awfb_bytes();
    let mut session = product_session_from_bytes(&bytes);
    let first = session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let [dispatch] = first.requested_tasks.as_slice() else {
        panic!("one accepted Need dispatch");
    };
    let original = session.program_owner();
    let candidate = ArcweftBundle::from_awfb_slice_with_resource_types(
        &bytes,
        &BundleSessionOptions::default().engine_resource_types,
    )
    .expect("independently decoded equivalent executable");
    let report = session
        .hot_swap_bundle(&candidate)
        .expect("content replacement");
    assert_eq!(
        report.compatibility,
        arcweft_runtime_driver::swap::SwapCompatibility::ContentOnly
    );
    assert_ne!(
        report.generation,
        dispatch.task.handle().correlation.generation
    );
    assert!(!session.program_owner().same_program(&original));
    let retained = session
        .product_program_owner_for_dispatch(dispatch)
        .expect("active task retains a lease");
    assert!(retained.same_program(&original));
}

fn exported_session_json(session: &BundleSession) -> serde_json::Value {
    let encoded = session
        .export_session_save_bytes()
        .expect("session save exports");
    let envelope = arcweft_save::SaveEnvelope::decode_bytes(
        &encoded,
        &arcweft_save::SaveDecodeOptions::default(),
    )
    .expect("session save envelope decodes");
    serde_json::from_slice(&envelope.payload).expect("typed session payload becomes JSON")
}

fn encode_session_save_with_version(session: &BundleSession, schema_version: u32) -> Vec<u8> {
    let encoded = session
        .export_session_save_bytes()
        .expect("session save exports");
    let mut envelope = arcweft_save::SaveEnvelope::decode_bytes(
        &encoded,
        &arcweft_save::SaveDecodeOptions::default(),
    )
    .expect("session save envelope decodes");
    envelope.schema_version = schema_version;
    envelope
        .encode_bytes()
        .expect("session save envelope encodes")
}

fn encode_session_json_value(value: &serde_json::Value) -> Vec<u8> {
    arcweft_save::SaveEnvelope::new(
        arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID),
        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        arcweft_save::TYPED_JSON_CODEC_ID,
        serde_json::to_vec(value).expect("JSON payload encodes"),
    )
    .encode_bytes()
    .expect("save envelope encodes")
}

fn session_save_with_view_binding(session: &BundleSession, value: &RuntimeValue) -> Vec<u8> {
    let mut payload = exported_session_json(session);
    let value = arcweft_core::value::AwbcRuntimeValueSnapshot::from_runtime_value_for_program(
        value,
        &session.program_owner(),
    )
    .expect("binding projects through the actual session program");
    payload["view_runtime"]["view_root_bindings"] = serde_json::json!([
        { "name": "asset-image", "value": value }
    ]);
    encode_session_json_value(&payload)
}

fn image_handle_for_bytes(session: &BundleSession, bytes: &[u8]) -> RuntimeValue {
    let context = session.active_generation().bundle_asset_context();
    let resource = RuntimeBundleAssetResourceId::try_new("asset.bg.room")
        .expect("fixture asset identity is canonical");
    let content_digest =
        RuntimeAssetContentDigest::try_for_bytes(bytes).expect("fixture content digest fits");
    let binding = RuntimeBundleAssetBinding::try_new(context, resource, content_digest)
        .expect("fixture asset binding is valid");
    RuntimeImageHandleValue::from_binding(binding)
        .into_runtime_value()
        .expect("fixture ImageHandle is a standard opaque value")
}

fn product_awfb_bytes(entry: &str) -> Vec<u8> {
    product_awfb_bytes_with_label(entry, "awbc-session.arcw")
}

fn restartable_need_awfb_bytes() -> Vec<u8> {
    let plan = restartable_need_plan();
    let program = AwbcLowerer::new(&plan, &DialogueContentCatalog::new(), "need-session.arcw")
        .lower()
        .expect("Need AWBC lowers")
        .program;
    product_bundle_with_program("entry.main", "need-session.arcw", program)
        .to_format_bytes(BundleFormat::Awfb)
        .expect("Need bundle encodes")
}

fn restartable_need_plan() -> arcweft_core::plan::RuntimePlan {
    use arcweft_core::plan::*;
    let flow = FlowRuntimeId::from_runtime_target_value("flow.restartable_need")
        .expect("fixture flow ID is valid");
    let string_ty = RuntimeSemanticTypeId::from_bytes([0x91; 32]);
    let asset_ty = RuntimeSemanticTypeId::from_bytes([0x92; 32]);
    let need_ty = RuntimeSemanticTypeId::from_bytes([0x93; 32]);
    let mut builder = RuntimePlanBuilder::new();
    let admitted = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(string_ty, RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(asset_ty, RuntimePlanTypeProjection::EntityReference(arcweft_core::value::RuntimeEntityReferenceType::family_only(arcweft_id::ProjectEntityReferenceFamily::Asset))),
                RuntimePlanTypeSeed::new(need_ty, RuntimePlanTypeProjection::Need(string_ty)),
            ],
            [RuntimeLocalDeclarationSeed::new(
                manual_local_source(
                    "arcweft-runtime-driver.fixture.tests.awbc_product_session.restartable_need_awfb_bytes.binding_a",
                ),
                need_ty,
            )],
        )
        .expect("Need types and local admit");
    let need_local = admitted.local_ids()[0].clone();
    let asset_path = AssetVirtualPath::try_new("save/restartable.png").expect("asset path");
    let asset = AssetId::try_from(&asset_path).expect("asset ID");
    let reference = RuntimeEntityReference::try_project(
        DeclarationIdentityFamily::Asset,
        asset.into_public_id(),
    )
    .expect("asset reference");
    let plan = NeedProducerTaskPlan::try_new(
        NeedProducerContractDigest::from_bytes([0x94; 32]),
        NeedProducerSiteDigest::from_bytes([0x95; 32]),
        NeedProducerRequestProjection::AssetLoad {
            kind: AssetLoadKind::Image,
            argument_name: "asset".to_owned(),
        },
        Box::new([asset_ty]),
        string_ty,
        TaskPolicy::JoinSameKey,
        HostRestartPolicy::Restartable,
        TaskClass::AssetDecode,
        TaskPriority(0),
        CancelScopeId("flow".to_owned()),
    )
    .expect("producer plan admits");
    let task_class = plan.class().clone();
    let task_coordinate = builder.reserve_task_plan().unwrap();
    let task_control = builder
        .push_control_effect_contract(RuntimeControlEffectContractDefinition {
            mode: RuntimeTaskControlMode::RuntimeAggregate,
            effects: Box::new([RuntimeControlEffectRow {
                kind: RuntimeControlEffectKind::HostOperation,
                identity: Some(RuntimeControlEffectIdentity::from_checked_digest(
                    *plan.contract().as_bytes(),
                )),
                inputs: Box::new([asset_ty]),
                output: Some(plan.payload_type()),
                cardinality: RuntimeControlEffectCardinality::ExactlyOnce,
                ordering: RuntimeControlEffectOrdering::SingleTerminal,
                cancellation: RuntimeControlEffectCancellation::NotObserved,
                terminal: RuntimeControlEffectTerminalBehavior::Value,
            }]),
            children: Box::new([]),
        })
        .unwrap();
    let function = builder
        .push_flow_seed(RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                string_ty,
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::StartNeedProducer {
                        binding: RuntimePatternSeed::new(
                            need_ty,
                            RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: need_local.clone(),
                            },
                        ),
                        target: arcweft_core::plan::RuntimeNeedProducerStartTargetSeed {
                            task_plan: task_coordinate.clone(),
                            plan,
                            arguments:
                                vec![arcweft_core::plan::RuntimeHostArgumentSeed::Positional(
                            arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity(
                                [42; 32],
                            ),
                            RuntimeExprSeed::new(
                                asset_ty,
                                RuntimeExprSeedKind::EntityRef(reference),
                            ),
                        )],
                        },
                    },
                    RuntimeFlowOpSeed::Await {
                        binding: None,
                        target: arcweft_core::plan::RuntimeAwaitTargetSeed {
                            source: RuntimeExprSeed::new(
                                need_ty,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    need_local,
                                    RuntimeLocalReadMode::Move,
                                )),
                            ),
                        },
                        observers: Vec::new(),
                    },
                    RuntimeFlowOpSeed::ReturnExpr(RuntimeExprSeed::new(
                        string_ty,
                        RuntimeExprSeedKind::Value(RuntimeValue::String("done".to_owned())),
                    )),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("Need flow admits");
    builder
        .define_task_plan(
            &task_coordinate,
            RuntimeTaskPlanSeed::new(
                function,
                arcweft_core::task::NeedProducerFamily::SelectedCallable,
                task_class,
                RuntimeTaskRequestTemplateSeed::new(
                    RuntimeTaskRequestSource::Operation(0),
                    Box::new([RuntimeRequestArgument {
                        role: RuntimeRequestArgumentRole::Positional,
                        identity: None,
                        ty: asset_ty,
                        source: RuntimeRequestValueSource::Literal,
                        path: Box::new([RuntimeRequestPathStep::Operand(0)]),
                    }]),
                    Box::new([]),
                ),
                task_control,
                RuntimeTaskSemanticBinding::Ordinary,
            ),
        )
        .unwrap();
    builder
        .push_flow_schema(RuntimeFlowSchema {
            flow: flow.clone(),
            parameters: Vec::new(),
        })
        .expect("Need Flow schema admits");
    builder
        .push_flow_executable(RuntimeFlowExecutable {
            flow: flow.clone(),
            contract: FlowContractHash::from_bytes([0x96; 32]),
            controller: None,
        })
        .expect("Need Flow executable admits");
    builder
        .push_entry(RuntimeEntrySpec {
            id: EntryRuntimeId::from_source_entity_body("entry.main").expect("entry ID"),
            kind: RuntimeEntryKind::Cli,
            binding: EntryBindingIdentity::from_bytes([0x97; 32]),
            target: RuntimeEntryTarget::Flow(flow),
            roles: RuntimeEntryRoles::None,
        })
        .expect("Need entry admits");
    builder.finish().expect("Need plan seals")
}

fn assertion_product_bundle(condition: bool) -> ArcweftBundle {
    let flow = FlowRuntimeId::from_runtime_target_value("flow.assertion")
        .expect("fixture flow ID is valid");
    let bool_ty = RuntimeSemanticTypeId::from_bytes([1; 32]);
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                bool_ty,
                RuntimePlanTypeProjection::Bool,
            )],
            [],
        )
        .expect("bool type admits");
    builder
        .admit_type_batch(
            [arcweft_core::plan::RuntimePlanTypeSeed::new(
                arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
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
                arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::EvaluatedEffect(RuntimeEvaluatedEffectSeed::Assert {
                        guard: RuntimeAssertionGuardId::try_from_bytes([7; 16])
                            .expect("fixture guard"),
                        condition: RuntimeExprSeed::new(
                            bool_ty,
                            RuntimeExprSeedKind::Value(RuntimeValue::Bool(condition)),
                        ),
                        message: "must be ready".to_owned(),
                        profile: RuntimeAssertionProfile::Always,
                    }),
                    RuntimeFlowOpSeed::Return("done".to_owned()),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("assertion flow admits");
    builder
        .push_flow_schema(RuntimeFlowSchema {
            flow: flow.clone(),
            parameters: Vec::new(),
        })
        .expect("assertion Flow schema admits");
    builder
        .push_flow_executable(RuntimeFlowExecutable {
            flow: flow.clone(),
            contract: FlowContractHash::from_bytes([0x73; 32]),
            controller: None,
        })
        .expect("assertion Flow executable admits");
    builder
        .push_entry(RuntimeEntrySpec {
            id: EntryRuntimeId::from_source_entity_body("entry.main")
                .expect("fixture entry ID is valid"),
            kind: RuntimeEntryKind::Cli,
            binding: EntryBindingIdentity::from_bytes([1; 32]),
            target: RuntimeEntryTarget::Flow(flow),
            roles: RuntimeEntryRoles::None,
        })
        .expect("entry admits");
    let plan = builder.finish().expect("assertion runtime plan is valid");
    let dialogue_content = DialogueContentCatalog::new();
    let product_awbc = AwbcLowerer::new(&plan, &dialogue_content, "assertion-session.arcw")
        .lower()
        .expect("assertion AWBC lowers")
        .program;
    ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            entry: Some("entry.main".to_owned()),
            adapter: None,
            locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeSummary {
                artifact_fingerprint: fixture_runtime_artifact_fingerprint(),
                entry_flow: Some("flow.assertion".to_owned()),
                flows: 1,
                bytecode_instructions: 2,
                line_task_groups: 0,
                stream_plans: 0,
            },
        },
        source_map("assertion-session.arcw", ""),
        product_awbc,
        dialogue_content,
    )
    .expect("assertion bundle is valid")
}

fn product_awfb_bytes_with_label(entry: &str, source_label: &str) -> Vec<u8> {
    product_bundle_with_label(entry, source_label)
        .to_format_bytes(BundleFormat::Awfb)
        .expect("awfb encodes")
}

fn product_awfb_bytes_with_profile(entry: &str, profile_id: &str) -> Vec<u8> {
    let mut bundle = product_bundle_with_label(entry, "awbc-session.arcw");
    bundle.manifest.profile_id = Some(profile_id.to_owned());
    bundle
        .to_format_bytes(BundleFormat::Awfb)
        .expect("awfb encodes")
}

fn product_bundle_with_label(entry: &str, source_label: &str) -> ArcweftBundle {
    product_bundle_with_program(entry, source_label, minimal_awbc_program(entry))
}

fn product_bundle_with_program(
    entry: &str,
    source_label: &str,
    program: AwbcProgram,
) -> ArcweftBundle {
    ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            entry: Some(entry.to_owned()),
            adapter: None,
            locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeSummary {
                artifact_fingerprint: fixture_runtime_artifact_fingerprint(),
                entry_flow: None,
                flows: 0,
                bytecode_instructions: 0,
                line_task_groups: 0,
                stream_plans: 0,
            },
        },
        source_map(source_label, ""),
        program,
        DialogueContentCatalog::new(),
    )
    .expect("standard dialogue source joins source map")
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

fn fx_definition() -> FxDefinition {
    FxDefinition::new(
        FxId::try_new("test", "pulse").expect("Fx identity"),
        vec![
            FxDefinitionParameter::try_new(
                0,
                "speed",
                FxDefinitionParameterType::Runtime(FxRuntimeType::F32),
                None,
            )
            .expect("Fx parameter"),
        ],
        FxGraph::default(),
    )
    .expect("Fx definition")
}

fn view_handle(id: &str, state: PresentationResourceState) -> PresentationHandleRecord {
    PresentationHandleRecord::new(
        PresentationHandleId::try_new(id).expect("valid handle id"),
        PresentationResourceKind::View,
        "view.FeedbackPanel".to_owned(),
        Some("flow.feedback".to_owned()),
        state,
        Some("layer.view".to_owned()),
        1_500,
    )
}

fn cleanup(program: &AwbcProgram, key: &str, value: &str) -> FiberScopeCleanup {
    FiberScopeCleanup {
        source: cleanup_source(program, key),
        args: vec![RuntimeValue::String(value.to_owned())],
    }
}

fn cleanup_source(program: &AwbcProgram, key: &str) -> arcweft_core::awbc::fiber::FiberCursor {
    for (index, block) in program.blocks.iter().enumerate() {
        for offset in 0..block.instructions.len {
            if let arcweft_core::awbc::schema::AwbcInstruction::RegisterCleanup {
                key: declared,
                ..
            } = &program.instructions[(block.instructions.start + offset) as usize]
                && program.strings[declared.index()] == key
            {
                return arcweft_core::awbc::fiber::FiberCursor {
                    function: block.owner,
                    block: AwbcBlockId(index.try_into().unwrap()),
                    instruction_offset: offset,
                };
            }
        }
    }
    panic!("missing fixture cleanup declaration {key}");
}

fn owner_cleanup_source(
    owner: &RuntimeProgramOwner,
    key: &str,
) -> arcweft_core::awbc::fiber::FiberCursor {
    let RuntimeProgramOwner::Awbc(program) = owner else {
        panic!("AWBC fixture owner")
    };
    cleanup_source(program, key)
}

fn with_root_cleanup(mut program: AwbcProgram, key: &str) -> AwbcProgram {
    let register = arcweft_core::awbc::schema::AwbcRegisterId(
        program.frame_layouts[0].slots.len().try_into().unwrap(),
    );
    program.frame_layouts[0].slots.push(AwbcFrameSlot {
        name: None,
        ty: AwbcTypeId(1),
        role: AwbcFrameSlotRole::Local,
        scope_depth: 0,
    });
    let key_id = AwbcStringId(program.strings.len().try_into().unwrap());
    program.strings.push(key.to_owned());
    assert_eq!(program.blocks[0].instructions.len, 0);
    assert!(program.instructions.is_empty());
    program.instructions.extend([
        arcweft_core::awbc::schema::AwbcInstruction::LoadConst {
            dst: register,
            constant: AwbcConstantId(1),
        },
        arcweft_core::awbc::schema::AwbcInstruction::RegisterCleanup {
            key: key_id,
            effect: AwbcEffectPlanId(0),
            args: vec![register],
        },
    ]);
    program.blocks[0].instructions = AwbcTableRange::new(0, 2);
    program.blocks[1].instructions = AwbcTableRange::new(2, 0);
    program.canonicalize_string_table();
    program
}

fn captured_awbc_runtime_callable_value(owner: RuntimeProgramOwner) -> RuntimeValue {
    RuntimeValue::Callable(
        RuntimeCallableValue::try_new(
            owner,
            RuntimeCallableStateId::from_zero_based(0).expect("callable state"),
            [RuntimeValue::String("saved value".to_owned())],
        )
        .expect("admitted callable capture"),
    )
}

fn callable_awbc_program() -> AwbcProgram {
    let entry = "entry.main";
    let mut program = minimal_awbc_program(entry);
    program.functions[1].kind = AwbcFunctionKind::Ordinary;
    program.runtime_types.push(AwbcRuntimeType::new(
        RuntimeSemanticTypeId::from_bytes([0x45; 32]),
        AwbcRuntimeTypeShape::Function {
            contract: RuntimeFunctionTypeContract::default(),
            parameters: Vec::new(),
            result: AwbcTypeId(0),
        },
    ));
    let state = RuntimeCallableStateId::from_zero_based(0).expect("callable state");
    program
        .callable_states
        .push(RuntimeCallableStateDefinition {
            function_type: AwbcTypeId(2),
            origin: state,
            position: RuntimeCallablePosition::Unapplied,
            retained: Box::new([RuntimeCallableRetainedInput {
                role: RuntimeCallableRetainedRole::Capture { position: 0 },
                ty: AwbcTypeId(0),
            }]),
            parameters: Box::new([]),
            result: AwbcTypeId(0),
            attached: RuntimeCallableAttachedContract::None,
            transition: RuntimeCallableTransition::Invoke {
                function: AwbcFunctionId(1),
                captures: Box::new([RuntimeCallableInputSource::Retained { position: 0 }]),
                arguments: Box::new([]),
            },
            partials: Box::new([]),
        });
    program
}

fn callable_product_awfb_bytes() -> Vec<u8> {
    product_bundle_with_program(
        "entry.main",
        "awbc-session.arcw",
        with_root_cleanup(callable_awbc_program(), "handle.callable"),
    )
    .to_format_bytes(BundleFormat::Awfb)
    .expect("callable AWBC bundle encodes")
}

fn opaque_runtime_value() -> RuntimeValue {
    RuntimeOpaqueTypeOwner::exact(
        RuntimeOpaqueTypeProducerId::try_new("fixture.session-save").expect("valid producer"),
        RuntimeSemanticTypeId::from_bytes([91; 32]),
    )
    .try_wrap(RuntimeValue::String("saved opaque payload".to_owned()))
    .expect("exact opaque owner wraps")
}

fn minimal_awbc_program(entry: &str) -> AwbcProgram {
    let flow = FlowRuntimeId::from_checked_declaration_digest([0x71; 32], "flow.main")
        .expect("test checked Flow identity");
    AwbcProgram {
        strings: vec![
            "captured".to_owned(),
            entry.to_owned(),
            "zz.debug".to_owned(),
            "zz.message".to_owned(),
        ],
        constants: vec![
            AwbcConstant::String(AwbcStringId(2)),
            AwbcConstant::String(AwbcStringId(3)),
        ],
        runtime_types: vec![
            AwbcRuntimeType::new(
                RuntimeCheckedType::String.semantic_identity_digest(),
                AwbcRuntimeTypeShape::String,
            ),
            AwbcRuntimeType::dynamic(),
        ],
        signatures: vec![
            AwbcSignature {
                params: Vec::new(),
                result: None,
                effects: AwbcEffectSetId(0),
            },
            AwbcSignature {
                params: vec![AwbcTypeId(0)],
                result: Some(AwbcTypeId(0)),
                effects: AwbcEffectSetId(0),
            },
            AwbcSignature {
                params: vec![AwbcTypeId(1)],
                result: None,
                effects: AwbcEffectSetId(0),
            },
        ],
        frame_layouts: vec![
            AwbcFrameLayout {
                scopes: Vec::new(),
                slots: Vec::new(),
                max_scope_depth: 1,
            },
            AwbcFrameLayout {
                scopes: Vec::new(),
                slots: vec![AwbcFrameSlot {
                    name: Some(AwbcStringId(0)),
                    ty: AwbcTypeId(0),
                    role: AwbcFrameSlotRole::Parameter,
                    scope_depth: 0,
                }],
                max_scope_depth: 0,
            },
        ],
        functions: vec![
            AwbcFunction {
                definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-runtime-driver.tests.awbc_product_session.minimal_awbc_program.definition.0.v1\0").as_bytes()),
                semantic_role: arcweft_core::plan::RuntimeFunctionSemanticRole::Ordinary,
                public_id: Some(AwbcStringId(1)),
                kind: AwbcFunctionKind::Flow,
                signature: AwbcSignatureId(0),
                type_context: None,
                input_ownership: Vec::new(),
                frame_layout: AwbcFrameLayoutId(0),
                blocks: AwbcTableRange::new(0, 1),
                entry_block: AwbcBlockId(0),
                flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
            },
            AwbcFunction {
                definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-runtime-driver.tests.awbc_product_session.minimal_awbc_program.definition.1.v1\0").as_bytes()),
                semantic_role: arcweft_core::plan::RuntimeFunctionSemanticRole::Ordinary,
                public_id: None,
                kind: AwbcFunctionKind::Synthetic,
                signature: AwbcSignatureId(1),
                type_context: None,
                input_ownership: vec![
                    arcweft_core::awbc::schema::AwbcFunctionInputOwnership::capture(
                        manual_awbc_capture_origin(
                            "arcweft-runtime-driver.tests.awbc_product_session.minimal_awbc_program.input-a",
                        ),
                        0,
                        arcweft_core::plan::RuntimeFunctionCaptureMode::Move,
                    ),
                ],
                frame_layout: AwbcFrameLayoutId(1),
                blocks: AwbcTableRange::new(1, 1),
                entry_block: AwbcBlockId(1),
                flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
            },
        ],
        flow_bindings: vec![AwbcFlowBinding {
            flow: flow.clone(),
            function: AwbcFunctionId(0),
        }],
        flow_executables: vec![AwbcFlowExecutable {
            metadata: RuntimeFlowExecutable {
                flow,
                contract: FlowContractHash::from_bytes([0x71; 32]),
                controller: None,
            },
            function: AwbcFunctionId(0),
        }],
        blocks: vec![
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(1),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return {
                    value: Some(arcweft_core::awbc::schema::AwbcRegisterId(0)),
                },
                safe_point: AwbcSafePointKind::CallableBoundary,
                source_map: None,
            },
        ],
        entries: vec![minimal_awbc_entry(entry)],
        effect_plans: vec![AwbcEffectPlan {
            signature: AwbcSignatureId(2),
            capability: None,
            payload: arcweft_core::awbc::schema::AwbcEffectPayload::Log(vec![
                AwbcConstantId(0), AwbcConstantId(1),
            ]),
            resources: Vec::new(),
        }],
        ..AwbcProgram::default()
    }
}

fn minimal_awbc_entry(entry: &str) -> AwbcEntry {
    AwbcEntry {
        runtime_id: EntryRuntimeId::from_source_entity_body(entry).expect("test entry ID is valid"),
        binding: EntryBindingIdentity::from_bytes([1; 32]),
        public_id: AwbcStringId(1),
        kind: AwbcEntryKind::Cli,
        target: AwbcEntryTarget::Function {
            function: AwbcFunctionId(0),
        },
        roles: RuntimeEntryRoles::None,
    }
}

fn manual_local_source(declaration: &str) -> arcweft_core::plan::RuntimeLocalDeclarationSource {
    // This fixture declares a semantic binding name independent of its value,
    // type, source offset, and builder-issued local ordinal.
    let mut identity = blake3::Hasher::new();
    identity.update(b"arcweft.manual-fixture-binding.v1\0");
    identity.update(declaration.as_bytes());
    arcweft_core::plan::RuntimeLocalDeclarationSource::Binding {
        identity: *identity.finalize().as_bytes(),
        declaration: arcweft_core::plan::RuntimeLocalBindingDeclaration::new(
            arcweft_core::plan::RuntimeLocalBindingKind::PatternBinding,
            false,
            arcweft_core::plan::RuntimeLocalBindingStorage::Derived,
        ),
    }
}

fn manual_awbc_capture_origin(declaration: &str) -> arcweft_core::plan::RuntimeLocalOrigin {
    let mut hash = blake3::Hasher::new();
    hash.update(b"arcweft.manual-awbc-capture.v1\0");
    hash.update(declaration.as_bytes());
    arcweft_core::plan::RuntimeLocalOrigin::Binding(*hash.finalize().as_bytes())
}

fn session_save_with_observation_value(
    session: &BundleSession,
    value: RuntimeValue,
    owner: &RuntimeProgramOwner,
) -> Vec<u8> {
    let mut observations = arcweft_core::observation::RuntimeObservationState::default();
    observations.record_effect(&arcweft_core::effect::LineEffectRequest::SignalWrite(
        arcweft_core::effect::RuntimeAssignment::try_new("signal.payload".to_owned(), value)
            .expect("fixture observation is unrestricted"),
    ));
    let saved = arcweft_core::observation::RuntimeObservationSaveSnapshot::from_live_for_program(
        &observations,
        owner,
    )
    .expect("fixture observations have an inert portable projection");
    let mut payload = exported_session_json(session);
    payload["executor"]["state"]["observations"] =
        serde_json::to_value(saved).expect("the owning observation DTO serializes");
    encode_session_json_value(&payload)
}

#[test]
fn observation_only_asset_restore_requires_the_existing_catalog_validator() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let before = session.snapshot_session().expect("live snapshot exports");
    let save = session_save_with_observation_value(
        &session,
        RuntimeValue::Tuple(vec![image_handle_for_bytes(&session, b"saved image bytes")]),
        &session.program_owner(),
    );
    let error = session
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect_err("an observation-only asset still requires catalog validation");
    assert!(matches!(
        error,
        BundleSessionSaveError::BundleAssetCatalogValidatorRequired {
            role: RuntimeBundleAssetOpaqueRole::ImageHandle,
        },
    ));
    assert_eq!(
        session.snapshot_session().expect("session remains valid"),
        before
    );
}

#[test]
fn observation_only_asset_catalog_refusal_restores_the_complete_prior_session() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    session.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    let before = session.snapshot_session().expect("live snapshot exports");
    let save = session_save_with_observation_value(
        &session,
        RuntimeValue::Tuple(vec![image_handle_for_bytes(
            &session,
            b"forged image bytes",
        )]),
        &session.program_owner(),
    );
    let catalog_digest = RuntimeAssetContentDigest::try_for_bytes(b"catalog image bytes")
        .expect("catalog digest fits");
    let mut images_seen = 0;
    let error = session
        .import_session_save_bytes_with_value_validator(
            &save,
            &arcweft_save::SaveDecodeOptions::default(),
            |value| match arcweft_core::value::runtime_bundle_asset_opaque_role(value) {
                Some(RuntimeBundleAssetOpaqueRole::ImageHandle) => {
                    images_seen += 1;
                    let image = RuntimeImageHandleValue::try_from_runtime_value(value)
                        .map_err(|error| error.to_string())?;
                    if image.binding().content_digest() == catalog_digest {
                        Ok(())
                    } else {
                        Err(
                            "observed image content digest differs from the accepted catalog"
                                .into(),
                        )
                    }
                }
                Some(role) => Err(format!("unexpected bundle asset role {role:?}")),
                None => Ok(()),
            },
        )
        .expect_err("the observation-only image cannot bypass its actual catalog callback");
    assert_eq!(images_seen, 1);
    assert!(matches!(
        error,
        BundleSessionSaveError::RuntimeValueValidation { message }
            if message == "observed image content digest differs from the accepted catalog",
    ));
    assert_eq!(
        session.snapshot_session().expect("session remains valid"),
        before
    );
}

#[test]
fn session_catalog_refusal_precedes_executor_construction_for_wire_and_snapshot() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    let before = session.snapshot_session().expect("live snapshot exports");
    let owner = session.program_owner();
    let save = session_save_with_observation_value(
        &session,
        RuntimeValue::Tuple(vec![image_handle_for_bytes(&session, b"unaccepted image")]),
        &owner,
    );
    let payload = arcweft_save::decode_strict_typed_json_save::<serde_json::Value>(
        &save,
        &arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID),
        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        &arcweft_save::SaveDecodeOptions::default(),
    )
    .expect("inert payload decodes");
    let mut seen = 0;
    let error = session
        .import_session_save_bytes_with_value_validator(
            &save,
            &arcweft_save::SaveDecodeOptions::default(),
            |value| {
                if arcweft_core::value::runtime_bundle_asset_opaque_role(value).is_some() {
                    seen += 1;
                    return Err("catalog refused inert asset".into());
                }
                Ok(())
            },
        )
        .expect_err("catalog rejects before executor restoration");
    assert_eq!(seen, 1);
    assert!(
        matches!(error, BundleSessionSaveError::RuntimeValueValidation { message }
        if message == "catalog refused inert asset")
    );
    assert!(session.program_owner().same_program(&owner));
    assert_eq!(session.snapshot_session().unwrap(), before);

    let mut snapshot = session
        .snapshot_session()
        .expect("independent catalog candidate");
    snapshot.executor.state.observations =
        serde_json::from_value(payload["executor"]["state"]["observations"].clone())
            .expect("observations remain inert");
    let mut seen = 0;
    let error = session
        .restore_session_snapshot_with_value_validator(snapshot, |value| {
            if arcweft_core::value::runtime_bundle_asset_opaque_role(value).is_some() {
                seen += 1;
                return Err("catalog refused snapshot asset".into());
            }
            Ok(())
        })
        .expect_err("snapshot catalog rejects before executor restoration");
    assert_eq!(seen, 1);
    assert!(
        matches!(error, BundleSessionSaveError::RuntimeValueValidation { message }
        if message == "catalog refused snapshot asset")
    );
    assert!(session.program_owner().same_program(&owner));
    assert_eq!(session.snapshot_session().unwrap(), before);

    let mut accepted = session
        .snapshot_session()
        .expect("independent catalog candidate");
    accepted.executor.state.observations =
        serde_json::from_value(payload["executor"]["state"]["observations"].clone())
            .expect("observations remain inert");
    let expected = accepted.executor.state.observations.clone();
    let mut seen = 0;
    session
        .restore_session_snapshot_with_value_validator(accepted, |value| {
            if arcweft_core::value::runtime_bundle_asset_opaque_role(value).is_some() {
                seen += 1;
            }
            Ok(())
        })
        .expect("accepted catalog values restore");
    assert_eq!(seen, 1, "the catalog is checked once before restoration");
    assert_eq!(
        session
            .snapshot_session()
            .unwrap()
            .executor
            .state
            .observations,
        expected
    );
}

#[test]
fn session_frame_admission_precedes_catalog_for_wire_and_snapshot() {
    let bytes = product_awfb_bytes("entry.main");
    let mut session = product_session_from_bytes(&bytes);
    let before = session
        .snapshot_session()
        .expect("the original session snapshots");
    let original_wire = exported_session_json(&session);
    let owner = session.program_owner();
    let save = session_save_with_observation_value(
        &session,
        RuntimeValue::Tuple(vec![image_handle_for_bytes(&session, b"unaccepted image")]),
        &owner,
    );
    let mut payload = arcweft_save::decode_strict_typed_json_save::<serde_json::Value>(
        &save,
        &arcweft_save::SaveSchemaId::new(BUNDLE_SESSION_SAVE_SCHEMA_ID),
        BUNDLE_SESSION_SAVE_SCHEMA_VERSION,
        &arcweft_save::SaveDecodeOptions::default(),
    )
    .expect("the candidate remains inert");
    // Original frame signatures/layouts supply the retained values' type
    // obligations. This borrowed admission must finish before external code.
    payload["executor"]["state"]["fiber"]["frames"][0]["function"] = 99.into();
    let mut visited = 0;
    let error = session
        .import_session_save_bytes_with_value_validator(
            &encode_session_json_value(&payload),
            &arcweft_save::SaveDecodeOptions::default(),
            |_| {
                visited += 1;
                Err("catalog must not inspect an invalid frame".into())
            },
        )
        .expect_err("borrowed frame admission refuses before catalog and activation");
    assert!(matches!(error, BundleSessionSaveError::Fiber { .. }));
    assert_eq!(visited, 0);
    assert!(session.program_owner().same_program(&owner));
    assert_eq!(session.snapshot_session().unwrap(), before);
    assert_eq!(exported_session_json(&session), original_wire);

    let mut snapshot = session
        .snapshot_session()
        .expect("an independent in-memory candidate");
    snapshot.executor.state.fiber.frames[0].function = AwbcFunctionId(99);
    snapshot.executor.state.observations =
        serde_json::from_value(payload["executor"]["state"]["observations"].clone())
            .expect("observation assets remain inert");
    let mut visited = 0;
    let error = session
        .restore_session_snapshot_with_value_validator(snapshot, |_| {
            visited += 1;
            Err("catalog must not inspect an invalid frame".into())
        })
        .expect_err("the in-memory entry has the same borrowed preflight");
    assert!(matches!(error, BundleSessionSaveError::Fiber { .. }));
    assert_eq!(visited, 0);
    assert!(session.program_owner().same_program(&owner));
    assert_eq!(session.snapshot_session().unwrap(), before);
    assert_eq!(exported_session_json(&session), original_wire);
}

#[test]
fn cold_observation_callable_restore_binds_the_installed_current_program() {
    let bytes = callable_product_awfb_bytes();
    let session = product_session_from_bytes(&bytes);
    let original_owner = session.program_owner();
    let portable_owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(callable_awbc_program()));
    assert!(!portable_owner.same_program(&original_owner));
    let save = session_save_with_observation_value(
        &session,
        RuntimeValue::Tuple(vec![captured_awbc_runtime_callable_value(
            portable_owner.clone(),
        )]),
        &portable_owner,
    );
    drop(session);
    let mut restored = product_session_from_bytes(&bytes);
    let current_owner = restored.program_owner();
    restored
        .import_session_save_bytes(&save, &arcweft_save::SaveDecodeOptions::default())
        .expect("portable AWBC callable state binds to the selected current program");
    let step = restored.step_with_clock(
        RuntimeClockStep::from_millis(1, 16).expect("clock"),
        BundleStepInput::default(),
    );
    assert!(step.diagnostics.is_empty(), "{:?}", step.diagnostics);
    let RuntimeValue::Tuple(values) = step.observations.signals()["signal.payload"].value() else {
        panic!("the installed observation remains a typed tuple")
    };
    let RuntimeValue::Callable(callable) = &values[0] else {
        panic!("the tuple retains its callable")
    };
    assert!(callable.owner().same_program(&current_owner));
    assert!(!callable.owner().same_program(&original_owner));
    assert_eq!(
        callable.retained(),
        &[RuntimeValue::String("saved value".to_owned())]
    );

    let before = restored
        .snapshot_session()
        .expect("current snapshot exports");
    let mut invalid: serde_json::Value = serde_json::from_slice(
        &arcweft_save::SaveEnvelope::decode_bytes(
            &save,
            &arcweft_save::SaveDecodeOptions::default(),
        )
        .expect("save envelope decodes")
        .payload,
    )
    .expect("inert save JSON decodes");
    invalid["executor"]["state"]["observations"]["signals"]["signal.payload"]["Tuple"][0]["Callable"]
        ["state"] = serde_json::to_value(
        RuntimeCallableStateId::from_zero_based(1).expect("unknown state is representable"),
    )
    .expect("inert state ID serializes");
    let error = restored
        .import_session_save_bytes(
            &encode_session_json_value(&invalid),
            &arcweft_save::SaveDecodeOptions::default(),
        )
        .expect_err("an observation callable cannot restore an absent state");
    assert!(
        matches!(
            &error,
            BundleSessionSaveError::Fiber { message }
                if message.contains("observation 'signal.payload' cannot be restored")
                    && message.contains("callable state 2 is absent from the selected program"),
        ),
        "{error:?}"
    );
    assert_eq!(
        restored
            .snapshot_session()
            .expect("rejection preserves the session"),
        before
    );
}

#[test]
fn live_product_observation_restore_and_hotpatch_install_the_checked_program_owner() {
    use arcweft_core::awbc::product_step::AwbcProductStepExecutor;

    let first_program = std::sync::Arc::new(callable_awbc_program());
    let first_owner = RuntimeProgramOwner::Awbc(std::sync::Arc::clone(&first_program));
    let mut executor = AwbcProductStepExecutor::for_entry_arc(
        std::sync::Arc::clone(&first_program),
        arcweft_core::awbc::schema::AwbcEntryId(0),
        64,
    )
    .expect("the original Product starts");
    let mut snapshot = executor.snapshot().expect("the original Product snapshots");
    let foreign_owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(callable_awbc_program()));
    assert!(!foreign_owner.same_program(&first_owner));
    let mut observations = arcweft_core::observation::RuntimeObservationState::default();
    observations.record_effect(&arcweft_core::effect::LineEffectRequest::SignalWrite(
        arcweft_core::effect::RuntimeAssignment::try_new(
            "signal.callback".to_owned(),
            captured_awbc_runtime_callable_value(foreign_owner.clone()),
        )
        .expect("portable AWBC callable is unrestricted"),
    ));
    snapshot.observations =
        arcweft_core::observation::RuntimeObservationSaveSnapshot::from_live_for_program(
            &observations,
            &foreign_owner,
        )
        .unwrap();
    executor = executor
        .restore_snapshot_owned(snapshot)
        .expect("live snapshot admits and rebinds observations");
    let RuntimeValue::Callable(callable) =
        executor.fiber().frame.observations.signals()["signal.callback"].value()
    else {
        panic!("installed observation is the checked callable")
    };
    assert!(callable.owner().same_program(&first_owner));

    let next_program = std::sync::Arc::new(callable_awbc_program());
    let next_owner = RuntimeProgramOwner::Awbc(std::sync::Arc::clone(&next_program));
    assert!(!next_owner.same_program(&first_owner));
    executor
        .replace_program_preserving_state_arc(next_program)
        .expect("matching checked code admits the hotpatch");
    let RuntimeValue::Callable(callable) =
        executor.fiber().frame.observations.signals()["signal.callback"].value()
    else {
        panic!("hotpatch retains its typed callable")
    };
    assert!(callable.owner().same_program(&next_owner));
    assert!(!callable.owner().same_program(&first_owner));
    assert_eq!(
        callable.retained(),
        &[RuntimeValue::String("saved value".to_owned())]
    );
}
