use super::*;
use crate::line_task::{
    LineCancelRule, LineCleanupPolicy, LineTaskCleanup, LineTaskGroup, LineTaskNode, ScopeExit,
};
use crate::pattern::{RuntimePattern, RuntimePatternKind, RuntimeSemanticTypeId};
use crate::plan::{
    RuntimeAwaitPendingObserver, RuntimeMatchArm, RuntimeMatchGuard, RuntimePlanBuilder,
    RuntimePlanTypeProjection, RuntimePlanTypeSeed,
};
use crate::runtime_id::{RuntimeLineTaskNodeId, RuntimeLocalDeclarationId, RuntimePlanTypeId};
use crate::value::{RuntimeExpr, RuntimeExprKind, RuntimeValue};
use arcweft_interaction_model::input::InputActionId;
use std::num::NonZeroU32;

fn ty() -> RuntimePlanTypeId {
    RuntimePlanTypeId::from_accepted_ordinal(NonZeroU32::MIN)
}

fn value() -> RuntimeExpr {
    RuntimeExpr::from_admitted_parts(ty(), RuntimeExprKind::Value(RuntimeValue::Bool(true)))
}

fn pattern() -> RuntimePattern {
    RuntimePattern::from_admitted_parts(ty(), RuntimePatternKind::Discard)
}

fn marker(label: &str) -> FlowOp {
    FlowOp::Return(label.to_owned())
}

#[test]
fn roles_retain_empty_branches_and_sparse_guard_arm_ordinals() {
    use RuntimeFlowBodyRole as Role;
    let op = FlowOp::Match {
        scrutinee: value(),
        arms: vec![
            RuntimeMatchArm {
                pattern: pattern(),
                guard: None,
                ops: vec![FlowOp::If {
                    condition: value(),
                    then_ops: vec![],
                    else_ops: vec![marker("else")],
                }],
            },
            RuntimeMatchArm {
                pattern: pattern(),
                guard: Some(RuntimeMatchGuard {
                    candidate: RuntimeLocalDeclarationId::from_accepted_ordinal(NonZeroU32::MIN),
                    result: value().ty(),
                    condition: Some(value()),
                    copy_locals: Box::new([]),
                    ops: vec![marker("guard")],
                }),
                ops: vec![marker("arm")],
            },
        ],
    };
    assert_eq!(
        op.owned_bodies().map(|(role, _)| role).collect::<Vec<_>>(),
        [
            Role::MatchArm { arm: 0 },
            Role::MatchGuard { arm: 1 },
            Role::MatchArm { arm: 1 }
        ]
    );
    let (_, first) = op.owned_bodies().next().unwrap();
    assert_eq!(
        first[0]
            .owned_bodies()
            .map(|(role, ops)| (role, ops.len()))
            .collect::<Vec<_>>(),
        [(Role::Then, 0), (Role::Else, 1)]
    );
    let mut returns = Vec::new();
    try_visit_ops(&[op], &mut |op| {
        if let FlowOp::Return(label) = op {
            returns.push(label.clone());
        }
        Ok::<(), ()>(())
    })
    .unwrap();
    assert_eq!(returns, ["else", "guard", "arm"]);
}

#[test]
fn observer_bodies_are_owned_in_source_order() {
    let op = FlowOp::Await {
        binding: None,
        target: crate::plan::RuntimeNeedAwaitTarget::new(value()),
        observers: vec![
            RuntimeAwaitPendingObserver {
                pattern: pattern(),
                ops: vec![],
            },
            RuntimeAwaitPendingObserver {
                pattern: pattern(),
                ops: vec![marker("pending")],
            },
        ],
    };
    assert_eq!(
        op.owned_bodies()
            .map(|(role, ops)| (role, ops.len()))
            .collect::<Vec<_>>(),
        [
            (RuntimeFlowBodyRole::AwaitObserver { ordinal: 0 }, 0),
            (RuntimeFlowBodyRole::AwaitObserver { ordinal: 1 }, 1)
        ]
    );
}

fn inventory_plan(activation: Box<[FlowOp]>) -> RuntimePlan {
    inventory_plan_with_nodes(
        activation,
        Box::new([LineTaskNode::Action(Box::new([marker("action")]))]),
    )
}

