//! Constructor induction and branch reasoning for checked contracts.

use std::collections::BTreeSet;

use super::{
    Method,
    evaluate::{Bindings, Evaluation, EvaluationError, Facts},
    project::Project,
    rewrite::{Rule, rule_sides},
    term::{
        Arena, Constructor, Depth, MAX_DEPTH, Operation, Shape, SortId, Term, TermId, Theorem,
        Work, descend,
    },
};

const MAX_BRANCH_DEPTH: Depth = 20;

struct Contract {
    premises: Box<[TermId]>,
    conclusions: Box<[TermId]>,
}

pub(super) fn discharge(
    theorem: &Theorem,
    project: &Project<'_, '_>,
    arena: &mut Arena,
    work: &mut Work,
    rules: &mut Vec<Rule>,
) -> Result<Option<Method>, EvaluationError> {
    let mut proof = Proof {
        project,
        arena,
        work,
        rules,
    };
    let universal = proof.parameters(theorem)?;
    let universal_parameters = universal.values().copied().collect();
    let contract = proof.contract(theorem, &universal)?;
    if proof.check(&contract)? {
        proof.register(&contract, &universal_parameters)?;
        return Ok(Some(Method::Reduction));
    }
    for &(target, sort) in &theorem.parameters {
        let Shape::Variant(cases) = proof.project.shape(sort) else {
            continue;
        };
        if cases.is_empty() {
            continue;
        }
        let mut verified = true;
        for (&ordinal, fields) in cases {
            let mut recursive = Vec::new();
            let fields = fields
                .iter()
                .map(|&field| proof.case_field(field, sort, &mut recursive, MAX_DEPTH))
                .collect::<Result<_, _>>()?;
            let case = proof.arena.intern(
                Term::Construct(Constructor { sort, ordinal }, fields),
                proof.work,
            )?;
            let mut branch_bindings = universal.clone();
            branch_bindings.insert(target, case);
            let branch_contract = proof.contract(theorem, &branch_bindings)?;
            let previous_rules = proof.rules.len();
            let result = (|| {
                for field in recursive {
                    // The induction hypothesis is universal in every other
                    // parameter. The selected recursive field stays rigid.
                    let mut inductive = proof.parameters(theorem)?;
                    inductive.insert(target, field);
                    let parameters = inductive
                        .iter()
                        .filter_map(|(local, &term)| (*local != target).then_some(term))
                        .collect();
                    let hypothesis = proof.contract(theorem, &inductive)?;
                    proof.register(&hypothesis, &parameters)?;
                }
                proof.check(&branch_contract)
            })();
            proof.rules.truncate(previous_rules);
            if !result? {
                verified = false;
                break;
            }
        }
        if verified {
            proof.register(&contract, &universal_parameters)?;
            return Ok(Some(Method::Induction));
        }
    }
    Ok(None)
}

struct Proof<'a, 'p, 's> {
    project: &'a Project<'p, 's>,
    arena: &'a mut Arena,
    work: &'a mut Work,
    rules: &'a mut Vec<Rule>,
}

