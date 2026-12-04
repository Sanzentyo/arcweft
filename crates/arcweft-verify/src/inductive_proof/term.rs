//! First-order terms over the checked, total fragment of Arcweft.

use std::collections::BTreeMap;

use arcweft_lang_hir::identity::{ItemId, LocalId};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct SortId(pub(super) usize);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Constructor {
    pub(super) sort: SortId,
    pub(super) ordinal: u32,
}

#[derive(PartialEq, Eq)]
pub(super) enum Shape {
    Atom,
    Tuple(Box<[SortId]>),
    Variant(BTreeMap<u32, Box<[SortId]>>),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct TermId(usize);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Variable(pub(super) u32);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Integer {
    Signed(i128),
    Unsigned(u128),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Operation {
    Equal,
    LessEqual,
    And,
    Or,
    Not,
    Add,
    Subtract,
    Multiply,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Term {
    Variable(Variable, SortId),
    Unit,
    Bool(bool),
    Integer(Integer, SortId),
    Construct(Constructor, Box<[TermId]>),
    Call(ItemId, Box<[TermId]>),
    Apply(Operation, Box<[TermId]>),
    If(TermId, TermId, TermId),
}

impl Term {
    fn edges(&self) -> usize {
        match self {
            Self::Construct(_, children) | Self::Call(_, children) | Self::Apply(_, children) => {
                children.len()
            }
            Self::If(..) => 3,
            _ => 0,
        }
    }
}

/// Interning makes equality and copying independent of unfolded term size.
/// Every node or edge constructed by the verifier spends the same work budget.
#[derive(Default)]
pub(super) struct Arena {
    terms: Vec<Term>,
    index: BTreeMap<Term, TermId>,
    next_variable: u32,
}

impl Arena {
    pub(super) fn term(&self, id: TermId) -> &Term {
        &self.terms[id.0]
    }

    pub(super) fn intern(&mut self, term: Term, work: &mut Work) -> Result<TermId, Exhausted> {
        work.spend(term.edges().saturating_add(1))?;
        if let Some(id) = self.index.get(&term) {
            return Ok(*id);
        }
        let id = TermId(self.terms.len());
        self.terms.push(term.clone());
        self.index.insert(term, id);
        Ok(id)
    }

    pub(super) fn copy_term(&self, id: TermId, work: &mut Work) -> Result<Term, Exhausted> {
        let term = self.term(id);
        work.spend(term.edges())?;
        Ok(term.clone())
    }

    pub(super) fn checkpoint(&self) -> ArenaCheckpoint {
        ArenaCheckpoint {
            terms: self.terms.len(),
            next_variable: self.next_variable,
        }
    }

    pub(super) fn discard_since(&mut self, checkpoint: &ArenaCheckpoint) {
        for term in self.terms.drain(checkpoint.terms..) {
            self.index.remove(&term);
        }
        self.next_variable = checkpoint.next_variable;
    }

    pub(super) fn fresh(&mut self, sort: SortId, work: &mut Work) -> Result<TermId, Exhausted> {
        let variable = Variable(self.next_variable);
        self.next_variable = self.next_variable.checked_add(1).ok_or(Exhausted)?;
        self.intern(Term::Variable(variable, sort), work)
    }
}

pub(super) struct ArenaCheckpoint {
    terms: usize,
    next_variable: u32,
}

#[derive(Debug)]
pub(super) struct Exhausted;

pub(super) struct Work(pub(super) usize);

impl Work {
    pub(super) fn spend(&mut self, amount: usize) -> Result<(), Exhausted> {
        let Some(remaining) = self.0.checked_sub(amount) else {
            self.0 = 0;
            return Err(Exhausted);
        };
        self.0 = remaining;
        Ok(())
    }
}

pub(super) type Depth = u16;
pub(super) const MAX_DEPTH: Depth = 96;

pub(super) fn descend(depth: Depth) -> Result<Depth, Exhausted> {
    depth.checked_sub(1).ok_or(Exhausted)
}

/// This representation is produced only from the accepted semantic generation.
/// Pattern binders remain local to an evaluation, outside the term arena.
pub(super) enum Expression {
    Local(LocalId),
    Unit,
    Bool(bool),
    Integer(Integer, SortId),
    Construct(Constructor, Box<[Self]>),
    Call(ItemId, Box<[Self]>),
    Apply(Operation, Box<[Self]>),
    If(Box<Self>, Box<Self>, Box<Self>),
    Match(Box<Self>, Box<[(Pattern, Self)]>),
}

pub(super) enum Pattern {
    Discard,
    Bind(LocalId),
    Construct(Constructor, Box<[Self]>),
}

pub(super) struct Function {
    pub(super) parameters: Box<[(LocalId, SortId)]>,
    pub(super) result: SortId,
    pub(super) body: Expression,
}

pub(super) struct Theorem {
    pub(super) parameters: Box<[(LocalId, SortId)]>,
    pub(super) premises: Box<[Expression]>,
    pub(super) conclusions: Box<[Expression]>,
}
