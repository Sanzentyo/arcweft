//! Native-flow behavior exercised through the sole typed runtime-plan builder.

mod function_call;
mod invocation;

use crate::scope::RuntimeScopeIdentity;
use crate::{
    engine::{Engine, FlowFiberStatus},
    entry::RuntimeNominalTypeId,
    pattern::RuntimeSemanticTypeId,
    plan::{
        FlowEvent, RuntimeAwaitPendingObserverSeed, RuntimeAwaitTargetSeed,
        RuntimeCallableAttachedContract, RuntimeCallableDefault, RuntimeCallableInputSource,
        RuntimeCallableParameterCoordinate, RuntimeCallableParameterInput,
        RuntimeCallableParameterKind, RuntimeCallablePosition, RuntimeCallableStateDefinition,
        RuntimeCallableStateSeedId, RuntimeCallableTransition, RuntimeEffectSet,
        RuntimeExecutableBodySeed, RuntimeExprSeed, RuntimeExprSeedKind,
        RuntimeFieldProjectionSeed, RuntimeFlowMatchArmSeed, RuntimeFlowOpSeed, RuntimeFlowSchema,
        RuntimeFlowSeed, RuntimeFunctionInputBindingSeed, RuntimeFunctionInputSource,
        RuntimeFunctionSiteBodyKind, RuntimeFunctionSiteBodySeed,
        RuntimeFunctionSiteDeclarationSeed, RuntimeLocalDeclarationSeed, RuntimeLocalReadSeed,
        RuntimeNominalRecordDomainFieldSeed, RuntimeNominalRecordDomainSeed,
        RuntimeNominalRecordFieldSeed, RuntimePatternSeed, RuntimePatternSeedKind,
        RuntimePlanBuilder, RuntimePlanSequenceKind, RuntimePlanTypeProjection,
        RuntimePlanTypeSeed, RuntimeProjectCallAttachedMaterializationSeed,
        RuntimeProjectCallAttachedPresenceSeed, RuntimeProjectCallOperandSeed,
        RuntimeProjectCallOrdinaryMaterializationSeed, RuntimeProjectCallPlanSeed,
        RuntimeProjectCallRestMaterializationSeed, RuntimeRecordFieldSeedId,
    },
    step::{RuntimeStepInput, RuntimeStepOptions},
    task::{LogicalEpoch, TaskSequence},
    value::{
        RuntimeBinaryOp, RuntimeLocalReadMode, RuntimeSignedIntWidth, RuntimeUnsignedIntWidth,
        RuntimeValue,
    },
};
use arcweft_id::DeclarationName;
use arcweft_need::Progress;

const STRING_TYPE_MARKER: u8 = 1;

fn string_type() -> RuntimeSemanticTypeId {
    RuntimeSemanticTypeId::from_bytes([STRING_TYPE_MARKER; 32])
}

fn string_value(value: &str) -> RuntimeExprSeed {
    RuntimeExprSeed::new(
        string_type(),
        RuntimeExprSeedKind::Value(RuntimeValue::String(value.to_owned())),
    )
}

fn unit_type() -> RuntimeSemanticTypeId {
    crate::pattern::RuntimeCheckedType::Unit.semantic_identity_digest()
}

fn unit_value() -> RuntimeExprSeed {
    RuntimeExprSeed::new(unit_type(), RuntimeExprSeedKind::Value(RuntimeValue::Unit))
}

fn callable_type(marker: u8) -> RuntimeSemanticTypeId {
    RuntimeSemanticTypeId::from_bytes([marker; 32])
}

fn define_invoke_callable(
    builder: &mut RuntimePlanBuilder,
    function_type: RuntimeSemanticTypeId,
    result: RuntimeSemanticTypeId,
    parameters: &[(
        RuntimeSemanticTypeId,
        RuntimeSemanticTypeId,
        RuntimeCallableParameterKind,
    )],
    attached: RuntimeCallableAttachedContract<
        RuntimeSemanticTypeId,
        crate::plan::RuntimeFunctionSiteSeedId,
    >,
    function: crate::plan::RuntimeFunctionSiteSeedId,
) -> (RuntimeCallableStateSeedId, RuntimeExprSeed) {
    let state = builder
        .reserve_callable_state_seed()
        .expect("callable state reserves");
    let arguments = (0..parameters.len())
        .map(|position| RuntimeCallableInputSource::Argument {
            position: u32::try_from(position).expect("test parameter ordinal"),
        })
        .chain(
            (!matches!(&attached, RuntimeCallableAttachedContract::None))
                .then_some(RuntimeCallableInputSource::Attached),
        )
        .collect();
    builder
        .define_callable_state_seed(
            &state,
            RuntimeCallableStateDefinition {
                function_type,
                origin: state.clone(),
                position: RuntimeCallablePosition::Unapplied,
                retained: Box::new([]),
                parameters: parameters
                    .iter()
                    .enumerate()
                    .map(
                        |(parameter, (abi_ty, binding_ty, kind))| RuntimeCallableParameterInput {
                            coordinate: RuntimeCallableParameterCoordinate {
                                group: 0,
                                parameter: u32::try_from(parameter).expect("test formal ordinal"),
                            },
                            kind: *kind,
                            abi_ty: *abi_ty,
                            binding_ty: *binding_ty,
                        },
                    )
                    .collect(),
                result,
                attached,
                transition: RuntimeCallableTransition::Invoke {
                    function,
                    captures: Box::new([]),
                    arguments,
                },
                partials: Box::new([]),
            },
        )
        .expect("callable state defines");
    let callee = RuntimeExprSeed::new(
        function_type,
        RuntimeExprSeedKind::MakeCallable {
            state: state.clone(),
            captures: Box::new([]),
        },
    );
    (state, callee)
}

fn flow_id(value: &str) -> crate::plan::FlowRuntimeId {
    crate::plan::FlowRuntimeId::from_runtime_target_value(value).expect("valid test flow id")
}

fn flow_schema(flow: &crate::plan::FlowRuntimeId) -> RuntimeFlowSchema {
    RuntimeFlowSchema {
        flow: flow.clone(),
        parameters: Vec::new(),
    }
}

fn finish_plan(flows: impl IntoIterator<Item = RuntimeFlowSeed>) -> crate::plan::RuntimePlan {
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                string_type(),
                RuntimePlanTypeProjection::String,
            )],
            [],
        )
        .expect("typed scalar admission");
    for flow in flows {
        builder
            .push_flow_schema(flow_schema(flow.id()))
            .expect("typed flow schema admission");
        builder.push_flow_seed(flow).expect("typed flow admission");
    }
    builder.finish().expect("valid typed runtime plan")
}

#[test]
fn deeply_nested_match_flow_seed_lowers_and_validates_without_recursion() {
    let unit = unit_type();
    let mut ops = vec![RuntimeFlowOpSeed::ReturnExpr(unit_value())];
    for _ in 0..256 {
        ops = vec![RuntimeFlowOpSeed::Match {
            scrutinee: unit_value(),
            arms: vec![RuntimeFlowMatchArmSeed {
                pattern: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                guard: None,
                ops,
            }],
        }];
    }

    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                unit,
                RuntimePlanTypeProjection::Unit,
            )],
            [],
        )
        .expect("unit type admission");
    let flow = RuntimeFlowSeed::new(
        flow_id("deep-match"),
        crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
            None,
            Box::new([]),
            unit,
            RuntimeEffectSet::empty(),
        ),
        crate::plan::RuntimeExecutableBodySeed {
            effects: RuntimeEffectSet::empty(),
            ops: (ops).into_boxed_slice(),
        },
    );
    builder
        .push_flow_schema(flow_schema(flow.id()))
        .expect("deep match schema admission");
    builder
        .push_flow_seed(flow)
        .expect("deep match seed lowers and validates");
    builder
        .finish()
        .expect("deep match plan seals without recursive traversal");
}

fn step(engine: &mut Engine) -> crate::step::RuntimeStepOutput {
    engine
        .step(RuntimeStepInput::default(), RuntimeStepOptions::default())
        .output
}

fn drain(engine: &mut Engine) -> crate::step::RuntimeStepOutput {
    let mut output = crate::step::RuntimeStepOutput::default();
    for _ in 0..8 {
        let next = step(engine);
        output.flow_events.extend(next.flow_events);
        output.diagnostics.extend(next.diagnostics);
        if matches!(
            engine.fiber().frame.status,
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
        ) {
            break;
        }
    }
    output
}

