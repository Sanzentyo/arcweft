use std::sync::Arc;

use crate::pattern::{RuntimeCheckedType, RuntimeSemanticTypeId};
use crate::plan::{
    RuntimeCallableAttachedContract, RuntimeCallableInputSource,
    RuntimeCallableParameterCoordinate, RuntimeCallableParameterInput,
    RuntimeCallableParameterKind, RuntimeCallablePosition, RuntimeCallableRetainedInput,
    RuntimeCallableRetainedRole, RuntimeCallableStateDefinition, RuntimeCallableTransition,
    RuntimeEffectSet, RuntimeExprSeed, RuntimeExprSeedKind, RuntimeFunctionInputBindingSeed,
    RuntimeFunctionInputSource, RuntimeFunctionSiteBodyKind, RuntimeFunctionSiteBodySeed,
    RuntimeFunctionSiteDeclarationSeed, RuntimeLocalDeclarationSeed, RuntimeLocalReadSeed,
    RuntimePatternSeed, RuntimePatternSeedKind, RuntimePlan, RuntimePlanBuilder,
    RuntimePlanTypeProjection, RuntimePlanTypeSeed,
};
use crate::runtime_id::RuntimeCallableStateId;
use crate::task::RuntimeProgramOwner;
use crate::value::{
    RuntimeCallableApplication, RuntimeCallableValue, RuntimeCallableValueError,
    RuntimeLocalReadMode, RuntimeValue,
};

fn captured_identity_plan() -> RuntimePlan {
    let integer = RuntimeCheckedType::Signed(crate::value::RuntimeSignedIntWidth::I64)
        .semantic_identity_digest();
    let function = RuntimeSemanticTypeId::from_bytes([0x8b; 32]);
    let mut builder = RuntimePlanBuilder::new();
    let inputs = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(
                    integer,
                    RuntimePlanTypeProjection::Signed(crate::value::RuntimeSignedIntWidth::I64),
                ),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([integer]),
                        result: integer,
                    },
                ),
            ],
            [
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source("arcweft-core.fixture.value.callable.tests.captured_identity_plan.binding_a"),
                    integer,
                ),
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source("arcweft-core.fixture.value.callable.tests.captured_identity_plan.binding_b"),
                    integer,
                ),
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source("arcweft-core.fixture.value.callable.tests.captured_identity_plan.binding_c"),
                    integer,
                ),
            ],
        )
        .unwrap();
    let site = builder
        .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                [41; 32],
            ),
            role: crate::plan::RuntimeFunctionSemanticRole::Closure,
            function_type: None,
            inputs: Box::new([
                RuntimeFunctionInputBindingSeed {
                    transfer: crate::plan::RuntimeFunctionInputTransfer::Transferred(
                        crate::plan::RuntimeFunctionCaptureMode::Move,
                    ),
                    origin: crate::plan::RuntimeFunctionInputOrigin::Binding([81; 32]),
                    ownership: Default::default(),
                    unrestricted_bindings: Box::new([]),
                    source: RuntimeFunctionInputSource::Capture { position: 0 },
                    input_local: inputs.local_ids()[2].clone(),
                    pattern: RuntimePatternSeed::new(
                        integer,
                        RuntimePatternSeedKind::Bind {
                            mutable: false,
                            local: inputs.local_ids()[0].clone(),
                        },
                    ),
                },
                RuntimeFunctionInputBindingSeed {
                    transfer: crate::plan::RuntimeFunctionInputTransfer::Formal,
                    origin: crate::plan::RuntimeFunctionInputOrigin::Parameter(
                        crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
                            [81; 32],
                        ),
                    ),
                    ownership: Default::default(),
                    unrestricted_bindings: Box::new([]),
                    source: RuntimeFunctionInputSource::Parameter {
                        position: 0,
                        passing: crate::plan::RuntimeFunctionParameterPassing::Value,
                    },
                    input_local: inputs.local_ids()[1].clone(),
                    pattern: RuntimePatternSeed::new(integer, RuntimePatternSeedKind::Discard),
                },
            ]),
            result: integer,
            body_kind: RuntimeFunctionSiteBodyKind::Expression,
            effects: RuntimeEffectSet::empty(),
        })
        .unwrap();
    builder
        .define_function_site_seed(
            &site,
            RuntimeFunctionSiteBodySeed::Expression(RuntimeExprSeed::new(
                integer,
                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                    inputs.local_ids()[0].clone(),
                    RuntimeLocalReadMode::Copy,
                )),
            )),
        )
        .unwrap();
    let state = builder.reserve_callable_state_seed().unwrap();
    builder
        .define_callable_state_seed(
            &state,
            RuntimeCallableStateDefinition {
                function_type: function,
                origin: state.clone(),
                position: RuntimeCallablePosition::Unapplied,
                retained: Box::new([RuntimeCallableRetainedInput {
                    role: RuntimeCallableRetainedRole::Capture { position: 0 },
                    ty: integer,
                }]),
                parameters: Box::new([RuntimeCallableParameterInput {
                    coordinate: RuntimeCallableParameterCoordinate {
                        group: 0,
                        parameter: 0,
                    },
                    kind: RuntimeCallableParameterKind::Fixed,
                    abi_ty: integer,
                    binding_ty: integer,
                }]),
                result: integer,
                attached: RuntimeCallableAttachedContract::None,
                transition: RuntimeCallableTransition::Invoke {
                    function: site,
                    captures: Box::new([RuntimeCallableInputSource::Retained { position: 0 }]),
                    arguments: Box::new([RuntimeCallableInputSource::Argument { position: 0 }]),
                },
                partials: Box::new([]),
            },
        )
        .unwrap();
    builder.finish().unwrap()
}

