//! Scalar and non-scoping expression payload records.

use crate::identity::{ExprId, HirModuleId, LocalId, PatternId};
use crate::leaf::{HirName, HirPath};
use crate::stmt::{HirContextualStmtBody, HirThreadStmtInvariantError};

/// Semantic role of an authored placeholder.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirPlaceholderKind {
    PartialApplication,
    PipeLeft,
}

impl HirPlaceholderKind {
    /// Closed semantic role retained by expression transcripts.
    pub const fn semantic_transcript_tag(self) -> u8 {
        match self {
            Self::PartialApplication => 0,
            Self::PipeLeft => 1,
        }
    }
}

/// Ordered tuple elements.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirTupleExpr {
    elements: Box<[ExprId]>,
}

impl HirTupleExpr {
    pub(crate) fn new(elements: Box<[ExprId]>) -> Self {
        Self { elements }
    }

    pub fn elements(&self) -> &[ExprId] {
        &self.elements
    }
}

/// Ordered general bracket-sequence elements.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirBracketSequenceExpr {
    elements: Box<[ExprId]>,
}

impl HirBracketSequenceExpr {
    pub(crate) fn new(elements: Box<[ExprId]>) -> Self {
        Self { elements }
    }

    pub fn elements(&self) -> &[ExprId] {
        &self.elements
    }
}

/// Repeated array value and length expressions.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirArrayRepeatExpr {
    value: ExprId,
    length: ExprId,
}

impl HirArrayRepeatExpr {
    pub(crate) const fn new(value: ExprId, length: ExprId) -> Self {
        Self { value, length }
    }

    pub const fn value(&self) -> ExprId {
        self.value
    }

    pub const fn length(&self) -> ExprId {
        self.length
    }
}

/// Member selection from an expression target.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirSelectedMember {
    Name(HirName),
    Missing,
}

/// Member selection from an expression target.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirSelectExpr {
    target: ExprId,
    member: HirSelectedMember,
}

impl HirSelectExpr {
    pub(crate) const fn new(target: ExprId, member: HirSelectedMember) -> Self {
        Self { target, member }
    }

    pub const fn target(&self) -> ExprId {
        self.target
    }

    pub const fn member(&self) -> &HirSelectedMember {
        &self.member
    }
}

/// Index operation over one target.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirIndexExpr {
    target: ExprId,
    index: ExprId,
}

impl HirIndexExpr {
    pub(crate) const fn new(target: ExprId, index: ExprId) -> Self {
        Self { target, index }
    }

    pub const fn target(&self) -> ExprId {
        self.target
    }

    pub const fn index(&self) -> ExprId {
        self.index
    }
}

/// Try operand. The only authored form is the prefix `try` expression.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirTryExpr {
    operand: ExprId,
}

impl HirTryExpr {
    pub(crate) const fn new(operand: ExprId) -> Self {
        Self { operand }
    }

    pub const fn operand(&self) -> ExprId {
        self.operand
    }
}

/// Closed semantic family of one Await branch.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirAwaitBranchKind {
    Pending,
    Recovered,
}

impl HirAwaitBranchKind {
    /// A recovered branch has no successful semantic transcript tag.
    pub const fn semantic_transcript_tag(self) -> Option<u8> {
        match self {
            Self::Pending => Some(0),
            Self::Recovered => None,
        }
    }
}

/// One source-ordered Await branch and its branch-local bindings.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirAwaitBranch {
    kind: HirAwaitBranchKind,
    pattern: Option<PatternId>,
    locals: Box<[LocalId]>,
    body: HirContextualStmtBody,
}

