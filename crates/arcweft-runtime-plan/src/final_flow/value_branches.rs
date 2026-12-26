//! Conditional evaluation in the flow-value continuation lowering.
//!
//! A branch evaluates its selector before entering exactly one body. Calls,
//! Try and suspension in a body stay under that body's control edge.

use crate::final_expr::RuntimeExpressionOverrides;

use arcweft_core::plan::{RuntimeExprSeed, RuntimeExprSeedKind, RuntimeFlowOpSeed};
use arcweft_core::value::RuntimeValue;
use arcweft_lang_hir::expr::HirExprKind;
use arcweft_lang_hir::identity::ExprId;

use crate::errors::RuntimePlanLowerError;

use super::{FinalFlowLowerer, FlowSequence, RuntimeFlowTail, RuntimeFlowValueContinuation};

impl FinalFlowLowerer<'_> {
    pub(super) fn schedule_value_branch(
        &self,
        owner: ExprId,
        selector: ExprId,
        continuation: RuntimeFlowValueContinuation,
        overrides: RuntimeExpressionOverrides,
    ) -> FlowSequence {
        self.schedule_value_with_overrides(
            selector,
            RuntimeFlowValueContinuation::Branch {
                owner,
                selector,
                overrides: overrides.clone(),
                outer: Box::new(continuation),
            },
            overrides,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one conditional evaluation boundary keeps each selector paired with its own lazy branch bodies"
    )]
    pub(super) fn finish_value_branch(
        &mut self,
        owner: ExprId,
        selector_expression: ExprId,
        selector: RuntimeExprSeed,
        continuation: RuntimeFlowValueContinuation,
        mut overrides: RuntimeExpressionOverrides,
    ) -> Result<FlowSequence, RuntimePlanLowerError> {
        // The selector may have suspended. If the other operands evaluate
        // inside the expression, join their value before lowering its consumer.
        // This keeps the rest of the flow out of each arm of a match.
        let mut needs_flow = false;
        for child in self.value_expression_children(owner)? {
            if child != selector_expression
                && !overrides.contains_key(&child)
                && self.contains_flow_value_expression(child)?
            {
                needs_flow = true;
                break;
            }
        }
        if !needs_flow {
            overrides.insert(selector_expression, selector);
            let value = self
                .expr_lowerer()
                .with_overrides(overrides)
                .lower_source(owner)
                .map_err(RuntimePlanLowerError::new)?;
            return Ok(self.schedule_continuation(value, continuation));
        }
        let expression = self
            .module
            .resolve_expr(owner)
            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        let sequence = match expression.kind() {
            HirExprKind::If(branch) => FlowSequence::conditional(
                selector,
                self.schedule_value_with_overrides(
                    branch.then_branch(),
                    continuation.clone(),
                    overrides.clone(),
                ),
                self.schedule_value_with_overrides(branch.else_branch(), continuation, overrides),
            ),
            HirExprKind::IfLet(branch) => {
                let pattern = self
                    .pattern_lowerer()
                    .lower(branch.pattern())
                    .map_err(RuntimePlanLowerError::new)?;
                let guard = branch
                    .guard()
                    .map(|guard| {
                        self.expr_lowerer()
                            .with_overrides(overrides.clone())
                            .lower_guard(guard)
                            .map_err(RuntimePlanLowerError::new)
                    })
                    .transpose()?;
                FlowSequence::branch(
                    self.schedule_value_with_overrides(
                        branch.then_branch(),
                        continuation.clone(),
                        overrides.clone(),
                    ),
                    self.schedule_value_with_overrides(
                        branch.else_branch(),
                        continuation,
                        overrides,
                    ),
                    move |then_ops, else_ops| RuntimeFlowOpSeed::IfLet {
                        pattern,
                        expr: selector,
                        guard,
                        then_ops,
                        else_ops,
                    },
                )
            }
            HirExprKind::Match(branch) => {
                let mut arms = Vec::with_capacity(branch.arms().len());
                for arm in branch.arms() {
                    let pattern = self
                        .pattern_lowerer()
                        .lower(arm.pattern())
                        .map_err(RuntimePlanLowerError::new)?;
                    let guard = arm
                        .guard()
                        .map(|guard| {
                            self.lower_match_guard(guard, branch.scrutinee(), overrides.clone())
                        })
                        .transpose()?;
                    let body = self.schedule_value_with_overrides(
                        arm.value(),
                        continuation.clone(),
                        overrides.clone(),
                    );
                    arms.push((pattern, guard, body));
                }
                FlowSequence::matching(selector, arms)
            }
            HirExprKind::Binary(binary) => {
                let operator = binary.operator().short_circuit().ok_or_else(|| {
                    RuntimePlanLowerError::new(
                        "strict binary operator reached conditional value lowering",
                    )
                })?;
                let skipped = RuntimeFlowTail::ContinueValue {
                    value: RuntimeExprSeed::new(
                        selector.ty(),
                        RuntimeExprSeedKind::Value(RuntimeValue::Bool(operator.skipped())),
                    ),
                    continuation: Box::new(continuation.clone()),
                };
                let evaluated = RuntimeFlowTail::Value {
                    expression: binary.right(),
                    continuation: Box::new(continuation),
                    overrides,
                };
                let (then_tail, else_tail) = operator.branches(evaluated, skipped);
                FlowSequence::conditional(
                    selector,
                    self.schedule_tail(then_tail),
                    self.schedule_tail(else_tail),
                )
            }
            _ => {
                return Err(RuntimePlanLowerError::new(
                    "conditional value continuation has a non-branch owner",
                ));
            }
        };
        Ok(sequence)
    }
}
