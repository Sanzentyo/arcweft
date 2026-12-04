//! Bounded definitional reduction of the accepted, terminating program.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_lang_hir::identity::LocalId;

use super::{
    project::Project,
    rewrite::Rule,
    term::{
        Arena, Constructor, Depth, Exhausted, Expression, Operation, Pattern, Shape, SortId, Term,
        TermId, Work, descend,
    },
};

#[derive(Debug)]
pub(super) enum EvaluationError {
    /// The available facts do not select a branch or supply a substitution.
    Stuck,
    Exhausted,
}

impl From<Exhausted> for EvaluationError {
    fn from(_: Exhausted) -> Self {
        Self::Exhausted
    }
}

pub(super) type Bindings = BTreeMap<LocalId, TermId>;
pub(super) type Facts = BTreeMap<TermId, bool>;

pub(super) struct Evaluation<'a, 'p, 's> {
    pub(super) project: &'a Project<'p, 's>,
    pub(super) arena: &'a mut Arena,
    pub(super) work: &'a mut Work,
    pub(super) rules: &'a [Rule],
    pub(super) facts: &'a Facts,
    pub(super) checking_premises: bool,
}

impl Evaluation<'_, '_, '_> {
    pub(super) fn intern(&mut self, value: Term) -> Result<TermId, EvaluationError> {
        Ok(self.arena.intern(value, self.work)?)
    }

    pub(super) fn instantiate(
        &mut self,
        expression: &Expression,
        locals: &Bindings,
        depth: Depth,
    ) -> Result<TermId, EvaluationError> {
        self.work.spend(1)?;
        let child = descend(depth)?;
        let value = match expression {
            Expression::Local(local) => {
                return locals.get(local).copied().ok_or(EvaluationError::Stuck);
            }
            Expression::Unit => Term::Unit,
            Expression::Bool(value) => Term::Bool(*value),
            Expression::Integer(value, sort) => Term::Integer(*value, *sort),
            Expression::Construct(owner, fields) => {
                let fields = self.instantiate_all(fields, locals, child)?;
                self.check_constructor(*owner, &fields, child)?;
                Term::Construct(*owner, fields)
            }
            Expression::Call(owner, operands) => {
                let operands = self.instantiate_all(operands, locals, child)?;
                let function = self
                    .project
                    .function(*owner)
                    .ok_or(EvaluationError::Stuck)?;
                if operands.len() != function.parameters.len() {
                    return Err(EvaluationError::Stuck);
                }
                for (&argument, &(_, sort)) in operands.iter().zip(&function.parameters) {
                    if !self.has_sort(argument, sort, child)? {
                        return Err(EvaluationError::Stuck);
                    }
                }
                Term::Call(*owner, operands)
            }
            Expression::Apply(op, operands) => {
                Term::Apply(*op, self.instantiate_all(operands, locals, child)?)
            }
            Expression::If(condition, yes, no) => {
                let condition = self.instantiate(condition, locals, child)?;
                let condition = self.normalize(condition, child)?;
                match self.arena.term(condition) {
                    Term::Bool(true) => return self.instantiate(yes, locals, child),
                    Term::Bool(false) => return self.instantiate(no, locals, child),
                    _ => Term::If(
                        condition,
                        self.instantiate(yes, locals, child)?,
                        self.instantiate(no, locals, child)?,
                    ),
                }
            }
            Expression::Match(scrutinee, arms) => {
                let scrutinee = self.instantiate(scrutinee, locals, child)?;
                let scrutinee = self.normalize(scrutinee, child)?;
                for (pattern, expression) in arms {
                    let mut bound = BTreeMap::new();
                    match self.match_pattern(pattern, scrutinee, &mut bound, child)? {
                        Some(false) => {}
                        Some(true) => {
                            self.work.spend(locals.len())?;
                            for (&local, &value) in locals {
                                // A function body evaluated recursively can
                                // reuse the same HIR binders in each invocation.
                                bound.entry(local).or_insert(value);
                            }
                            return self.instantiate(expression, &bound, child);
                        }
                        None => break,
                    }
                }
                return Err(EvaluationError::Stuck);
            }
        };
        self.intern(value)
    }

    fn instantiate_all(
        &mut self,
        expressions: &[Expression],
        locals: &Bindings,
        depth: Depth,
    ) -> Result<Box<[TermId]>, EvaluationError> {
        self.work.spend(expressions.len())?;
        expressions
            .iter()
            .map(|expr| self.instantiate(expr, locals, depth))
            .collect()
    }

    fn match_pattern(
        &mut self,
        pattern: &Pattern,
        term: TermId,
        locals: &mut Bindings,
        depth: Depth,
    ) -> Result<Option<bool>, EvaluationError> {
        self.work.spend(1)?;
        let child = descend(depth)?;
        match pattern {
            Pattern::Discard => Ok(Some(true)),
            Pattern::Bind(local) => Ok(Some(locals.insert(*local, term).is_none())),
            Pattern::Construct(expected, fields) => {
                let Term::Construct(actual, values) = self.arena.term(term) else {
                    return Ok(None);
                };
                if *expected != *actual || fields.len() != values.len() {
                    return Ok(Some(false));
                }
                self.work.spend(values.len())?;
                let values = values.clone();
                for (pattern, &value) in fields.iter().zip(&values) {
                    if let result @ (None | Some(false)) =
                        self.match_pattern(pattern, value, locals, child)?
                    {
                        return Ok(result);
                    }
                }
                Ok(Some(true))
            }
        }
    }

    fn check_constructor(
        &mut self,
        constructor: Constructor,
        operands: &[TermId],
        depth: Depth,
    ) -> Result<(), EvaluationError> {
        let fields = match self.project.shape(constructor.sort) {
            Shape::Tuple(fields) if constructor.ordinal == 0 => fields,
            Shape::Variant(cases) => cases
                .get(&constructor.ordinal)
                .ok_or(EvaluationError::Stuck)?,
            _ => return Err(EvaluationError::Stuck),
        };
        if fields.len() != operands.len() {
            return Err(EvaluationError::Stuck);
        }
        for (&operand, &sort) in operands.iter().zip(fields) {
            if !self.has_sort(operand, sort, depth)? {
                return Err(EvaluationError::Stuck);
            }
        }
        Ok(())
    }

    pub(super) fn has_sort(
        &mut self,
        term: TermId,
        expected: SortId,
        depth: Depth,
    ) -> Result<bool, EvaluationError> {
        self.work.spend(1)?;
        let child = descend(depth)?;
        Ok(match self.arena.term(term) {
            Term::Variable(_, sort) | Term::Integer(_, sort) => *sort == expected,
            Term::Unit => self.project.is_unit(expected),
            Term::Construct(constructor, _) => constructor.sort == expected,
            Term::Call(owner, _) => self
                .project
                .function(*owner)
                .is_some_and(|function| function.result == expected),
            Term::If(_, yes, no) => {
                let (yes, no) = (*yes, *no);
                self.has_sort(yes, expected, child)? && self.has_sort(no, expected, child)?
            }
            Term::Apply(Operation::Add | Operation::Subtract | Operation::Multiply, arguments) => {
                let &[left, right] = arguments.as_ref() else {
                    return Ok(false);
                };
                self.has_sort(left, expected, child)? && self.has_sort(right, expected, child)?
            }
            Term::Bool(_) | Term::Apply(_, _) => self.project.is_bool(expected),
        })
    }

    pub(super) fn normalize(
        &mut self,
        id: TermId,
        depth: Depth,
    ) -> Result<TermId, EvaluationError> {
        self.work.spend(1)?;
        let child = descend(depth)?;
        if let Some(&truth) = self.facts.get(&id) {
            return self.intern(Term::Bool(truth));
        }
        if let Some(replacement) = self.rewrite(id, child)? {
            return self.normalize(replacement, child);
        }
        let value = self.arena.copy_term(id, self.work)?;
        let reduced = match value {
            Term::If(condition, yes, no) => {
                let condition = self.normalize(condition, child)?;
                match self.arena.term(condition) {
                    Term::Bool(true) => return self.normalize(yes, child),
                    Term::Bool(false) => return self.normalize(no, child),
                    _ => {
                        let yes = self.normalize(yes, child)?;
                        let no = self.normalize(no, child)?;
                        if yes == no {
                            return Ok(yes);
                        }
                        self.intern(Term::If(condition, yes, no))?
                    }
                }
            }
            Term::Construct(owner, operands) => {
                let operands = self.normalize_all(&operands, child)?;
                self.intern(Term::Construct(owner, operands))?
            }
            Term::Apply(operation, operands) => {
                let operands = self.normalize_all(&operands, child)?;
                if let Some(folded) = self.fold(operation, &operands, child)? {
                    folded
                } else {
                    self.intern(Term::Apply(operation, operands))?
                }
            }
            Term::Call(owner, operands) => {
                let operands = self.normalize_all(&operands, child)?;
                let updated = self.intern(Term::Call(owner, operands.clone()))?;
                if updated != id
                    && let Some(&truth) = self.facts.get(&updated)
                {
                    return self.intern(Term::Bool(truth));
                }
                if updated != id
                    && let Some(replacement) = self.rewrite(updated, child)?
                {
                    return self.normalize(replacement, child);
                }
                let function = self.project.function(owner).ok_or(EvaluationError::Stuck)?;
                let locals = function
                    .parameters
                    .iter()
                    .map(|(local, _)| *local)
                    .zip(operands)
                    .collect();
                match self.instantiate(&function.body, &locals, child) {
                    Ok(expansion) if expansion != updated => {
                        return self.normalize(expansion, child);
                    }
                    Ok(_) | Err(EvaluationError::Stuck) => return Ok(updated),
                    Err(error) => return Err(error),
                }
            }
            Term::Unit | Term::Bool(_) | Term::Integer(..) | Term::Variable(..) => return Ok(id),
        };
        if reduced != id {
            if let Some(&truth) = self.facts.get(&reduced) {
                return self.intern(Term::Bool(truth));
            }
            if let Some(replacement) = self.rewrite(reduced, child)? {
                return self.normalize(replacement, child);
            }
        }
        Ok(reduced)
    }

    fn normalize_all(
        &mut self,
        operands: &[TermId],
        depth: Depth,
    ) -> Result<Box<[TermId]>, EvaluationError> {
        self.work.spend(operands.len())?;
        operands
            .iter()
            .map(|&operand| self.normalize(operand, depth))
            .collect()
    }

    fn fold(
        &mut self,
        operation: Operation,
        operands: &[TermId],
        depth: Depth,
    ) -> Result<Option<TermId>, EvaluationError> {
        use Operation::{And, Equal, LessEqual, Not, Or};
        match (operation, operands) {
            (Not, [operand]) => match self.arena.term(*operand) {
                Term::Bool(value) => self.intern(Term::Bool(!value)).map(Some),
                Term::Apply(Not, arguments) => Ok(arguments.first().copied()),
                _ => Ok(None),
            },
            (And | Or, [left, right]) => {
                let absorbing = operation == Or;
                let left_truth = self.arena.term(*left);
                let right_truth = self.arena.term(*right);
                if left_truth == &Term::Bool(absorbing) || right_truth == &Term::Bool(absorbing) {
                    return self.intern(Term::Bool(absorbing)).map(Some);
                }
                if *left == *right || right_truth == &Term::Bool(!absorbing) {
                    return Ok(Some(*left));
                }
                if left_truth == &Term::Bool(!absorbing) {
                    return Ok(Some(*right));
                }
                Ok(None)
            }
            (Equal, [left, right]) => self.equal(*left, *right, depth),
            (LessEqual, [left, right]) => {
                if left == right || self.ordered(*left, *right)? {
                    return self.intern(Term::Bool(true)).map(Some);
                }
                if let (Term::Integer(left, a), Term::Integer(right, b)) =
                    (self.arena.term(*left), self.arena.term(*right))
                    && a == b
                {
                    return self.intern(Term::Bool(left <= right)).map(Some);
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn equal(
        &mut self,
        left: TermId,
        right: TermId,
        depth: Depth,
    ) -> Result<Option<TermId>, EvaluationError> {
        if left == right {
            return self.intern(Term::Bool(true)).map(Some);
        }
        match (self.arena.term(left), self.arena.term(right)) {
            (Term::Bool(a), Term::Bool(b)) => self.intern(Term::Bool(a == b)).map(Some),
            (Term::Integer(a, sort_a), Term::Integer(b, sort_b)) if sort_a == sort_b => {
                self.intern(Term::Bool(a == b)).map(Some)
            }
            (Term::Construct(a, lhs), Term::Construct(b, rhs)) if a.sort == b.sort => {
                if a != b {
                    return self.intern(Term::Bool(false)).map(Some);
                }
                if lhs.len() != rhs.len() {
                    return Err(EvaluationError::Stuck);
                }
                self.work.spend(lhs.len())?;
                let pairs = lhs
                    .iter()
                    .copied()
                    .zip(rhs.iter().copied())
                    .collect::<Vec<_>>();
                let mut result = self.intern(Term::Bool(true))?;
                for (left, right) in pairs {
                    let same =
                        self.intern(Term::Apply(Operation::Equal, Box::new([left, right])))?;
                    result = self.intern(Term::Apply(Operation::And, Box::new([result, same])))?;
                }
                self.normalize(result, depth).map(Some)
            }
            _ => Ok(None),
        }
    }

    fn ordered(&mut self, left: TermId, right: TermId) -> Result<bool, EvaluationError> {
        // Exact integer order is transitive and total. A false `a <= b`
        // supplies the weaker edge `b <= a`, which is sufficient here.
        let mut seen = BTreeSet::from([left]);
        let mut pending = vec![left];
        while let Some(current) = pending.pop() {
            self.work.spend(self.facts.len().saturating_add(1))?;
            for (&id, &truth) in self.facts {
                let Term::Apply(Operation::LessEqual, args) = self.arena.term(id) else {
                    continue;
                };
                let &[a, b] = args.as_ref() else {
                    continue;
                };
                let (start, end) = if truth { (a, b) } else { (b, a) };
                if start == current && seen.insert(end) {
                    if end == right {
                        return Ok(true);
                    }
                    pending.push(end);
                }
            }
        }
        Ok(false)
    }
}