fn zero_parameter_flow_invocation_plan() -> (crate::plan::RuntimePlan, crate::plan::FlowRuntimeId) {
    let entry = flow_id("flow.return");
    let plan = finish_plan([RuntimeFlowSeed::new(
        entry.clone(),
        crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
            None,
            Box::new([]),
            string_type(),
            crate::plan::RuntimeEffectSet::empty(),
        ),
        crate::plan::RuntimeExecutableBodySeed {
            effects: crate::plan::RuntimeEffectSet::empty(),
            ops: (vec![RuntimeFlowOpSeed::ReturnExpr(string_value("ready"))]).into_boxed_slice(),
        },
    )]);
    (plan, entry)
}

#[test]
fn flow_invocation_rejects_unknown_flow_without_consuming_inputs() {
    let (plan, _) = zero_parameter_flow_invocation_plan();
    let bindings = std::iter::from_fn(|| -> Option<crate::value::RuntimeFlowParameterBinding> {
        panic!("an unknown Flow must be refused before polling its input iterator")
    });

    assert!(matches!(
        plan.seal_flow_invocation(flow_id("flow.unknown"), bindings),
        Err(crate::plan::RuntimeFlowInvocationError::UnknownFlow { .. })
    ));
}

#[test]
fn flow_invocation_refuses_excess_inputs_without_trusting_their_size_hint() {
    for finite in [false, true] {
        let (plan, flow) = zero_parameter_flow_invocation_plan();
        let polled = std::cell::Cell::new(0);
        let bindings = std::iter::repeat_with(|| {
            assert_eq!(polled.get(), 0, "no input after the first excess is polled");
            polled.set(polled.get() + 1);
            crate::value::RuntimeFlowParameterBinding {
                parameter: crate::entry::FlowParameterCoordinate::from_position(0),
                value: RuntimeValue::Unit,
            }
        });
        let bindings: Box<dyn Iterator<Item = _> + '_> = if finite {
            Box::new(bindings.take(usize::MAX))
        } else {
            Box::new(bindings)
        };

        assert!(matches!(
            plan.seal_flow_invocation(flow, bindings),
            Err(crate::plan::RuntimeFlowInvocationError::BindingCount {
                expected: 0,
                actual: 1,
                ..
            })
        ));
        assert_eq!(polled.get(), 1, "the first excess binding ends admission");
    }
}

#[test]
fn native_flow_returns_a_typed_scalar_value() {
    let (plan, entry) = zero_parameter_flow_invocation_plan();
    let mut engine = Engine::for_flow(plan, &entry).expect("entry flow exists");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "ready".to_owned(),
        }]
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn named_flow_scope_binds_its_result_in_the_parent_and_keeps_aot_identity() {
    let string = string_type();
    let entry = flow_id("flow.named_scope");
    let identity =
        RuntimeScopeIdentity::Named(DeclarationName::try_new("window").expect("valid scope name"));
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                string,
                RuntimePlanTypeProjection::String,
            )],
            [RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.named_flow_scope_binds_its_result_in_the_parent_and_keeps_aot_identity.binding_a", false), string)],
        )
        .expect("named scope result local admits");
    let result = admission.local_ids()[0].clone();
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("flow schema admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string,
                RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::EnterScope {
                        identity: identity.clone(),
                    },
                    RuntimeFlowOpSeed::ExitScopeBind {
                        pattern: RuntimePatternSeed::new(
                            string,
                            RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: result.clone(),
                            },
                        ),
                        expr: string_value("scope result"),
                    },
                    RuntimeFlowOpSeed::ReturnExpr(RuntimeExprSeed::new(
                        string,
                        RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                            result,
                            RuntimeLocalReadMode::Copy,
                        )),
                    )),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("named flow body admits");
    let plan = builder.finish().expect("named flow plan seals");

    let aot = crate::aot::AotProgram::from_runtime_plan(&plan);
    assert!(matches!(
        aot.flow_block(plan.flows()[0].function_site())
            .and_then(|block| block.linear_op(0)),
        Some(crate::aot::AotLinearOp::EnterScope { identity: projected })
            if projected == &identity
    ));
    let mut engine = Engine::for_flow(plan, &entry).expect("named scope flow starts");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "scope result".to_owned(),
        }]
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn native_flow_evaluates_a_named_expression_scope_before_its_outer_return() {
    let entry = flow_id("flow.named_expression_scope");
    let plan = finish_plan([RuntimeFlowSeed::new(
        entry.clone(),
        crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
            None,
            Box::new([]),
            string_type(),
            RuntimeEffectSet::empty(),
        ),
        crate::plan::RuntimeExecutableBodySeed {
            effects: RuntimeEffectSet::empty(),
            ops: (vec![RuntimeFlowOpSeed::ReturnExpr(RuntimeExprSeed::new(
                string_type(),
                RuntimeExprSeedKind::Scope {
                    identity: RuntimeScopeIdentity::Named(
                        DeclarationName::try_new("window").expect("valid scope name"),
                    ),
                    body: Box::new(string_value("expression scope")),
                },
            ))])
            .into_boxed_slice(),
        },
    )]);
    let mut engine = Engine::for_flow(plan, &entry).expect("named expression scope starts");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "expression scope".to_owned(),
        }]
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn native_goto_selects_the_targeted_typed_flow() {
    let opening = flow_id("flow.opening");
    let ending = flow_id("flow.ending");
    let plan = finish_plan([
        RuntimeFlowSeed::new(
            opening.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::Goto(
                    crate::plan::RuntimeFlowTransfer::static_without_arguments(ending.clone()),
                )])
                .into_boxed_slice(),
            },
        ),
        RuntimeFlowSeed::new(
            ending.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::ReturnExpr(string_value("finished"))])
                    .into_boxed_slice(),
            },
        ),
    ]);
    let mut engine = Engine::for_flow(plan, &opening).expect("opening flow exists");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![
            FlowEvent::Goto { target: ending },
            FlowEvent::Return {
                value: "finished".to_owned(),
            },
        ]
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn native_project_call_direct_continue_publishes_one_catalog_site() {
    let unit = unit_type();
    let function = callable_type(0x77);
    let outer = callable_type(0x76);
    let entry = flow_id("flow.project_call_continue");
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([]),
                        result: unit,
                    },
                ),
                RuntimePlanTypeSeed::new(
                    outer,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([]),
                        result: function,
                    },
                ),
            ],
            [],
        )
        .expect("project-call continuation types admit");
    let target_site = builder
        .push_function_site_seed(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
            crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            [],
            unit_value(),
        )
        .expect("continued callable target admits");
    let initial = builder
        .reserve_callable_state_seed()
        .expect("initial state");
    let continuation = builder
        .reserve_callable_state_seed()
        .expect("continuation state");
    builder
        .define_callable_state_seed(
            &initial,
            RuntimeCallableStateDefinition {
                function_type: outer,
                origin: initial.clone(),
                position: RuntimeCallablePosition::Unapplied,
                retained: Box::new([]),
                parameters: Box::new([]),
                result: function,
                attached: RuntimeCallableAttachedContract::None,
                transition: RuntimeCallableTransition::Retain {
                    state: continuation.clone(),
                    values: Box::new([]),
                },
                partials: Box::new([]),
            },
        )
        .expect("initial state defines");
    builder
        .define_callable_state_seed(
            &continuation,
            RuntimeCallableStateDefinition {
                function_type: function,
                origin: initial.clone(),
                position: RuntimeCallablePosition::AfterGroup { completed: 0 },
                retained: Box::new([]),
                parameters: Box::new([]),
                result: unit,
                attached: RuntimeCallableAttachedContract::None,
                transition: RuntimeCallableTransition::Invoke {
                    function: target_site,
                    captures: Box::new([]),
                    arguments: Box::new([]),
                },
                partials: Box::new([]),
            },
        )
        .expect("continuation state defines");
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("project-call flow schema admits");
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                string_type(),
                RuntimePlanTypeProjection::String,
            )],
            [],
        )
        .expect("Flow String result type admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::ProjectCall {
                        plan: RuntimeProjectCallPlanSeed {
                            binding: crate::plan::RuntimeCallableGroupBinding::Materialized,
                            placement: crate::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                            callee: RuntimeExprSeed::new(
                                outer,
                                RuntimeExprSeedKind::MakeCallable {
                                    state: initial.clone(),
                                    captures: Box::new([]),
                                },
                            ),
                            state: initial,
                            completed_group: 0,
                            operands: Box::new([]),
                            ordinary: Box::new([]),
                            attached: None,
                        },
                        result: RuntimePatternSeed::new(function, RuntimePatternSeedKind::Discard),
                    },
                    RuntimeFlowOpSeed::Return("continued".to_owned()),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("direct project-call flow admits");
    let plan = builder.finish().expect("direct project-call plan seals");
    assert_eq!(plan.project_call_sites().len(), 1);
    let mut engine = Engine::for_flow(plan, &entry).expect("project-call flow exists");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "continued".to_owned(),
        }]
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn native_project_call_defaulted_omitted_rejoins_target_through_catalog_site() {
    let unit = unit_type();
    let function = callable_type(0x79);
    let tuple =
        crate::pattern::RuntimeCheckedType::Tuple(vec![crate::pattern::RuntimeCheckedType::Unit])
            .semantic_identity_digest();
    let option = crate::pattern::RuntimeCheckedType::Option(Box::new(
        crate::pattern::RuntimeCheckedType::Unit,
    ))
    .semantic_identity_digest();
    let entry = flow_id("flow.project_call_default");
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                RuntimePlanTypeSeed::new(tuple, RuntimePlanTypeProjection::Tuple(Box::new([unit]))),
                RuntimePlanTypeSeed::new(
                    option,
                    RuntimePlanTypeProjection::Option {
                        item: unit,
                        some_payload: tuple,
                    },
                ),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([]),
                        result: unit,
                    },
                ),
            ],
            [RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_project_call_defaulted_omitted_rejoins_target_through_catalog_site.binding_a", false), unit)],
        )
        .expect("project-call attached types admit");
    let target_input = admission
        .local_ids()
        .first()
        .cloned()
        .expect("target parameter local admits");
    let default_site = builder
        .push_function_site_seed(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
            crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            [],
            unit_value(),
        )
        .expect("default function-site admits");
    let target_site = builder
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
                input_local: target_input,
                pattern: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
            }],
            unit_value(),
        )
        .expect("target function-site admits");
    let (state, callee) = define_invoke_callable(
        &mut builder,
        function,
        unit,
        &[],
        RuntimeCallableAttachedContract::Defaulted {
            ty: unit,
            default: RuntimeCallableDefault::Body {
                function: default_site,
                captures: Box::new([]),
            },
        },
        target_site,
    );
    let arrow_entry = flow_id("flow.arrow_default");
    builder
        .push_flow_schema(flow_schema(&arrow_entry))
        .expect("defaulted arrow-call flow schema admits");
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                string_type(),
                RuntimePlanTypeProjection::String,
            )],
            [],
        )
        .expect("Flow String result type admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            arrow_entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::ApplyFunction {
                        callee: callee.clone(),
                        args: Box::new([]),
                        result: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                    },
                    RuntimeFlowOpSeed::Return("defaulted".to_owned()),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("defaulted arrow-call flow admits");
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("defaulted project-call flow schema admits");
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                string_type(),
                RuntimePlanTypeProjection::String,
            )],
            [],
        )
        .expect("Flow String result type admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::ProjectCall {
                        plan: RuntimeProjectCallPlanSeed {
                            binding: crate::plan::RuntimeCallableGroupBinding::Materialized,
                            placement: crate::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                            callee,
                            state,
                            completed_group: 0,
                            operands: Box::new([]),
                            ordinary: Box::new([]),
                            attached: Some(RuntimeProjectCallAttachedMaterializationSeed {
                                abi_ty: option,
                                binding_ty: unit,
                                source_index: None,
                                presence: RuntimeProjectCallAttachedPresenceSeed::DefaultedOmitted,
                            }),
                        },
                        result: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                    },
                    RuntimeFlowOpSeed::Return("defaulted".to_owned()),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("defaulted project-call flow admits");
    let plan = builder.finish().expect("defaulted project-call plan seals");
    assert_eq!(plan.project_call_sites().len(), 1);
    for entry in [entry, arrow_entry] {
        let mut engine = Engine::for_flow(plan.clone(), &entry).expect("defaulted flow exists");
        let output = drain(&mut engine);
        assert_eq!(
            output.flow_events,
            vec![FlowEvent::Return {
                value: "defaulted".to_owned(),
            }]
        );
        assert!(matches!(
            engine.fiber().frame.status,
            FlowFiberStatus::Done(_)
        ));
    }
}

