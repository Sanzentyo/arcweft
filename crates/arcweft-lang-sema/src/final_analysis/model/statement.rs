//! Final checked statement payloads and their read-only semantic projections.

use arcweft_id::{AcceptedUnsafeAuditSemanticId, LocaleTag, UnsafeAuditId};
use arcweft_interaction_model::input::InputActionId;
use arcweft_lang_hir::symbol::{CallableDeclarationDigest, ImplMethodDeclarationId};
use arcweft_lang_syntax::ast::line_plan::DeferOutcome;

use crate::{
    effects::EffectSet,
    semantic_coordinate::{CheckedControlTransferTarget, StableCheckedDialogueMarkCoordinate},
    types::{CanonicalEffects, IteratorStateKind, TypeEffectDomain, TypeKind},
};

use super::{CheckedEvaluatedEffectReference, CheckedExecutableCapture, CheckedPlace};
use crate::final_analysis::statement_effects::CompletedStatementEffectFold;
use arcweft_lang_hir::{identity::ExprId, project::HirRuntimeIteratorWitnessMethodRole};

/// Built-in iteration families whose runtime behavior is language-owned.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedIteratorFamily {
    Range,
    Seq,
    Stream,
    Vec,
    Array,
    Slice,
}

impl CheckedIteratorFamily {
    pub(crate) fn source_item<D: TypeEffectDomain>(
        source: &TypeKind<D>,
    ) -> Option<(Self, &TypeKind<D>)> {
        let (family, item) = match source {
            TypeKind::Range(item) => (Self::Range, item),
            TypeKind::Seq(item) => (Self::Seq, item),
            TypeKind::Stream { item, .. } => (Self::Stream, item),
            TypeKind::Vec(item) => (Self::Vec, item),
            TypeKind::Array { item, .. } => (Self::Array, item),
            TypeKind::Slice(item) => (Self::Slice, item),
            _ => return None,
        };
        Some((family, item))
    }

    const fn state_kind(self) -> IteratorStateKind {
        match self {
            Self::Range => IteratorStateKind::Range,
            Self::Seq => IteratorStateKind::Seq,
            Self::Stream => IteratorStateKind::Stream,
            Self::Vec => IteratorStateKind::Vec,
            Self::Array => IteratorStateKind::Array,
            Self::Slice => IteratorStateKind::Slice,
        }
    }
}

/// Generation-bound identity of the selected trait authority.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedTraitIdentity {
    Project(arcweft_lang_hir::identity::ItemId),
    StandardIterator,
    StandardIntoIterator,
}

/// Generation-bound trait conformance used by iteration lowering.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckedTraitConformance {
    implementation: arcweft_lang_hir::identity::ItemId,
    trait_identity: CheckedTraitIdentity,
    method: u16,
    declaration: Box<ImplMethodDeclarationId>,
}

impl CheckedTraitConformance {
    pub(crate) fn new(
        implementation: arcweft_lang_hir::identity::ItemId,
        trait_identity: CheckedTraitIdentity,
        method: u16,
        declaration: ImplMethodDeclarationId,
    ) -> Self {
        Self {
            implementation,
            trait_identity,
            method,
            declaration: Box::new(declaration),
        }
    }

    pub const fn implementation(&self) -> arcweft_lang_hir::identity::ItemId {
        self.implementation
    }

    pub const fn trait_identity(&self) -> &CheckedTraitIdentity {
        &self.trait_identity
    }

    pub const fn method(&self) -> u16 {
        self.method
    }

    pub const fn declaration(&self) -> &ImplMethodDeclarationId {
        &self.declaration
    }
}

/// Checked iteration dispatch for one final-HIR `for` statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckedIteration<D: TypeEffectDomain = CanonicalEffects> {
    Builtin {
        family: CheckedIteratorFamily,
        item: TypeKind<D>,
    },
    Witness {
        source: TypeKind<D>,
        item: TypeKind<D>,
        into_iter: TypeKind<D>,
        into_iterator: CheckedTraitConformance,
        iterator: CheckedTraitConformance,
    },
    IteratorWitness {
        source: TypeKind<D>,
        item: TypeKind<D>,
        iterator: CheckedTraitConformance,
    },
}