fn inventory_plan_with_nodes(activation: Box<[FlowOp]>, nodes: Box<[LineTaskNode]>) -> RuntimePlan {
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                RuntimeSemanticTypeId::from_bytes([1; 32]),
                RuntimePlanTypeProjection::Bool,
            )],
            [],
        )
        .unwrap();
    let mut plan = builder.finish().unwrap();
    // This isolated inventory fixture bypasses unrelated group attachment
    // validation; it exercises the same owned bodies as finished group rows.
    plan.inventory.line_task_groups.push(LineTaskGroup::new(
        crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([71; 32]),
        crate::plan::RuntimeEffectSet::empty(),
        Box::new([]),
        Box::new([]),
        activation,
        ty(),
        Box::new([]),
        RuntimeLineTaskNodeId::from_zero_based(0).unwrap(),
        nodes,
        Box::new([LineCancelRule::new(
            InputActionId::new("Cancel").unwrap(),
            Box::new([marker("cancel")]),
        )]),
        LineTaskCleanup::new(
            Box::new([marker("completed")]),
            Box::new([marker("cancelled")]),
            Box::new([marker("failed")]),
            LineCleanupPolicy::default(),
        ),
    ));
    plan
}

#[test]
fn code_root_resolution_retains_original_line_bodies_and_rejects_other_rows_and_roles() {
    use crate::plan::code::{RuntimeCodeOwner, RuntimeLineCodeBody};
    use crate::runtime_id::RuntimeLineTaskGroupId;

    let plan = inventory_plan_with_nodes(
        Box::new([marker("activation")]),
        Box::new([
            LineTaskNode::Action(Box::new([marker("action")])),
            LineTaskNode::Sequence(Box::new([])),
        ]),
    );
    let group_id = RuntimeLineTaskGroupId::from_zero_based(0).unwrap();
    let action = RuntimeLineTaskNodeId::from_zero_based(0).unwrap();
    let owner = |body| RuntimeCodeOwner::LineTask {
        group: group_id,
        body,
    };
    let group = &plan.line_task_groups()[0];
    let LineTaskNode::Action(action_body) = group.node(action).unwrap() else {
        panic!("the fixture owns one action body");
    };
    let originals = [
        group.activation_ops(),
        action_body.as_ref(),
        group.cancel_rules()[0].action(),
        group.cleanup().actions(ScopeExit::Completed),
        group.cleanup().actions(ScopeExit::Cancelled),
        group.cleanup().actions(ScopeExit::Failed),
    ];
    let mut roots = Vec::new();
    plan.inventory
        .try_visit_code_roots(&mut |owner, body| {
            let RuntimeCodeBodyRef::Operations(operations) = body else {
                panic!("line code roots retain their original operation slices");
            };
            let RuntimeCodeBodyRef::Operations(resolved) = plan.inventory.code_body(owner).unwrap()
            else {
                panic!("the same owner resolves the same body kind");
            };
            assert!(std::ptr::eq(operations, resolved));
            assert!(std::ptr::eq(operations, originals[roots.len()]));
            roots.push(owner);
            Ok::<(), ()>(())
        })
        .unwrap();
    assert_eq!(
        roots,
        [
            owner(RuntimeLineCodeBody::Activation),
            owner(RuntimeLineCodeBody::Action(action)),
            owner(RuntimeLineCodeBody::Cancellation { rule: 0 }),
            owner(RuntimeLineCodeBody::Cleanup(ScopeExit::Completed)),
            owner(RuntimeLineCodeBody::Cleanup(ScopeExit::Cancelled)),
            owner(RuntimeLineCodeBody::Cleanup(ScopeExit::Failed)),
        ]
    );
    for body in [
        RuntimeLineCodeBody::Action(RuntimeLineTaskNodeId::from_zero_based(1).unwrap()),
        RuntimeLineCodeBody::Action(RuntimeLineTaskNodeId::from_zero_based(2).unwrap()),
        RuntimeLineCodeBody::Cancellation { rule: 1 },
    ] {
        assert!(plan.inventory.code_body(owner(body)).is_none());
    }
    assert!(
        plan.inventory
            .code_body(RuntimeCodeOwner::LineTask {
                group: RuntimeLineTaskGroupId::from_zero_based(1).unwrap(),
                body: RuntimeLineCodeBody::Activation,
            })
            .is_none()
    );
}