impl HirAwaitBranch {
    pub(crate) fn try_new(
        kind: HirAwaitBranchKind,
        pattern: Option<PatternId>,
        locals: Box<[LocalId]>,
        body: HirContextualStmtBody,
    ) -> Result<Self, HirThreadStmtInvariantError> {
        let invalid_shape = match kind {
            HirAwaitBranchKind::Recovered => pattern.is_some() || !locals.is_empty(),
            HirAwaitBranchKind::Pending => pattern.is_none(),
        };
        if invalid_shape {
            return Err(HirThreadStmtInvariantError::InvalidAwaitBranchShape);
        }
        body.validate_module(body.scope().module())?;
        if let Some(pattern) = pattern
            && pattern.module() != body.scope().module()
        {
            return Err(HirThreadStmtInvariantError::ForeignChild {
                expected: body.scope().module(),
                actual: pattern.module(),
            });
        }
        if locals
            .iter()
            .any(|local| local.module() != body.scope().module())
        {
            let actual = locals
                .iter()
                .find(|local| local.module() != body.scope().module())
                .expect("checked local identity")
                .module();
            return Err(HirThreadStmtInvariantError::ForeignChild {
                expected: body.scope().module(),
                actual,
            });
        }
        crate::stmt::reject_duplicate_ids(locals.iter().copied())?;
        Ok(Self {
            kind,
            pattern,
            locals,
            body,
        })
    }

    pub const fn kind(&self) -> HirAwaitBranchKind {
        self.kind
    }

    pub const fn pattern(&self) -> Option<PatternId> {
        self.pattern
    }

    pub fn locals(&self) -> &[LocalId] {
        &self.locals
    }

    pub const fn body(&self) -> &HirContextualStmtBody {
        &self.body
    }

    pub(crate) fn thread_body_for_scope(
        &self,
        scope: crate::identity::ScopeId,
    ) -> Option<&crate::expr::HirThreadBody> {
        self.body.thread_body_for_scope(scope)
    }

    pub(crate) fn validate_module(
        &self,
        expected: HirModuleId,
    ) -> Result<(), HirThreadStmtInvariantError> {
        self.body.validate_module(expected)?;
        if let Some(pattern) = self.pattern
            && pattern.module() != expected
        {
            return Err(HirThreadStmtInvariantError::ForeignChild {
                expected,
                actual: pattern.module(),
            });
        }
        for local in &self.locals {
            if local.module() != expected {
                return Err(HirThreadStmtInvariantError::ForeignChild {
                    expected,
                    actual: local.module(),
                });
            }
        }
        crate::stmt::reject_duplicate_ids(self.locals.iter().copied())
    }
}

/// Await operand and source-ordered Pending observer bodies. Await removes only
/// the temporal `Need` layer; propagation is modeled by an enclosing
/// `HirTryExpr` when the payload itself is a carrier.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirAwaitExpr {
    operand: ExprId,
    branches: Box<[HirAwaitBranch]>,
}

impl HirAwaitExpr {
    pub(crate) fn try_new(
        operand: ExprId,
        branches: Box<[HirAwaitBranch]>,
    ) -> Result<Self, HirThreadStmtInvariantError> {
        validate_await_branches(operand.module(), &branches)?;
        Ok(Self { operand, branches })
    }

    pub const fn operand(&self) -> ExprId {
        self.operand
    }

    pub fn branches(&self) -> &[HirAwaitBranch] {
        &self.branches
    }

    pub(crate) fn thread_body_for_scope(
        &self,
        scope: crate::identity::ScopeId,
    ) -> Option<&crate::expr::HirThreadBody> {
        self.branches
            .iter()
            .find_map(|branch| branch.thread_body_for_scope(scope))
    }
}

pub(crate) fn validate_await_branches(
    expected: HirModuleId,
    branches: &[HirAwaitBranch],
) -> Result<(), HirThreadStmtInvariantError> {
    for branch in branches {
        branch.validate_module(expected)?;
    }
    crate::stmt::reject_duplicate_ids(branches.iter().map(|branch| branch.body.scope()))
}

/// Optional range endpoints and inclusive-end semantics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirRangeExpr {
    start: Option<ExprId>,
    end: Option<ExprId>,
    inclusive: bool,
}

impl HirRangeExpr {
    pub(crate) const fn new(start: Option<ExprId>, end: Option<ExprId>, inclusive: bool) -> Self {
        Self {
            start,
            end,
            inclusive,
        }
    }

    pub const fn start(&self) -> Option<ExprId> {
        self.start
    }

    pub const fn end(&self) -> Option<ExprId> {
        self.end
    }

    pub const fn inclusive(&self) -> bool {
        self.inclusive
    }
}