#[test]
fn snapshot_byte_budget_counts_callable_state_order_and_retained_value() {
    let owner = RuntimeProgramOwner::Plan(Arc::new(captured_identity_plan()));
    let value = RuntimeValue::Callable(
        RuntimeCallableValue::try_new(
            owner.clone(),
            RuntimeCallableStateId::from_zero_based(0).unwrap(),
            [RuntimeValue::i64(42)],
        )
        .unwrap(),
    );
    let function = RuntimeSemanticTypeId::from_bytes([0x8b; 32]);
    let exact = crate::entry::RuntimeSchemaLimits {
        max_encoded_bytes: 23,
        ..crate::entry::RuntimeSchemaLimits::engine_default()
    };
    owner
        .types()
        .validate_snapshot_value(function, &value, exact)
        .unwrap();
    assert!(
        owner
            .types()
            .validate_snapshot_value(
                function,
                &value,
                crate::entry::RuntimeSchemaLimits {
                    max_encoded_bytes: 22,
                    ..exact
                }
            )
            .is_err()
    );
}

#[test]
fn admitted_callable_argument_identity_preserves_captures_and_static_encoding_rejection() {
    use crate::entry::{RuntimeSchemaError, RuntimeSchemaLimits};
    use crate::value::{AwbcRuntimeValueSnapshot, RuntimeRetainedValueAdmission};
    let owner = RuntimeProgramOwner::Plan(Arc::new(captured_identity_plan()));
    let function = RuntimeSemanticTypeId::from_bytes([0x8b; 32]);
    let state = RuntimeCallableStateId::from_zero_based(0).unwrap();
    let mut digests = Vec::new();
    for retained in [42, 43] {
        let value = RuntimeValue::Callable(
            RuntimeCallableValue::try_new(owner.clone(), state, [RuntimeValue::i64(retained)])
                .unwrap(),
        );
        let image =
            AwbcRuntimeValueSnapshot::from_runtime_value_for_program(&value, &owner).unwrap();
        let mut admission = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits::engine_default(),
        );
        admission.validate_typed(&value, function).unwrap();
        let live = admission.admitted_arguments_digest(value.view()).unwrap();
        admission.validate_typed_snapshot(&image, function).unwrap();
        assert_eq!(
            live,
            admission.admitted_arguments_digest(image.view()).unwrap()
        );
        let mut foreign = RuntimeRetainedValueAdmission::for_program(
            RuntimeProgramOwner::Plan(Arc::new(captured_identity_plan())),
            RuntimeSchemaLimits::engine_default(),
        );
        assert!(foreign.validate_typed(&value, function).is_err());
        assert!(foreign.admitted_arguments_digest(value.view()).is_err());
        assert!(crate::entry::schema::canonical_runtime_value_bytes(&value, 1024).is_err());
        assert!(matches!(
            crate::entry::schema::retained_argument_identity_digest(value.view(), 0),
            Err(RuntimeSchemaError::BudgetExceeded {
                budget: "encoded_bytes"
            })
        ));
        let RuntimeValue::Callable(callable) = &value else {
            unreachable!()
        };
        assert_eq!(callable.retained(), &[RuntimeValue::i64(retained)]);
        digests.push(live);
    }
    assert_ne!(digests[0], digests[1]);
}

