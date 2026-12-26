//! Bounded counterexample queries from checked assertions and proof contracts.

use arcweft_lang_sema::final_analysis::CheckedExpressionExecutionPlan;
use std::collections::BTreeMap;

use arcweft_lang_hir::{
    expr::{HirBinaryOp, HirExprKind, HirUnaryOp},
    identity::{ExprId, LocalId},
    leaf::HirLiteral,
    module::HirModule,
};
use arcweft_lang_sema::{
    final_analysis::{CheckedExpressionResolution, FinalSemanticAnalysis},
    types::TypeKind,
};

use crate::smt::{ProofExpr, SmtProblem, SmtSort, SmtSymbol, SmtSymbolId};

mod proof_body;

pub(crate) use proof_body::{ContractCalls, ProofSource, proof_body_counterexample};

// Bound both recursive query traversal and solver input size. An expression
// outside this fragment or budget remains an unresolved proof obligation.
const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 512;

pub(crate) fn counterexample(
    name: &str,
    module: &HirModule,
    semantics: &FinalSemanticAnalysis,
    condition: ExprId,
) -> Option<SmtProblem> {
    let mut projection = ScalarProjection {
        module,
        semantics,
        bindings: BTreeMap::new(),
        symbols: Vec::new(),
        proof: None,
        domains: Vec::new(),
        remaining: MAX_NODES,
    };
    let claim = projection.expression(condition, MAX_DEPTH)?;
    let symbols = projection.symbols;
    let model = symbols.iter().map(|symbol| symbol.id.clone()).collect();
    Some(SmtProblem::counterexample(name, symbols, [], claim, model))
}

struct ScalarProjection<'a> {
    module: &'a HirModule,
    semantics: &'a FinalSemanticAnalysis,
    bindings: BTreeMap<LocalId, ProjectedBinding>,
    symbols: Vec<SmtSymbol>,
    proof: Option<proof_body::ProofContext<'a>>,
    domains: Vec<ProofExpr>,
    remaining: usize,
}

struct ProjectedBinding {
    expression: ProofExpr,
    nodes: usize,
    depth: usize,
}

impl ProjectedBinding {
    fn new(expression: ProofExpr) -> Self {
        let (nodes, depth) = proof_expression_footprint(&expression);
        Self {
            expression,
            nodes,
            depth,
        }
    }
}