/// Path-qualified record construction.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirRecordExpr {
    path: HirPath,
    fields: Box<[HirRecordField]>,
}

impl HirRecordExpr {
    pub(crate) const fn new(path: HirPath, fields: Box<[HirRecordField]>) -> Self {
        Self { path, fields }
    }

    pub const fn path(&self) -> &HirPath {
        &self.path
    }

    pub fn fields(&self) -> &[HirRecordField] {
        &self.fields
    }
}

/// Pathless record literal construction.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirRecordLiteralExpr {
    fields: Box<[HirRecordField]>,
}

impl HirRecordLiteralExpr {
    pub(crate) const fn new(fields: Box<[HirRecordField]>) -> Self {
        Self { fields }
    }

    pub fn fields(&self) -> &[HirRecordField] {
        &self.fields
    }
}

/// Binary operation over two expression children.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirBinaryExpr {
    left: ExprId,
    operator: HirBinaryOp,
    right: ExprId,
}

impl HirBinaryExpr {
    pub(crate) const fn new(left: ExprId, operator: HirBinaryOp, right: ExprId) -> Self {
        Self {
            left,
            operator,
            right,
        }
    }

    pub const fn left(&self) -> ExprId {
        self.left
    }

    pub const fn operator(&self) -> HirBinaryOp {
        self.operator
    }

    pub const fn right(&self) -> ExprId {
        self.right
    }
}

/// HIR-owned binary operator vocabulary.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirBinaryOp {
    Implies,
    Or,
    And,
    In,
    Equal,
    NotEqual,
    GreaterOrEqual,
    LessOrEqual,
    Greater,
    Less,
    Merge,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}

/// Lazy Boolean operator. Only the selected branch evaluates its right operand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HirShortCircuit {
    evaluate_when: bool,
    skipped: bool,
}

impl HirShortCircuit {
    /// Result when the right operand is not evaluated.
    pub const fn skipped(self) -> bool {
        self.skipped
    }

    /// Order deferred expressions or continuations as the true and false edges.
    pub fn branches<T>(self, evaluated: T, skipped: T) -> (T, T) {
        if self.evaluate_when {
            (evaluated, skipped)
        } else {
            (skipped, evaluated)
        }
    }
}

impl HirBinaryOp {
    /// Operators whose two operands and result have the same numeric type.
    pub const fn is_arithmetic(self) -> bool {
        matches!(
            self,
            Self::Add | Self::Subtract | Self::Multiply | Self::Divide | Self::Remainder
        )
    }

    /// The control edges for a conditional operator, independent of either operand's effects.
    pub const fn short_circuit(self) -> Option<HirShortCircuit> {
        match self {
            Self::And => Some(HirShortCircuit {
                evaluate_when: true,
                skipped: false,
            }),
            Self::Or => Some(HirShortCircuit {
                evaluate_when: false,
                skipped: true,
            }),
            Self::Implies => Some(HirShortCircuit {
                evaluate_when: true,
                skipped: true,
            }),
            Self::In
            | Self::Equal
            | Self::NotEqual
            | Self::GreaterOrEqual
            | Self::LessOrEqual
            | Self::Greater
            | Self::Less
            | Self::Merge
            | Self::Add
            | Self::Subtract
            | Self::Multiply
            | Self::Divide
            | Self::Remainder => None,
        }
    }

    /// Closed operator identity; operand digests alone do not select an operation.
    pub const fn semantic_transcript_tag(self) -> u8 {
        match self {
            Self::Implies => 0,
            Self::Or => 1,
            Self::And => 2,
            Self::In => 3,
            Self::Equal => 4,
            Self::NotEqual => 5,
            Self::GreaterOrEqual => 6,
            Self::LessOrEqual => 7,
            Self::Greater => 8,
            Self::Less => 9,
            Self::Merge => 10,
            Self::Add => 11,
            Self::Subtract => 12,
            Self::Multiply => 13,
            Self::Divide => 14,
            Self::Remainder => 15,
        }
    }
}

/// Borrow operation over one expression.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirBorrowExpr {
    kind: HirBorrowKind,
    operand: ExprId,
}

impl HirBorrowExpr {
    pub(crate) const fn new(kind: HirBorrowKind, operand: ExprId) -> Self {
        Self { kind, operand }
    }