#[test]
fn native_project_call_rest_materialization_accepts_empty_and_source_ordered_values() {
    let unit = unit_type();
    let function = callable_type(0x7a);
    let sequence = crate::pattern::RuntimeCheckedType::Sequence(Box::new(
        crate::pattern::RuntimeCheckedType::Unit,
    ))
    .semantic_identity_digest();

    for source_count in [0_usize, 2] {
        let entry = flow_id(if source_count == 0 {
            "flow.project_call_rest_empty"
        } else {
            "flow.project_call_rest_values"
        });
        let mut builder = RuntimePlanBuilder::new();
        let admission = builder
            .admit_type_batch(
                [
                    RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                    RuntimePlanTypeSeed::new(
                        sequence,
                        RuntimePlanTypeProjection::Sequence {
                            kind: RuntimePlanSequenceKind::Vec,
                            item: unit,
                        },
                    ),
                    RuntimePlanTypeSeed::new(
                        function,
                        RuntimePlanTypeProjection::Function {
                            contract: Default::default(),
                            parameters: Box::new([unit]),
                            result: unit,
                        },
                    ),
                ],
                [RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_project_call_rest_materialization_accepts_empty_and_source_ordered_values.binding_a", false), sequence)],
            )
            .expect("rest project-call types admit");
        let target_input = admission
            .local_ids()
            .first()
            .cloned()
            .expect("rest target parameter local admits");
        let target_site = builder
            .push_function_site_seed(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([41; 32]),
                crate::plan::RuntimeFunctionSemanticRole::Ordinary,
                [RuntimeFunctionInputBindingSeed {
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
                    input_local: target_input,
                    pattern: RuntimePatternSeed::new(sequence, RuntimePatternSeedKind::Discard),
                }],
                unit_value(),
            )
            .expect("rest target function-site admits");
        let (callable_state, callee) = define_invoke_callable(
            &mut builder,
            function,
            unit,
            &[(unit, sequence, RuntimeCallableParameterKind::Rest)],
            RuntimeCallableAttachedContract::None,
            target_site,
        );
        builder
            .push_flow_schema(flow_schema(&entry))
            .expect("rest flow schema admits");
        let operands = (0..source_count)
            .map(|_| RuntimeProjectCallOperandSeed {
                value: unit_value(),
                mode: crate::value::RuntimeCallArgumentMode::Value,
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let source_indices = (0..source_count)
            .map(|position| u32::try_from(position).expect("test source count fits u32"))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        builder
            .admit_type_batch(
                [RuntimePlanTypeSeed::new(
                    string_type(),
                    RuntimePlanTypeProjection::String,
                )],
                [],
            )
            .expect("Flow String result type admits");
        builder
            .push_flow_seed(RuntimeFlowSeed::new(
                entry.clone(),
                crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                    crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                        [61; 32],
                    ),
                    None,
                    Box::new([]),
                    string_type(),
                    crate::plan::RuntimeEffectSet::empty(),
                ),
                crate::plan::RuntimeExecutableBodySeed {
                    effects: crate::plan::RuntimeEffectSet::empty(),
                    ops: (vec![
                        RuntimeFlowOpSeed::ProjectCall {
                            plan: RuntimeProjectCallPlanSeed {
                                binding: crate::plan::RuntimeCallableGroupBinding::Materialized,
                                placement:
                                    crate::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                                callee,
                                state: callable_state,
                                completed_group: 0,
                                operands,
                                ordinary: Box::new([
                                    RuntimeProjectCallOrdinaryMaterializationSeed::Rest(
                                        RuntimeProjectCallRestMaterializationSeed {
                                            parameter: 0,
                                            abi_ty: unit,
                                            binding_ty: sequence,
                                            source_indices,
                                        },
                                    ),
                                ]),
                                attached: None,
                            },
                            result: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                        },
                        RuntimeFlowOpSeed::Return("rest".to_owned()),
                    ])
                    .into_boxed_slice(),
                },
            ))
            .expect("rest project-call flow admits");
        let plan = builder.finish().expect("rest project-call plan seals");
        assert_eq!(plan.project_call_sites().len(), 1);
        let mut engine = Engine::for_flow(plan, &entry).expect("rest flow exists");
        let output = drain(&mut engine);
        assert_eq!(
            output.flow_events,
            vec![FlowEvent::Return {
                value: "rest".to_owned(),
            }]
        );
        assert!(matches!(
            engine.fiber().frame.status,
            FlowFiberStatus::Done(_)
        ));
    }
}

#[test]
fn native_project_call_evaluates_rest_operands_once_in_source_order() {
    use crate::entry::{
        RuntimeNominalSchemaBody, RuntimeNominalSchemaDefinition, RuntimeNominalSchemaField,
        RuntimeNominalSchemaGraph, RuntimeNominalSchemaIdentity, RuntimeSchemaLimits,
        RuntimeTypeSchema,
    };
    let unit = unit_type();
    let u32_ty = crate::pattern::RuntimeCheckedType::Unsigned(RuntimeUnsignedIntWidth::U32)
        .semantic_identity_digest();
    let sequence = crate::pattern::RuntimeCheckedType::Sequence(Box::new(
        crate::pattern::RuntimeCheckedType::Unsigned(RuntimeUnsignedIntWidth::U32),
    ))
    .semantic_identity_digest();
    let function = callable_type(0x7b);
    let state_ty = RuntimeSemanticTypeId::from_bytes([0x91; 32]);
    let state_nominal =
        RuntimeNominalTypeId::try_new("test.ProjectCallState").expect("state nominal identity");
    let schema = RuntimeNominalSchemaGraph::try_new(
        vec![RuntimeNominalSchemaDefinition::new(
            crate::entry::RuntimeNominalDeclarationId::from_bytes(
                *(RuntimeNominalSchemaIdentity::new(state_nominal.clone(), state_ty))
                    .semantic_identity()
                    .as_bytes(),
            ),
            RuntimeNominalSchemaIdentity::new(state_nominal.clone(), state_ty),
            vec![],
            RuntimeNominalSchemaBody::Record {
                shape: crate::entry::RuntimeNominalRecordShape::Record,
                fields: vec![RuntimeNominalSchemaField::new(
                    crate::value::RuntimeRecordFieldId::try_from_zero_based_ordinal(0).unwrap(),
                    Some("value".to_owned()),
                    RuntimeTypeSchema::U32,
                )]
                .into_boxed_slice(),
            },
        )],
        RuntimeSchemaLimits::engine_default(),
    )
    .unwrap();
    let state_layout = schema.try_layout_hash(state_ty).unwrap();
    let field = RuntimeRecordFieldSeedId::from_zero_based(0);
    let entry = flow_id("flow.project_call_source_once");
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_semantic_batch(
            [
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                RuntimePlanTypeSeed::new(
                    u32_ty,
                    RuntimePlanTypeProjection::Unsigned(RuntimeUnsignedIntWidth::U32),
                ),
                RuntimePlanTypeSeed::new(
                    sequence,
                    RuntimePlanTypeProjection::Sequence {
                        kind: RuntimePlanSequenceKind::Vec,
                        item: u32_ty,
                    },
                ),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([u32_ty]),
                        result: unit,
                    },
                ),
                RuntimePlanTypeSeed::new(
                    state_ty,
                    RuntimePlanTypeProjection::Nominal {
                        nominal: state_nominal,
                        layout: state_layout,
                        arguments: Box::new([]),
                    },
                ),
            ],
            [
                RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_project_call_evaluates_rest_operands_once_in_source_order.binding_a", true), state_ty),
                RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_project_call_evaluates_rest_operands_once_in_source_order.binding_b", false), sequence),
            ],
            [RuntimeNominalRecordDomainSeed::new(
                state_ty,
                crate::entry::RuntimeNominalRecordShape::Record,
                [RuntimeNominalRecordDomainFieldSeed::new(
                    crate::value::RuntimeRecordFieldId::try_from_zero_based_ordinal(0).unwrap(),
                    Some("value".to_owned()),
                    u32_ty,
                )],
            )],
            [],
            &schema,
        )
        .expect("source-once types and state domain admit");
    let state = admission.local_ids()[0].clone();
    let target_input = admission.local_ids()[1].clone();
    let target_site = builder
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
                input_local: target_input,
                pattern: RuntimePatternSeed::new(sequence, RuntimePatternSeedKind::Discard),
            }],
            unit_value(),
        )
        .expect("source-once target function-site admits");
    let (callable_state, callee) = define_invoke_callable(
        &mut builder,
        function,
        unit,
        &[(u32_ty, sequence, RuntimeCallableParameterKind::Rest)],
        RuntimeCallableAttachedContract::None,
        target_site,
    );

    let local_state = |local| {
        RuntimeExprSeed::new(
            state_ty,
            RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                local,
                RuntimeLocalReadMode::Copy,
            )),
        )
    };
    let state_value = |local| {
        RuntimeExprSeed::new(
            u32_ty,
            RuntimeExprSeedKind::Field {
                target: Box::new(local_state(local)).into(),
                field: RuntimeFieldProjectionSeed::Nominal {
                    owner: state_ty,
                    field,
                },
            },
        )
    };
    let bump_state = |local: crate::plan::RuntimeLocalSeedId, amount: u32| {
        RuntimeExprSeed::new(
            u32_ty,
            RuntimeExprSeedKind::Assign {
                place: crate::plan::RuntimeAssignmentSeed {
                    place: crate::plan::RuntimeMutablePlaceSeed::Fields {
                        base: local.clone(),
                        fields: vec![field].into_boxed_slice(),
                    },
                    displacement: crate::value::RuntimePlaceDisplacement::Reachable {
                        initialization: crate::value::RuntimePlaceInitialization::Initialized,
                        fields: Box::new([]),
                    },
                },
                expr: Box::new(RuntimeExprSeed::new(
                    u32_ty,
                    RuntimeExprSeedKind::Binary {
                        lhs: Box::new(RuntimeExprSeed::new(
                            u32_ty,
                            RuntimeExprSeedKind::Binary {
                                lhs: Box::new(state_value(local.clone())),
                                op: RuntimeBinaryOp::Mul,
                                rhs: Box::new(RuntimeExprSeed::new(
                                    u32_ty,
                                    RuntimeExprSeedKind::Value(RuntimeValue::u32(10)),
                                )),
                            },
                        )),
                        op: RuntimeBinaryOp::Add,
                        rhs: Box::new(RuntimeExprSeed::new(
                            u32_ty,
                            RuntimeExprSeedKind::Value(RuntimeValue::u32(amount)),
                        )),
                    },
                )),
                body: Box::new(state_value(local)),
            },
        )
    };
    let initial_state = RuntimeExprSeed::new(
        state_ty,
        RuntimeExprSeedKind::NominalRecord(
            [RuntimeNominalRecordFieldSeed::new(
                field,
                RuntimeExprSeed::new(u32_ty, RuntimeExprSeedKind::Value(RuntimeValue::u32(0))),
            )]
            .into(),
        ),
    );
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("source-once flow schema admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                u32_ty,
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::Let {
                        pattern: RuntimePatternSeed::new(
                            state_ty,
                            RuntimePatternSeedKind::Bind {
                                mutable: true,
                                local: state.clone(),
                            },
                        ),
                        expr: initial_state,
                    },
                    RuntimeFlowOpSeed::ProjectCall {
                        plan: RuntimeProjectCallPlanSeed {
                            binding: crate::plan::RuntimeCallableGroupBinding::Materialized,
                            placement: crate::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                            callee,
                            state: callable_state,
                            completed_group: 0,
                            operands: Box::new([
                                RuntimeProjectCallOperandSeed {
                                    value: bump_state(state.clone(), 1),
                                    mode: crate::value::RuntimeCallArgumentMode::Value,
                                },
                                RuntimeProjectCallOperandSeed {
                                    value: bump_state(state.clone(), 2),
                                    mode: crate::value::RuntimeCallArgumentMode::Value,
                                },
                            ]),
                            ordinary: Box::new([
                                RuntimeProjectCallOrdinaryMaterializationSeed::Rest(
                                    RuntimeProjectCallRestMaterializationSeed {
                                        parameter: 0,
                                        abi_ty: u32_ty,
                                        binding_ty: sequence,
                                        source_indices: Box::new([0, 1]),
                                    },
                                ),
                            ]),
                            attached: None,
                        },
                        result: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                    },
                    RuntimeFlowOpSeed::ReturnExpr(state_value(state)),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("source-once project-call flow admits");
    let plan = builder.finish().expect("source-once plan seals");
    let mut engine = Engine::for_flow(plan, &entry).expect("source-once flow exists");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "12".to_owned(),
        }],
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn native_project_call_executable_target_explicit_return_rejoins_catalog_site() {
    let string = string_type();
    let function = callable_type(0x7c);
    let entry = flow_id("flow.project_call_explicit_return");
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(string, RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([]),
                        result: string,
                    },
                ),
            ],
            [],
        )
        .expect("project-call return type admits");
    let target_site = builder
        .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                [41; 32],
            ),
            role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            function_type: None,
            inputs: Box::new([]),
            result: string,
            body_kind: RuntimeFunctionSiteBodyKind::Executable,
            effects: RuntimeEffectSet::empty(),
        })
        .expect("executable target site reserves");
    builder
        .define_function_site_seed(
            &target_site,
            RuntimeFunctionSiteBodySeed::Executable(RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: Box::new([RuntimeFlowOpSeed::Return("target".to_owned())]),
            }),
        )
        .expect("executable target site defines");
    let (state, callee) = define_invoke_callable(
        &mut builder,
        function,
        string,
        &[],
        RuntimeCallableAttachedContract::None,
        target_site,
    );
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("explicit-return flow schema admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::ProjectCall {
                        plan: RuntimeProjectCallPlanSeed {
                            binding: crate::plan::RuntimeCallableGroupBinding::Materialized,
                            placement: crate::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                            callee,
                            state,
                            completed_group: 0,
                            operands: Box::new([]),
                            ordinary: Box::new([]),
                            attached: None,
                        },
                        result: RuntimePatternSeed::new(string, RuntimePatternSeedKind::Discard),
                    },
                    RuntimeFlowOpSeed::Return("done".to_owned()),
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("explicit-return project-call flow admits");
    let plan = builder.finish().expect("explicit-return plan seals");
    let mut engine = Engine::for_flow(plan, &entry).expect("explicit-return flow exists");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "done".to_owned(),
        }]
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn native_project_call_target_goto_unwinds_the_catalog_return_boundary() {
    let unit = unit_type();
    let function = callable_type(0x7d);
    let entry = flow_id("flow.project_call_goto");
    let target = flow_id("flow.project_call_goto_target");
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([]),
                        result: unit,
                    },
                ),
            ],
            [],
        )
        .expect("goto project-call type admits");
    let target_site = builder
        .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                [41; 32],
            ),
            role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            function_type: None,
            inputs: Box::new([]),
            result: unit,
            body_kind: RuntimeFunctionSiteBodyKind::Executable,
            effects: RuntimeEffectSet::empty(),
        })
        .expect("goto target site reserves");
    builder
        .define_function_site_seed(
            &target_site,
            RuntimeFunctionSiteBodySeed::Executable(RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: Box::new([RuntimeFlowOpSeed::Goto(
                    crate::plan::RuntimeFlowTransfer::static_without_arguments(target.clone()),
                )]),
            }),
        )
        .expect("goto target site defines");
    let (state, callee) = define_invoke_callable(
        &mut builder,
        function,
        unit,
        &[],
        RuntimeCallableAttachedContract::None,
        target_site,
    );
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("goto entry schema admits");
    builder
        .push_flow_schema(flow_schema(&target))
        .expect("goto target schema admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                unit,
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::ProjectCall {
                    plan: RuntimeProjectCallPlanSeed {
                        binding: crate::plan::RuntimeCallableGroupBinding::Materialized,
                        placement: crate::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                        callee,
                        state,
                        completed_group: 0,
                        operands: Box::new([]),
                        ordinary: Box::new([]),
                        attached: None,
                    },
                    result: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                }])
                .into_boxed_slice(),
            },
        ))
        .expect("goto project-call entry admits");
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                string_type(),
                RuntimePlanTypeProjection::String,
            )],
            [],
        )
        .expect("Flow String result type admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            target.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::Return("goto-done".to_owned())]).into_boxed_slice(),
            },
        ))
        .expect("goto target flow admits");
    let mut engine = Engine::for_flow(
        builder.finish().expect("goto project-call plan seals"),
        &entry,
    )
    .expect("goto project-call flow exists");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![
            FlowEvent::Goto {
                target: target.clone(),
            },
            FlowEvent::Return {
                value: "goto-done".to_owned(),
            },
        ]
    );
    assert!(matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
}