impl CheckedIteration {
    /// Iterates the exact checked method rows required by this witness.
    pub fn witness_methods(
        &self,
    ) -> impl Iterator<
        Item = (
            HirRuntimeIteratorWitnessMethodRole,
            &CheckedTraitConformance,
            &TypeKind,
        ),
    > + '_ {
        let rows = match self {
            Self::Builtin { .. } => [None, None],
            Self::Witness {
                source,
                into_iter,
                into_iterator,
                iterator,
                ..
            } => [
                Some((
                    HirRuntimeIteratorWitnessMethodRole::IntoIterator,
                    into_iterator,
                    source,
                )),
                Some((
                    HirRuntimeIteratorWitnessMethodRole::IteratorNext,
                    iterator,
                    into_iter,
                )),
            ],
            Self::IteratorWitness {
                source, iterator, ..
            } => [
                Some((
                    HirRuntimeIteratorWitnessMethodRole::IteratorNext,
                    iterator,
                    source,
                )),
                None,
            ],
        };
        rows.into_iter().flatten()
    }
}

impl<D: TypeEffectDomain> CheckedIteration<D> {
    pub(crate) const fn item_type(&self) -> &TypeKind<D> {
        match self {
            Self::Builtin { item, .. }
            | Self::Witness { item, .. }
            | Self::IteratorWitness { item, .. } => item,
        }
    }

    pub(crate) fn iterator_type(&self) -> TypeKind<D> {
        match self {
            Self::Builtin { family, item } => TypeKind::IteratorState {
                family: family.state_kind(),
                item: Box::new(item.clone()),
            },
            Self::Witness { into_iter, .. } => into_iter.clone(),
            Self::IteratorWitness { source, .. } => source.clone(),
        }
    }

    pub(crate) fn matches_source(&self, source: &TypeKind<D>) -> bool {
        match self {
            Self::Builtin { family, item } => {
                CheckedIteratorFamily::source_item(source) == Some((*family, item))
            }
            Self::Witness {
                source: expected, ..
            }
            | Self::IteratorWitness {
                source: expected, ..
            } => source == expected,
        }
    }

    pub(crate) fn try_map_types<T: TypeEffectDomain, E>(
        self,
        mut map: impl FnMut(TypeKind<D>) -> Result<TypeKind<T>, E>,
    ) -> Result<CheckedIteration<T>, E> {
        Ok(match self {
            Self::Builtin { family, item } => CheckedIteration::Builtin {
                family,
                item: map(item)?,
            },
            Self::Witness {
                source,
                item,
                into_iter,
                into_iterator,
                iterator,
            } => CheckedIteration::Witness {
                source: map(source)?,
                item: map(item)?,
                into_iter: map(into_iter)?,
                into_iterator,
                iterator,
            },
            Self::IteratorWitness {
                source,
                item,
                iterator,
            } => CheckedIteration::IteratorWitness {
                source: map(source)?,
                item: map(item)?,
                iterator,
            },
        })
    }

    pub(crate) fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<D>) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Builtin { item, .. } => visitor(item),
            Self::Witness {
                source,
                item,
                into_iter,
                ..
            } => {
                visitor(source)?;
                visitor(item)?;
                visitor(into_iter)
            }
            Self::IteratorWitness { source, item, .. } => {
                visitor(source)?;
                visitor(item)
            }
        }
    }
}

/// Checked assertion disposition before verification and runtime admission.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedAssertionDisposition {
    /// Every condition requires compile-time verifier admission.
    PendingProof,
    /// A claim to discharge in its proof body's lexical contract.
    ProofBodyClaim,
    Runtime(crate::assertion::AssertionRuntimePolicy),
    OmittedDebug,
}

/// Complete semantic assignment fact for one final-HIR statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedAssignment {
    place: CheckedPlace,
    value_type: TypeKind,
}