    pub const fn kind(&self) -> HirBorrowKind {
        self.kind
    }

    pub const fn operand(&self) -> ExprId {
        self.operand
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirBorrowKind {
    Shared,
    Mutable,
}

impl HirBorrowKind {
    /// Closed borrow mode retained independently of its checked result type.
    pub const fn semantic_transcript_tag(self) -> u8 {
        match self {
            Self::Shared => 0,
            Self::Mutable => 1,
        }
    }
}

/// Dereference operation over one expression.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirDereferenceExpr {
    operand: ExprId,
}

impl HirDereferenceExpr {
    pub(crate) const fn new(operand: ExprId) -> Self {
        Self { operand }
    }

    pub const fn operand(&self) -> ExprId {
        self.operand
    }
}

/// Unary operation over one expression.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirUnaryExpr {
    operator: HirUnaryOp,
    operand: ExprId,
}

impl HirUnaryExpr {
    pub(crate) const fn new(operator: HirUnaryOp, operand: ExprId) -> Self {
        Self { operator, operand }
    }

    pub const fn operator(&self) -> HirUnaryOp {
        self.operator
    }

    pub const fn operand(&self) -> ExprId {
        self.operand
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirUnaryOp {
    Not,
    Negate,
    /// The entry value observed by a postcondition.
    Old,
}

impl From<arcweft_lang_syntax::expressions::SyntaxUnaryOperator> for HirUnaryOp {
    fn from(operator: arcweft_lang_syntax::expressions::SyntaxUnaryOperator) -> Self {
        use arcweft_lang_syntax::expressions::SyntaxUnaryOperator as Syntax;
        match operator {
            Syntax::Not => Self::Not,
            Syntax::Negate => Self::Negate,
            Syntax::Old => Self::Old,
        }
    }
}

impl HirUnaryOp {
    /// Closed unary operation selected by this HIR node.
    pub const fn semantic_transcript_tag(self) -> u8 {
        match self {
            Self::Not => 0,
            Self::Negate => 1,
            Self::Old => 2,
        }
    }
}

/// One explicit, shorthand, or typed-invalid record field.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRecordField {
    Explicit {
        name: HirName,
        value: ExprId,
    },
    Shorthand {
        name: HirName,
        local: LocalId,
    },
    /// A well-formed field name with no visible lexical binding. Sema rejects
    /// the input; lowering must not manufacture a local or an expression.
    UnresolvedShorthand {
        name: HirName,
    },
    Invalid {
        issue: HirRecordFieldIssue,
    },
}

impl HirRecordField {
    pub(crate) const fn explicit(name: HirName, value: ExprId) -> Self {
        Self::Explicit { name, value }
    }

    pub(crate) const fn shorthand(name: HirName, local: LocalId) -> Self {
        Self::Shorthand { name, local }
    }

    pub(crate) const fn invalid(issue: HirRecordFieldIssue) -> Self {
        Self::Invalid { issue }
    }

    pub const fn name(&self) -> Option<&HirName> {
        match self {
            Self::Explicit { name, .. }
            | Self::Shorthand { name, .. }
            | Self::UnresolvedShorthand { name } => Some(name),
            Self::Invalid { .. } => None,
        }
    }

    pub const fn value(&self) -> Option<ExprId> {
        match self {
            Self::Explicit { value, .. } => Some(*value),
            Self::Shorthand { .. } | Self::UnresolvedShorthand { .. } | Self::Invalid { .. } => {
                None
            }
        }
    }

    pub const fn local(&self) -> Option<LocalId> {
        match self {
            Self::Shorthand { local, .. } => Some(*local),
            Self::Explicit { .. } | Self::UnresolvedShorthand { .. } | Self::Invalid { .. } => None,
        }
    }

    pub const fn issue(&self) -> Option<HirRecordFieldIssue> {
        match self {
            Self::Invalid { issue } => Some(*issue),
            Self::Explicit { .. } | Self::Shorthand { .. } | Self::UnresolvedShorthand { .. } => {
                None
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRecordFieldIssue {
    MissingName,
    MissingValue,
    DuplicateName,
    ForeignChild,
}