#[test]
fn expression_code_root_borrows_the_original_return_expression() {
    use crate::plan::code::{RuntimeCodeBodyRef, RuntimeCodeOwner};
    use crate::plan::{
        RuntimeEffectSet, RuntimeExprSeed, RuntimeExprSeedKind, RuntimeFunctionDefinitionIdentity,
        RuntimeFunctionSemanticRole, RuntimeFunctionSiteBody, RuntimeFunctionSiteBodyKind,
        RuntimeFunctionSiteDeclarationSeed,
    };

    let identity = RuntimeSemanticTypeId::from_bytes([1; 32]);
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(
            [RuntimePlanTypeSeed::new(
                identity,
                RuntimePlanTypeProjection::Bool,
            )],
            [],
        )
        .unwrap();
    let site = builder
        .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
            definition: RuntimeFunctionDefinitionIdentity::from_accepted_identity([72; 32]),
            role: RuntimeFunctionSemanticRole::Ordinary,
            function_type: None,
            inputs: Box::new([]),
            result: identity,
            body_kind: RuntimeFunctionSiteBodyKind::Expression,
            effects: RuntimeEffectSet::empty(),
        })
        .unwrap();
    builder
        .define_function_site_seed(
            &site,
            RuntimeExprSeed::new(
                identity,
                RuntimeExprSeedKind::Value(RuntimeValue::Bool(true)),
            ),
        )
        .unwrap();
    let plan = builder.finish().unwrap();
    let (site, declaration) = plan.function_sites().iter_with_ids().next().unwrap();
    let RuntimeFunctionSiteBody::Expression(original) = declaration.body() else {
        panic!("the fixture's actual function owns its return expression");
    };
    let mut owners = Vec::new();
    plan.inventory
        .try_visit_code_roots(&mut |owner, body| {
            let RuntimeCodeBodyRef::Expression(expression) = body else {
                panic!("expression roots do not allocate executable wrappers");
            };
            assert!(std::ptr::eq(expression, original));
            owners.push(owner);
            Ok::<(), ()>(())
        })
        .unwrap();
    assert_eq!(owners, [RuntimeCodeOwner::Function(site)]);
}

#[test]
fn whole_plan_inventory_includes_activation_before_action_cancel_and_cleanup() {
    let plan = inventory_plan(Box::new([FlowOp::Loop {
        result: None,
        body: vec![marker("activation")],
    }]));
    let mut labels = Vec::new();
    plan.visit_flow_ops(&mut |op| {
        if let FlowOp::Return(label) = op {
            labels.push(label.clone());
        }
    });
    assert_eq!(
        labels,
        [
            "activation",
            "action",
            "cancel",
            "completed",
            "cancelled",
            "failed"
        ]
    );
}

#[test]
fn deep_owned_bodies_visit_without_native_recursion() {
    let depth = 20_000;
    let mut ops = vec![marker("leaf")];
    for _ in 0..depth {
        ops = vec![FlowOp::Loop {
            result: None,
            body: ops,
        }];
    }
    let mut count = 0;
    try_visit_ops(&ops, &mut |_| {
        count += 1;
        Ok::<(), ()>(())
    })
    .unwrap();
    assert_eq!(count, depth + 1);
    // Drop the fixture iteratively too: this test concerns traversal, not the
    // recursive drop glue of a deliberately very deep synthetic tree.
    while let Some(op) = ops.pop() {
        if let FlowOp::Loop { body, .. } = op {
            ops = body;
        }
    }
}

#[test]
fn visitor_rejection_stops_before_later_children_and_inventory_rows() {
    let plan = inventory_plan(Box::new([FlowOp::If {
        condition: value(),
        then_ops: vec![marker("before"), marker("reject"), marker("after")],
        else_ops: vec![marker("else")],
    }]));
    let mut visited = Vec::new();
    let result = plan.try_visit_flow_ops(&mut |op| {
        if let FlowOp::Return(label) = op {
            visited.push(label.clone());
            if label == "reject" {
                return Err("first rejection");
            }
        }
        Ok(())
    });
    assert_eq!(result, Err("first rejection"));
    assert_eq!(visited, ["before", "reject"]);
}

#[test]
fn executable_site_verification_rejects_the_first_nested_activation_reference() {
    use crate::plan::entry_inventory::RuntimePlanError;
    use crate::runtime_id::RuntimeProjectCallSiteId;
    let first = RuntimeProjectCallSiteId::from_accepted_ordinal(NonZeroU32::MIN);
    let later = RuntimeProjectCallSiteId::from_accepted_ordinal(NonZeroU32::new(2).unwrap());
    let plan = inventory_plan(Box::new([FlowOp::If {
        condition: value(),
        then_ops: vec![FlowOp::Loop {
            result: None,
            body: vec![FlowOp::ProjectCall { site: first }],
        }],
        else_ops: vec![FlowOp::ProjectCall { site: later }],
    }]));
    assert!(
        matches!(plan.verify(), Err(RuntimePlanError::MissingProjectCallSite { site }) if site == first)
    );
}

