//! Builds conjunctive theory cases for the OxiZ arithmetic adapter.

use std::collections::BTreeSet;

use arcweft_verify::smt::{ProofExpr, SmtSort, SmtSymbol, SmtSymbolId};

#[derive(Clone, Copy)]
pub(super) struct Predicate<'a> {
    pub(super) expression: &'a ProofExpr,
    pub(super) negated: bool,
}

impl<'a> Predicate<'a> {
    pub(super) const fn new(expression: &'a ProofExpr, negated: bool) -> Self {
        Self {
            expression,
            negated,
        }
    }

    fn alternatives(self, booleans: &BTreeSet<&SmtSymbolId>) -> Option<Vec<Vec<Self>>> {
        let predicate = |expression| Self::new(expression, self.negated);
        match self.expression {
            ProofExpr::Not { expr } => Some(vec![vec![Self::new(expr, !self.negated)]]),
            ProofExpr::And { exprs } if !self.negated => {
                Some(vec![exprs.iter().map(predicate).collect()])
            }
            ProofExpr::Or { exprs } if self.negated => {
                Some(vec![exprs.iter().map(predicate).collect()])
            }
            ProofExpr::And { exprs } | ProofExpr::Or { exprs } => {
                Some(exprs.iter().map(|expr| vec![predicate(expr)]).collect())
            }
            ProofExpr::Implies {
                premise,
                consequence,
            } if self.negated => Some(vec![vec![
                Self::new(premise, false),
                Self::new(consequence, true),
            ]]),
            ProofExpr::Implies {
                premise,
                consequence,
            } => Some(vec![
                vec![Self::new(premise, true)],
                vec![Self::new(consequence, false)],
            ]),
            ProofExpr::Eq { lhs, rhs } if is_boolean(lhs, booleans) => Some(vec![
                vec![Self::new(lhs, false), predicate(rhs)],
                vec![Self::new(lhs, true), Self::new(rhs, !self.negated)],
            ]),
            ProofExpr::Ite {
                condition,
                then_expr,
                else_expr,
            } if is_boolean(then_expr, booleans) => Some(vec![
                vec![Self::new(condition, false), predicate(then_expr)],
                vec![Self::new(condition, true), predicate(else_expr)],
            ]),
            _ => None,
        }
    }
}

fn is_boolean(expression: &ProofExpr, booleans: &BTreeSet<&SmtSymbolId>) -> bool {
    match expression {
        ProofExpr::Var(var) => booleans.contains(var),
        ProofExpr::Ite { then_expr, .. } => is_boolean(then_expr, booleans),
        ProofExpr::Bool(_)
        | ProofExpr::Not { .. }
        | ProofExpr::And { .. }
        | ProofExpr::Or { .. }
        | ProofExpr::Implies { .. }
        | ProofExpr::Eq { .. }
        | ProofExpr::Le { .. }
        | ProofExpr::Lt { .. }
        | ProofExpr::Ge { .. }
        | ProofExpr::Gt { .. } => true,
        ProofExpr::Int(_)
        | ProofExpr::Neg { .. }
        | ProofExpr::Add { .. }
        | ProofExpr::Sub { .. }
        | ProofExpr::Mul { .. } => false,
    }
}

#[derive(Clone)]
struct Case<'a> {
    pending: Vec<Predicate<'a>>,
    atoms: Vec<Predicate<'a>>,
}

pub(super) struct TheoryCases<'a> {
    booleans: BTreeSet<&'a SmtSymbolId>,
    pending: Vec<Case<'a>>,
}

impl<'a> TheoryCases<'a> {
    pub(super) fn new(assertions: &'a [ProofExpr], symbols: &'a [SmtSymbol]) -> Self {
        Self {
            booleans: symbols
                .iter()
                .filter(|symbol| symbol.sort == SmtSort::Bool)
                .map(|symbol| &symbol.id)
                .collect(),
            pending: vec![Case {
                pending: assertions
                    .iter()
                    .rev()
                    .map(|expr| Predicate::new(expr, false))
                    .collect(),
                atoms: Vec::new(),
            }],
        }
    }

    pub(super) fn next(&mut self, remaining: &mut usize) -> Result<Option<Vec<Predicate<'a>>>, ()> {
        'cases: while let Some(mut case) = self.pending.pop() {
            while let Some(predicate) = case.pending.pop() {
                *remaining = remaining.checked_sub(1).ok_or(())?;
                match predicate.alternatives(&self.booleans) {
                    None => case.atoms.push(predicate),
                    Some(alternatives) => {
                        let mut alternatives = alternatives.into_iter();
                        let Some(first) = alternatives.next() else {
                            continue 'cases;
                        };
                        for alternative in alternatives.rev() {
                            let cells = case
                                .pending
                                .len()
                                .checked_add(case.atoms.len())
                                .and_then(|size| size.checked_add(alternative.len()))
                                .ok_or(())?;
                            *remaining = remaining.checked_sub(cells).ok_or(())?;
                            let mut alternative_case = case.clone();
                            alternative_case
                                .pending
                                .extend(alternative.into_iter().rev());
                            self.pending.push(alternative_case);
                        }
                        case.pending.extend(first.into_iter().rev());
                    }
                }
            }
            return Ok(Some(case.atoms));
        }
        Ok(None)
    }
}