impl<'p, 's> Proof<'_, 'p, 's> {
    fn parameters(&mut self, theorem: &Theorem) -> Result<Bindings, EvaluationError> {
        theorem
            .parameters
            .iter()
            .map(|&(local, sort)| Ok((local, self.arena.fresh(sort, self.work)?)))
            .collect()
    }

    fn evaluation<'a>(&'a mut self, facts: &'a Facts) -> Evaluation<'a, 'p, 's> {
        Evaluation {
            project: self.project,
            arena: self.arena,
            work: self.work,
            rules: self.rules,
            facts,
            checking_premises: false,
        }
    }

    fn contract(
        &mut self,
        theorem: &Theorem,
        locals: &Bindings,
    ) -> Result<Contract, EvaluationError> {
        let facts = Facts::new();
        let mut evaluation = self.evaluation(&facts);
        let premises = theorem
            .premises
            .iter()
            .map(|expr| evaluation.instantiate(expr, locals, MAX_DEPTH))
            .collect::<Result<_, _>>()?;
        let conclusions = theorem
            .conclusions
            .iter()
            .map(|expr| evaluation.instantiate(expr, locals, MAX_DEPTH))
            .collect::<Result<_, _>>()?;
        Ok(Contract {
            premises,
            conclusions,
        })
    }

    fn case_field(
        &mut self,
        sort: SortId,
        target: SortId,
        recursive: &mut Vec<TermId>,
        depth: Depth,
    ) -> Result<TermId, EvaluationError> {
        let child = descend(depth)?;
        if let Shape::Tuple(fields) = self.project.shape(sort) {
            let operands = fields
                .iter()
                .map(|&field| self.case_field(field, target, recursive, child))
                .collect::<Result<_, _>>()?;
            return Ok(self.arena.intern(
                Term::Construct(Constructor { sort, ordinal: 0 }, operands),
                self.work,
            )?);
        }
        let variable = self.arena.fresh(sort, self.work)?;
        if sort == target {
            recursive.push(variable);
        }
        Ok(variable)
    }

    fn register(
        &mut self,
        contract: &Contract,
        parameters: &BTreeSet<TermId>,
    ) -> Result<(), EvaluationError> {
        let facts = Facts::new();
        let mut registered = Vec::new();
        for &conclusion in &contract.conclusions {
            let (left, right) = rule_sides(conclusion, &mut self.evaluation(&facts))?;
            self.work
                .spend(parameters.len().saturating_add(contract.premises.len()))?;
            if left != right
                && !matches!(
                    self.arena.term(left),
                    Term::Variable(..) | Term::Bool(_) | Term::Integer(..) | Term::Unit
                )
            {
                registered.push(Rule {
                    parameters: parameters.clone(),
                    premises: contract.premises.clone(),
                    left,
                    right,
                });
            }
        }
        self.rules.extend(registered);
        Ok(())
    }

    fn check(&mut self, contract: &Contract) -> Result<bool, EvaluationError> {
        self.branch(contract, &Facts::new(), MAX_BRANCH_DEPTH)
    }

    fn branch(
        &mut self,
        contract: &Contract,
        incoming: &Facts,
        depth: Depth,
    ) -> Result<bool, EvaluationError> {
        let child = descend(depth)?;
        self.work.spend(incoming.len().saturating_add(1))?;
        let mut facts = incoming.clone();
        for &premise in &contract.premises {
            let premise = self.evaluation(&facts).normalize(premise, MAX_DEPTH)?;
            if !self.assume(premise, true, &mut facts)? {
                return Ok(true);
            }
        }
        let mut split = None;
        let mut complete = true;
        for &goal in &contract.conclusions {
            let goal = self.evaluation(&facts).normalize(goal, MAX_DEPTH)?;
            if self.arena.term(goal) == &Term::Bool(true) {
                continue;
            }
            complete = false;
            if split.is_none() {
                split = self.find_condition(goal, &facts)?;
            }
        }
        if complete {
            return Ok(true);
        }
        if split.is_none() {
            for &premise in &contract.premises {
                let premise = self.evaluation(incoming).normalize(premise, MAX_DEPTH)?;
                split = self.find_condition(premise, &facts)?;
                if split.is_some() {
                    break;
                }
            }
        }
        let Some(condition) = split else {
            return Ok(false);
        };
        self.work.spend(incoming.len().saturating_add(1))?;
        let mut branch = incoming.clone();
        for truth in [true, false] {
            branch.insert(condition, truth);
            if !self.branch(contract, &branch, child)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn assume(
        &mut self,
        term: TermId,
        truth: bool,
        facts: &mut Facts,
    ) -> Result<bool, EvaluationError> {
        let mut pending = vec![(term, truth)];
        while let Some((term, truth)) = pending.pop() {
            self.work.spend(1)?;
            match self.arena.term(term) {
                Term::Bool(value) if *value != truth => return Ok(false),
                Term::Bool(_) => continue,
                Term::Apply(Operation::Not, arguments) => {
                    if let &[only] = arguments.as_ref() {
                        pending.push((only, !truth));
                    }
                }
                Term::Apply(Operation::And, arguments) if truth => {
                    self.work.spend(arguments.len())?;
                    pending.extend(arguments.iter().map(|&argument| (argument, true)));
                }
                Term::Apply(Operation::Or, arguments) if !truth => {
                    self.work.spend(arguments.len())?;
                    pending.extend(arguments.iter().map(|&argument| (argument, false)));
                }
                _ => {}
            }
            if facts
                .insert(term, truth)
                .is_some_and(|before| before != truth)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn find_condition(
        &mut self,
        term: TermId,
        facts: &Facts,
    ) -> Result<Option<TermId>, EvaluationError> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![term];
        while let Some(term) = pending.pop() {
            self.work.spend(1)?;
            if !seen.insert(term) {
                continue;
            }
            match self.arena.term(term) {
                Term::If(condition, yes, no) => {
                    if !facts.contains_key(condition) {
                        return Ok(Some(*condition));
                    }
                    pending.extend([*yes, *no]);
                }
                Term::Apply(_, operands)
                | Term::Call(_, operands)
                | Term::Construct(_, operands) => {
                    self.work.spend(operands.len())?;
                    pending.extend(operands.iter().rev().copied());
                }
                Term::Unit | Term::Bool(_) | Term::Integer(..) | Term::Variable(..) => {}
            }
        }
        Ok(None)
    }
}