#[test]
fn native_project_call_executable_target_fallthrough_fails_closed() {
    let unit = unit_type();
    let function = callable_type(0x7e);
    let entry = flow_id("flow.project_call_fallthrough");
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                RuntimePlanTypeSeed::new(
                    function,
                    RuntimePlanTypeProjection::Function {
                        contract: Default::default(),
                        parameters: Box::new([]),
                        result: unit,
                    },
                ),
            ],
            [],
        )
        .expect("fallthrough type admits");
    let target_site = builder
        .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                [41; 32],
            ),
            role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            function_type: None,
            inputs: Box::new([]),
            result: unit,
            body_kind: RuntimeFunctionSiteBodyKind::Executable,
            effects: RuntimeEffectSet::empty(),
        })
        .expect("fallthrough target site reserves");
    builder
        .define_function_site_seed(
            &target_site,
            RuntimeFunctionSiteBodySeed::Executable(RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: Box::new([]),
            }),
        )
        .expect("fallthrough target site defines");
    let (state, callee) = define_invoke_callable(
        &mut builder,
        function,
        unit,
        &[],
        RuntimeCallableAttachedContract::None,
        target_site,
    );
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("fallthrough flow schema admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                unit,
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::ProjectCall {
                    plan: RuntimeProjectCallPlanSeed {
                        binding: crate::plan::RuntimeCallableGroupBinding::Materialized,
                        placement: crate::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                        callee,
                        state,
                        completed_group: 0,
                        operands: Box::new([]),
                        ordinary: Box::new([]),
                        attached: None,
                    },
                    result: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                }])
                .into_boxed_slice(),
            },
        ))
        .expect("fallthrough project-call flow admits");
    let mut engine = Engine::for_flow(builder.finish().expect("fallthrough plan seals"), &entry)
        .expect("fallthrough flow exists");

    let output = drain(&mut engine);

    let FlowFiberStatus::Failed(diagnostic) = &engine.fiber().frame.status else {
        panic!("the call cannot return without a value");
    };
    assert_eq!(
        diagnostic.trap_code(),
        Some(crate::step::RuntimeTrapCode::FunctionFallthrough)
    );
    assert!(output.diagnostics.contains(diagnostic));
}

