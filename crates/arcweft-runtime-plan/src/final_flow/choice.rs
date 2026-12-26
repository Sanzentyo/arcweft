//! Choice evaluation is ordinary Flow control until the single suspension.
//! Values are read from admitted locals on both runtime backends. A skipped
//! branch leaves both outcomes false, including when its predicate would fail.

use super::{
    FinalFlowLowerer, FlowSequence, RuntimeFlowTail, RuntimeFlowValueContinuation, bind_seed,
};
use crate::errors::RuntimePlanLowerError;
use crate::final_expr::RuntimeExpressionOverrides;
use crate::semantic_facts::RuntimeProjectItem;
use arcweft_core::pattern::RuntimeCheckedType;
use arcweft_core::plan::{
    ChoiceConditions, RuntimeAssignmentSeed, RuntimeChoiceOptionSeed, RuntimeExprSeed,
    RuntimeExprSeedKind, RuntimeFlowOpSeed, RuntimeFlowTransfer, RuntimeLocalReadSeed,
    RuntimeLocalSeedId, RuntimeMutablePlaceSeed, RuntimePatternSeed, RuntimePatternSeedKind,
};
use arcweft_core::value::{
    RuntimeBinaryOp, RuntimeLocalReadMode, RuntimePlaceDisplacement, RuntimePlaceInitialization,
    RuntimeUnaryOp, RuntimeValue,
};
use arcweft_lang_hir::expr::{HirChoiceBranch, HirChoiceExpr, HirChoiceStep};
use arcweft_lang_hir::identity::ExprId;
use arcweft_lang_sema::final_analysis::ChoiceAction;

fn boolean(kind: RuntimeExprSeedKind) -> RuntimeExprSeed {
    RuntimeExprSeed::new(RuntimeCheckedType::Bool.semantic_identity_digest(), kind)
}
fn read(local: &RuntimeLocalSeedId) -> RuntimeExprSeed {
    boolean(RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
        local.clone(),
        RuntimeLocalReadMode::Copy,
    )))
}
fn combine(lhs: RuntimeExprSeed, op: RuntimeBinaryOp, rhs: RuntimeExprSeed) -> RuntimeExprSeed {
    boolean(RuntimeExprSeedKind::Binary {
        lhs: Box::new(lhs),
        op,
        rhs: Box::new(rhs),
    })
}

/// This only combines immutable reads. No authored expression is re-evaluated.
/// Keep the tree balanced for large menus.
fn any_selectable(options: &[RuntimeChoiceOptionSeed]) -> Option<RuntimeExprSeed> {
    match options {
        [] => Some(boolean(RuntimeExprSeedKind::Value(RuntimeValue::Bool(
            false,
        )))),
        [option] => option
            .conditions
            .operands()
            .map(read)
            .reduce(|lhs, rhs| combine(lhs, RuntimeBinaryOp::And, rhs)),
        many => {
            let (left, right) = many.split_at(many.len() / 2);
            Some(combine(
                any_selectable(left)?,
                RuntimeBinaryOp::Or,
                any_selectable(right)?,
            ))
        }
    }
}

pub(super) fn store_boolean(
    local: RuntimeLocalSeedId,
    value: RuntimeExprSeed,
) -> RuntimeFlowOpSeed {
    RuntimeFlowOpSeed::Assign {
        place: RuntimeAssignmentSeed {
            place: RuntimeMutablePlaceSeed::Local(local),
            displacement: RuntimePlaceDisplacement::Reachable {
                initialization: RuntimePlaceInitialization::Initialized,
                fields: Box::new([]),
            },
        },
        value,
    }
}