#[test]
fn inert_callable_admission_uses_original_retained_types_and_preserves_live_lease_checks() {
    use crate::{entry::RuntimeSchemaLimits, value::AwbcRuntimeValueSnapshot};
    let plan = captured_identity_plan();
    let owner = RuntimeProgramOwner::Plan(Arc::new(plan.clone()));
    let function = RuntimeSemanticTypeId::from_bytes([0x8b; 32]);
    let state = RuntimeCallableStateId::from_zero_based(0).unwrap();
    let limits = RuntimeSchemaLimits::engine_default();
    let value = RuntimeValue::Callable(
        RuntimeCallableValue::try_new(owner.clone(), state, [RuntimeValue::i64(42)]).unwrap(),
    );
    let image = AwbcRuntimeValueSnapshot::from_runtime_value_for_program(&value, &owner).unwrap();
    assert_eq!(value.view().label(None).unwrap(), "function/1");
    assert_eq!(
        image.view().label(Some(owner.types())).unwrap(),
        "function/1"
    );
    owner
        .types()
        .validate_inert_snapshot_value(function, &image, limits)
        .unwrap();
    // Resource traversal and typed traversal each visit the callable and its
    // retained scalar. Relating the original function type costs one more step.
    let exact = RuntimeSchemaLimits {
        max_validation_work: 5,
        ..limits
    };
    owner
        .types()
        .validate_inert_snapshot_value(function, &image, exact)
        .unwrap();
    assert!(matches!(
        owner.types().validate_inert_snapshot_value(
            function,
            &image,
            RuntimeSchemaLimits { max_validation_work: 4, ..exact },
        ),
        Err(crate::program_types::RuntimeProgramTypeError::PlanValue(error))
        if matches!(*error, crate::plan::RuntimePlanValueAdmissionError::Value {
            source: crate::entry::RuntimeSchemaError::ValidationWork {
                ref path, limit: 4, consumed: 5,
            }, ..
        } if path == "$[0]")
    ));
    assert_eq!(
        image
            .clone()
            .into_typed_runtime_value_for_program_with_limits(&owner, function, limits)
            .unwrap(),
        value
    );
    let foreign = RuntimeProgramOwner::Plan(Arc::new(plan));
    assert!(
        foreign
            .types()
            .validate_snapshot_value(function, &value, limits)
            .is_err()
    );
    for retained in [vec![], vec![AwbcRuntimeValueSnapshot::Bool(true)]] {
        let candidate =
            AwbcRuntimeValueSnapshot::Callable(crate::value::AwbcRuntimeCallableSnapshot {
                state,
                retained_order: crate::value::RuntimeInputOrder::for_arity(retained.len()).unwrap(),
                retained,
            });
        assert!(
            owner
                .types()
                .validate_inert_snapshot_value(function, &candidate, limits)
                .is_err()
        );
    }
}

#[test]
fn callable_admission_requires_the_complete_retained_layout_and_exact_owner() {
    let owner = RuntimeProgramOwner::Plan(Arc::new(captured_identity_plan()));
    let state = RuntimeCallableStateId::from_zero_based(0).unwrap();
    assert!(matches!(
        RuntimeCallableValue::try_new(owner.clone(), state, []),
        Err(RuntimeCallableValueError::RetainedCount {
            expected: 1,
            actual: 0,
            ..
        })
    ));
    assert!(matches!(
        RuntimeCallableValue::try_new(owner.clone(), state, [RuntimeValue::Bool(true)]),
        Err(RuntimeCallableValueError::RetainedType { position: 0, .. })
    ));
    let callable = RuntimeCallableValue::try_new(owner, state, [RuntimeValue::i64(42)]).unwrap();
    let unrelated = RuntimeProgramOwner::Plan(Arc::new(captured_identity_plan()));
    assert!(matches!(
        callable.validate_for_owner(&unrelated),
        Err(RuntimeCallableValueError::ForeignProgram)
    ));
    for argument in [1, 2] {
        let RuntimeCallableApplication::Invoke(invocation) = callable
            .try_duplicate_unrestricted()
            .unwrap()
            .prepare_group(vec![RuntimeValue::i64(argument)], None)
            .unwrap()
        else {
            panic!("terminal state must invoke");
        };
        assert_eq!(invocation.captures, [RuntimeValue::i64(42)]);
        assert_eq!(invocation.arguments, [RuntimeValue::i64(argument)]);
    }
    assert_eq!(callable.retained(), [RuntimeValue::i64(42)]);
    assert!(matches!(
        callable.prepare_group(vec![RuntimeValue::Unit], None),
        Err(error) if matches!(error.reason(), RuntimeCallableValueError::ArgumentType { position: 0, .. })
    ));
}