fn labelled(label: &str) -> RuntimeExpr {
    RuntimeExpr::from_admitted_parts(
        ty(),
        RuntimeExprKind::Value(RuntimeValue::String(label.to_owned())),
    )
}

#[test]
fn value_roles_preserve_sparse_match_and_observer_source_positions() {
    use RuntimeFlowValueRole as Role;
    let op = FlowOp::Match {
        scrutinee: labelled("subject"),
        arms: vec![
            RuntimeMatchArm {
                pattern: pattern(),
                guard: None,
                ops: vec![],
            },
            RuntimeMatchArm {
                pattern: pattern(),
                guard: Some(RuntimeMatchGuard {
                    candidate: RuntimeLocalDeclarationId::from_accepted_ordinal(NonZeroU32::MIN),
                    result: labelled("guard").ty(),
                    condition: Some(labelled("guard")),
                    copy_locals: Box::new([]),
                    ops: vec![],
                }),
                ops: vec![],
            },
        ],
    };
    let mut roles = Vec::new();
    op.try_visit_value_roots(&mut |role, _| {
        roles.push(role);
        Ok::<(), ()>(())
    })
    .unwrap();
    assert_eq!(
        roles,
        [
            Role::Scrutinee,
            Role::MatchPattern { arm: 0 },
            Role::MatchPattern { arm: 1 },
            Role::MatchGuard { arm: 1 }
        ]
    );
    let await_op = FlowOp::Await {
        binding: None,
        target: crate::plan::RuntimeNeedAwaitTarget::new(value()),
        observers: vec![
            RuntimeAwaitPendingObserver {
                pattern: pattern(),
                ops: vec![],
            },
            RuntimeAwaitPendingObserver {
                pattern: pattern(),
                ops: vec![],
            },
        ],
    };
    roles.clear();
    await_op
        .try_visit_value_roots(&mut |role, _| {
            roles.push(role);
            Ok::<(), ()>(())
        })
        .unwrap();
    assert_eq!(
        roles,
        [
            Role::Source,
            Role::AwaitObserverPattern { ordinal: 0 },
            Role::AwaitObserverPattern { ordinal: 1 }
        ]
    );
}

#[test]
fn value_root_rejection_stops_before_later_match_roots() {
    let op = FlowOp::Match {
        scrutinee: value(),
        arms: vec![RuntimeMatchArm {
            pattern: pattern(),
            guard: None,
            ops: vec![],
        }],
    };
    let mut visits = 0;
    let result = op.try_visit_value_roots(&mut |_, _| {
        visits += 1;
        Err("reject subject")
    });
    assert_eq!(result, Err("reject subject"));
    assert_eq!(visits, 1);
}

#[test]
fn static_control_copy_rejects_affine_pattern_audio_and_deep_child_literals() {
    let affine = || {
        RuntimeExpr::from_admitted_parts(
            ty(),
            RuntimeExprKind::Value(RuntimeValue::NeedHandle(crate::tests::reusable_need(
                "need.control",
            ))),
        )
    };
    let affine_pattern = RuntimePattern::from_admitted_parts(
        ty(),
        RuntimePatternKind::Literal(RuntimeValue::NeedHandle(crate::tests::reusable_need(
            "need.pattern",
        ))),
    );
    assert!(
        !FlowOp::Let {
            pattern: affine_pattern,
            expr: value()
        }
        .literals_permit_copy()
    );
    assert!(
        !FlowOp::RegisterCleanup {
            key: "cleanup".to_owned(),
            effect: crate::effect::LineEffectRequest::Audio(Box::new(
                crate::audio::RuntimeAudioCommand::StopAll {
                    fade_out_millis: affine()
                }
            ))
        }
        .literals_permit_copy()
    );
    assert!(
        !FlowOp::Loop {
            result: None,
            body: vec![FlowOp::ReturnExpr(affine())]
        }
        .literals_permit_copy()
    );
    assert!(
        FlowOp::Loop {
            result: None,
            body: vec![FlowOp::ReturnExpr(value())]
        }
        .literals_permit_copy()
    );
}

