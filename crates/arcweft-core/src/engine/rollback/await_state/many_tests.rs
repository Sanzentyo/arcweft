use super::*;
use crate::engine::{AwaitManyStateRollbackImage, Engine, NativeEngineRollbackImage};
use crate::entry::RuntimeSchemaLimits;
use crate::plan::*;
use crate::task::*;
use crate::value::{AwbcRuntimeValueSnapshot, RuntimeValue};

fn fanout_plan() -> (RuntimePlan, FlowRuntimeId) {
    let boolean = crate::pattern::RuntimeCheckedType::Bool.semantic_identity_digest();
    let unit = crate::pattern::RuntimeCheckedType::Unit.semantic_identity_digest();
    let sequence = crate::pattern::RuntimeSemanticTypeId::from_bytes(
        *blake3::hash(b"arcweft.fixture.native-await-many.seq-bool.v1\0").as_bytes(),
    );
    let mut builder = RuntimePlanBuilder::new();
    let admitted = builder
        .admit_type_batch(
            [
                RuntimePlanTypeSeed::new(boolean, RuntimePlanTypeProjection::Bool),
                RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                RuntimePlanTypeSeed::new(
                    sequence,
                    RuntimePlanTypeProjection::Sequence {
                        kind: RuntimePlanSequenceKind::Seq,
                        item: boolean,
                    },
                ),
            ],
            [
                (
                    b"arcweft.fixture.native-await-many.item.v1\0".as_slice(),
                    boolean,
                ),
                (
                    b"arcweft.fixture.native-await-many.result.v1\0".as_slice(),
                    sequence,
                ),
            ]
            .map(|(identity, ty)| {
                RuntimeLocalDeclarationSeed::new(
                    RuntimeLocalDeclarationSource::Binding {
                        identity: *blake3::hash(identity).as_bytes(),
                        declaration: RuntimeLocalBindingDeclaration::new(
                            RuntimeLocalBindingKind::PatternBinding,
                            false,
                            RuntimeLocalBindingStorage::Derived,
                        ),
                    },
                    ty,
                )
            }),
        )
        .unwrap();
    let base_coordinate = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    let child_coordinate = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    let template = |coordinate,
                    family,
                    payload: crate::pattern::RuntimeSemanticTypeId,
                    identity| {
        RuntimeNeedProducerTemplateSeed {
            definition: crate::task::NeedProducerDefinition {
                function: RuntimeFunctionDefinitionIdentity::from_accepted_identity([identity; 32]),
                family: family,
                contract: NeedProducerContractDigest::from_bytes([11; 32]),
                plan: coordinate,
                producer_site: NeedProducerSiteDigest::from_bytes([identity; 32]),
                handle_type: crate::task::TaskHandleType::Need {
                    payload: RuntimeTypeSemanticDigest::from_bytes(*payload.as_bytes()),
                },
                class: TaskClass::Cpu,
                priority: TaskPriority(0),
                cancel_scope: CancelScopeId("native-await-many".into()),
                policy: TaskPolicy::JoinSameKey,
                debug_label: "native-await-many".into(),
            },
            request: RuntimeHostTaskRequestTemplateSeed {
                operation: crate::task::HostTaskTemplateOperation::Custom {
                    capability: HostCapabilityId("fixture".into()),
                    operation: "run".into(),
                },
                args: vec![],
            },
        }
    };
    let flow = FlowRuntimeId::canonical("native-await-many").unwrap();
    builder
        .push_flow_schema(RuntimeFlowSchema {
            flow: flow.clone(),
            parameters: vec![],
        })
        .unwrap();
    builder
        .push_flow_seed(RuntimeFlowSeed::new(
            flow.clone(),
            RuntimeFunctionSiteDeclarationSeed::flow(
                RuntimeFunctionDefinitionIdentity::from_accepted_identity([99; 32]),
                None,
                Box::new([]),
                unit,
                RuntimeEffectSet::empty(),
            ),
            RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: vec![
                    RuntimeFlowOpSeed::AwaitMany {
                        binding: Some(RuntimePatternSeed::new(
                            sequence,
                            RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: admitted.local_ids()[1].clone(),
                            },
                        )),
                        target: RuntimeAwaitManyTargetSeed {
                            source: RuntimeExprSeed::new(
                                sequence,
                                RuntimeExprSeedKind::Value(crate::value::runtime_sequence_values(
                                    vec![RuntimeValue::Bool(true); 3],
                                )),
                            ),
                            item_binding: admitted.local_ids()[0].clone(),
                            limit: 2,
                            base: template(
                                base_coordinate.clone(),
                                NeedProducerFamily::AwaitManyBase,
                                sequence,
                                21,
                            ),
                            child: template(
                                child_coordinate.clone(),
                                NeedProducerFamily::AwaitManyChild,
                                boolean,
                                22,
                            ),
                        },
                        pending: vec![],
                    },
                    RuntimeFlowOpSeed::Noop,
                ]
                .into_boxed_slice(),
            },
        ))
        .unwrap();
    let plan = builder.finish().unwrap();
    let base = plan.task_plan(&base_coordinate).unwrap().definition();
    let child = plan.task_plan(&child_coordinate).unwrap().definition();
    assert_eq!(
        plan.control_effect_contracts()
            .get(base.control_effect())
            .unwrap()
            .children(),
        &[child.control_effect()]
    );
    (plan, flow)
}