#[test]
fn native_if_uses_the_admitted_bool_condition() {
    let bool_type = RuntimeSemanticTypeId::from_bytes([2; 32]);
    let entry = flow_id("flow.branch");
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(string_type(), RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(bool_type, RuntimePlanTypeProjection::Bool),
            ],
            [],
        )
        .expect("typed scalar admission");
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("typed branch flow schema admission");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::If {
                    condition: RuntimeExprSeed::new(
                        bool_type,
                        RuntimeExprSeedKind::Value(RuntimeValue::Bool(true)),
                    ),
                    then_ops: vec![RuntimeFlowOpSeed::ReturnExpr(string_value("then"))],
                    else_ops: vec![RuntimeFlowOpSeed::ReturnExpr(string_value("else"))],
                }])
                .into_boxed_slice(),
            },
        ))
        .expect("typed if flow admission");
    let plan = builder.finish().expect("valid typed branch plan");
    let mut engine = Engine::for_flow(plan, &entry).expect("branch flow exists");

    let output = drain(&mut engine);

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "then".to_owned(),
        }]
    );
}

#[test]
fn native_while_let_pop_front_drains_a_vec_and_handles_an_empty_vec() {
    let item_type = RuntimeSemanticTypeId::from_bytes([4; 32]);
    let payload_type = RuntimeSemanticTypeId::from_bytes([5; 32]);
    let option_type = RuntimeSemanticTypeId::from_bytes([6; 32]);
    let sequence_type = RuntimeSemanticTypeId::from_bytes([7; 32]);
    let entry = flow_id("flow.pop_front");

    for values in [vec![RuntimeValue::i32(1), RuntimeValue::i32(2)], Vec::new()] {
        let mut builder = RuntimePlanBuilder::new();
        let admission = builder
            .admit_type_batch(
                [
                    RuntimePlanTypeSeed::new(string_type(), RuntimePlanTypeProjection::String),
                    RuntimePlanTypeSeed::new(
                        item_type,
                        RuntimePlanTypeProjection::Signed(RuntimeSignedIntWidth::I32),
                    ),
                    RuntimePlanTypeSeed::new(
                        payload_type,
                        RuntimePlanTypeProjection::Tuple(Box::new([item_type])),
                    ),
                    RuntimePlanTypeSeed::new(
                        option_type,
                        RuntimePlanTypeProjection::Option {
                            item: item_type,
                            some_payload: payload_type,
                        },
                    ),
                    RuntimePlanTypeSeed::new(
                        sequence_type,
                        RuntimePlanTypeProjection::Sequence {
                            kind: RuntimePlanSequenceKind::Vec,
                            item: item_type,
                        },
                    ),
                ],
                [
                    RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_while_let_pop_front_drains_a_vec_and_handles_an_empty_vec.binding_a", true), sequence_type),
                    RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_while_let_pop_front_drains_a_vec_and_handles_an_empty_vec.binding_b", false), item_type),
                ],
            )
            .expect("typed Vec.pop_front plan types admit");
        let sequence = admission.local_ids()[0].clone();
        let item = admission.local_ids()[1].clone();
        let some_pattern = |payload| {
            RuntimePatternSeed::new(
                option_type,
                RuntimePatternSeedKind::Variant {
                    ordinal: 0,
                    payload: Some(Box::new(RuntimePatternSeed::new(
                        payload_type,
                        RuntimePatternSeedKind::Tuple(Box::new([RuntimePatternSeed::new(
                            item_type, payload,
                        )])),
                    ))),
                },
            )
        };
        let pop_front = || {
            RuntimeExprSeed::new(
                option_type,
                RuntimeExprSeedKind::SequencePopFront {
                    place: crate::plan::RuntimeMutablePlaceSeed::Local(sequence.clone()),
                },
            )
        };
        builder
            .push_flow_schema(flow_schema(&entry))
            .expect("pop_front flow schema admits");
        builder
            .push_flow_seed(RuntimeFlowSeed::new(
                entry.clone(),
                crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                    crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                        [61; 32],
                    ),
                    None,
                    Box::new([]),
                    string_type(),
                    RuntimeEffectSet::empty(),
                ),
                crate::plan::RuntimeExecutableBodySeed {
                    effects: RuntimeEffectSet::empty(),
                    ops: (vec![
                        RuntimeFlowOpSeed::Let {
                            pattern: RuntimePatternSeed::new(
                                sequence_type,
                                RuntimePatternSeedKind::Bind {
                                    mutable: true,
                                    local: sequence.clone(),
                                },
                            ),
                            expr: RuntimeExprSeed::new(
                                sequence_type,
                                RuntimeExprSeedKind::Value(RuntimeValue::Seq(
                                    crate::value::RuntimeSeq::values(values),
                                )),
                            ),
                        },
                        RuntimeFlowOpSeed::WhileLet {
                            pattern: some_pattern(RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: item,
                            }),
                            expr: pop_front(),
                            guard: None,
                            body: vec![RuntimeFlowOpSeed::Noop],
                        },
                        RuntimeFlowOpSeed::IfLet {
                            pattern: some_pattern(RuntimePatternSeedKind::Discard),
                            expr: pop_front(),
                            guard: None,
                            then_ops: vec![RuntimeFlowOpSeed::ReturnExpr(string_value("leftover"))],
                            else_ops: Vec::new(),
                        },
                        RuntimeFlowOpSeed::ReturnExpr(string_value("drained")),
                    ])
                    .into_boxed_slice(),
                },
            ))
            .expect("pop_front flow admits");
        let mut engine = Engine::for_flow(builder.finish().expect("pop_front plan seals"), &entry)
            .expect("pop_front flow exists");

        let mut output = crate::step::RuntimeStepOutput::default();
        for _ in 0..64 {
            let next = step(&mut engine);
            output.flow_events.extend(next.flow_events);
            output.diagnostics.extend(next.diagnostics);
            if matches!(
                engine.fiber().frame.status,
                FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
            ) {
                break;
            }
        }

        assert_eq!(
            output.flow_events,
            vec![FlowEvent::Return {
                value: "drained".to_owned(),
            }],
            "output: {output:?}; status: {:?}",
            engine.fiber().frame.status
        );
    }
}