#[test]
fn generic_serialization_cannot_publish_or_restore_a_live_callable() {
    let owner = RuntimeProgramOwner::Plan(Arc::new(captured_identity_plan()));
    let callable = RuntimeCallableValue::try_new(
        owner,
        RuntimeCallableStateId::from_zero_based(0).unwrap(),
        [RuntimeValue::i64(42)],
    )
    .unwrap();
    assert!(serde_json::to_value(RuntimeValue::Callable(callable)).is_err());
    assert!(serde_json::from_str::<RuntimeCallableValue>(r#"{"state":1,"retained":[]}"#).is_err());
}

#[test]
fn checked_partial_application_seals_retained_parameter_coordinates() {
    let integer = RuntimeCheckedType::Signed(crate::value::RuntimeSignedIntWidth::I64)
        .semantic_identity_digest();
    let boolean = RuntimeCheckedType::Bool.semantic_identity_digest();
    let initial_type = RuntimeSemanticTypeId::from_bytes([0x93; 32]);
    let partial_type = RuntimeSemanticTypeId::from_bytes([0x94; 32]);
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(
                    integer,
                    RuntimePlanTypeProjection::Signed(crate::value::RuntimeSignedIntWidth::I64),
                ),
                RuntimePlanTypeSeed::new(boolean, RuntimePlanTypeProjection::Bool),
                RuntimePlanTypeSeed::new(
                    initial_type,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([integer, boolean]),
                        result: integer,
                    },
                ),
                RuntimePlanTypeSeed::new(
                    partial_type,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([boolean]),
                        result: integer,
                    },
                ),
            ],
            [
                RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.value.callable.tests.checked_partial_application_seals_retained_parameter_coordinates.binding_a"), integer),
                RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.value.callable.tests.checked_partial_application_seals_retained_parameter_coordinates.binding_b"), boolean),
                RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.value.callable.tests.checked_partial_application_seals_retained_parameter_coordinates.binding_c"), integer),
            ],
        )
        .unwrap();
    let target = builder
        .push_function_site_seed(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
            crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            [integer, boolean]
                .into_iter()
                .enumerate()
                .map(|(position, ty)| RuntimeFunctionInputBindingSeed {
                    transfer: crate::plan::RuntimeFunctionInputTransfer::Formal,
                    origin: crate::plan::RuntimeFunctionInputOrigin::Parameter(
                        crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
                            [81; 32],
                        ),
                    ),
                    ownership: Default::default(),
                    unrestricted_bindings: Box::new([]),
                    source: RuntimeFunctionInputSource::Parameter {
                        position: position as u32,
                        passing: crate::plan::RuntimeFunctionParameterPassing::Value,
                    },
                    input_local: admission.local_ids()[if position == 0 { 2 } else { position }]
                        .clone(),
                    pattern: RuntimePatternSeed::new(
                        ty,
                        if position == 0 {
                            RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: admission.local_ids()[0].clone(),
                            }
                        } else {
                            RuntimePatternSeedKind::Discard
                        },
                    ),
                }),
            RuntimeExprSeed::new(
                integer,
                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                    admission.local_ids()[0].clone(),
                    RuntimeLocalReadMode::Copy,
                )),
            ),
        )
        .unwrap();
    builder
        .push_function_site_seed(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
            crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            [],
            RuntimeExprSeed::new(
                partial_type,
                RuntimeExprSeedKind::Apply {
                    callee: Box::new(RuntimeExprSeed::new(
                        initial_type,
                        RuntimeExprSeedKind::Function {
                            site: target,
                            captures: Box::new([]),
                        },
                    )),
                    args: Box::new([crate::plan::RuntimeCallArgumentSeed::new(
                        RuntimeExprSeed::new(
                            integer,
                            RuntimeExprSeedKind::Value(RuntimeValue::i64(42)),
                        ),
                        crate::value::RuntimeCallArgumentMode::Value,
                        0,
                    )]),
                },
            ),
        )
        .unwrap();
    let plan = Arc::new(builder.finish().unwrap());
    let (initial, definition) = plan
        .callable_states()
        .iter_with_ids()
        .find(|(_, state)| matches!(state.position, RuntimeCallablePosition::Unapplied))
        .unwrap();
    assert_eq!(definition.partials.len(), 1);
    assert_eq!(
        definition.partials[0].parameters.as_ref(),
        [RuntimeCallableParameterCoordinate {
            group: 0,
            parameter: 0
        }]
    );
    let callable =
        RuntimeCallableValue::try_new(RuntimeProgramOwner::Plan(plan), initial, []).unwrap();
    let partial = callable
        .try_bind_prefix(vec![RuntimeValue::i64(42)])
        .unwrap();
    assert_eq!(partial.function_type().unwrap(), partial_type);
    assert_eq!(partial.retained(), [RuntimeValue::i64(42)]);
    let RuntimeCallableApplication::Invoke(invocation) = partial
        .prepare_group(vec![RuntimeValue::Bool(false)], None)
        .unwrap()
    else {
        panic!("the remaining current-group parameter must invoke the original body");
    };
    assert_eq!(
        invocation.arguments,
        [RuntimeValue::i64(42), RuntimeValue::Bool(false)]
    );
}