#[test]
fn choice_audio_values_keep_option_and_effect_positions() {
    let op = FlowOp::Choice {
        selection: None,
        id: None,
        options: vec![
            crate::plan::ChoiceRuntimeOption {
                conditions: crate::plan::ChoiceConditions::unrestricted(),
                id: arcweft_id::PublicId::try_new("choice.empty").unwrap(),
                label: "empty".to_owned(),
                target: None,
                out: None,
                effects: vec![],
            },
            crate::plan::ChoiceRuntimeOption {
                conditions: crate::plan::ChoiceConditions::unrestricted(),
                id: arcweft_id::PublicId::try_new("choice.audio").unwrap(),
                label: "audio".to_owned(),
                target: None,
                out: None,
                effects: vec![crate::effect::LineEffectRequest::Audio(Box::new(
                    crate::audio::RuntimeAudioCommand::SetCaptureMonitor {
                        capture: labelled("capture"),
                        bus: None,
                        gain_db_milli: labelled("gain"),
                    },
                ))],
            },
        ],
    };
    let mut actual = Vec::new();
    op.try_visit_value_roots(&mut |role, node| {
        if let crate::value::RuntimeExpressionNode::Expression(expr) = node
            && let RuntimeExprKind::Value(RuntimeValue::String(label)) = expr.kind()
        {
            actual.push((role, label.clone()));
        }
        Ok::<(), ()>(())
    })
    .unwrap();
    assert_eq!(
        actual,
        [
            (
                RuntimeFlowValueRole::ChoiceAudioArgument {
                    option: 1,
                    effect: 0,
                    argument: 0
                },
                "capture".to_owned()
            ),
            (
                RuntimeFlowValueRole::ChoiceAudioArgument {
                    option: 1,
                    effect: 0,
                    argument: 1
                },
                "gain".to_owned()
            ),
        ]
    );
}

#[test]
fn balanced_flow_events_distinguish_empty_branches_and_nested_sibling_bodies() {
    let ops = [FlowOp::If {
        condition: value(),
        then_ops: vec![],
        else_ops: vec![
            FlowOp::Loop {
                result: None,
                body: vec![marker("leaf")],
            },
            marker("sibling"),
        ],
    }];
    let mut actual = Vec::new();
    try_visit_ops_events(&ops, &mut |event| {
        let label = match event {
            RuntimeFlowTreeEvent::EnterBody { role, ops } => format!("body:{role:?}:{}", ops.len()),
            RuntimeFlowTreeEvent::ExitBody => "end-body".to_owned(),
            RuntimeFlowTreeEvent::EnterOperation { ordinal, .. } => format!("op:{ordinal}"),
            RuntimeFlowTreeEvent::ExitOperation => "end-op".to_owned(),
        };
        actual.push(label);
        Ok::<(), ()>(())
    })
    .unwrap();
    assert_eq!(
        actual,
        [
            "body:Body:1",
            "op:0",
            "body:Then:0",
            "end-body",
            "body:Else:2",
            "op:0",
            "body:Body:1",
            "op:0",
            "end-op",
            "end-body",
            "end-op",
            "op:1",
            "end-op",
            "end-body",
            "end-op",
            "end-body"
        ]
    );
}

#[test]
fn balanced_flow_rejection_stops_before_pending_boundaries() {
    let mut actual = Vec::new();
    let ops = [FlowOp::Loop {
        result: None,
        body: vec![marker("reject"), marker("later")],
    }];
    let result = try_visit_ops_events(&ops, &mut |event| {
        match event {
            RuntimeFlowTreeEvent::EnterOperation {
                op: FlowOp::Return(label),
                ..
            } => {
                actual.push(label.clone());
                return Err("leaf rejection");
            }
            RuntimeFlowTreeEvent::ExitBody | RuntimeFlowTreeEvent::ExitOperation => {
                actual.push("exit".to_owned());
            }
            _ => {}
        }
        Ok(())
    });
    assert_eq!(result, Err("leaf rejection"));
    assert_eq!(actual, ["reject"]);
}

#[test]
fn semantic_body_roles_do_not_renumber_sparse_source_positions() {
    let mut meter = crate::task::semantic::TaskSemanticMeter::new(20, 100);
    let mut encoder =
        crate::task::semantic::TaskSemanticEncoder::new(b"body-role.v1\0", &mut meter);
    for role in [
        RuntimeFlowBodyRole::Then,
        RuntimeFlowBodyRole::MatchGuard { arm: 3 },
        RuntimeFlowBodyRole::AwaitObserver { ordinal: 7 },
    ] {
        role.encode_semantic_path(&mut encoder);
    }
    let mut expected = b"body-role.v1\0".to_vec();
    expected.extend([1, 4]);
    expected.extend(3_u32.to_le_bytes());
    expected.push(3);
    expected.extend(7_u32.to_le_bytes());
    assert_eq!(encoder.finish().unwrap(), blake3::hash(&expected));
}