impl FinalFlowLowerer<'_> {
    fn choice_branch(
        &self,
        branch: HirChoiceBranch,
    ) -> Result<RuntimeLocalSeedId, RuntimePlanLowerError> {
        let locals = if branch.taken {
            &self.control.choice_predicates
        } else {
            &self.control.choice_alternatives
        };
        locals
            .get(&branch.condition)
            .cloned()
            .ok_or_else(|| RuntimePlanLowerError::new("choice branch has no issued boolean local"))
    }

    fn bind_choice_condition(
        &mut self,
        condition: ExprId,
        parent: Option<&RuntimeLocalSeedId>,
        overrides: &RuntimeExpressionOverrides,
        ops: &mut FlowSequence,
    ) -> Result<RuntimeLocalSeedId, RuntimePlanLowerError> {
        let local = self.choice_branch(HirChoiceBranch {
            condition,
            taken: true,
        })?;
        let ty = self.expression_type(condition)?;
        if let Some(parent) = parent {
            ops.push(RuntimeFlowOpSeed::Let {
                pattern: RuntimePatternSeed::new(
                    ty.identity(),
                    RuntimePatternSeedKind::Bind {
                        local: local.clone(),
                        mutable: true,
                    },
                ),
                expr: boolean(RuntimeExprSeedKind::Value(RuntimeValue::Bool(false))),
            });
            let when_active = self.schedule_value_with_overrides(
                condition,
                RuntimeFlowValueContinuation::StoreChoiceCondition(local.clone()),
                overrides.clone(),
            );
            ops.extend(FlowSequence::conditional(
                read(parent),
                when_active,
                FlowSequence::default(),
            ));
        } else {
            let pattern = bind_seed(ty, local.clone());
            ops.extend(self.schedule_value_with_overrides(
                condition,
                RuntimeFlowValueContinuation::Bind {
                    pattern,
                    tail: RuntimeFlowTail::None,
                },
                overrides.clone(),
            ));
        }
        Ok(local)
    }

    fn choice_test(
        &mut self,
        condition: ExprId,
        parent: Option<HirChoiceBranch>,
        overrides: &RuntimeExpressionOverrides,
        ops: &mut FlowSequence,
    ) -> Result<(), RuntimePlanLowerError> {
        let parent = parent
            .map(|branch| self.choice_branch(branch))
            .transpose()?;
        let accepted = self.bind_choice_condition(condition, parent.as_ref(), overrides, ops)?;
        let rejected = self.choice_branch(HirChoiceBranch {
            condition,
            taken: false,
        })?;
        let negated = boolean(RuntimeExprSeedKind::Unary {
            op: RuntimeUnaryOp::Not,
            expr: Box::new(read(&accepted)),
        });
        let expr = if let Some(active) = &parent {
            combine(read(active), RuntimeBinaryOp::And, negated)
        } else {
            negated
        };
        ops.push(RuntimeFlowOpSeed::Let {
            pattern: bind_seed(self.expression_type(condition)?, rejected),
            expr,
        });
        Ok(())
    }

    pub(super) fn lower_choice_value(
        &mut self,
        owner: ExprId,
        choice: &HirChoiceExpr,
        continuation: &RuntimeFlowValueContinuation,
        overrides: &RuntimeExpressionOverrides,
    ) -> Result<FlowSequence, RuntimePlanLowerError> {
        if choice.plan().is_some() {
            return Err(RuntimePlanLowerError::new(
                "choice lifecycle handlers require a runtime owner",
            ));
        }
        let fact = self
            .semantic_facts
            .choice(owner)
            .ok_or_else(|| RuntimePlanLowerError::new("missing checked choice routes"))?;
        let mut arms = Vec::new();
        let id = fact.public_id().map(|id| id.as_str().to_owned());
        let menu = choice
            .static_menu(self.module)
            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        let mut ops = FlowSequence::default();
        let mut options = Vec::with_capacity(fact.options().len());
        for step in menu.steps {
            let offer = match step {
                HirChoiceStep::Test { parent, condition } => {
                    self.choice_test(condition, parent, overrides, &mut ops)?;
                    continue;
                }
                HirChoiceStep::Offer(offer) => offer,
            };
            let route = fact
                .options()
                .get(options.len())
                .ok_or_else(|| RuntimePlanLowerError::new("missing choice option identity"))?;
            let present = offer
                .parent
                .map(|branch| self.choice_branch(branch))
                .transpose()?;
            let mut bind = |condition| {
                self.bind_choice_condition(condition, present.as_ref(), overrides, &mut ops)
            };
            let visible = offer.visible.map(&mut bind).transpose()?;
            let enabled = offer.enabled.map(bind).transpose()?;
            let label = match self.expression_literal(offer.label) {
                Some(RuntimeValue::String(label)) => label.clone(),
                _ => {
                    return Err(RuntimePlanLowerError::new(
                        "a static choice needs a constant string label",
                    ));
                }
            };
            let target = match route.action() {
                ChoiceAction::Goto(target) => Some(
                    target
                        .flow_runtime_id()
                        .cloned()
                        .ok_or_else(|| RuntimePlanLowerError::new("missing choice Flow target"))?,
                ),
                ChoiceAction::Out(value) => {
                    let pattern = RuntimePatternSeed::new(
                        self.expression_type(route.label())?.identity(),
                        RuntimePatternSeedKind::Literal(RuntimeValue::String(
                            route.id().as_str().to_owned(),
                        )),
                    );
                    let ops = self.schedule_value_with_overrides(
                        *value,
                        continuation.clone(),
                        overrides.clone(),
                    );
                    arms.push((pattern, None, ops));
                    None
                }
            };
            options.push(RuntimeChoiceOptionSeed {
                conditions: ChoiceConditions {
                    present,
                    visible,
                    enabled,
                },
                id: route.id().clone(),
                label,
                target,
                out: None,
                effects: Vec::new(),
            });
        }
        let fallback = fact
            .fallback()
            .and_then(RuntimeProjectItem::flow_runtime_id);
        let condition = fallback.and_then(|_| any_selectable(&options));
        if options.is_empty() {
            let target = fallback
                .ok_or_else(|| RuntimePlanLowerError::new("empty choice has no fallback"))?;
            ops.push(RuntimeFlowOpSeed::Goto(
                RuntimeFlowTransfer::static_without_arguments(target.clone()),
            ));
            return Ok(ops);
        }
        let selection = self.control.choice_selections.get(&owner).cloned();
        let mut present = FlowSequence::from(RuntimeFlowOpSeed::Choice {
            id,
            options,
            selection: selection.clone(),
        });
        if let Some(local) = selection {
            let scrutinee = RuntimeExprSeed::new(
                RuntimeCheckedType::String.semantic_identity_digest(),
                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                    local,
                    RuntimeLocalReadMode::Move,
                )),
            );
            present.extend(FlowSequence::matching(scrutinee, arms));
        } else if !arms.is_empty() {
            return Err(RuntimePlanLowerError::new(
                "choice has no admitted selection destination",
            ));
        }
        if let (Some(target), Some(condition)) = (fallback, condition) {
            let transfer = RuntimeFlowOpSeed::Goto(RuntimeFlowTransfer::static_without_arguments(
                target.clone(),
            ));
            ops.extend(FlowSequence::conditional(
                condition,
                present,
                transfer.into(),
            ));
        } else {
            ops.extend(present);
        }
        Ok(ops)
    }
}