fn partial_binding_plan(
    kind: crate::plan::RuntimePlanSequenceKind,
    parameter_kind: RuntimeCallableParameterKind,
) -> Result<RuntimePlan, Box<crate::plan::RuntimePlanBuildError>> {
    let unit = RuntimeCheckedType::Unit.semantic_identity_digest();
    let boolean = RuntimeCheckedType::Bool.semantic_identity_digest();
    let sequence =
        RuntimeCheckedType::Sequence(Box::new(RuntimeCheckedType::Unit)).semantic_identity_digest();
    let initial_type = RuntimeSemanticTypeId::from_bytes([0x91; 32]);
    let partial_type = RuntimeSemanticTypeId::from_bytes([0x92; 32]);
    let payload = RuntimeSemanticTypeId::from_bytes([0x93; 32]);
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                RuntimePlanTypeSeed::new(boolean, RuntimePlanTypeProjection::Bool),
                RuntimePlanTypeSeed::new(
                    sequence,
                    if parameter_kind == RuntimeCallableParameterKind::Optional {
                        RuntimePlanTypeProjection::Option {
                            item: unit,
                            some_payload: payload,
                        }
                    } else {
                        RuntimePlanTypeProjection::Sequence { kind, item: unit }
                    },
                ),
                RuntimePlanTypeSeed::new(
                    payload,
                    RuntimePlanTypeProjection::Tuple(Box::new([unit])),
                ),
                RuntimePlanTypeSeed::new(
                    initial_type,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([unit, boolean]),
                        result: unit,
                    },
                ),
                RuntimePlanTypeSeed::new(
                    partial_type,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([boolean]),
                        result: unit,
                    },
                ),
            ],
            [
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source(
                        "arcweft-core.fixture.value.callable.tests.rest_partial_plan.binding_a",
                    ),
                    sequence,
                ),
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source(
                        "arcweft-core.fixture.value.callable.tests.rest_partial_plan.binding_b",
                    ),
                    boolean,
                ),
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source(
                        "arcweft-core.fixture.value.callable.tests.rest_partial_plan.binding_c",
                    ),
                    boolean,
                ),
            ],
        )
        .unwrap();
    let site = builder
        .push_function_site_seed(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
            crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            [sequence, boolean, boolean]
                .into_iter()
                .enumerate()
                .map(|(position, ty)| RuntimeFunctionInputBindingSeed {
                    transfer: crate::plan::RuntimeFunctionInputTransfer::Formal,
                    origin: crate::plan::RuntimeFunctionInputOrigin::Parameter(
                        crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
                            [81; 32],
                        ),
                    ),
                    ownership: Default::default(),
                    unrestricted_bindings: Box::new([]),
                    source: RuntimeFunctionInputSource::Parameter {
                        position: position as u32,
                        passing: crate::plan::RuntimeFunctionParameterPassing::Value,
                    },
                    input_local: admission.local_ids()[position].clone(),
                    pattern: RuntimePatternSeed::new(ty, RuntimePatternSeedKind::Discard),
                }),
            RuntimeExprSeed::new(unit, RuntimeExprSeedKind::Value(RuntimeValue::Unit)),
        )
        .unwrap();
    let initial = builder.reserve_callable_state_seed().unwrap();
    let partial = builder.reserve_callable_state_seed().unwrap();
    let coordinate = RuntimeCallableParameterCoordinate {
        group: 0,
        parameter: 0,
    };
    let second_coordinate = RuntimeCallableParameterCoordinate {
        group: 0,
        parameter: 1,
    };
    builder
        .define_callable_state_seed(
            &initial,
            RuntimeCallableStateDefinition {
                function_type: initial_type,
                origin: initial.clone(),
                position: RuntimeCallablePosition::Unapplied,
                retained: Box::new([]),
                parameters: Box::new([
                    RuntimeCallableParameterInput {
                        coordinate,
                        kind: parameter_kind,
                        abi_ty: unit,
                        binding_ty: sequence,
                    },
                    RuntimeCallableParameterInput {
                        coordinate: second_coordinate,
                        kind: RuntimeCallableParameterKind::Fixed,
                        abi_ty: boolean,
                        binding_ty: boolean,
                    },
                ]),
                result: unit,
                attached: RuntimeCallableAttachedContract::Required { ty: boolean },
                transition: RuntimeCallableTransition::Invoke {
                    function: site.clone(),
                    captures: Box::new([]),
                    arguments: Box::new([
                        RuntimeCallableInputSource::Argument { position: 0 },
                        RuntimeCallableInputSource::Argument { position: 1 },
                        RuntimeCallableInputSource::Attached,
                    ]),
                },
                partials: Box::new([crate::plan::RuntimeCallablePartialTransition {
                    parameters: Box::new([coordinate]),
                    state: partial.clone(),
                    values: Box::new([RuntimeCallableInputSource::Argument { position: 0 }]),
                }]),
            },
        )
        .unwrap();
    builder
        .define_callable_state_seed(
            &partial,
            RuntimeCallableStateDefinition {
                function_type: partial_type,
                origin: initial,
                position: RuntimeCallablePosition::WithinGroup {
                    group: 0,
                    bound: Box::new([coordinate]),
                },
                retained: Box::new([RuntimeCallableRetainedInput {
                    role: RuntimeCallableRetainedRole::Parameter(coordinate),
                    ty: sequence,
                }]),
                parameters: Box::new([RuntimeCallableParameterInput {
                    coordinate: second_coordinate,
                    kind: RuntimeCallableParameterKind::Fixed,
                    abi_ty: boolean,
                    binding_ty: boolean,
                }]),
                result: unit,
                attached: RuntimeCallableAttachedContract::Required { ty: boolean },
                transition: RuntimeCallableTransition::Invoke {
                    function: site,
                    captures: Box::new([]),
                    arguments: Box::new([
                        RuntimeCallableInputSource::Retained { position: 0 },
                        RuntimeCallableInputSource::Argument { position: 0 },
                        RuntimeCallableInputSource::Attached,
                    ]),
                },
                partials: Box::new([]),
            },
        )
        .unwrap();
    builder.finish().map_err(Box::new)
}