impl ScalarProjection<'_> {
    fn expression(&mut self, owner: ExprId, depth: usize) -> Option<ProofExpr> {
        let child_depth = depth.checked_sub(1)?;
        self.remaining = self.remaining.checked_sub(1)?;
        let checked = self.semantics.expression(owner)?;
        let ty = checked.value_type()?;
        if !checked.effects().is_empty()
            || (ty != &TypeKind::Bool
                && (self.proof.is_none()
                    || (ty != &TypeKind::Unit && integer_bounds(ty).is_none())))
        {
            return None;
        }

        if let Some(integer) = checked
            .execution_plan()
            .and_then(CheckedExpressionExecutionPlan::integer)
        {
            use arcweft_lang_sema::final_analysis::CheckedInteger;
            return Some(match integer {
                CheckedInteger::Signed(value) => ProofExpr::Int(value.as_i128().into()),
                CheckedInteger::Unsigned(value) => ProofExpr::natural(value.as_u128()),
            });
        }
        let expression = self.module.resolve_expr(owner).ok()?;
        match (expression.kind(), checked.resolution()) {
            (HirExprKind::Unit, CheckedExpressionResolution::Structural)
                if ty == &TypeKind::Unit =>
            {
                Some(ProofExpr::bool(true))
            }
            (
                HirExprKind::Literal(HirLiteral::Boolean(authored)),
                CheckedExpressionResolution::Literal(HirLiteral::Boolean(value)),
            ) if authored == value => Some(ProofExpr::bool(*value)),
            (HirExprKind::Path(_), _) => self.local(checked.execution_local_use()?, ty, depth),
            (HirExprKind::Unary(unary), CheckedExpressionResolution::Structural) => {
                let operand = self.expression(unary.operand(), child_depth)?;
                match unary.operator() {
                    HirUnaryOp::Not => Some(ProofExpr::negated(operand)),
                    HirUnaryOp::Old => Some(operand),
                    HirUnaryOp::Negate => self.checked_integer(
                        ty,
                        ProofExpr::Neg {
                            expr: Box::new(operand),
                        },
                    ),
                }
            }
            (HirExprKind::Binary(binary), CheckedExpressionResolution::Structural) => {
                let operation: fn(ProofExpr, ProofExpr) -> ProofExpr = match binary.operator() {
                    HirBinaryOp::And => |lhs, rhs| ProofExpr::conjunction([lhs, rhs]),
                    HirBinaryOp::Or => |lhs, rhs| ProofExpr::disjunction([lhs, rhs]),
                    HirBinaryOp::Implies => ProofExpr::implies,
                    HirBinaryOp::Equal => ProofExpr::equal,
                    HirBinaryOp::NotEqual => {
                        |lhs, rhs| ProofExpr::negated(ProofExpr::equal(lhs, rhs))
                    }
                    HirBinaryOp::GreaterOrEqual => ProofExpr::greater_equal,
                    HirBinaryOp::LessOrEqual => ProofExpr::less_equal,
                    HirBinaryOp::Greater => ProofExpr::greater_than,
                    HirBinaryOp::Less => ProofExpr::less_than,
                    HirBinaryOp::Add => |lhs, rhs| ProofExpr::add([lhs, rhs]),
                    HirBinaryOp::Subtract => ProofExpr::subtract,
                    HirBinaryOp::Multiply => ProofExpr::multiply,
                    _ => return None,
                };
                let lhs = self.expression(binary.left(), child_depth)?;
                let rhs = match (self.proof.is_some(), binary.operator()) {
                    (true, HirBinaryOp::And | HirBinaryOp::Implies) => {
                        self.guarded_expression(&lhs, binary.right(), child_depth, false)?
                    }
                    (true, HirBinaryOp::Or) => {
                        self.guarded_expression(&lhs, binary.right(), child_depth, true)?
                    }
                    _ => self.expression(binary.right(), child_depth)?,
                };
                if matches!(
                    binary.operator(),
                    HirBinaryOp::Equal
                        | HirBinaryOp::NotEqual
                        | HirBinaryOp::GreaterOrEqual
                        | HirBinaryOp::LessOrEqual
                        | HirBinaryOp::Greater
                        | HirBinaryOp::Less
                ) {
                    return self.checked_comparison(operation, lhs, rhs, child_depth);
                }
                let value = operation(lhs, rhs);
                match binary.operator() {
                    HirBinaryOp::Add | HirBinaryOp::Subtract | HirBinaryOp::Multiply => {
                        self.checked_integer(ty, value)
                    }
                    _ => Some(value),
                }
            }
            (HirExprKind::If(branch), CheckedExpressionResolution::Structural)
                if self.proof.is_some() =>
            {
                let condition = self.expression(branch.condition(), child_depth)?;
                let consequent =
                    self.guarded_expression(&condition, branch.then_branch(), child_depth, false)?;
                let alternate =
                    self.guarded_expression(&condition, branch.else_branch(), child_depth, true)?;
                Some(ProofExpr::if_then_else(condition, consequent, alternate))
            }
            (HirExprKind::Block(block), CheckedExpressionResolution::Structural)
                if self.proof.is_some() =>
            {
                self.block(block.statements(), block.tail(), child_depth)
            }
            (HirExprKind::Call(_), _) if self.proof.is_some() => self.call(owner, child_depth),
            _ => None,
        }
    }

    /// Keep branch guards outside arithmetic atoms. Copying the opposite
    /// operand is charged to the same budget as lexical substitution.
    fn checked_comparison(
        &mut self,
        compare: fn(ProofExpr, ProofExpr) -> ProofExpr,
        lhs: ProofExpr,
        rhs: ProofExpr,
        depth: usize,
    ) -> Option<ProofExpr> {
        match (lhs, rhs) {
            (
                ProofExpr::Ite {
                    condition,
                    then_expr,
                    else_expr,
                },
                rhs,
            ) => {
                let next = depth.checked_sub(1)?;
                let other = self.copy_proof_expression(&rhs)?;
                Some(ProofExpr::if_then_else(
                    *condition,
                    self.checked_comparison(compare, *then_expr, other, next)?,
                    self.checked_comparison(compare, *else_expr, rhs, next)?,
                ))
            }
            (
                lhs,
                ProofExpr::Ite {
                    condition,
                    then_expr,
                    else_expr,
                },
            ) => {
                let next = depth.checked_sub(1)?;
                let other = self.copy_proof_expression(&lhs)?;
                Some(ProofExpr::if_then_else(
                    *condition,
                    self.checked_comparison(compare, other, *then_expr, next)?,
                    self.checked_comparison(compare, lhs, *else_expr, next)?,
                ))
            }
            (lhs, rhs) => Some(compare(lhs, rhs)),
        }
    }

    fn checked_integer(&mut self, ty: &TypeKind, value: ProofExpr) -> Option<ProofExpr> {
        let (min, max) = integer_bounds(ty)?;
        let lower = ProofExpr::greater_equal(
            self.copy_proof_expression(&value)?,
            ProofExpr::Int(min.into()),
        );
        let upper =
            ProofExpr::less_equal(self.copy_proof_expression(&value)?, ProofExpr::natural(max));
        self.requirements()?.extend([lower, upper]);
        Some(value)
    }

    fn local(&mut self, owner: LocalId, ty: &TypeKind, depth: usize) -> Option<ProofExpr> {
        if self.semantics.local(owner)?.ty() != ty {
            return None;
        }
        if let Some(binding) = self.bindings.get(&owner) {
            if binding.depth > depth {
                return None;
            }
            self.remaining = self
                .remaining
                .checked_sub(binding.nodes.saturating_sub(1))?;
            return Some(binding.expression.clone());
        }
        if self
            .proof
            .as_ref()
            .is_some_and(|proof| !proof.parameters.contains(&owner))
        {
            return None;
        }
        if ty == &TypeKind::Unit && self.proof.is_some() {
            return Some(ProofExpr::bool(true));
        }
        let local = self.module.resolve_local(owner).ok()?;
        let (sort, label) = if ty == &TypeKind::Bool {
            (SmtSort::Bool, "bool")
        } else {
            (SmtSort::Int, "int")
        };
        let symbol = SmtSymbolId::new(format!("{label}_{}", self.symbols.len()));
        let binding = ProofExpr::var(symbol.clone());
        if sort == SmtSort::Int {
            let (min, max) = integer_bounds(ty)?;
            self.domains.push(ProofExpr::greater_equal(
                binding.clone(),
                ProofExpr::Int(min.into()),
            ));
            self.domains.push(ProofExpr::less_equal(
                binding.clone(),
                ProofExpr::natural(max),
            ));
        }
        self.symbols
            .push(SmtSymbol::new(symbol, sort).with_source_label(local.name().as_str()));
        self.bindings
            .insert(owner, ProjectedBinding::new(binding.clone()));
        Some(binding)
    }
}