#[test]
fn native_nominal_field_pop_front_drains_a_vec_and_handles_an_empty_field() {
    use crate::entry::{
        RuntimeNominalRecordShape, RuntimeNominalSchemaBody, RuntimeNominalSchemaDefinition,
        RuntimeNominalSchemaField, RuntimeNominalSchemaGraph, RuntimeNominalSchemaIdentity,
        RuntimeSchemaLimits, RuntimeTypeSchema,
    };
    use crate::value::{RuntimeNominalRecordValue, RuntimeRecordFieldId, RuntimeSeq};

    let item_type = RuntimeSemanticTypeId::from_bytes([0x41; 32]);
    let payload_type = RuntimeSemanticTypeId::from_bytes([0x42; 32]);
    let option_type = RuntimeSemanticTypeId::from_bytes([0x43; 32]);
    let sequence_type = RuntimeSemanticTypeId::from_bytes([0x44; 32]);
    let record_type = RuntimeSemanticTypeId::from_bytes([0x45; 32]);
    let nominal = RuntimeNominalTypeId::try_new("game.Container").expect("nominal identity");
    let field = RuntimeRecordFieldId::try_from_zero_based_ordinal(0).expect("field identity");
    let schema = RuntimeNominalSchemaGraph::try_new(
        vec![RuntimeNominalSchemaDefinition::new(
            crate::entry::RuntimeNominalDeclarationId::from_bytes(
                *(RuntimeNominalSchemaIdentity::new(nominal.clone(), record_type))
                    .semantic_identity()
                    .as_bytes(),
            ),
            RuntimeNominalSchemaIdentity::new(nominal.clone(), record_type),
            vec![],
            RuntimeNominalSchemaBody::Record {
                shape: RuntimeNominalRecordShape::Tuple,
                fields: vec![RuntimeNominalSchemaField::new(
                    field,
                    None,
                    RuntimeTypeSchema::Seq(Box::new(RuntimeTypeSchema::I32)),
                )]
                .into_boxed_slice(),
            },
        )],
        RuntimeSchemaLimits::engine_default(),
    )
    .expect("container schema graph admits");
    let layout = schema
        .try_layout_hash(record_type)
        .expect("container layout hash exists");
    let entry = flow_id("flow.nominal_field_pop_front");

    for values in [vec![RuntimeValue::i32(1), RuntimeValue::i32(2)], Vec::new()] {
        let mut builder = RuntimePlanBuilder::new();
        let admission = builder
            .admit_semantic_batch(
                [
                    RuntimePlanTypeSeed::new(string_type(), RuntimePlanTypeProjection::String),
                    RuntimePlanTypeSeed::new(
                        item_type,
                        RuntimePlanTypeProjection::Signed(RuntimeSignedIntWidth::I32),
                    ),
                    RuntimePlanTypeSeed::new(
                        payload_type,
                        RuntimePlanTypeProjection::Tuple(Box::new([item_type])),
                    ),
                    RuntimePlanTypeSeed::new(
                        option_type,
                        RuntimePlanTypeProjection::Option {
                            item: item_type,
                            some_payload: payload_type,
                        },
                    ),
                    RuntimePlanTypeSeed::new(
                        sequence_type,
                        RuntimePlanTypeProjection::Sequence {
                            kind: RuntimePlanSequenceKind::Vec,
                            item: item_type,
                        },
                    ),
                    RuntimePlanTypeSeed::new(
                        record_type,
                        RuntimePlanTypeProjection::Nominal {
                            nominal: nominal.clone(),
                            layout,
                            arguments: Box::new([]),
                        },
                    ),
                ],
                [
                    RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_nominal_field_pop_front_drains_a_vec_and_handles_an_empty_field.binding_a", true), record_type),
                    RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_nominal_field_pop_front_drains_a_vec_and_handles_an_empty_field.binding_b", false), item_type),
                ],
                [RuntimeNominalRecordDomainSeed::new(
                    record_type,
                    RuntimeNominalRecordShape::Tuple,
                    [RuntimeNominalRecordDomainFieldSeed::new(
                        field,
                        None,
                        sequence_type,
                    )],
                )],
                [],
                &schema,
            )
            .expect("typed nominal Vec field place admits");
        let record = admission.local_ids()[0].clone();
        let item = admission.local_ids()[1].clone();
        let some_pattern = |payload| {
            RuntimePatternSeed::new(
                option_type,
                RuntimePatternSeedKind::Variant {
                    ordinal: 0,
                    payload: Some(Box::new(RuntimePatternSeed::new(
                        payload_type,
                        RuntimePatternSeedKind::Tuple(Box::new([RuntimePatternSeed::new(
                            item_type, payload,
                        )])),
                    ))),
                },
            )
        };
        let pop_front = || {
            RuntimeExprSeed::new(
                option_type,
                RuntimeExprSeedKind::SequencePopFront {
                    place: crate::plan::RuntimeMutablePlaceSeed::Fields {
                        base: record.clone(),
                        fields: vec![RuntimeRecordFieldSeedId::from_zero_based(
                            field.zero_based(),
                        )]
                        .into_boxed_slice(),
                    },
                },
            )
        };
        let record_value = RuntimeValue::NominalRecord(RuntimeNominalRecordValue::new(
            nominal.clone(),
            record_type,
            layout,
            vec![RuntimeValue::Seq(RuntimeSeq::values(values))],
        ));
        builder
            .push_flow_schema(flow_schema(&entry))
            .expect("nominal field pop_front flow schema admits");
        builder
            .push_flow_seed(RuntimeFlowSeed::new(
                entry.clone(),
                crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                    crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                        [61; 32],
                    ),
                    None,
                    Box::new([]),
                    string_type(),
                    RuntimeEffectSet::empty(),
                ),
                crate::plan::RuntimeExecutableBodySeed {
                    effects: RuntimeEffectSet::empty(),
                    ops: (vec![
                        RuntimeFlowOpSeed::Let {
                            pattern: RuntimePatternSeed::new(
                                record_type,
                                RuntimePatternSeedKind::Bind {
                                    mutable: true,
                                    local: record.clone(),
                                },
                            ),
                            expr: RuntimeExprSeed::new(
                                record_type,
                                RuntimeExprSeedKind::Value(record_value),
                            ),
                        },
                        RuntimeFlowOpSeed::WhileLet {
                            pattern: some_pattern(RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: item,
                            }),
                            expr: pop_front(),
                            guard: None,
                            body: vec![RuntimeFlowOpSeed::Noop],
                        },
                        RuntimeFlowOpSeed::ReturnExpr(string_value("drained")),
                    ])
                    .into_boxed_slice(),
                },
            ))
            .expect("nominal field pop_front flow admits");
        let mut engine = Engine::for_flow(
            builder.finish().expect("field pop_front plan seals"),
            &entry,
        )
        .expect("field pop_front flow exists");

        let mut output = crate::step::RuntimeStepOutput::default();
        for _ in 0..64 {
            let next = step(&mut engine);
            output.flow_events.extend(next.flow_events);
            output.diagnostics.extend(next.diagnostics);
            if matches!(
                engine.fiber().frame.status,
                FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
            ) {
                break;
            }
        }

        assert_eq!(
            output.flow_events,
            vec![FlowEvent::Return {
                value: "drained".to_owned(),
            }],
            "output: {output:?}; status: {:?}",
            engine.fiber().frame.status
        );
    }
}