fn suspended_engine() -> Engine {
    let (plan, flow) = fanout_plan();
    let mut engine = Engine::for_flow(plan, &flow).unwrap();
    for _ in 0..8 {
        let output = engine.step(
            crate::step::RuntimeStepInput::default(),
            crate::step::RuntimeStepOptions::default(),
        );
        assert!(output.output.diagnostics.is_empty(), "{output:?}");
        if matches!(engine.fiber.frame.status, FlowFiberStatus::WaitingMany(_)) {
            return engine;
        }
    }
    panic!("accepted AwaitMany must suspend with its real child journal receipts");
}

fn state(image: &mut NativeEngineRollbackImage) -> &mut AwaitManyStateRollbackImage {
    let FlowFiberStatus::WaitingMany(WaitingManyStatus::Native(state)) =
        &mut image.fiber.frame.status
    else {
        panic!("native scheduler retained the original bounded fanout")
    };
    state
}

#[test]
fn native_fanout_publications_survive_rollback_without_repeating_progress() {
    use crate::plan::FlowEvent;
    use crate::step::{RuntimeStepInput, RuntimeStepOptions};
    let (plan, flow) = fanout_plan();
    let FlowOp::AwaitMany {
        binding: Some(binding),
        ..
    } = &plan.flows()[0].body().ops()[0]
    else {
        panic!("the original wait binds its aggregate result");
    };
    let local = binding.binding_declarations().next().unwrap().local();
    let mut engine = Engine::for_flow(plan, &flow).unwrap();
    let mut pending = vec![];
    let mut launched = 0;
    let mut progresses = 0;
    let mut result = None;
    let mut ready = vec![];
    let mut delay = 0_u8;
    for _ in 0..64 {
        let step = engine.step(
            RuntimeStepInput {
                task_events: std::mem::take(&mut pending),
                ..RuntimeStepInput::default()
            },
            RuntimeStepOptions::default(),
        );
        assert!(step.stats.executed_ops <= 1);
        assert!(
            !matches!(engine.fiber.frame.status, FlowFiberStatus::Failed(_)),
            "{:?}",
            step.output.diagnostics
        );
        for task in step.output.requests.tasks {
            let index = launched;
            launched += 1;
            let correlation = task.handle().correlation;
            pending.push(
                TaskEvent {
                    correlation,
                    cursor: TaskPublicationCursor {
                        logical_epoch: LogicalEpoch(17),
                        sequence: TaskSequence(1),
                    },
                    kind: TaskEventKind::Progress(arcweft_need::Progress::new(0.5).unwrap()),
                }
                .into(),
            );
            ready.push(
                TaskEvent {
                    correlation,
                    cursor: TaskPublicationCursor {
                        logical_epoch: LogicalEpoch(17),
                        sequence: TaskSequence(2),
                    },
                    kind: TaskEventKind::Ready(RuntimeValue::Bool(index % 2 == 0).into()),
                }
                .into(),
            );
            delay = 3;
        }
        for event in step.output.flow_events {
            match event {
                FlowEvent::AwaitProgress { .. } => progresses += 1,
                FlowEvent::AwaitReady {
                    value: Some(value), ..
                } if matches!(value.value(), RuntimeValue::Seq(_)) => {
                    assert!(result.replace(value.into_value()).is_none());
                }
                _ => {}
            }
        }
        let owner = RuntimeProgramOwner::Plan(engine.program_plan());
        let mut image = engine.inert_rollback_image().unwrap();
        if let FlowFiberStatus::WaitingMany(WaitingManyStatus::Native(suspended)) =
            &mut image.fiber.frame.status
        {
            let wire = serde_json::to_vec(suspended.as_ref()).unwrap();
            *suspended = Box::new(serde_json::from_slice(&wire).unwrap());
        }
        engine = Engine::from_rollback_image(image, &owner).unwrap();
        if pending.is_empty() && delay == 0 {
            pending = std::mem::take(&mut ready);
            pending.reverse();
        } else {
            delay = delay.saturating_sub(1);
        }
        if result.is_some() {
            break;
        }
    }
    assert_eq!(launched, 3);
    assert_eq!(
        progresses, 3,
        "one progress per cursor, including after rollback and empty polls"
    );
    assert_eq!(
        result,
        Some(crate::value::runtime_sequence_values(vec![
            RuntimeValue::Bool(true),
            RuntimeValue::Bool(false),
            RuntimeValue::Bool(true),
        ]))
    );
    assert_eq!(engine.fiber.frame.env.get(local), result.as_ref());
}

