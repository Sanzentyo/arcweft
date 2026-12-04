//! Checks `OxiZ` models against the exact integer semantics of the SMT input.

use std::collections::BTreeMap;

use arcweft_verify::smt::{ProofExpr, SMT_PROOF_WORK_LIMIT, SmtSort, SmtSymbol};
use num_bigint::BigInt;

use super::theory_cases::Predicate;

#[derive(PartialEq)]
enum Value {
    Bool(bool),
    Int(BigInt),
}

struct Model<'a> {
    symbols: BTreeMap<&'a str, SmtSort>,
    values: &'a BTreeMap<String, String>,
    remaining: usize,
}

pub(super) fn satisfies(
    symbols: &[SmtSymbol],
    case: &[Predicate<'_>],
    values: &BTreeMap<String, String>,
) -> bool {
    let mut model = Model {
        symbols: symbols
            .iter()
            .map(|symbol| (symbol.id.as_str(), symbol.sort))
            .collect(),
        values,
        remaining: SMT_PROOF_WORK_LIMIT,
    };
    case.iter()
        .all(|predicate| model.boolean(predicate.expression) == Some(!predicate.negated))
}

impl Model<'_> {
    fn evaluate(&mut self, expression: &ProofExpr) -> Option<Value> {
        self.remaining = self.remaining.checked_sub(1)?;
        Some(match expression {
            ProofExpr::Bool(value) => Value::Bool(*value),
            ProofExpr::Int(value) => Value::Int(value.as_str().parse().ok()?),
            ProofExpr::Var(id) => {
                let name = id.as_str();
                let value = self.values.get(name)?;
                match self.symbols.get(name)? {
                    SmtSort::Bool => Value::Bool(value.parse().ok()?),
                    SmtSort::Int => Value::Int(value.parse().ok()?),
                }
            }
            ProofExpr::Not { expr } => Value::Bool(!self.boolean(expr)?),
            ProofExpr::Neg { expr } => Value::Int(-self.integer(expr)?),
            ProofExpr::And { exprs } => {
                for expr in exprs {
                    if !self.boolean(expr)? {
                        return Some(Value::Bool(false));
                    }
                }
                Value::Bool(true)
            }
            ProofExpr::Or { exprs } => {
                for expr in exprs {
                    if self.boolean(expr)? {
                        return Some(Value::Bool(true));
                    }
                }
                Value::Bool(false)
            }
            ProofExpr::Implies {
                premise,
                consequence,
            } => Value::Bool(!self.boolean(premise)? || self.boolean(consequence)?),
            ProofExpr::Eq { lhs, rhs } => Value::Bool(self.evaluate(lhs)? == self.evaluate(rhs)?),
            ProofExpr::Le { lhs, rhs } => Value::Bool(self.integer(lhs)? <= self.integer(rhs)?),
            ProofExpr::Lt { lhs, rhs } => Value::Bool(self.integer(lhs)? < self.integer(rhs)?),
            ProofExpr::Ge { lhs, rhs } => Value::Bool(self.integer(lhs)? >= self.integer(rhs)?),
            ProofExpr::Gt { lhs, rhs } => Value::Bool(self.integer(lhs)? > self.integer(rhs)?),
            ProofExpr::Add { terms } => {
                Value::Int(terms.iter().try_fold(BigInt::default(), |sum, term| {
                    Some(sum + self.integer(term)?)
                })?)
            }
            ProofExpr::Sub { lhs, rhs } => Value::Int(self.integer(lhs)? - self.integer(rhs)?),
            ProofExpr::Mul { lhs, rhs } => {
                let lhs = self.integer(lhs)?;
                let rhs = self.integer(rhs)?;
                if lhs.bits().saturating_add(rhs.bits()) > SMT_PROOF_WORK_LIMIT as u64 {
                    return None;
                }
                Value::Int(lhs * rhs)
            }
            ProofExpr::Ite {
                condition,
                then_expr,
                else_expr,
            } => {
                let selected = if self.boolean(condition)? {
                    then_expr
                } else {
                    else_expr
                };
                return self.evaluate(selected);
            }
        })
    }

    fn boolean(&mut self, expression: &ProofExpr) -> Option<bool> {
        match self.evaluate(expression)? {
            Value::Bool(value) => Some(value),
            Value::Int(_) => None,
        }
    }

    fn integer(&mut self, expression: &ProofExpr) -> Option<BigInt> {
        match self.evaluate(expression)? {
            Value::Int(value) if value.bits() <= SMT_PROOF_WORK_LIMIT as u64 => Some(value),
            Value::Bool(_) | Value::Int(_) => None,
        }
    }
}
