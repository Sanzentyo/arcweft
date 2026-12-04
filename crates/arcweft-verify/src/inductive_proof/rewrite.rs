//! Instantiation of already discharged equalities and conditional facts.

use std::collections::{BTreeMap, BTreeSet};

use super::evaluate::{Evaluation, EvaluationError};
use super::term::{Depth, Operation, Term, TermId, descend};

pub(super) struct Rule {
    pub(super) parameters: BTreeSet<TermId>,
    pub(super) premises: Box<[TermId]>,
    pub(super) left: TermId,
    pub(super) right: TermId,
}

impl Evaluation<'_, '_, '_> {
    pub(super) fn rewrite(
        &mut self,
        term: TermId,
        depth: Depth,
    ) -> Result<Option<TermId>, EvaluationError> {
        let child = descend(depth)?;
        for rule in self.rules {
            self.work.spend(1)?;
            if (self.checking_premises && !rule.premises.is_empty())
                || self.arena.term(term) == &Term::Bool(true)
            {
                continue;
            }
            let mut variables = BTreeMap::new();
            if !self.bind_rule(rule, rule.left, term, &mut variables, child)? {
                continue;
            }
            // A rule is a universally quantified implication. Every free
            // variable in its premises and result must be instantiated by the
            // matched left side. A sibling rule cannot assume this premise.
            let mut proven = true;
            for &premise in &rule.premises {
                let premise = self.substitute(rule, premise, &variables, child);
                let premise = match premise {
                    Ok(premise) => premise,
                    Err(EvaluationError::Stuck) => {
                        proven = false;
                        break;
                    }
                    Err(error) => return Err(error),
                };
                self.checking_premises = true;
                let result = self.normalize(premise, child);
                self.checking_premises = false;
                if self.arena.term(result?) != &Term::Bool(true) {
                    proven = false;
                    break;
                }
            }
            if proven {
                match self.substitute(rule, rule.right, &variables, child) {
                    Ok(result) if result != term => return Ok(Some(result)),
                    Ok(_) | Err(EvaluationError::Stuck) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(None)
    }

    fn bind_rule(
        &mut self,
        rule: &Rule,
        pattern: TermId,
        value: TermId,
        variables: &mut BTreeMap<TermId, TermId>,
        depth: Depth,
    ) -> Result<bool, EvaluationError> {
        use Term::{Apply, Call, Construct, If};

        self.work.spend(1)?;
        let child = descend(depth)?;
        if rule.parameters.contains(&pattern) {
            let Term::Variable(_, sort) = self.arena.term(pattern) else {
                return Ok(false);
            };
            if !self.has_sort(value, *sort, child)? {
                return Ok(false);
            }
            return Ok(*variables.entry(pattern).or_insert(value) == value);
        }
        let lhs_if;
        let rhs_if;
        let (lhs, rhs) = match (self.arena.term(pattern), self.arena.term(value)) {
            (Construct(left, a), Construct(right, b)) if left == right => (a.as_ref(), b.as_ref()),
            (Call(left, a), Call(right, b)) if left == right => (a.as_ref(), b.as_ref()),
            (Apply(left, a), Apply(right, b)) if left == right => (a.as_ref(), b.as_ref()),
            (If(left_guard, left_yes, left_no), If(right_guard, right_yes, right_no)) => {
                lhs_if = [*left_guard, *left_yes, *left_no];
                rhs_if = [*right_guard, *right_yes, *right_no];
                (&lhs_if[..], &rhs_if[..])
            }
            _ => return Ok(pattern == value),
        };
        if lhs.len() != rhs.len() {
            return Ok(false);
        }
        self.work.spend(lhs.len())?;
        let pairs = lhs
            .iter()
            .copied()
            .zip(rhs.iter().copied())
            .collect::<Vec<_>>();
        for (pattern, value) in pairs {
            if !self.bind_rule(rule, pattern, value, variables, child)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn substitute(
        &mut self,
        rule: &Rule,
        value: TermId,
        variables: &BTreeMap<TermId, TermId>,
        depth: Depth,
    ) -> Result<TermId, EvaluationError> {
        self.work.spend(1)?;
        let child = descend(depth)?;
        if rule.parameters.contains(&value) {
            return variables.get(&value).copied().ok_or(EvaluationError::Stuck);
        }
        let term = self.arena.copy_term(value, self.work)?;
        let updated = match term {
            Term::Construct(owner, arguments) => Term::Construct(
                owner,
                self.substitute_all(rule, &arguments, variables, child)?,
            ),
            Term::Call(owner, arguments) => Term::Call(
                owner,
                self.substitute_all(rule, &arguments, variables, child)?,
            ),
            Term::Apply(owner, arguments) => Term::Apply(
                owner,
                self.substitute_all(rule, &arguments, variables, child)?,
            ),
            Term::If(a, b, c) => Term::If(
                self.substitute(rule, a, variables, child)?,
                self.substitute(rule, b, variables, child)?,
                self.substitute(rule, c, variables, child)?,
            ),
            _ => return Ok(value),
        };
        self.intern(updated)
    }

    fn substitute_all(
        &mut self,
        rule: &Rule,
        arguments: &[TermId],
        variables: &BTreeMap<TermId, TermId>,
        depth: Depth,
    ) -> Result<Box<[TermId]>, EvaluationError> {
        self.work.spend(arguments.len())?;
        arguments
            .iter()
            .map(|&argument| self.substitute(rule, argument, variables, depth))
            .collect()
    }
}

pub(super) fn rule_sides(
    conclusion: TermId,
    evaluation: &mut Evaluation<'_, '_, '_>,
) -> Result<(TermId, TermId), EvaluationError> {
    if let Term::Apply(Operation::Equal, arguments) = evaluation.arena.term(conclusion)
        && let &[left, right] = arguments.as_ref()
        && matches!(
            evaluation.arena.term(left),
            Term::Call(..) | Term::Construct(..)
        )
    {
        return Ok((left, right));
    }
    Ok((conclusion, evaluation.intern(Term::Bool(true))?))
}