#[test]
fn optional_binding_preserves_presence_in_arrow_prefix_and_saved_callable() {
    let owner = RuntimeProgramOwner::Plan(Arc::new(
        partial_binding_plan(
            crate::plan::RuntimePlanSequenceKind::Vec,
            RuntimeCallableParameterKind::Optional,
        )
        .unwrap(),
    ));
    let callable = RuntimeCallableValue::try_new(
        owner.clone(),
        RuntimeCallableStateId::from_zero_based(0).unwrap(),
        [],
    )
    .unwrap();
    let bindings = callable
        .materialize_arrow_arguments(vec![RuntimeValue::Unit, RuntimeValue::Bool(false)])
        .unwrap();
    assert_eq!(
        bindings,
        [
            RuntimeValue::option_some(RuntimeValue::Unit),
            RuntimeValue::Bool(false)
        ]
    );
    let RuntimeCallableApplication::Invoke(invocation) = callable
        .try_duplicate_unrestricted()
        .unwrap()
        .prepare_group(
            vec![RuntimeValue::option_none(), RuntimeValue::Bool(false)],
            Some(RuntimeValue::Bool(true)),
        )
        .unwrap()
    else {
        panic!("a complete checked group invokes the declaration");
    };
    assert_eq!(
        invocation.arguments,
        [
            RuntimeValue::option_none(),
            RuntimeValue::Bool(false),
            RuntimeValue::Bool(true)
        ]
    );
    let error = callable
        .try_duplicate_unrestricted()
        .unwrap()
        .prepare_group(
            vec![RuntimeValue::Unit, RuntimeValue::Bool(false)],
            Some(RuntimeValue::Bool(true)),
        )
        .unwrap_err();
    assert!(matches!(
        error.reason(),
        RuntimeCallableValueError::ArgumentType { position: 0, .. }
    ));
    let prefix = callable.try_bind_prefix(vec![RuntimeValue::Unit]).unwrap();
    assert_eq!(
        prefix.retained(),
        [RuntimeValue::option_some(RuntimeValue::Unit)]
    );
    let saved = crate::value::AwbcRuntimeValueSnapshot::from_runtime_value_for_program(
        &RuntimeValue::Callable(prefix),
        &owner,
    )
    .unwrap();
    let RuntimeValue::Callable(restored) = saved.into_runtime_value_for_program(&owner).unwrap()
    else {
        unreachable!()
    };
    let RuntimeCallableApplication::Invoke(invocation) = restored
        .prepare_group(
            vec![RuntimeValue::Bool(false)],
            Some(RuntimeValue::Bool(true)),
        )
        .unwrap()
    else {
        panic!("the restored prefix invokes the same declaration");
    };
    assert_eq!(
        invocation.arguments,
        [
            RuntimeValue::option_some(RuntimeValue::Unit),
            RuntimeValue::Bool(false),
            RuntimeValue::Bool(true)
        ]
    );
}

#[test]
fn rest_binding_rejects_other_sequence_families() {
    for kind in [
        crate::plan::RuntimePlanSequenceKind::Seq,
        crate::plan::RuntimePlanSequenceKind::Slice,
        crate::plan::RuntimePlanSequenceKind::Array,
    ] {
        let error = partial_binding_plan(kind, RuntimeCallableParameterKind::Rest).unwrap_err();
        assert!(matches!(
            *error,
            crate::plan::RuntimePlanBuildError::Plan(crate::plan::RuntimePlanError::CallableState(
                crate::plan::RuntimeCallableStateError::InvalidLayout { .. }
            ))
        ));
    }
}

#[test]
fn partial_rest_binding_retains_a_pack_and_keeps_attached_content_separate() {
    let owner = RuntimeProgramOwner::Plan(Arc::new(
        partial_binding_plan(
            crate::plan::RuntimePlanSequenceKind::Vec,
            RuntimeCallableParameterKind::Rest,
        )
        .unwrap(),
    ));
    let callable = RuntimeCallableValue::try_new(
        owner,
        RuntimeCallableStateId::from_zero_based(0).unwrap(),
        [],
    )
    .unwrap();
    assert_eq!(callable.remaining_arity().unwrap(), 2);
    assert!(matches!(
        callable
            .try_duplicate_unrestricted()
            .unwrap()
            .try_bind_prefix(vec![RuntimeValue::Bool(true)]),
        Err(error) if matches!(error.reason(), RuntimeCallableValueError::ArgumentType { position: 0, .. })
    ));
    assert!(callable.retained().is_empty());
    let prefix = callable.try_bind_prefix(vec![RuntimeValue::Unit]).unwrap();
    let pack = crate::value::runtime_sequence_values(vec![RuntimeValue::Unit]);
    assert_eq!(prefix.retained(), [pack.clone()]);
    assert_eq!(prefix.remaining_arity().unwrap(), 1);
    let ordinary = prefix
        .materialize_arrow_arguments(vec![RuntimeValue::Bool(false)])
        .unwrap();
    assert!(matches!(
        prefix
            .try_duplicate_unrestricted()
            .unwrap()
            .prepare_group(ordinary, None),
        Err(error) if matches!(error.reason(), RuntimeCallableValueError::RequiredAttached { .. })
    ));
    assert!(matches!(
        prefix.materialize_arrow_arguments(vec![RuntimeValue::Bool(false), RuntimeValue::Bool(true)]),
        Err(error) if matches!(error.reason(), RuntimeCallableValueError::ArgumentCount {
            expected: 1,
            actual: 2,
            ..
        })
    ));
    let ordinary = prefix
        .materialize_arrow_arguments(vec![RuntimeValue::Bool(false)])
        .unwrap();
    let RuntimeCallableApplication::Invoke(invocation) = prefix
        .prepare_group(ordinary, Some(RuntimeValue::Bool(true)))
        .unwrap()
    else {
        panic!("the completed attached group must invoke");
    };
    assert_eq!(
        invocation.arguments,
        [pack, RuntimeValue::Bool(false), RuntimeValue::Bool(true)]
    );
}