#[test]
fn native_vec_push_returns_unit_and_pop_back_moves_the_last_item() {
    use crate::value::RuntimeSeq;

    let item_type = RuntimeSemanticTypeId::from_bytes([0x51; 32]);
    let payload_type = RuntimeSemanticTypeId::from_bytes([0x52; 32]);
    let option_type = RuntimeSemanticTypeId::from_bytes([0x53; 32]);
    let sequence_type = RuntimeSemanticTypeId::from_bytes([0x54; 32]);
    let unit = unit_type();
    let entry = flow_id("flow.vec_push_pop_back");
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(string_type(), RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(
                    item_type,
                    RuntimePlanTypeProjection::Signed(RuntimeSignedIntWidth::I32),
                ),
                RuntimePlanTypeSeed::new(
                    payload_type,
                    RuntimePlanTypeProjection::Tuple(Box::new([item_type])),
                ),
                RuntimePlanTypeSeed::new(
                    option_type,
                    RuntimePlanTypeProjection::Option {
                        item: item_type,
                        some_payload: payload_type,
                    },
                ),
                RuntimePlanTypeSeed::new(
                    sequence_type,
                    RuntimePlanTypeProjection::Sequence {
                        kind: RuntimePlanSequenceKind::Vec,
                        item: item_type,
                    },
                ),
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
            ],
            [
                RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_vec_push_returns_unit_and_pop_back_moves_the_last_item.binding_a", true), sequence_type),
                RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.native_vec_push_returns_unit_and_pop_back_moves_the_last_item.binding_b", false), item_type),
            ],
        )
        .expect("Vec mutation types admit");
    let sequence = admission.local_ids()[0].clone();
    let popped_item = admission.local_ids()[1].clone();
    let pop_back = || {
        RuntimeExprSeed::new(
            option_type,
            RuntimeExprSeedKind::SequencePopBack {
                place: crate::plan::RuntimeMutablePlaceSeed::Local(sequence.clone()),
            },
        )
    };
    let some_item = |binding| {
        RuntimePatternSeed::new(
            option_type,
            RuntimePatternSeedKind::Variant {
                ordinal: 0,
                payload: Some(Box::new(RuntimePatternSeed::new(
                    payload_type,
                    RuntimePatternSeedKind::Tuple(Box::new([RuntimePatternSeed::new(
                        item_type, binding,
                    )])),
                ))),
            },
        )
    };
    builder
        .push_flow_schema(flow_schema(&entry))
        .expect("Vec mutation flow schema admits");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([]),
                item_type,
                RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::Let {
                        pattern: RuntimePatternSeed::new(
                            sequence_type,
                            RuntimePatternSeedKind::Bind {
                                mutable: true,
                                local: sequence.clone(),
                            },
                        ),
                        expr: RuntimeExprSeed::new(
                            sequence_type,
                            RuntimeExprSeedKind::Value(RuntimeValue::Seq(RuntimeSeq::values(
                                Vec::new(),
                            ))),
                        ),
                    },
                    RuntimeFlowOpSeed::Let {
                        pattern: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
                        expr: RuntimeExprSeed::new(
                            unit,
                            RuntimeExprSeedKind::SequencePush {
                                place: crate::plan::RuntimeMutablePlaceSeed::Local(
                                    sequence.clone(),
                                ),
                                value: Box::new(RuntimeExprSeed::new(
                                    item_type,
                                    RuntimeExprSeedKind::Value(RuntimeValue::i32(3)),
                                )),
                            },
                        ),
                    },
                    RuntimeFlowOpSeed::Let {
                        pattern: some_item(RuntimePatternSeedKind::Bind {
                            mutable: false,
                            local: popped_item.clone(),
                        }),
                        expr: pop_back(),
                    },
                    RuntimeFlowOpSeed::IfLet {
                        pattern: some_item(RuntimePatternSeedKind::Discard),
                        expr: pop_back(),
                        guard: None,
                        then_ops: vec![RuntimeFlowOpSeed::Return(
                            "expected an empty Vec".to_owned(),
                        )],
                        else_ops: vec![RuntimeFlowOpSeed::ReturnExpr(RuntimeExprSeed::new(
                            item_type,
                            RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                popped_item,
                                RuntimeLocalReadMode::Copy,
                            )),
                        ))],
                    },
                ])
                .into_boxed_slice(),
            },
        ))
        .expect("Vec mutation flow admits");
    let mut engine = Engine::for_flow(builder.finish().expect("Vec mutation plan seals"), &entry)
        .expect("Vec mutation flow exists");

    let mut output = crate::step::RuntimeStepOutput::default();
    for _ in 0..64 {
        let next = step(&mut engine);
        output.flow_events.extend(next.flow_events);
        output.diagnostics.extend(next.diagnostics);
        if matches!(
            engine.fiber().frame.status,
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
        ) {
            break;
        }
    }

    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "3".to_owned(),
        }],
        "output: {output:?}; status: {:?}",
        engine.fiber().frame.status
    );
}