impl CheckedAssignment {
    pub(crate) const fn new(place: CheckedPlace, value_type: TypeKind) -> Self {
        Self { place, value_type }
    }

    pub const fn place(&self) -> &CheckedPlace {
        &self.place
    }

    pub const fn value_type(&self) -> &TypeKind {
        &self.value_type
    }
}

/// Complete semantic disposition for one suspension statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckedSuspensionStatement {
    /// Exact once-evaluated Duration operand admitted by this statement.
    Wait { target: ExprId },
}

/// Non-child meaning of one accepted trigger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedTrigger {
    kind: CheckedTriggerKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum CheckedTriggerKind {
    Input,
    InputAction(InputActionId),
    Event,
    Signal,
    Timeout,
    Mark(StableCheckedDialogueMarkCoordinate),
    Select,
    Task,
    Scope,
    Expression,
}

/// Borrowed read-only projection of an accepted trigger fact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckedTriggerView<'a> {
    Input,
    InputAction(&'a InputActionId),
    Event,
    Signal,
    Timeout,
    Mark(&'a StableCheckedDialogueMarkCoordinate),
    Select,
    Task,
    Scope,
    Expression,
}

impl CheckedTrigger {
    pub(crate) const fn input() -> Self {
        Self {
            kind: CheckedTriggerKind::Input,
        }
    }

    pub(crate) const fn input_action(action: InputActionId) -> Self {
        Self {
            kind: CheckedTriggerKind::InputAction(action),
        }
    }

    pub(crate) const fn event() -> Self {
        Self {
            kind: CheckedTriggerKind::Event,
        }
    }

    pub(crate) const fn signal() -> Self {
        Self {
            kind: CheckedTriggerKind::Signal,
        }
    }

    pub(crate) const fn timeout() -> Self {
        Self {
            kind: CheckedTriggerKind::Timeout,
        }
    }

    pub(crate) const fn mark(coordinate: StableCheckedDialogueMarkCoordinate) -> Self {
        Self {
            kind: CheckedTriggerKind::Mark(coordinate),
        }
    }

    pub(crate) const fn select() -> Self {
        Self {
            kind: CheckedTriggerKind::Select,
        }
    }

    pub(crate) const fn task() -> Self {
        Self {
            kind: CheckedTriggerKind::Task,
        }
    }

    pub(crate) const fn scope() -> Self {
        Self {
            kind: CheckedTriggerKind::Scope,
        }
    }

    pub(crate) const fn expression() -> Self {
        Self {
            kind: CheckedTriggerKind::Expression,
        }
    }

    pub const fn view(&self) -> CheckedTriggerView<'_> {
        match &self.kind {
            CheckedTriggerKind::Input => CheckedTriggerView::Input,
            CheckedTriggerKind::InputAction(action) => CheckedTriggerView::InputAction(action),
            CheckedTriggerKind::Event => CheckedTriggerView::Event,
            CheckedTriggerKind::Signal => CheckedTriggerView::Signal,
            CheckedTriggerKind::Timeout => CheckedTriggerView::Timeout,
            CheckedTriggerKind::Mark(coordinate) => CheckedTriggerView::Mark(coordinate),
            CheckedTriggerKind::Select => CheckedTriggerView::Select,
            CheckedTriggerKind::Task => CheckedTriggerView::Task,
            CheckedTriggerKind::Scope => CheckedTriggerView::Scope,
            CheckedTriggerKind::Expression => CheckedTriggerView::Expression,
        }
    }

    #[allow(
        dead_code,
        reason = "consumed by the version-one statement transcript cut"
    )]
    pub(crate) const fn semantic_tag(&self) -> u8 {
        match &self.kind {
            CheckedTriggerKind::Input => 0,
            CheckedTriggerKind::InputAction(_) => 9,
            CheckedTriggerKind::Event => 1,
            CheckedTriggerKind::Signal => 2,
            CheckedTriggerKind::Timeout => 3,
            CheckedTriggerKind::Mark(_) => 4,
            CheckedTriggerKind::Select => 5,
            CheckedTriggerKind::Task => 6,
            CheckedTriggerKind::Scope => 7,
            CheckedTriggerKind::Expression => 8,
        }
    }
}