fn defaulted_attached_plan_builder(flatten_attached_into_arrow: bool) -> RuntimePlanBuilder {
    let boolean = RuntimeCheckedType::Bool.semantic_identity_digest();
    let function = RuntimeSemanticTypeId::from_bytes([0x8e; 32]);
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(boolean, RuntimePlanTypeProjection::Bool),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: crate::plan::RuntimeFunctionTypeContract::default(),
                        parameters: if flatten_attached_into_arrow {
                            Box::new([boolean])
                        } else {
                            Box::new([])
                        },
                        result: boolean,
                    },
                ),
            ],
            [
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source(
                        "arcweft-core.fixture.value.callable.tests.defaulted_attached_plan_builder.binding_a",
                    ),
                    boolean,
                ),
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source(
                        "arcweft-core.fixture.value.callable.tests.defaulted_attached_plan_builder.binding_b",
                    ),
                    boolean,
                ),
            ],
        )
        .unwrap();
    let input = admission.local_ids()[0].clone();
    let default = builder
        .push_function_site_seed(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
            crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            [],
            RuntimeExprSeed::new(
                boolean,
                RuntimeExprSeedKind::Value(RuntimeValue::Bool(true)),
            ),
        )
        .unwrap();
    let target = builder
        .push_function_site_seed(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
            crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            [RuntimeFunctionInputBindingSeed {
                transfer: crate::plan::RuntimeFunctionInputTransfer::Formal,
                origin: crate::plan::RuntimeFunctionInputOrigin::Parameter(
                    crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity([81; 32]),
                ),
                ownership: Default::default(),
                unrestricted_bindings: Box::new([]),
                source: RuntimeFunctionInputSource::Parameter {
                    position: 0,
                    passing: crate::plan::RuntimeFunctionParameterPassing::Value,
                },
                input_local: admission.local_ids()[1].clone(),
                pattern: RuntimePatternSeed::new(
                    boolean,
                    RuntimePatternSeedKind::Bind {
                        mutable: false,
                        local: input.clone(),
                    },
                ),
            }],
            RuntimeExprSeed::new(
                boolean,
                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                    input,
                    RuntimeLocalReadMode::Copy,
                )),
            ),
        )
        .unwrap();
    let state = builder.reserve_callable_state_seed().unwrap();
    builder
        .define_callable_state_seed(
            &state,
            RuntimeCallableStateDefinition {
                function_type: function,
                origin: state.clone(),
                position: RuntimeCallablePosition::Unapplied,
                retained: Box::new([]),
                parameters: Box::new([]),
                result: boolean,
                attached: RuntimeCallableAttachedContract::Defaulted {
                    ty: boolean,
                    default: crate::plan::RuntimeCallableDefault::Body {
                        function: default,
                        captures: Box::new([]),
                    },
                },
                transition: RuntimeCallableTransition::Invoke {
                    function: target,
                    captures: Box::new([]),
                    arguments: Box::new([RuntimeCallableInputSource::Attached]),
                },
                partials: Box::new([]),
            },
        )
        .unwrap();
    builder
}