#[test]
fn native_fanout_preflight_rejects_corrupt_frontiers_indices_and_results() {
    let engine = suspended_engine();
    let owner = RuntimeProgramOwner::Plan(engine.program_plan());
    let image = engine.inert_rollback_image().unwrap();
    let plan = engine.program_plan();
    let cursor = crate::engine::NativeCodeCursor::root(
        &plan,
        crate::plan::code::RuntimeCodeOwner::Function(plan.flows()[0].function_site()),
    )
    .unwrap();
    for case in 0..13 {
        let mut corrupt = image.clone();
        let state = state(&mut corrupt);
        assert_eq!(state.next_index, 2);
        assert_eq!(state.in_flight.len(), 2);
        match case {
            0 => state.next_index = 4,
            1 => {
                state.results.pop();
            }
            2 => state.in_flight[1].index = state.in_flight[0].index,
            3 => state.results[0] = Some(AwbcRuntimeValueSnapshot::Bool(true)),
            4 => state.in_flight.clear(),
            5 => state.results[2] = Some(AwbcRuntimeValueSnapshot::Bool(true)),
            6 => state.items[0] = AwbcRuntimeValueSnapshot::Unit,
            7 => state.captured.push(AwbcRuntimeValueSnapshot::Bool(true)),
            8 => {
                state.source_context = crate::value::RuntimeScopeFunctionContext::Function {
                    site: crate::runtime_id::RuntimeFunctionSiteId::from_accepted_ordinal(
                        std::num::NonZeroU32::new(u32::MAX).unwrap(),
                    ),
                    instantiation: None,
                    input_order: crate::value::RuntimeInputOrder::canonical(0).into(),
                };
            }
            9 => {
                state.in_flight[0].observed_through = Some(TaskPublicationCursor {
                    logical_epoch: LogicalEpoch(99),
                    sequence: TaskSequence(99),
                })
            }
            10 => state.source = cursor.source_operation_at_offset(&plan, 1).unwrap(),
            11 => state.items[0] = AwbcRuntimeValueSnapshot::Bool(false),
            12 => {
                state.in_flight.swap(0, 1);
                state.in_flight[0].index = 0;
                state.in_flight[1].index = 1;
            }
            _ => unreachable!(),
        }
        assert!(
            Engine::from_rollback_image(corrupt, &owner).is_err(),
            "case {case}"
        );
    }
    let restored = Engine::from_rollback_image(image.clone(), &owner).unwrap();
    assert_eq!(restored.inert_rollback_image().unwrap(), image);
}

#[test]
fn native_fanout_values_borrow_the_enclosing_resource_bank() {
    let engine = suspended_engine();
    let owner = RuntimeProgramOwner::Plan(engine.program_plan());
    let mut image = engine.inert_rollback_image().unwrap();
    let FlowFiberStatus::WaitingMany(WaitingManyStatus::Native(live)) = &engine.fiber.frame.status
    else {
        unreachable!()
    };
    let inert = state(&mut image);
    let limits = RuntimeSchemaLimits {
        // Three complete Need descriptors (30 each), plus three source Bools.
        max_nodes: 93,
        ..RuntimeSchemaLimits::engine_default()
    };
    for state in [live.as_ref() as &dyn SuspendedValues, inert] {
        let mut exact = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        state.admit_suspended_values(&mut exact, None).unwrap();
        let mut shared = RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        shared.validate(&RuntimeValue::Bool(false)).unwrap();
        let error = state.admit_suspended_values(&mut shared, None).unwrap_err();
        assert!(matches!(
            error,
            AwbcRuntimeValueSnapshotError::Resource(
                crate::entry::RuntimeSchemaError::BudgetExceeded { budget: "nodes" }
            )
        ));
        assert_eq!(
            state.admit_suspended_values(&mut shared, None).unwrap_err(),
            error
        );
    }
}