/// Source-ordered, non-child meaning of one Select branch head.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedSelectBranchHead {
    Bind,
    Frame,
    Event,
}

impl CheckedSelectBranchHead {
    #[allow(
        dead_code,
        reason = "consumed by the version-one statement transcript cut"
    )]
    pub(crate) const fn semantic_tag(self) -> u8 {
        match self {
            Self::Bind => 0,
            Self::Frame => 1,
            Self::Event => 2,
        }
    }
}

/// Non-child meaning of one accepted Select statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedSelectStatement {
    kind: CheckedSelectStatementKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum CheckedSelectStatementKind {
    Operand,
    Branches(Box<[CheckedSelectBranchHead]>),
}

/// Borrowed read-only projection of one accepted Select statement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckedSelectStatementView<'a> {
    Operand,
    Branches(&'a [CheckedSelectBranchHead]),
}

impl CheckedSelectStatement {
    pub(crate) const fn operand() -> Self {
        Self {
            kind: CheckedSelectStatementKind::Operand,
        }
    }

    pub(crate) const fn branches(branches: Box<[CheckedSelectBranchHead]>) -> Self {
        Self {
            kind: CheckedSelectStatementKind::Branches(branches),
        }
    }

    pub const fn view(&self) -> CheckedSelectStatementView<'_> {
        match &self.kind {
            CheckedSelectStatementKind::Operand => CheckedSelectStatementView::Operand,
            CheckedSelectStatementKind::Branches(branches) => {
                CheckedSelectStatementView::Branches(branches)
            }
        }
    }

    #[allow(
        dead_code,
        reason = "consumed by the version-one statement transcript cut"
    )]
    pub(crate) const fn semantic_tag(&self) -> u8 {
        match &self.kind {
            CheckedSelectStatementKind::Operand => 0,
            CheckedSelectStatementKind::Branches(_) => 1,
        }
    }
}

/// Accepted unsafe-audit identity and documentation disposition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedUnsafeAudit {
    id: UnsafeAuditId,
    reason: Option<ExprId>,
    has_safety_doc: bool,
}

impl CheckedUnsafeAudit {
    pub(crate) const fn new(
        id: UnsafeAuditId,
        reason: Option<ExprId>,
        has_safety_doc: bool,
    ) -> Self {
        Self {
            id,
            reason,
            has_safety_doc,
        }
    }

    pub const fn id(&self) -> &UnsafeAuditId {
        &self.id
    }

    pub const fn has_safety_doc(&self) -> bool {
        self.has_safety_doc
    }

    pub const fn is_complete(&self) -> bool {
        self.reason.is_some() && self.has_safety_doc
    }

    /// The original checked literal retained as this audit's reason.
    pub const fn reason(&self) -> Option<ExprId> {
        self.reason
    }

    pub fn semantic_id(&self) -> AcceptedUnsafeAuditSemanticId {
        self.id.semantic_id()
    }
}

/// Accepted namespace identity of a lexical statement or expression scope.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedScopeIdentity {
    Anonymous,
    Named(arcweft_id::DeclarationName),
}

/// Accepted Flow declaration selected for one Include statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedIncludeFlowTarget {
    origin: crate::semantic_coordinate::CheckedStatementOrigin,
    declaration: CallableDeclarationDigest,
}

impl CheckedIncludeFlowTarget {
    pub(crate) const fn new(
        origin: crate::semantic_coordinate::CheckedStatementOrigin,
        declaration: CallableDeclarationDigest,
    ) -> Self {
        Self {
            origin,
            declaration,
        }
    }

    pub const fn origin(&self) -> &crate::semantic_coordinate::CheckedStatementOrigin {
        &self.origin
    }

    pub const fn statement(&self) -> arcweft_lang_hir::identity::StmtId {
        self.origin.statement()
    }

    pub const fn declaration(&self) -> CallableDeclarationDigest {
        self.declaration
    }
}