#[test]
fn ordinary_arrow_omission_selects_the_default_and_supplied_attached_bypasses_it() {
    let owner = RuntimeProgramOwner::Plan(Arc::new(
        defaulted_attached_plan_builder(false).finish().unwrap(),
    ));
    let callable = RuntimeCallableValue::try_new(
        owner,
        RuntimeCallableStateId::from_zero_based(0).unwrap(),
        [],
    )
    .unwrap();
    assert_eq!(callable.remaining_arity().unwrap(), 0);
    let arguments = callable.materialize_arrow_arguments(vec![]).unwrap();
    let RuntimeCallableApplication::AttachedDefault {
        invocation: default_invocation,
        pending,
    } = callable
        .try_duplicate_unrestricted()
        .unwrap()
        .prepare_group(arguments, None)
        .unwrap()
    else {
        panic!("ordinary omission must select the attached default")
    };
    assert!(default_invocation.arguments.is_empty());
    let RuntimeCallableApplication::Invoke(defaulted) =
        pending.complete_default(RuntimeValue::Bool(true)).unwrap()
    else {
        panic!("a completed default must enter the target rather than select another default")
    };
    assert_eq!(defaulted.arguments, [RuntimeValue::Bool(true)]);
    let RuntimeCallableApplication::Invoke(supplied) = callable
        .try_duplicate_unrestricted()
        .unwrap()
        .prepare_group(vec![], Some(RuntimeValue::Bool(false)))
        .unwrap()
    else {
        panic!("supplied attached content must bypass the default")
    };
    assert_eq!(supplied.arguments, [RuntimeValue::Bool(false)]);
    assert!(matches!(
        callable.materialize_arrow_arguments(vec![RuntimeValue::Bool(false)]),
        Err(error) if matches!(error.reason(), RuntimeCallableValueError::ArgumentCount {
            expected: 0,
            actual: 1,
            ..
        })
    ));
}

#[test]
fn native_pending_default_uses_the_same_inert_packet_and_original_owner() {
    let owner = RuntimeProgramOwner::Plan(Arc::new(
        defaulted_attached_plan_builder(false).finish().unwrap(),
    ));
    let callable = RuntimeCallableValue::try_new(
        owner.clone(),
        RuntimeCallableStateId::from_zero_based(0).unwrap(),
        [],
    )
    .unwrap();
    let RuntimeCallableApplication::AttachedDefault { pending, .. } =
        callable.prepare_group(vec![], None).unwrap()
    else {
        panic!("native omission suspends its owning packet");
    };
    let limits = crate::entry::RuntimeSchemaLimits::engine_default();
    pending
        .validate_borrowed_program_inputs(
            owner.types(),
            &mut crate::entry::schema::value_encoding::ValueResourceAdmission::live(limits),
        )
        .unwrap();
    let foreign = RuntimeProgramOwner::Plan(Arc::new(
        defaulted_attached_plan_builder(false).finish().unwrap(),
    ));
    assert_eq!(
        pending.validate_borrowed_program_inputs(
            foreign.types(),
            &mut crate::entry::schema::value_encoding::ValueResourceAdmission::live(limits),
        ),
        Err(RuntimeCallableValueError::ForeignProgram)
    );
    let snapshot =
        crate::value::RuntimeCallablePendingSnapshot::from_live(&pending, &owner).unwrap();
    let decoded = serde_json::from_slice::<crate::value::RuntimeCallablePendingSnapshot>(
        &serde_json::to_vec(&snapshot).unwrap(),
    )
    .unwrap();
    let restored = decoded.into_live(&owner).unwrap();
    assert_eq!(restored, pending);
    let RuntimeCallableApplication::Invoke(invocation) =
        restored.complete_default(RuntimeValue::Bool(true)).unwrap()
    else {
        panic!("native restored packet resumes its original function");
    };
    assert!(matches!(
        invocation.body,
        super::RuntimeCallableBodyReference::Plan(_)
    ));
    assert_eq!(invocation.arguments, [RuntimeValue::Bool(true)]);
    let mut malformed = snapshot;
    malformed
        .arguments
        .push(Some(crate::value::AwbcRuntimeValueSnapshot::Callable(
            crate::value::AwbcRuntimeCallableSnapshot {
                state: RuntimeCallableStateId::from_zero_based(999).unwrap(),
                retained_order: crate::value::RuntimeInputOrder::canonical(0),
                retained: vec![],
            },
        )));
    assert!(matches!(
        malformed.into_live(&owner),
        Err(crate::value::AwbcRuntimeValueSnapshotError::Callable(source))
            if matches!(*source, crate::value::RuntimeCallableValueError::InputProjection { .. })
    ));
}

#[test]
fn callable_state_rejects_attached_content_flattened_into_the_function_arrow() {
    assert!(matches!(
        defaulted_attached_plan_builder(true).finish(),
        Err(crate::plan::RuntimePlanBuildError::Plan(
            crate::plan::RuntimePlanError::CallableState(
                crate::plan::RuntimeCallableStateError::InvalidLayout { .. }
            )
        ))
    ));
}

fn manual_local_source(declaration: &str) -> crate::plan::RuntimeLocalDeclarationSource {
    // This fixture declares a semantic binding name independent of its value,
    // type, source offset, and builder-issued local ordinal.
    let mut identity = blake3::Hasher::new();
    identity.update(b"arcweft.manual-fixture-binding.v1\0");
    identity.update(declaration.as_bytes());
    crate::plan::RuntimeLocalDeclarationSource::Binding {
        identity: *identity.finalize().as_bytes(),
        declaration: crate::plan::RuntimeLocalBindingDeclaration::new(
            crate::plan::RuntimeLocalBindingKind::PatternBinding,
            false,
            crate::plan::RuntimeLocalBindingStorage::Derived,
        ),
    }
}
