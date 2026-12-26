//! Bidirectional expectations for binary operands. The HIR keeps source order
//! for evaluation, including for operations which may fail or short-circuit.

use arcweft_lang_hir::project::HirExpressionUseRow;

use super::{
    Analyzer, AnalyzerExpressionContext, AnalyzerExpressionError, CheckedTypeSelection, ExprId,
    FinalSemanticAnalysisError, HirBinaryOp, HirExpr, HirExprKind, HirModule, PreparedEffects,
    PreparedExpressionFact, PreparedResolvedExpression, TypeKind, common_type,
    structural_expression,
};

impl Analyzer<'_, '_, '_> {
    pub(super) fn check_binary_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expected: Option<&TypeKind<PreparedEffects>>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        let HirExprKind::Binary(binary) = expression.kind() else {
            return Ok(None);
        };
        let op = binary.operator();
        let boolean = op.short_circuit().map(|_| TypeKind::Bool);
        let hint = boolean.as_ref().or_else(|| {
            expected.filter(|ty| op.is_arithmetic() && (ty.is_integer() || ty.is_float()))
        });
        // A comparison's bool result says nothing about its operand width.
        // Obtain a type from the right only when the entire left subtree can
        // take a numeric context. Neither operand is checked twice.
        let homogeneous = !matches!(op, HirBinaryOp::In | HirBinaryOp::Merge);
        let mut first = binary.left();
        let mut second = binary.right();
        if homogeneous && hint.is_none() {
            let uses = self
                .topology
                .module(owner.module())
                .filter(|topology| topology.snapshot() == module.snapshot_id())
                .ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                })?
                .expression_uses();
            let unsuffixed = |id| {
                uses.row(id)
                    .map(HirExpressionUseRow::is_unsuffixed_numeric)
                    .ok_or_else(|| {
                        AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                    })
            };
            if unsuffixed(first)? && !unsuffixed(second)? {
                std::mem::swap(&mut first, &mut second);
            }
        }
        let first_fact = self.evaluate_expression(context, first, hint)?;
        let first_type = operand_type(first, &first_fact)?;
        let other_hint = boolean.as_ref().unwrap_or(first_type);
        let second_fact = self.evaluate_expression(context, second, Some(other_hint))?;
        let second_type = operand_type(second, &second_fact)?;
        if let Some(required) = &boolean {
            self.require_source_type(context, first, required, first_type)?;
            self.require_source_type(context, second, required, second_type)?;
        } else if homogeneous && !matches!(first_type, TypeKind::Never) && first_type != second_type
        {
            self.require_source_type(context, second, first_type, second_type)?;
        }
        let result = match op {
            HirBinaryOp::Implies
            | HirBinaryOp::Or
            | HirBinaryOp::And
            | HirBinaryOp::In
            | HirBinaryOp::Equal
            | HirBinaryOp::NotEqual
            | HirBinaryOp::GreaterOrEqual
            | HirBinaryOp::LessOrEqual
            | HirBinaryOp::Greater
            | HirBinaryOp::Less => TypeKind::Bool,
            HirBinaryOp::Merge
            | HirBinaryOp::Add
            | HirBinaryOp::Subtract
            | HirBinaryOp::Multiply
            | HirBinaryOp::Divide
            | HirBinaryOp::Remainder => common_type([first_type, second_type], expected)
                .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?,
        };
        Ok(Some(structural_expression(
            result,
            CheckedTypeSelection::Inferred,
        )))
    }
}

fn operand_type(
    owner: ExprId,
    fact: &PreparedExpressionFact,
) -> Result<&TypeKind<PreparedEffects>, AnalyzerExpressionError> {
    fact.value_type().ok_or_else(|| {
        AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
            owner,
        })
    })
}