/// Checked source defer registration and executable body capture ABI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedDefer {
    owner: arcweft_lang_hir::identity::StmtId,
    outcome: DeferOutcome,
    runtime_owner: arcweft_core::plan::RuntimeDeferOwner,
    body: ExprId,
    definition_identity: crate::final_analysis::CheckedExecutionDefinitionIdentity,
    captures: Box<[CheckedExecutableCapture]>,
}

impl CheckedDefer {
    pub(crate) fn new(
        owner: arcweft_lang_hir::identity::StmtId,
        outcome: DeferOutcome,
        runtime_owner: arcweft_core::plan::RuntimeDeferOwner,
        body: ExprId,
        definition_identity: crate::final_analysis::CheckedExecutionDefinitionIdentity,
        captures: Box<[CheckedExecutableCapture]>,
    ) -> Self {
        Self {
            owner,
            outcome,
            runtime_owner,
            body,
            definition_identity,
            captures,
        }
    }

    pub const fn outcome(&self) -> DeferOutcome {
        self.outcome
    }

    pub const fn runtime_owner(&self) -> arcweft_core::plan::RuntimeDeferOwner {
        self.runtime_owner
    }

    pub const fn owner(&self) -> arcweft_lang_hir::identity::StmtId {
        self.owner
    }

    pub const fn body(&self) -> ExprId {
        self.body
    }

    pub const fn definition_identity(
        &self,
    ) -> crate::final_analysis::CheckedExecutionDefinitionIdentity {
        self.definition_identity
    }

    pub const fn captures(&self) -> &[CheckedExecutableCapture] {
        &self.captures
    }
}

/// Complete non-child semantic payload for one accepted statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckedStatementPayload {
    Structural,
    Assignment(Box<CheckedAssignment>),
    RegistryWrite(Box<super::CheckedRegistryWrite>),
    Assertion(CheckedAssertionDisposition),
    Defer(Box<CheckedDefer>),
    EvaluatedEffect(CheckedEvaluatedEffectReference),
    Iteration(Box<CheckedIteration>),
    ControlTransfer(CheckedControlTransferTarget),
    Trigger(CheckedTrigger),
    UnsafeAudit(CheckedUnsafeAudit),
    Select(CheckedSelectStatement),
    SourceLocale(LocaleTag),
    Scope(CheckedScopeIdentity),
    Include(CheckedIncludeFlowTarget),
    Suspension(Box<CheckedSuspensionStatement>),
    Yield,
}

impl CheckedStatementPayload {
    #[allow(
        dead_code,
        reason = "consumed by the version-one statement transcript cut"
    )]
    pub(crate) const fn semantic_tag(&self) -> u8 {
        match self {
            Self::Structural => 0,
            Self::Assignment(_) => 1,
            Self::Assertion(_) => 2,
            Self::Defer(_) => 3,
            Self::EvaluatedEffect(_) => 4,
            Self::Iteration(_) => 5,
            Self::ControlTransfer(_) => 6,
            Self::Trigger(_) => 7,
            Self::UnsafeAudit(_) => 8,
            Self::Select(_) => 9,
            Self::SourceLocale(_) => 10,
            Self::Scope(_) => 11,
            Self::Include(_) => 12,
            Self::Suspension(_) => 13,
            Self::Yield => 14,
            Self::RegistryWrite(_) => 15,
        }
    }
}

/// Closed checked fact for one live statement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedStatement {
    effects: EffectSet,
    payload: CheckedStatementPayload,
}

impl CheckedStatement {
    /// Consumes the only completed effect fold accepted for this payload.
    pub(crate) fn new(
        payload: CheckedStatementPayload,
        fold: CompletedStatementEffectFold,
    ) -> Option<Self> {
        fold.into_effects(&payload)
            .map(|effects| Self { effects, payload })
    }

    pub const fn effects(&self) -> &EffectSet {
        &self.effects
    }

    pub const fn payload(&self) -> &CheckedStatementPayload {
        &self.payload
    }
}