fn proof_expression_footprint(expression: &ProofExpr) -> (usize, usize) {
    let mut nodes = 1;
    let mut depth = 1;
    let mut include = |child: &ProofExpr| {
        let (child_nodes, child_depth) = proof_expression_footprint(child);
        nodes += child_nodes;
        depth = depth.max(child_depth + 1);
    };
    match expression {
        ProofExpr::Bool(_) | ProofExpr::Int(_) | ProofExpr::Var(_) => {}
        ProofExpr::Not { expr } | ProofExpr::Neg { expr } => include(expr),
        ProofExpr::And { exprs } | ProofExpr::Or { exprs } | ProofExpr::Add { terms: exprs } => {
            exprs.iter().for_each(include);
        }
        ProofExpr::Implies {
            premise: lhs,
            consequence: rhs,
        }
        | ProofExpr::Eq { lhs, rhs }
        | ProofExpr::Le { lhs, rhs }
        | ProofExpr::Lt { lhs, rhs }
        | ProofExpr::Ge { lhs, rhs }
        | ProofExpr::Gt { lhs, rhs }
        | ProofExpr::Sub { lhs, rhs }
        | ProofExpr::Mul { lhs, rhs } => {
            include(lhs);
            include(rhs);
        }
        ProofExpr::Ite {
            condition,
            then_expr,
            else_expr,
        } => {
            include(condition);
            include(then_expr);
            include(else_expr);
        }
    }
    (nodes, depth)
}

fn integer_bounds(ty: &TypeKind) -> Option<(i128, u128)> {
    let (min, max) = match ty {
        TypeKind::I8 => (i128::from(i8::MIN), u128::from(i8::MAX.unsigned_abs())),
        TypeKind::I16 => (i128::from(i16::MIN), u128::from(i16::MAX.unsigned_abs())),
        TypeKind::I32 => (i128::from(i32::MIN), u128::from(i32::MAX.unsigned_abs())),
        TypeKind::I64 => (i128::from(i64::MIN), u128::from(i64::MAX.unsigned_abs())),
        TypeKind::I128 => (i128::MIN, i128::MAX.unsigned_abs()),
        TypeKind::U8 => (0, u128::from(u8::MAX)),
        TypeKind::U16 => (0, u128::from(u16::MAX)),
        TypeKind::U32 => (0, u128::from(u32::MAX)),
        TypeKind::U64 => (0, u128::from(u64::MAX)),
        TypeKind::U128 => (0, u128::MAX),
        _ => return None,
    };
    Some((min, max))
}