#[test]
fn await_progress_runs_only_the_first_matching_observer() {
    let progress_type = RuntimeSemanticTypeId::from_bytes([3; 32]);
    let need_string_type = RuntimeSemanticTypeId::from_bytes([4; 32]);
    let (registry, need_id) = crate::tests::pending_string_need(string_type());
    let entry = flow_id("flow.await_observer");
    let mut builder = RuntimePlanBuilder::new();
    let admission = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(string_type(), RuntimePlanTypeProjection::String),
                RuntimePlanTypeSeed::new(progress_type, RuntimePlanTypeProjection::Progress),
                RuntimePlanTypeSeed::new(
                    need_string_type,
                    RuntimePlanTypeProjection::Need(string_type()),
                ),
            ],
            [RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.tests.flow.await_progress_runs_only_the_first_matching_observer.binding_a", false), need_string_type)],
        )
        .expect("Await observer types admit");
    let need_local = admission.local_ids()[0].clone();
    builder
        .push_flow_schema(RuntimeFlowSchema {
            flow: entry.clone(),
            parameters: vec![crate::entry::RuntimeFlowExecutableParameter {
                identity: crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
                    [92; 32],
                ),
                coordinate: crate::entry::FlowParameterCoordinate::from_position(0),
                name: Some("pending".to_owned()),
                mode: crate::entry::RuntimeFlowParameterMode::Owned,
                passing: crate::plan::RuntimeFunctionParameterPassing::Affine,
                semantic_identity: need_string_type,
            }],
        })
        .expect("Await observer flow schema admission");
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            entry.clone(),
            crate::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([61; 32]),
                None,
                Box::new([crate::plan::RuntimeFunctionInputBindingSeed {
                    transfer: crate::plan::RuntimeFunctionInputTransfer::Formal,
                    origin: crate::plan::RuntimeFunctionInputOrigin::Parameter(
                        crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
                            [92; 32],
                        ),
                    ),
                    source: crate::plan::RuntimeFunctionInputSource::Parameter {
                        position: 0,
                        passing: crate::plan::RuntimeFunctionParameterPassing::Affine,
                    },
                    input_local: need_local.clone(),
                    pattern: crate::plan::RuntimePatternSeed::new(
                        need_string_type,
                        crate::plan::RuntimePatternSeedKind::Bind {
                            mutable: false,
                            local: need_local.clone(),
                        },
                    ),
                    ownership: crate::plan::RuntimeValueOwnershipRequirement::Owned,
                    unrestricted_bindings: Box::new([]),
                }]),
                string_type(),
                crate::plan::RuntimeEffectSet::empty(),
            ),
            crate::plan::RuntimeExecutableBodySeed {
                effects: crate::plan::RuntimeEffectSet::empty(),
                ops: (vec![RuntimeFlowOpSeed::Await {
                    binding: None,
                    target: RuntimeAwaitTargetSeed {
                        source: RuntimeExprSeed::new(
                            need_string_type,
                            RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                need_local,
                                RuntimeLocalReadMode::Move,
                            )),
                        ),
                    },
                    observers: vec![
                        RuntimeAwaitPendingObserverSeed {
                            pattern: RuntimePatternSeed::new(
                                progress_type,
                                RuntimePatternSeedKind::Discard,
                            ),
                            ops: vec![RuntimeFlowOpSeed::Return("first".to_owned())],
                        },
                        RuntimeAwaitPendingObserverSeed {
                            pattern: RuntimePatternSeed::new(
                                progress_type,
                                RuntimePatternSeedKind::Discard,
                            ),
                            ops: vec![RuntimeFlowOpSeed::Return("second".to_owned())],
                        },
                    ],
                }])
                .into_boxed_slice(),
            },
        ))
        .expect("Await observer flow admits");
    let plan = builder.finish().expect("valid Await observer plan");
    let invocation = plan
        .seal_flow_invocation(
            entry,
            [crate::value::RuntimeFlowParameterBinding {
                parameter: crate::entry::FlowParameterCoordinate::from_position(0),
                value: RuntimeValue::NeedHandle(need_id.clone()),
            }],
        )
        .expect("Await observer Need argument admits");
    let mut engine = Engine::for_flow_invocation_with_need_context(
        invocation,
        crate::task::GenerationId::new(0),
        registry,
    )
    .expect("Await observer flow exists");
    let _started = step(&mut engine);
    let (restored, observing) = engine.roundtrip_await_for_test();
    assert!(!observing);
    engine = restored;

    let result = engine.step(
        RuntimeStepInput {
            task_events: vec![
                crate::task::TaskEvent {
                    correlation: need_id.correlation(),
                    cursor: crate::task::TaskPublicationCursor {
                        logical_epoch: LogicalEpoch(1),
                        sequence: TaskSequence(1),
                    },
                    kind: crate::task::TaskEventKind::Progress(
                        Progress::new(0.5).expect("fixture Progress is valid"),
                    ),
                }
                .into(),
            ],
            ..RuntimeStepInput::default()
        },
        RuntimeStepOptions::default(),
    );

    assert_eq!(
        result
            .output
            .flow_events
            .iter()
            .filter(|event| matches!(event, FlowEvent::AwaitProgress { .. }))
            .count(),
        1
    );
    let (mut engine, observing) = engine.roundtrip_await_for_test();
    assert!(observing);
    let output = drain(&mut engine);
    assert_eq!(
        output.flow_events,
        vec![FlowEvent::Return {
            value: "first".to_owned(),
        }]
    );
}

fn manual_local_source(
    declaration: &str,
    mutable: bool,
) -> crate::plan::RuntimeLocalDeclarationSource {
    // This fixture declares a semantic binding name independent of its value,
    // type, source offset, and builder-issued local ordinal.
    let mut identity = blake3::Hasher::new();
    identity.update(b"arcweft.manual-fixture-binding.v1\0");
    identity.update(declaration.as_bytes());
    crate::plan::RuntimeLocalDeclarationSource::Binding {
        identity: *identity.finalize().as_bytes(),
        declaration: crate::plan::RuntimeLocalBindingDeclaration::new(
            crate::plan::RuntimeLocalBindingKind::PatternBinding,
            mutable,
            crate::plan::RuntimeLocalBindingStorage::Derived,
        ),
    }
}

#[test]
fn imported_flow_goto_requires_exact_admitted_identity_and_never_falls_back_to_public_label() {
    use crate::plan::{
        FlowRuntimeId, RuntimeFunctionDefinitionIdentity, RuntimeFunctionSiteDeclarationSeed,
    };
    use crate::value::{RuntimeEntityReference, RuntimeImportedProjectEntityReference};
    use arcweft_id::{ProjectEntityReferenceFamily, PublicId};
    let entry = flow_id("flow.entry");
    let target = FlowRuntimeId::from_checked_declaration_digest([0x11; 32], "flow.opening")
        .expect("local admitted target");
    let foreign = FlowRuntimeId::from_checked_declaration_digest([0x22; 32], "flow.opening")
        .expect("same label, different declaration");
    let reference_ty = RuntimeSemanticTypeId::from_bytes([0x73; 32]);
    for (selected, accepted) in [(target.clone(), true), (foreign, false)] {
        let reference = RuntimeImportedProjectEntityReference::try_new(
            ProjectEntityReferenceFamily::Flow,
            PublicId::try_new("flow.opening").expect("Flow ID"),
            [1; 32],
            [2; 32],
            [3; 32],
            Some(selected),
        )
        .expect("imported reference");
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [
                    RuntimePlanTypeSeed::new(string_type(), RuntimePlanTypeProjection::String),
                    RuntimePlanTypeSeed::new(
                        reference_ty,
                        RuntimePlanTypeProjection::EntityReference(
                            crate::value::RuntimeEntityReferenceType::family_only(
                                arcweft_id::ProjectEntityReferenceFamily::Flow,
                            ),
                        ),
                    ),
                ],
                [],
            )
            .expect("exact runtime type admissions");
        for (flow, definition, ops) in [
            (
                entry.clone(),
                [0x71; 32],
                vec![RuntimeFlowOpSeed::Goto(
                    crate::plan::RuntimeFlowTransfer::dynamic_without_arguments(
                        RuntimeExprSeed::new(
                            reference_ty,
                            RuntimeExprSeedKind::EntityRef(
                                RuntimeEntityReference::ImportedProject(reference),
                            ),
                        ),
                    ),
                )],
            ),
            (
                target.clone(),
                [0x72; 32],
                vec![RuntimeFlowOpSeed::ReturnExpr(string_value("selected"))],
            ),
        ] {
            builder
                .push_flow_schema(flow_schema(&flow))
                .expect("schema");
            builder
                .push_flow_seed(RuntimeFlowSeed::new(
                    flow,
                    RuntimeFunctionSiteDeclarationSeed::flow(
                        RuntimeFunctionDefinitionIdentity::from_accepted_identity(definition),
                        None,
                        Box::new([]),
                        string_type(),
                        RuntimeEffectSet::empty(),
                    ),
                    RuntimeExecutableBodySeed {
                        effects: RuntimeEffectSet::empty(),
                        ops: ops.into_boxed_slice(),
                    },
                ))
                .expect("admitted Flow");
        }
        let mut engine = Engine::for_flow(builder.finish().expect("plan"), &entry).expect("entry");
        let output = drain(&mut engine);
        if accepted {
            assert!(output.diagnostics.is_empty());
            assert!(matches!(
                engine.fiber().frame.status,
                FlowFiberStatus::Done(_)
            ));
            assert!(
                output.flow_events.iter().any(
                    |event| matches!(event, FlowEvent::Return { value } if value == "selected")
                )
            );
        } else {
            assert!(matches!(
                engine.fiber().frame.status,
                FlowFiberStatus::Failed(_)
            ));
            assert!(!output.diagnostics.is_empty());
            assert!(
                !output
                    .flow_events
                    .iter()
                    .any(|event| matches!(event, FlowEvent::Return { .. }))
            );
        }
    }
}
