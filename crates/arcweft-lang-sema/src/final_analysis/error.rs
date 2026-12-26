//! Publication and semantic-analysis failures.

use std::sync::Arc;

use arcweft_interaction_model::dialogue::CharacterDialogueCustomFieldId;
use arcweft_lang_hir::leaf::{HirPath, HirPathRoot, HirPathSegment};
use arcweft_lang_syntax::ast::module_path::CanonicalModulePath;
use arcweft_source::{Diagnostic, DiagnosticLabel, DiagnosticSeverity, SourceSpan};
use thiserror::Error;

use super::analyzer::{CallAnalysisFailure, CallFrameInvariant};
use super::{
    AssertionContext, AssertionMode, CharacterDialogueFieldCoordinate,
    CheckedCaptureAuthorityViolation, CheckedTryOperandAuthorityViolation, EffectSet, ExprId,
    ItemId, LocalId, PatternId, SealedFxEdgePlanError, StmtId, TypeId, TypeKind,
};
use crate::callable::{
    CallConstraintInvariant, CheckedCallSite, CheckedCallableId, CheckedCallableJoinError,
    UnknownCallKind,
};
use crate::entry::CheckedEntryDiagnostic;
use crate::semantic_coordinate::AcceptedSemanticRootCatalogError;

/// One typed call edge participating in a forbidden Predicate/Proof SCC.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RecursiveCallableContractEdge {
    caller: CheckedCallableId,
    callee: CheckedCallableId,
    expression: ExprId,
}

impl RecursiveCallableContractEdge {
    pub(crate) fn new(
        source_callable: CheckedCallableId,
        target_callable: CheckedCallableId,
        expression: ExprId,
    ) -> Self {
        Self {
            caller: source_callable,
            callee: target_callable,
            expression,
        }
    }

    pub const fn caller(&self) -> &CheckedCallableId {
        &self.caller
    }

    pub const fn callee(&self) -> &CheckedCallableId {
        &self.callee
    }

    pub const fn expression(&self) -> ExprId {
        self.expression
    }
}

/// Fact family used for duplicate and completeness diagnostics.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SemanticFactFamily {
    Type,
    Local,
    Capture,
    Expression,
    Pattern,
    Statement,
    Item,
    Call,
}

/// Opaque public carrier for one terminal call-constraint failure.
///
/// The outer expression owner and the exact analyzer failure remain paired in
/// one immutable value.  Its payload is intentionally private: public users
/// can report the failure without manufacturing or reclassifying lower
/// constraint evidence, while the internal analyzer retains the full typed
/// disposition and nested source payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalCallConstraintFailure {
    owner: ExprId,
    failure: Arc<CallAnalysisFailure>,
}

impl FinalCallConstraintFailure {
    pub(crate) fn new(owner: ExprId, failure: CallAnalysisFailure) -> Self {
        Self {
            owner,
            failure: Arc::new(failure),
        }
    }

    pub const fn owner(&self) -> ExprId {
        self.owner
    }

    pub(crate) fn abort(&self) -> Option<&crate::types::constraints::TypeConstraintAbort> {
        match self.failure.as_ref() {
            CallAnalysisFailure::Abort(error) => Some(error),
            CallAnalysisFailure::FatalSource(_) | CallAnalysisFailure::Invariant(_) => None,
        }
    }
}

impl std::fmt::Display for FinalCallConstraintFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "call constraint failure for expression {:?}",
            self.owner
        )
    }
}

/// Exact coordinate at which final callable-graph sealing failed.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum FinalCallSealLocation {
    /// Failure while consuming one exact checked call graph node.
    Site(CheckedCallSite),
    /// Failure in the affine graph-wide detach or completion boundary.
    Graph,
}

impl FinalCallSealLocation {
    pub(super) fn failure(self, failure: CallConstraintInvariant) -> FinalSemanticAnalysisError {
        FinalSemanticAnalysisError::CallSeal(FinalCallSealFailure::new(self, failure))
    }
}

/// Opaque public carrier for a terminal C-seal invariant.
///
/// The location and private typed callable invariant remain paired instead of
/// being reclassified as a checked-catalog lookup failure. Public consumers
/// can report the exact phase and site but cannot manufacture or branch on the
/// internal invariant vocabulary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalCallSealFailure {
    location: FinalCallSealLocation,
    failure: Arc<CallConstraintInvariant>,
}

impl FinalCallSealFailure {
    pub(crate) fn new(location: FinalCallSealLocation, failure: CallConstraintInvariant) -> Self {
        Self {
            location,
            failure: Arc::new(failure),
        }
    }

    pub const fn location(&self) -> FinalCallSealLocation {
        self.location
    }
}

impl std::fmt::Display for FinalCallSealFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "call seal failure at {:?}: {}",
            self.location, self.failure
        )
    }
}

/// Opaque public carrier for a poisoned or otherwise invalid call-frame
/// transaction.  The analyzer retains the exact internal violation while the
/// public error keeps the generation-bound owner and a stable error boundary.
#[derive(Clone, Eq, PartialEq)]
pub struct FinalCallFrameInvariant {
    owner: ExprId,
    violation: CallFrameInvariant,
}

impl FinalCallFrameInvariant {
    pub(crate) fn new(owner: ExprId, violation: CallFrameInvariant) -> Self {
        Self { owner, violation }
    }
}

impl std::fmt::Debug for FinalCallFrameInvariant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FinalCallFrameInvariant")
            .field("owner", &self.owner)
            .finish()
    }
}

impl std::fmt::Display for FinalCallFrameInvariant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "call-frame invariant for expression {:?}",
            self.owner
        )
    }
}

/// Internal affine-token violation at the semantic fact transaction boundary.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum CandidateFactTransactionViolation {
    #[error("candidate fact checkpoint sequence is exhausted")]
    SequenceExhausted,
    #[error("candidate fact checkpoint belongs to another issuer")]
    ForeignCheckpoint,
    #[error("candidate fact checkpoint is stale")]
    StaleCheckpoint,
    #[error("candidate fact checkpoint is not the active LIFO checkpoint")]
    NonLifoCheckpoint,
    #[error("candidate fact checkpoint journal cursor is inconsistent")]
    JournalCursorMismatch,
    #[error("candidate semantic projection belongs to another issuer")]
    ForeignProjection,
    #[error("candidate semantic projection requires one active transaction")]
    ProjectionOutsideTransaction,
    #[error("candidate semantic projection was not retained for publication")]
    ProjectionUnavailable,
    #[error("candidate semantic projections contain overlapping writes to one fact")]
    ProjectionWriteConflict,
    #[error("candidate fact ledger is poisoned after an unrecoverable close")]
    Poisoned,
    #[error("candidate fact ledger could not recover to its oldest active frame")]
    UnrecoverableLedger,
    #[error(
        "implicit capture use {callable:?}/{site:?} resolved to conflicting locals {existing:?} and {proposed:?}"
    )]
    ImplicitCaptureUseConflict {
        callable: ExprId,
        site: super::CheckedLocalUseSite,
        existing: LocalId,
        proposed: LocalId,
    },
    #[error("candidate semantic projection authority is stale or mismatched")]
    ProjectionAuthorityMismatch,
    #[error("physical call attempt is not rooted in the active call-frame issuer")]
    PhysicalCallAttemptRootMismatch,
    #[error("physical call attempt is not the active LIFO attempt")]
    PhysicalCallAttemptOrder,
    #[error("physical candidate evaluation does not belong to the active call attempt")]
    PhysicalCallAttemptMismatch,
    #[error("physical candidate type observation has no admitted evaluation at {owner:?}")]
    PhysicalCandidateEvaluationMissing { owner: ExprId },
    #[error("physical candidate type observations conflict at {owner:?}")]
    PhysicalCandidateTypeObservationConflict { owner: ExprId },
    #[error("prepared call graph transaction violation: {0}")]
    PreparedCallGraph(crate::callable::PreparedCallGraphInvariant),
}

/// The actual algebra failure retained by callable-body closure. Its private
/// source is available through the standard error chain without exposing
/// preparation references as a public semantic capability.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("callable effect closure failed: {source}")]
pub struct CallableEffectClosureError {
    #[source]
    source: crate::effect_row::prepared::PreparedEffectFailure<FinalSemanticAnalysisError>,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("callable value type preparation failed: {source}")]
pub struct CallableValueTypePreparationError {
    #[source]
    source: crate::callable::PreparedCallableValueTypeFailure<FinalSemanticAnalysisError>,
}

impl From<crate::callable::PreparedCallableValueTypeFailure<FinalSemanticAnalysisError>>
    for FinalSemanticAnalysisError
{
    fn from(source: crate::callable::PreparedCallableValueTypeFailure<Self>) -> Self {
        use crate::callable::{
            CallableFunctionTypeProjectionError as ArrowFailure,
            PreparedCallableFunctionTypeFailure as PreparationFailure,
            PreparedCallableValueTypeFailure as ValueFailure,
        };
        match source {
            ValueFailure::Effect(error) => Self::from(error),
            ValueFailure::Projection(ArrowFailure::Projection(PreparationFailure::Projection(
                crate::types::TypeProjectionError::Control(error),
            ))) => error,
            source => {
                Self::CallableValueTypePreparation(Box::new(CallableValueTypePreparationError {
                    source,
                }))
            }
        }
    }
}

impl From<crate::effect_row::prepared::PreparedEffectFailure<FinalSemanticAnalysisError>>
    for FinalSemanticAnalysisError
{
    fn from(error: crate::effect_row::prepared::PreparedEffectFailure<Self>) -> Self {
        use crate::effect_row::prepared::PreparedEffectFailure;
        match error {
            PreparedEffectFailure::Control(error) => error,
            PreparedEffectFailure::Row(error) => Self::EffectRow(error),
            source => Self::CallableEffectClosure(Box::new(CallableEffectClosureError { source })),
        }
    }
}

impl FinalSemanticAnalysisError {
    pub(crate) fn effect_observation_dependency(
        &self,
    ) -> Option<&crate::effect_row::prepared::PreparedEffectSchemeRef> {
        let Self::CallableEffectClosure(error) = self else {
            return None;
        };
        match &error.source {
            crate::effect_row::prepared::PreparedEffectFailure::ObservationNeedsBody(scheme) => {
                Some(scheme)
            }
            _ => None,
        }
    }
}

/// A source type retains its actual producer and the original failure kind.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum SourceTypeRetentionFailure {
    #[error(transparent)]
    GenericUses(#[from] crate::types::TypeGenericUseError),
    #[error(transparent)]
    Owner(#[from] crate::callable::CheckedConstraintSourceOwnerError),
    #[error(transparent)]
    Type(#[from] crate::types::TypeInstantiationError),
    #[error(transparent)]
    Variant(#[from] super::CheckedVariantOwnerError),
}

impl FinalSemanticAnalysisError {
    pub(crate) fn source_prepared_type_retention(
        owner: arcweft_lang_hir::project::HirSemanticPathOwnerId,
        error: crate::types::TypeProjectionError<crate::types::PreparedTypeRetentionFailure<Self>>,
    ) -> Self {
        use crate::types::{PreparedTypeRetentionFailure, TypeProjectionError};
        match error {
            TypeProjectionError::Instantiation(error) => {
                Self::source_type_projection(owner, TypeProjectionError::Instantiation(error))
            }
            TypeProjectionError::Control(PreparedTypeRetentionFailure::Control(error)) => error,
            TypeProjectionError::Control(PreparedTypeRetentionFailure::Effect(error)) => {
                Self::from(
                    crate::effect_row::prepared::PreparedEffectFailure::<Self>::Invariant(error),
                )
            }
        }
    }

    pub(crate) fn source_type_effect_projection(
        owner: arcweft_lang_hir::project::HirSemanticPathOwnerId,
        error: crate::types::TypeProjectionError<
            crate::types::PreparedTypeEffectProjectionFailure<Self>,
        >,
    ) -> Self {
        use crate::types::{PreparedTypeEffectProjectionFailure, TypeProjectionError};
        match error {
            TypeProjectionError::Instantiation(error) => {
                Self::source_type_projection(owner, TypeProjectionError::Instantiation(error))
            }
            TypeProjectionError::Control(PreparedTypeEffectProjectionFailure::Control(error)) => {
                error
            }
            TypeProjectionError::Control(PreparedTypeEffectProjectionFailure::Effects(error)) => {
                Self::from(error.map_control(|error| Self::source_type_projection(owner, error)))
            }
        }
    }

    pub(crate) fn source_type_projection(
        owner: arcweft_lang_hir::project::HirSemanticPathOwnerId,
        error: crate::types::TypeProjectionError<Self>,
    ) -> Self {
        match error {
            crate::types::TypeProjectionError::Control(error) => error,
            crate::types::TypeProjectionError::Instantiation(error) => Self::SourceTypeRetention {
                owner,
                error: SourceTypeRetentionFailure::Type(error),
            },
        }
    }
}

/// A mismatch retains only source descriptions from the selected analysis.
/// Candidate lifetimes and unsealed effect variables never escape as types.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("expected `{expected}`, found `{actual}`")]
pub struct ExpressionTypeMismatch {
    pub(super) expression: ExprId,
    pub(super) expected: String,
    pub(super) actual: String,
    pub(super) at: SourceSpan,
    pub(super) declaration: Option<SourceSpan>,
    pub(super) suffix: Option<SourceSpan>,
}

impl ExpressionTypeMismatch {
    fn diagnostic(&self, code: &'static str) -> Diagnostic {
        let mut diagnostic = Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
            .with_code(code)
            .with_label(DiagnosticLabel::primary(
                self.at.clone(),
                Some(format!("has type `{}`", self.actual)),
            ));
        if let Some(span) = &self.declaration {
            diagnostic = diagnostic.with_label(DiagnosticLabel::secondary(
                span.clone(),
                Some(format!("declared result is `{}`", self.expected)),
            ));
        }
        if let Some(span) = &self.suffix {
            diagnostic = diagnostic.with_suggestion(
                arcweft_source::DiagnosticSuggestion::new(
                    format!(
                        "use the `{}` suffix if this literal is meant to have the expected type",
                        self.expected
                    ),
                    arcweft_source::DiagnosticApplicability::MaybeIncorrect,
                )
                .with_edit(arcweft_source::SourceEdit::new(
                    span.clone(),
                    self.expected.clone(),
                )),
            );
        }
        diagnostic
    }
}

/// A checked source location that contributes to a missing effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectContribution {
    pub effect: crate::effects::EffectId,
    pub span: SourceSpan,
    pub kind: EffectContributionKind,
}

/// The role of a selected expression or binding in effect propagation.
/// Anonymous calls still have a source location.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EffectContributionKind {
    Await,
    DirectCall(Option<String>),
    FunctionValueCall(Option<String>),
    ReturnedFunction(Option<String>),
    CapturedBinding(String),
}

impl EffectContribution {
    fn label(&self) -> String {
        let (role, name) = match &self.kind {
            EffectContributionKind::Await => return format!("await performs `{}`", self.effect),
            EffectContributionKind::DirectCall(name) => ("call", name),
            EffectContributionKind::FunctionValueCall(name) => ("function value call", name),
            EffectContributionKind::ReturnedFunction(name) => {
                ("function value returned by this call", name)
            }
            EffectContributionKind::CapturedBinding(name) => {
                return format!(
                    "binding `{name}` captured by the returned closure contributes `{}`",
                    self.effect
                );
            }
        };
        match name {
            Some(name) => format!("{role} `{name}` contributes `{}`", self.effect),
            None => format!("{role} contributes `{}`", self.effect),
        }
    }
}

/// Failure to publish final semantic facts.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum FinalSemanticAnalysisError {
    #[error("invalid public Character identity: {cause}")]
    InvalidCharacterIdentity {
        source_span: SourceSpan,
        #[source]
        cause: arcweft_character::id::CharacterIdError,
    },
    #[error(transparent)]
    TypeMismatch(Box<ExpressionTypeMismatch>),
    #[error(
        "record invariant must compare a sequence field's length or its remainder by a positive constant with a natural-number literal"
    )]
    InvalidRecordInvariant {
        owner: ExprId,
        source_span: SourceSpan,
    },
    #[error("record construction does not establish the length invariant for field `{field}`")]
    UnprovedRecordInvariant {
        owner: ExprId,
        field: String,
        source_span: SourceSpan,
    },
    #[error("source type at {owner:?} could not be retained: {error}")]
    SourceTypeRetention {
        owner: arcweft_lang_hir::project::HirSemanticPathOwnerId,
        #[source]
        error: SourceTypeRetentionFailure,
    },
    #[error("Flow transfer {owner:?} requires {expected} arguments, but supplies {actual}")]
    FlowTransferArgumentCount {
        owner: ExprId,
        expected: usize,
        actual: usize,
        source_span: SourceSpan,
    },
    #[error("callable reference {owner:?} could not be resolved: {error}")]
    CallableReferenceResolution {
        owner: ExprId,
        #[source]
        error: Box<crate::callable::ResolveCallError>,
    },
    #[error("local state {owner:?} must be declared in a retained View lexical scope")]
    InvalidRetainedState { owner: LocalId },
    #[error("local state {owner:?} must declare at least one retained field")]
    EmptyRetainedState { owner: StmtId },
    #[error(transparent)]
    DeclarationDefaultConstraintFailure(super::FinalDeclarationDefaultConstraintFailure),
    #[error("return {owner:?} has no selected enclosing callable frame")]
    ReturnBoundaryUnavailable { owner: StmtId },
    #[error("yield requires a generator body")]
    YieldOutsideGenerator {
        owner: StmtId,
        container: ItemId,
        source_span: SourceSpan,
    },
    #[error("return {owner:?} has type {actual:?}, but its callable frame returns {expected:?}")]
    ReturnValueTypeMismatch {
        owner: StmtId,
        expected: Box<TypeKind>,
        actual: Box<TypeKind>,
    },
    #[error(transparent)]
    VariantOwner(#[from] super::CheckedVariantOwnerError),
    #[error(transparent)]
    TypeReferenceScope(#[from] crate::types::GenericScopeError),
    #[error("semantic analysis publication was cancelled")]
    Cancelled,
    #[error("semantic analysis work accounting overflowed")]
    AccountingOverflow,
    #[error("callable effect closure exceeded its work limit of {limit}")]
    CallableEffectClosureWorkLimit { limit: u64 },
    #[error(transparent)]
    CallableEffectClosure(Box<CallableEffectClosureError>),
    #[error(transparent)]
    CallableValueTypePreparation(Box<CallableValueTypePreparationError>),
    #[error("project symbol authority does not match the executable HIR generation")]
    SymbolGenerationMismatch,
    #[error("semantic analysis contains duplicate {family:?} fact")]
    DuplicateFact { family: SemanticFactFamily },
    #[error("selected dialogue-line identity seal failed: {0}")]
    DialogueLineSeal(#[from] arcweft_lang_hir::project::DialogueLineProjectError),
    #[error("semantic analysis is missing a {family:?} fact")]
    MissingFact { family: SemanticFactFamily },
    #[error("semantic expression fact {owner:?} is outside the selected expression graph")]
    UnexpectedExpressionFact { owner: ExprId },
    #[error("semantic fact references a foreign or missing HIR owner")]
    InvalidOwner,
    #[error(transparent)]
    ControlTransfer(#[from] arcweft_lang_hir::project::HirControlTransferResolutionError),
    #[error("semantic fact does not match its final-HIR payload family")]
    WrongPayloadFamily,
    #[error(
        "dialogue interpolation expression {expression:?} has unsupported display type {actual:?}"
    )]
    UnsupportedDialogueDisplayType {
        owner: ExprId,
        expression: ExprId,
        actual: Box<TypeKind>,
    },
    #[error(
        "dialogue interpolation expression {expression:?} must be pure and non-suspending; found {effects:?}"
    )]
    ImpureDialogueInterpolation {
        owner: ExprId,
        expression: ExprId,
        effects: EffectSet,
    },
    #[error("standard DisplayText implementation {implementation:?} is invalid: {reason}")]
    InvalidDisplayTextImpl {
        implementation: ItemId,
        reason: super::analyzer::display::DisplayConformanceRejection,
    },
    #[error(transparent)]
    LocalUse(#[from] super::CheckedLocalUseError),
    #[error("DisplayText implementations {first:?} and {second:?} both match {target:?}")]
    DuplicateDisplayTextImpl {
        target: Box<TypeKind>,
        first: ItemId,
        second: ItemId,
    },
    #[error(
        "line-plan init statement {owner:?} starts a child that would escape its pre-reveal scope"
    )]
    InitEscapingChild { owner: StmtId },
    #[error(
        "line-plan application {application:?} has an item after exiting through out {after:?}"
    )]
    LinePlanItemAfterOut { application: ExprId, after: StmtId },
    #[error("sealed Fx edge plan for expression {owner:?} is invalid: {source}")]
    FxEdgePlan {
        owner: ExprId,
        source: SealedFxEdgePlanError,
    },
    #[error("checked terminal capture authority violation: {violation}")]
    CaptureAuthority {
        violation: CheckedCaptureAuthorityViolation,
    },
    #[error("checked Try operand authority violation: {violation}")]
    TryOperandAuthority {
        violation: CheckedTryOperandAuthorityViolation,
    },
    #[error("semantic fact references a recovered HIR payload")]
    RecoveredOwner,
    #[error("semantic type contains a poison carrier and cannot enter an executable report")]
    PoisonedType,
    #[error("semantic fact references an invalid project nominal owner")]
    InvalidNominalOwner,
    #[error(transparent)]
    NominalInstantiation(#[from] super::CheckedProjectNominalInstantiationError),
    #[error("projection-dependent semantic owner reached publication before the C2 seal")]
    UnsealedPreparedC2Owner,
    #[error("runtime nominal projection failed: {0}")]
    NominalSchemaProjection(#[from] super::NominalSchemaProjectionError),
    #[error("semantic fact references an invalid project callable owner")]
    InvalidCallableOwner,
    #[error("call diagnostic source does not belong to the accepted project generation")]
    DiagnosticSourceMismatch,
    #[error("semantic effect row is not closed")]
    OpenEffectRow,
    #[error(transparent)]
    EffectRow(#[from] crate::effect_row::EffectRowError),
    #[error(
        "terminal effect-row projection for checked callable {checked:?} remains pending at group {group:?}"
    )]
    CallableEffectProjectionPending {
        checked: Box<CheckedCallableId>,
        group: crate::callable::CallableGroupIndex,
    },
    #[error("semantic candidate fact transaction violation: {violation}")]
    CandidateFactTransaction {
        violation: Box<CandidateFactTransactionViolation>,
    },
    #[error(
        "assertion statement {owner:?} mode {mode:?} is not admitted in semantic context {context:?}"
    )]
    AssertionModeNotAllowed {
        owner: StmtId,
        mode: AssertionMode,
        context: AssertionContext,
    },
    #[error(
        "assertion statement {owner:?} condition {index} ({condition:?}) must have type Bool, found {actual:?}"
    )]
    AssertionConditionNotBool {
        owner: StmtId,
        condition: ExprId,
        index: usize,
        actual: Box<TypeKind>,
    },
    #[error(
        "assertion statement {owner:?} condition {index} ({condition:?}) must be pure and deterministic, found effects {effects}"
    )]
    AssertionConditionNotPure {
        owner: StmtId,
        condition: ExprId,
        index: usize,
        effects: EffectSet,
    },
    #[error("unsafe lifetime audit requires a nonempty string literal reason")]
    InvalidUnsafeAuditReason {
        owner: StmtId,
        reason: ExprId,
        source_span: SourceSpan,
    },
    #[error("{error}")]
    InvalidLifetimePromotionOperands {
        source_span: SourceSpan,
        #[source]
        error: arcweft_lang_hir::expr::HirLifetimePromotionError,
    },
    #[error("lifetime promotion proof could not be resolved: {error}")]
    LifetimePromotionProofLookup {
        source_span: SourceSpan,
        #[source]
        error: Box<arcweft_lang_hir::symbol::ProjectEntityReferenceLookupError>,
    },
    #[error("lifetime promotion proof must name a registered proof declaration")]
    LifetimePromotionProofFamily { source_span: SourceSpan },
    #[error("outlives requires a proof postcondition and a direct whole proof parameter")]
    LifetimeOutlivesPostcondition { source_span: SourceSpan },
    #[error("promote_unchecked requires an enclosing unsafe lifetime audit")]
    LifetimePromotionAuditRequired { source_span: SourceSpan },
    #[error("lifetime promotion has no reached '{scope} activation", scope = .scope.as_str())]
    LifetimePromotionTargetUnavailable {
        scope: arcweft_id::LifetimeScopeKind,
        source_span: SourceSpan,
    },
    #[error("lifetime promotion requires a value receiver")]
    LifetimePromotionReceiverRequired { source_span: SourceSpan },
    #[error("safe lifetime promotion requires an owned receiver")]
    LifetimePromotionBorrowedReceiver { source_span: SourceSpan },
    #[error("safe lifetime promotion cannot establish the receiver's stored capture ownership")]
    LifetimePromotionUnresolvedReceiver { source_span: SourceSpan },
    #[error("lifetime promotion receiver ownership analysis exceeded its type work limit")]
    LifetimePromotionReceiverLimit { source_span: SourceSpan },
    #[error("call fact is not a clean selected call")]
    UnacceptedCall,
    #[error("call result/effects disagree with the expression fact")]
    CallFactMismatch,
    #[error("semantic analysis belongs to a different HIR generation")]
    GenerationMismatch,
    #[error("semantic catalogs do not belong to the supplied project symbol authority")]
    CatalogGenerationMismatch,
    #[error("checked callable catalog construction or validation failed")]
    CheckedCallableCatalog,
    #[error("project Fx declaration {declaration:?} cannot be sealed: {cause}")]
    FxDefinition {
        declaration: arcweft_lang_hir::symbol::CallableDeclarationKey,
        cause: Box<super::CheckedFxDefinitionSealError>,
    },
    #[error("accepted semantic root catalog construction or validation failed: {0}")]
    AcceptedSemanticRootCatalog(#[source] Box<AcceptedSemanticRootCatalogError>),
    #[error("checked callable join enrichment failed: {0}")]
    CheckedCallableJoin(Box<CheckedCallableJoinError>),
    #[error("failed to construct the accepted nominal-resolution input for {owner:?}")]
    TypeResolutionInput { owner: TypeId },
    /// A nominal failure with the resolver's original, source-backed evidence.
    #[error("type resolution failed ({})", .report.diagnostics().first().map_or("sema.type.unresolved", |row| row.kind().code().as_str()))]
    NominalType {
        owner: TypeId,
        report: Box<crate::nominal::TypeResolutionReport>,
    },
    #[error("nominal type resolution did not produce one complete type for {owner:?}")]
    TypeResolutionFailed { owner: TypeId },
    #[error("Signal observable type {owner:?} must be Watch<T>, Stream<T, E>, or Sample<T>")]
    SignalObservableType {
        owner: TypeId,
        source_span: SourceSpan,
    },
    #[error("nominal-resolution evidence disagrees with final type fact {owner:?}")]
    TypeResolutionReportMismatch { owner: TypeId },
    #[error("failed to construct the lexical generic scope for {owner:?}")]
    GenericScope { owner: TypeId },
    #[error("semantic expression dependency cycle contains {owner:?}")]
    ExpressionCycle { owner: ExprId },
    #[error("predicate/proof recursive callable contract contains call edges {edges:?}")]
    RecursiveCallableContract {
        edges: Box<[RecursiveCallableContractEdge]>,
    },
    #[error("expected a Style {} value", expected.value_kind().source_name())]
    InvalidStyleNumber {
        owner: ExprId,
        expected: crate::types::StyleNumericType,
    },
    #[error("semantic expression {owner:?} has no admissible final type")]
    ExpressionTypeUnavailable { owner: ExprId },
    #[error(
        "contextual type decision for expression {owner:?} changed after closing effects (original acceptance: {originally_accepted})"
    )]
    SourceTypeDecisionChanged {
        owner: ExprId,
        originally_accepted: bool,
    },
    #[error("{source}")]
    MatchCoverage {
        source_span: SourceSpan,
        source: Box<super::CheckedSemanticTranscriptError>,
    },
    #[error("floating-point literal is outside the finite range of `{expected}`")]
    FloatOutOfRange {
        source_span: SourceSpan,
        expected: arcweft_primitives::float::FloatFormat,
    },
    #[error("integer literal is outside the range of `{expected}`")]
    IntegerOutOfRange {
        source_span: SourceSpan,
        expected: String,
    },
    #[error("a pipeline without `^` needs a right-hand value that accepts one argument")]
    InvalidPipeApplication { source_span: SourceSpan },
    #[error("control flow analysis exceeded its work limit")]
    CompletionLimit,
    #[error("this Flow can finish without returning its declared result `{expected}`")]
    FlowFallsThrough {
        expected: String,
        witness: Option<(SourceSpan, &'static str)>,
        end: SourceSpan,
        declaration: SourceSpan,
    },
    #[error("a choice needs at least one selectable option or a fallback")]
    EmptyChoice { source_span: SourceSpan },
    #[error("duplicate option ID `{id}` in this choice")]
    DuplicateChoiceOption {
        id: arcweft_id::PublicId,
        source_span: SourceSpan,
        first: SourceSpan,
    },
    #[error("{cause}")]
    InvalidChoiceMenu {
        source_span: SourceSpan,
        cause: arcweft_lang_hir::expr::HirChoiceMenuError,
    },
    #[error("callable result branches must produce one compatible type")]
    IncompatibleCallableResults {
        owner: ExprId,
        source_span: SourceSpan,
        result_sources: Box<[SourceSpan]>,
    },
    #[error("Thread {owner:?} expected result {expected:?} but a completed result was {actual:?}")]
    ThreadResultTypeMismatch {
        owner: ExprId,
        expected: Box<TypeKind>,
        actual: Box<TypeKind>,
    },
    #[error(
        "lifetime registry write {owner:?} requires a non-optional registry address at {target:?}"
    )]
    RegistryWriteTarget { owner: StmtId, target: ExprId },
    #[error("lifetime registry read {owner:?} has no reached {scope:?} scope")]
    RegistryReadScope {
        owner: ExprId,
        scope: arcweft_id::LifetimeScopeKind,
    },
    #[error("lifetime registry drop at {owner:?} requires one address with matching presence mode")]
    RegistryDropTarget { owner: ExprId },
    #[error("checked expression {owner:?} has no accepted eager execution region")]
    ExpressionExecutionUnavailable { owner: ExprId },
    #[error("expression input {site:?} has no checked local-access authority")]
    ExpressionInputAccessUnavailable { site: super::CheckedLocalUseSite },
    #[error("View parameter default {owner:?} executes external effects")]
    ViewParameterDefaultEffects { owner: ExprId },
    #[error("View parameter default {owner:?} may suspend")]
    ViewParameterDefaultSuspension { owner: ExprId },
    #[error("View parameter default {owner:?} reads non-prior parameter {parameter:?}")]
    ViewParameterDefaultForwardInput {
        owner: ExprId,
        parameter: crate::callable::CallableParameterCoordinate,
    },
    #[error("compact numeric sequence {owner:?} element {ordinal} does not fit {item:?}")]
    CompactNumericElementOutOfRange {
        owner: ExprId,
        ordinal: u32,
        item: Box<TypeKind>,
    },
    #[error("contextual capability expression {owner:?} is used as a runtime value")]
    ContextualCapabilityRequiresDirectReceiver { owner: ExprId },
    #[error("statement {statement:?} operand {owner:?} expects {expected:?}, found {actual:?}")]
    StatementOperandTypeMismatch {
        statement: StmtId,
        owner: ExprId,
        expected: Box<TypeKind>,
        actual: Box<TypeKind>,
    },
    #[error("Action emission {owner:?} requires an original Action payload, found {actual:?}")]
    ActionPayloadRequired {
        owner: ExprId,
        source_span: SourceSpan,
        actual: Box<TypeKind>,
    },
    #[error("postfix-bracket expression {owner:?} has more than one admissible interpretation")]
    AmbiguousPostfixBracket { owner: ExprId },
    #[error("postfix-bracket expression {owner:?} has no admissible interpretation")]
    UnresolvedPostfixBracket { owner: ExprId },
    #[error("dialogue content {owner:?} has invalid typed RichText attributes")]
    InvalidRichTextContent {
        owner: ExprId,
        diagnostics: Box<[crate::checked_rich_text::RichTextDiagnostic]>,
        declaration_diagnostics: Box<[arcweft_source::Diagnostic]>,
    },
    #[error("text-proxy declarations contain invalid authored defaults")]
    InvalidTextProxyDeclarations {
        diagnostics: Box<[crate::checked_text_proxy::TextProxyDeclarationDiagnostic]>,
    },
    #[error("dialogue content {owner:?} has inconsistent final-HIR source-role evidence")]
    RichTextSourceQuery { owner: ExprId },
    #[error("semantic local {owner:?} has no admissible final type")]
    LocalTypeUnavailable { owner: LocalId },
    #[error("semantic pattern {owner:?} has no admissible final type")]
    PatternTypeUnavailable { owner: PatternId },
    #[error("semantic value resolution failed for expression {owner:?}")]
    ValueResolutionFailed { owner: ExprId },
    #[error("unknown symbol `{}`", value_path_label(.path))]
    UnknownValuePath {
        owner: ExprId,
        in_interpolation: bool,
        path: Box<HirPath>,
        path_source: SourceSpan,
    },
    #[error("unknown member `{}` on type {receiver}", .member.as_str())]
    UnknownValueMember {
        owner: ExprId,
        receiver: Box<TypeKind>,
        member: arcweft_lang_hir::leaf::HirName,
        member_source: SourceSpan,
    },
    #[error("shared callable resolution failed for expression {owner:?}")]
    CallResolutionFailed { owner: ExprId },
    #[error("final call facts could not seal for expression {owner:?}: {error}")]
    CallFactsSeal {
        owner: ExprId,
        #[source]
        error: Box<crate::callable::SemanticSignatureError>,
    },
    #[error("typed call constraint failure: {0}")]
    CallConstraintFailure(FinalCallConstraintFailure),
    #[error("typed final call seal failure: {0}")]
    CallSeal(FinalCallSealFailure),
    #[error("typed call-frame invariant: {0}")]
    CallFrameInvariant(FinalCallFrameInvariant),
    #[error("CharacterDialogue patch on expression {owner:?} has an invalid argument shape")]
    InvalidCharacterDialoguePatch { owner: ExprId },
    #[error("CharacterDialogue patch uses unknown field `{name}` in module {scope:?}")]
    UnknownCharacterDialogueField {
        name: String,
        field_span: SourceSpan,
        scope: CanonicalModulePath,
    },
    #[error("CharacterDialogue patch repeats field coordinate {coordinate:?}")]
    DuplicateCharacterDialogueField {
        coordinate: CharacterDialogueFieldCoordinate,
        first_span: SourceSpan,
        duplicate_span: SourceSpan,
    },
    #[error("CharacterDialogue field `{field}` expects {declared:?}, found {actual:?}")]
    CharacterDialogueCustomFieldTypeMismatch {
        field: CharacterDialogueCustomFieldId,
        declared: Box<TypeKind>,
        actual: Box<TypeKind>,
        value_span: SourceSpan,
        declaration_span: SourceSpan,
    },
    #[error("CharacterDialogue field `{field}` is only valid on an immediate content application")]
    CharacterDialogueApplicationOnlyField {
        field: String,
        field_span: SourceSpan,
    },
    #[error("CharacterDialogue patch field on expression {owner:?} has an incompatible type")]
    CharacterDialogueFieldType { owner: ExprId },
    #[error("CharacterDialogue custom field `{field}` is not clearable")]
    CharacterDialogueFieldNotClearable {
        field: CharacterDialogueCustomFieldId,
        field_span: SourceSpan,
        declaration_span: SourceSpan,
    },
    #[error("DialogueLine execution operation cannot escape into a runtime value")]
    DialogueLineEscape { escape_span: SourceSpan },
    #[error("unknown function `{name}`")]
    UnknownCallTarget {
        owner: ExprId,
        kind: UnknownCallKind,
        name: String,
        call_source: SourceSpan,
    },
    #[error(
        "try propagates error type {operand_error:?}, but the enclosing return boundary requires {return_error:?}"
    )]
    PropagationErrorMismatch {
        owner: ExprId,
        operand_error: Box<TypeKind>,
        return_error: Box<TypeKind>,
        operator_source: SourceSpan,
        return_source: SourceSpan,
    },
    #[error("callable `{callable}` performs effects {missing} outside its declared upper bound")]
    EffectUpperBoundExceeded {
        owner: ItemId,
        callable: String,
        missing: EffectSet,
        contract_source: SourceSpan,
        contributions: Box<[EffectContribution]>,
    },
    #[error("{reason}")]
    InvalidConstBlock {
        source_span: SourceSpan,
        reason: super::ConstAdmissionError,
    },
    #[error("{reason}")]
    InvalidContract {
        source_span: SourceSpan,
        reason: &'static str,
    },
    #[error("invalid VirtualPath argument ({reason})")]
    InvalidVirtualPath {
        reason: arcweft_id::VirtualPathError,
        path_source: SourceSpan,
    },
    #[error("selected target cannot provide effects {unavailable} required by call {owner:?}")]
    TargetCapabilityUnavailable {
        owner: ExprId,
        unavailable: EffectSet,
        call_source: SourceSpan,
    },
    #[error(
        "selected target does not provide the checked host contract {contract:?} required by call {owner:?}"
    )]
    TargetHostCallUnavailable {
        owner: ExprId,
        contract: arcweft_manifest_model::HostCallContractDigest,
        call_source: SourceSpan,
    },
    #[error("ordinary function {owner:?} has an invalid execution role")]
    InvalidFunctionExecution { owner: ItemId },
    #[error("ordinary function {owner:?} admits more than one body execution interpretation")]
    AmbiguousFunctionExecution { owner: ItemId },
    #[error("callable body support remains deferred for item {owner:?}")]
    UnsupportedCallableBody { owner: ItemId },
}

/// Terminal result boundary for one complete final-project semantic seal.
/// Entry admission remains distinct from semantic invariant failure so its
/// complete source-backed diagnostic set is never flattened.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum FinalSemanticProjectError {
    #[error(transparent)]
    Semantic(Box<FinalSemanticAnalysisError>),
    #[error("checked Entry seal rejected one or more declarations")]
    Entry(Box<[CheckedEntryDiagnostic]>),
}

impl From<FinalSemanticAnalysisError> for FinalSemanticProjectError {
    fn from(error: FinalSemanticAnalysisError) -> Self {
        Self::Semantic(Box::new(error))
    }
}

impl FinalSemanticProjectError {
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Semantic(error) => error.diagnostic_code(),
            Self::Entry(diagnostics) => match diagnostics.first() {
                Some(diagnostic) => diagnostic.code(),
                None => "sema.entry.invalid_catalog",
            },
        }
    }

    pub fn source_diagnostic(&self) -> Option<Diagnostic> {
        match self {
            Self::Semantic(error) => error.source_diagnostic(),
            Self::Entry(diagnostics) => {
                let diagnostic = diagnostics.first()?;
                let mut projected =
                    Diagnostic::new(DiagnosticSeverity::Error, diagnostic.message().to_owned())
                        .with_code(diagnostic.code())
                        .with_label(DiagnosticLabel::primary(diagnostic.primary().clone(), None));
                for related in diagnostic.related() {
                    projected =
                        projected.with_label(DiagnosticLabel::secondary(related.clone(), None));
                }
                Some(projected)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn into_semantic_fixture_error(self) -> FinalSemanticAnalysisError {
        match self {
            Self::Semantic(error) => *error,
            Self::Entry(diagnostics) => panic!(
                "call-free semantic fixture unexpectedly reached Entry rejection: {diagnostics:?}"
            ),
        }
    }
}

impl From<super::NominalSchemaProjectionError> for FinalSemanticProjectError {
    fn from(error: super::NominalSchemaProjectionError) -> Self {
        FinalSemanticAnalysisError::from(error).into()
    }
}

impl From<AcceptedSemanticRootCatalogError> for FinalSemanticProjectError {
    fn from(error: AcceptedSemanticRootCatalogError) -> Self {
        FinalSemanticAnalysisError::from(error).into()
    }
}

impl From<AcceptedSemanticRootCatalogError> for FinalSemanticAnalysisError {
    fn from(error: AcceptedSemanticRootCatalogError) -> Self {
        Self::AcceptedSemanticRootCatalog(Box::new(error))
    }
}

impl From<CandidateFactTransactionViolation> for FinalSemanticAnalysisError {
    fn from(violation: CandidateFactTransactionViolation) -> Self {
        Self::CandidateFactTransaction {
            violation: Box::new(violation),
        }
    }
}

impl From<CheckedCallableJoinError> for FinalSemanticAnalysisError {
    fn from(error: CheckedCallableJoinError) -> Self {
        Self::CheckedCallableJoin(Box::new(error))
    }
}

impl From<CheckedCaptureAuthorityViolation> for FinalSemanticAnalysisError {
    fn from(violation: CheckedCaptureAuthorityViolation) -> Self {
        Self::CaptureAuthority { violation }
    }
}

impl From<CheckedTryOperandAuthorityViolation> for FinalSemanticAnalysisError {
    fn from(violation: CheckedTryOperandAuthorityViolation) -> Self {
        Self::TryOperandAuthority { violation }
    }
}

impl FinalSemanticAnalysisError {
    /// All source diagnostics for this rejection, in the resolver's order.
    /// Several independent type arguments may be invalid in one annotation.
    pub fn diagnostics_for(
        &self,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    ) -> Vec<Diagnostic> {
        if let Self::NominalType { report, .. } = self {
            let issues = report
                .diagnostics()
                .iter()
                .filter_map(crate::nominal::NominalTypeDiagnostic::to_source_diagnostic)
                .collect::<Vec<_>>();
            if !issues.is_empty() {
                return issues;
            }
        }
        vec![self.diagnostic_for(project).unwrap_or_else(|| {
            Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                .with_code(self.diagnostic_code())
        })]
    }

    /// Projects failures whose typed owners belong to the rejected HIR generation.
    /// Lookup uses the exact module identity, including for non-root files.
    pub fn diagnostic_for(
        &self,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    ) -> Option<Diagnostic> {
        use arcweft_lang_hir::project::{
            HirControlTransferKind, HirControlTransferResolutionError as Transfer,
        };
        use arcweft_lang_hir::source_index::{
            HirExprSourceRole, HirSourceQuery, HirStmtSourceRole,
        };

        if let Some(diagnostic) = self.source_diagnostic() {
            return Some(diagnostic);
        }
        let expression = |owner: ExprId| {
            (
                owner.module(),
                HirSourceQuery::Expr {
                    owner,
                    role: HirExprSourceRole::Whole,
                },
            )
        };
        let statement = |owner: StmtId| {
            (
                owner.module(),
                HirSourceQuery::Stmt {
                    owner,
                    role: HirStmtSourceRole::Whole,
                },
            )
        };
        let local_use = |site: super::CheckedLocalUseSite| match site.owner() {
            arcweft_lang_hir::body_edges::HirBodyChild::Expression(owner) => expression(owner),
            arcweft_lang_hir::body_edges::HirBodyChild::Statement(owner) => statement(owner),
        };
        let ((module, query), message, help) = match self {
            Self::ControlTransfer(Transfer::UnresolvedTarget {
                statement: owner,
                kind,
            }) => (
                statement(*owner),
                match kind {
                    HirControlTransferKind::Out => "out has no enclosing output boundary",
                    HirControlTransferKind::Return => "return has no enclosing callable",
                    HirControlTransferKind::Break => "break has no enclosing loop",
                    HirControlTransferKind::Continue => "continue has no enclosing loop",
                },
                "use a control transfer that belongs to this scope",
            ),
            Self::ControlTransfer(Transfer::BreakValueRequiresLoopExpression {
                statement,
                target,
            }) => return self.break_value_diagnostic(project, *statement, *target),
            Self::LocalUse(super::CheckedLocalUseError::Unavailable { site, .. }) => (
                local_use(*site),
                "this local value is no longer available",
                "use the value before it is moved or initialize it again",
            ),
            Self::LocalUse(super::CheckedLocalUseError::BorrowedReceiverInvalidation {
                site,
                ..
            }) => (
                local_use(*site),
                "evaluating this operand would invalidate a borrowed receiver",
                "evaluate the operand before borrowing the receiver",
            ),
            Self::LocalUse(super::CheckedLocalUseError::LetElseContinues { statement: owner }) => (
                statement(*owner),
                "the else branch of let-else can continue without binding the pattern",
                "leave this path with return or another diverging expression",
            ),
            Self::InvalidStyleNumber { owner, expected } => (
                expression(*owner),
                "this numeric style value has the wrong type, unit or range",
                expected.input_help(),
            ),
            Self::ExpressionTypeUnavailable { owner } => (
                expression(*owner),
                "this expression has no valid type in its context",
                "check the expected type, or qualify a short variant or reference",
            ),
            Self::ValueResolutionFailed { owner } => (
                expression(*owner),
                "this reference does not resolve to a value in the current scope",
                "use a declared value or a reference with its entity family",
            ),
            Self::CallResolutionFailed { owner } => (
                expression(*owner),
                "no callable matches this application",
                "check the receiver, argument groups and parameter types",
            ),
            Self::FxDefinition { cause, .. }
                if let super::CheckedFxDefinitionSealError::UnsupportedExpression { owner } =
                    cause.as_ref() =>
            {
                (
                    expression(*owner),
                    "this expression cannot be evaluated in a symbolic Fx graph",
                    "use a typed Fx constructor or an Fx function",
                )
            }
            _ => return None,
        };
        let (_, module) = project
            .modules()
            .find(|(_, candidate)| candidate.module_id() == module)?;
        let source = module.source_anchor(query).ok()??;
        Some(
            Diagnostic::new(DiagnosticSeverity::Error, message)
                .with_code(self.diagnostic_code())
                .with_label(DiagnosticLabel::primary(source, Some(help.to_owned()))),
        )
    }

    /// Stable compiler/LSP diagnostic code owned by the final semantic authority.
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::InvalidCharacterIdentity { .. } => "sema.character.invalid_id",
            Self::InvalidRecordInvariant { .. } => "sema.record.invariant_expression",
            Self::UnprovedRecordInvariant { .. } => "sema.record.invariant_unproved",
            Self::ControlTransfer(arcweft_lang_hir::project::HirControlTransferResolutionError::BreakValueRequiresLoopExpression { .. }) => "sema.break.value_target",
            Self::ControlTransfer(_) => "sema.control.target",
            Self::LocalUse(super::CheckedLocalUseError::Unavailable { .. }) => "sema.local.unavailable",
            Self::LocalUse(super::CheckedLocalUseError::BorrowedReceiverInvalidation { .. }) => "sema.local.borrowed_receiver_invalidation",
            Self::LocalUse(super::CheckedLocalUseError::LetElseContinues { .. }) => "sema.let_else.continues",
            Self::InvalidStyleNumber { .. } => "sema.style.number",
            Self::ExpressionTypeUnavailable {..} => "sema.type.unavailable",
            Self::ValueResolutionFailed {..} => "sema.value.unresolved",
            Self::CallResolutionFailed {..} => "sema.call.unresolved",
            Self::NominalType { report, .. } => match report.diagnostics().first() {
                Some(issue) => issue.kind().code().as_str(),
                None => "sema.type.unresolved",
            },
            Self::TypeMismatch(_) => "sema.type.mismatch",
            Self::InvalidPipeApplication { .. } => "sema.pipe.application",
            Self::FloatOutOfRange { .. } => "sema.float.out_of_range",
            Self::IntegerOutOfRange { .. } => "sema.integer.out_of_range",
            Self::FlowFallsThrough { .. } => "sema.flow.fallthrough",
            Self::MatchCoverage { .. } => "sema.match.coverage",
            Self::EmptyChoice { .. } => "sema.choice.empty",
            Self::DuplicateChoiceOption { .. } => "sema.choice.duplicate_id",
            Self::InvalidChoiceMenu { .. } => "sema.choice.invalid_menu",
            Self::FlowTransferArgumentCount { .. } => "sema.goto.argument_count",
            Self::AssertionModeNotAllowed { .. } => "sema.assert.context",
            Self::SignalObservableType { .. } => "sema.signal.observable_type",
            Self::ReturnBoundaryUnavailable { .. } => "sema.return.boundary",
            Self::YieldOutsideGenerator { .. } => "sema.yield.context",
            Self::ReturnValueTypeMismatch { .. } => "sema.return.value_type",
            Self::IncompatibleCallableResults { .. } | Self::ThreadResultTypeMismatch { .. } => {
                "sema.callable.result_type"
            }
            Self::AssertionConditionNotBool { .. } => "sema.assert.condition_not_bool",
            Self::AssertionConditionNotPure { .. } => "sema.assert.condition_not_pure",
            Self::InvalidUnsafeAuditReason { .. } => "sema.unsafe.reason",
            Self::InvalidLifetimePromotionOperands { .. } => "sema.lifetime.promotion_operands",
            Self::LifetimePromotionProofLookup { .. }
            | Self::LifetimePromotionProofFamily { .. } => "sema.lifetime.promotion_proof",
            Self::LifetimeOutlivesPostcondition { .. } => "sema.lifetime.outlives_postcondition",
            Self::LifetimePromotionAuditRequired { .. } => "sema.lifetime.promotion_audit",
            Self::LifetimePromotionTargetUnavailable { .. } => "sema.lifetime.promotion_target",
            Self::LifetimePromotionReceiverRequired { .. }
            | Self::LifetimePromotionBorrowedReceiver { .. }
            | Self::LifetimePromotionUnresolvedReceiver { .. } => {
                "sema.lifetime.promotion_receiver"
            }
            Self::LifetimePromotionReceiverLimit { .. } => "sema.lifetime.promotion_receiver_limit",
            Self::RecursiveCallableContract { .. } => "sema.callable.recursive_contract",
            Self::StatementOperandTypeMismatch { .. } => "sema.statement.operand_type",
            Self::ActionPayloadRequired { .. } => "sema.action.payload_type",
            Self::UnknownCallTarget { .. } => "sema.call.unknown_target",
            Self::UnknownValuePath { .. } => "sema.value.unknown_symbol",
            Self::UnknownValueMember { .. } => "sema.value.unknown_member",
            Self::PropagationErrorMismatch { .. } => "sema.try.error_mismatch",
            Self::EffectUpperBoundExceeded { .. } => "AWF-EFX-001",
            Self::InvalidConstBlock {reason, ..} => reason.code(),
            Self::InvalidContract { .. } => "sema.contract.invalid_condition",
            Self::InvalidVirtualPath { .. } => "sema.path.invalid_relative_path",
            Self::TargetCapabilityUnavailable { .. } => "AWF-EFX-007",
            Self::TargetHostCallUnavailable { .. } => "AWF-EFX-007",
            Self::DuplicateCharacterDialogueField { .. } => "AW-CD-005",
            Self::CharacterDialogueApplicationOnlyField { .. } => "AW-CD-007",
            Self::UnknownCharacterDialogueField { .. } => "AW-CD-014",
            Self::CharacterDialogueCustomFieldTypeMismatch { .. } => "AW-CD-015",
            Self::CharacterDialogueFieldNotClearable { .. } => "AW-CD-016",
            Self::DialogueLineEscape { .. } => "AW-CD-017",
            Self::InvalidTextProxyDeclarations { diagnostics } => match diagnostics.first() {
                Some(diagnostic) => diagnostic.diagnostic_code(),
                None => "sema.rich_text.proxy.invalid_default",
            },
            Self::FxEdgePlan { .. } => "sema.fx.edge_plan",
            Self::FxDefinition { .. } => "sema.fx.invalid_definition",
            Self::DialogueLineSeal(_) => "AW-CD-020",
            _ => "sema.final_analysis",
        }
    }

    /// Source-backed semantic rejection retained by the final analyzer.
    pub fn source_diagnostic(&self) -> Option<Diagnostic> {
        match self {
            Self::NominalType { report, .. } => report.diagnostics().iter().find_map(crate::nominal::NominalTypeDiagnostic::to_source_diagnostic),
            Self::TypeMismatch(mismatch) => Some(mismatch.diagnostic(self.diagnostic_code())),
            Self::MatchCoverage {
                source_span,
                source,
            } => {
                let label = match source.as_ref() {
                    super::CheckedSemanticTranscriptError::NonExhaustive { witness } => {
                        Some(witness.boolean().map_or_else(
                            || "cover the missing case or add a wildcard arm".to_owned(),
                            |value| format!("missing case {value}"),
                        ))
                    }
                    _ => None,
                };
                Some(
                    Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                        .with_code(self.diagnostic_code())
                        .with_label(DiagnosticLabel::primary(source_span.clone(), label)),
                )
            }
            Self::FlowFallsThrough {
                end,
                declaration,
                witness,
                ..
            } => {
                let diagnostic = Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        end.clone(),
                        Some("return a value or transfer control before reaching this end".into()),
                    ))
                    .with_label(DiagnosticLabel::secondary(
                        declaration.clone(),
                        Some("result type declared here".into()),
                    ));
                Some(match witness {
                    Some((span, message)) => diagnostic.with_label(DiagnosticLabel::secondary(
                        span.clone(),
                        Some((*message).to_owned()),
                    )),
                    None => diagnostic,
                })
            }
            Self::DuplicateChoiceOption {source_span,first,..} => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(source_span.clone(), Some("choose a distinct option ID".into())))
                    .with_label(DiagnosticLabel::secondary(first.clone(), Some("first declared here".into()))),
            ),
            Self::InvalidCharacterIdentity { source_span, .. } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some("choose an ASCII public ID for external character references".into()),
                    ))
                    .with_note(r#"Use a separate local name, for example `pub character @character.alice アリス { display = "アリス" }`."#.to_owned()),
            ),
            Self::FlowTransferArgumentCount { source_span, .. } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some(
                            "this transfer does not supply the target Flow's formal inputs"
                                .to_owned(),
                        ),
                    )),
            ),
            Self::IncompatibleCallableResults {
                source_span,
                result_sources,
                ..
            } => {
                let mut diagnostic = Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some("this callable has incompatible result paths".to_owned()),
                    ));
                for source in result_sources {
                    diagnostic = diagnostic.with_label(DiagnosticLabel::secondary(
                        source.clone(),
                        Some("this path contributes a result type".to_owned()),
                    ));
                }
                Some(diagnostic)
            }
            Self::YieldOutsideGenerator { source_span, .. } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some(
                            "yield requires seq, stream, or a Stream-returning function body"
                                .to_owned(),
                        ),
                    )),
            ),
            Self::ActionPayloadRequired { source_span, .. } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some("expected a payload constructed by an Action declaration".to_owned()),
                    )),
            ),
            Self::InvalidUnsafeAuditReason { source_span, .. } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some("write the audit reason as a string literal".to_owned()),
                    )),
            ),
            Self::InvalidPipeApplication { source_span }
            | Self::FloatOutOfRange { source_span, .. }
            | Self::IntegerOutOfRange { source_span, .. }
            | Self::EmptyChoice { source_span }
            | Self::InvalidChoiceMenu { source_span, .. }
            | Self::InvalidRecordInvariant { source_span, .. }
            | Self::UnprovedRecordInvariant { source_span, .. }
            | Self::InvalidLifetimePromotionOperands { source_span, .. }
            | Self::LifetimePromotionProofLookup { source_span, .. }
            | Self::LifetimePromotionProofFamily { source_span }
            | Self::LifetimeOutlivesPostcondition { source_span }
            | Self::LifetimePromotionAuditRequired { source_span }
            | Self::LifetimePromotionTargetUnavailable { source_span, .. }
            | Self::LifetimePromotionReceiverRequired { source_span }
            | Self::LifetimePromotionBorrowedReceiver { source_span }
            | Self::LifetimePromotionUnresolvedReceiver { source_span }
            | Self::LifetimePromotionReceiverLimit { source_span } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(source_span.clone(), None)),
            ),
            Self::UnknownValueMember { member_source, .. } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        member_source.clone(),
                        Some("this value has no such member".to_owned()),
                    )),
            ),
            Self::UnknownValuePath {
                path_source,
                in_interpolation,
                ..
            } => {
                let mut diagnostic = Diagnostic::new(DiagnosticSeverity::Error, self.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        path_source.clone(),
                        Some("no value is defined for this path".to_owned()),
                    ));
                if *in_interpolation {
                    diagnostic = diagnostic.with_note(
                        "Shorthand interpolation reads a whole identifier. Separate the name from the following text with brackets, for example `#[名前]さん`.".to_owned(),
                    );
                }
                Some(diagnostic)
            }
            Self::SignalObservableType { source_span, .. } => Some(
                Diagnostic::new(
                    DiagnosticSeverity::Error,
                    "Signal observable type must be Watch<T>, Stream<T, E>, or Sample<T>",
                )
                .with_code(self.diagnostic_code())
                .with_label(DiagnosticLabel::primary(
                    source_span.clone(),
                    Some("this type is not an accepted Signal carrier".to_owned()),
                )),
            ),
            Self::UnknownCallTarget {
                kind,
                name,
                call_source,
                ..
            } => Some(unknown_call_diagnostic(
                *kind,
                name,
                call_source,
                self.diagnostic_code(),
            )),
            Self::PropagationErrorMismatch {
                operand_error,
                return_error,
                operator_source,
                return_source,
                ..
            } => Some(propagation_diagnostic(
                operand_error,
                return_error,
                operator_source,
                return_source,
                self.diagnostic_code(),
            )),
            Self::EffectUpperBoundExceeded {
                callable,
                missing,
                contract_source,
                contributions,
                ..
            } => Some(effect_upper_bound_diagnostic(
                callable,
                missing,
                contract_source,
                contributions,
                self.diagnostic_code(),
            )),
            Self::TargetCapabilityUnavailable {
                unavailable,
                call_source,
                ..
            } => Some(
                Diagnostic::new(
                    DiagnosticSeverity::Error,
                    format!("selected target cannot provide effects {unavailable}"),
                )
                .with_code(self.diagnostic_code())
                .with_label(DiagnosticLabel::primary(
                    call_source.clone(),
                    Some("this selected call requires unavailable host effects".to_owned()),
                )),
            ),
            Self::InvalidConstBlock {
                source_span,
                reason,
            } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, reason.to_string())
                    .with_code(reason.code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some("const block".into()),
                    )),
            ),
            Self::InvalidContract {
                source_span,
                reason,
            } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, *reason)
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        source_span.clone(),
                        Some("contract condition".to_owned()),
                    )),
            ),
            Self::InvalidVirtualPath {
                reason,
                path_source,
            } => Some(
                Diagnostic::new(DiagnosticSeverity::Error, reason.to_string())
                    .with_code(self.diagnostic_code())
                    .with_label(DiagnosticLabel::primary(
                        path_source.clone(),
                        Some(
                            "use a relative virtual path such as \"profiles/main.json\"".to_owned(),
                        ),
                    )),
            ),
            Self::TargetHostCallUnavailable { call_source, .. } => Some(
                Diagnostic::new(
                    DiagnosticSeverity::Error,
                    "selected target does not provide this host call",
                )
                .with_code(self.diagnostic_code())
                .with_label(DiagnosticLabel::primary(
                    call_source.clone(),
                    Some(
                        "this checked host contract is absent from the selected adapter".to_owned(),
                    ),
                )),
            ),
            Self::DialogueLineEscape { escape_span } => Some(dialogue_line_escape_diagnostic(
                escape_span,
                self.diagnostic_code(),
            )),
            Self::DialogueLineSeal(error) => match error {
                arcweft_lang_hir::project::DialogueLineProjectError::Rejected(rejection) => {
                    rejection
                        .diagnostics()
                        .first()
                        .map(|diagnostic| diagnostic.to_source_diagnostic())
                }
                arcweft_lang_hir::project::DialogueLineProjectError::Fatal(_) => None,
            },
            Self::InvalidTextProxyDeclarations { diagnostics } => diagnostics
                .first()
                .map(crate::checked_text_proxy::TextProxyDeclarationDiagnostic::source_diagnostic),
            _ => character_dialogue_diagnostic(self),
        }
    }

    fn break_value_diagnostic(
        &self,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
        statement: StmtId,
        target: StmtId,
    ) -> Option<Diagnostic> {
        use arcweft_lang_hir::source_index::{
            HirExprSourceRole, HirSourceQuery, HirStmtSourceRole,
        };
        use arcweft_lang_hir::stmt::HirStmtKind;

        let (_, module) = project
            .modules()
            .find(|(_, module)| module.module_id() == statement.module())?;
        let HirStmtKind::Break {
            value: Some(value), ..
        } = module.resolve_stmt(statement).ok()?.kind()
        else {
            return None;
        };
        let value = module
            .source_anchor(HirSourceQuery::Expr {
                owner: *value,
                role: HirExprSourceRole::Whole,
            })
            .ok()??;
        let target = module
            .source_anchor(HirSourceQuery::Stmt {
                owner: target,
                role: HirStmtSourceRole::Whole,
            })
            .ok()??;
        Some(
            Diagnostic::new(
                DiagnosticSeverity::Error,
                "only a loop expression can receive a break value",
            )
            .with_code(self.diagnostic_code())
            .with_label(DiagnosticLabel::primary(
                value,
                Some("this break carries a value".to_owned()),
            ))
            .with_label(DiagnosticLabel::secondary(
                target,
                Some("use break without a value in this loop".to_owned()),
            )),
        )
    }
}

fn value_path_label(path: &HirPath) -> String {
    let mut label = match path.root() {
        HirPathRoot::ImplicitCrate => String::new(),
        HirPathRoot::Crate => "crate::".to_owned(),
        HirPathRoot::SelfModule => "self::".to_owned(),
        HirPathRoot::Super { depth } => "super::".repeat(depth),
    };
    for (ordinal, segment) in path.segments().iter().enumerate() {
        if ordinal != 0 {
            label.push_str("::");
        }
        label.push_str(match segment {
            HirPathSegment::Identifier(name) => name.as_str(),
            HirPathSegment::ProjectSymbol(name) => name.as_str(),
        });
    }
    label
}

fn unknown_call_diagnostic(
    kind: UnknownCallKind,
    name: &str,
    call_source: &SourceSpan,
    code: &'static str,
) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        match kind {
            UnknownCallKind::Free => format!("unknown function `{name}`"),
            UnknownCallKind::Method => format!("unknown method `{name}`"),
            UnknownCallKind::AssociatedType => format!("unknown associated function `{name}`"),
        },
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        call_source.clone(),
        Some("no registered callable candidate matches this target".to_owned()),
    ))
}

fn propagation_diagnostic(
    operand_error: &TypeKind,
    return_error: &TypeKind,
    operator_source: &SourceSpan,
    return_source: &SourceSpan,
    code: &'static str,
) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        format!(
            "try propagates error type {}, but the enclosing return boundary requires {}",
            operand_error.source_label(),
            return_error.source_label(),
        ),
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        operator_source.clone(),
        Some("propagated error type does not match this boundary".to_owned()),
    ))
    .with_label(DiagnosticLabel::secondary(
        return_source.clone(),
        Some("enclosing return error is declared here".to_owned()),
    ))
}

fn effect_upper_bound_diagnostic(
    callable: &str,
    missing: &EffectSet,
    contract_source: &SourceSpan,
    contributions: &[EffectContribution],
    code: &'static str,
) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(
        DiagnosticSeverity::Error,
        format!(
            "callable `{callable}` performs effects {missing} outside its declared upper bound"
        ),
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        contract_source.clone(),
        Some("declared effect upper bound is exceeded".to_owned()),
    ));
    for contribution in contributions {
        let label = contribution.label();
        // A source diagnostic can carry locations for only one revision.
        diagnostic = if contribution.span.source() == contract_source.source() {
            diagnostic.with_label(DiagnosticLabel::secondary(
                contribution.span.clone(),
                Some(label),
            ))
        } else {
            diagnostic.with_note(label)
        };
    }
    diagnostic
}

fn dialogue_line_escape_diagnostic(escape_span: &SourceSpan, code: &'static str) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        "DialogueLine is a line-execution operation and cannot be stored, captured, returned, or passed as a runtime value",
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        escape_span.clone(),
        Some("this operation escapes its line-execution boundary".to_owned()),
    ))
}

fn character_dialogue_diagnostic(error: &FinalSemanticAnalysisError) -> Option<Diagnostic> {
    let code = error.diagnostic_code();
    match error {
        FinalSemanticAnalysisError::UnknownCharacterDialogueField {
            name,
            field_span,
            scope,
        } => Some(unknown_character_dialogue_field_diagnostic(
            name, field_span, scope, code,
        )),
        FinalSemanticAnalysisError::DuplicateCharacterDialogueField {
            coordinate,
            first_span,
            duplicate_span,
        } => Some(duplicate_character_dialogue_field_diagnostic(
            coordinate,
            first_span,
            duplicate_span,
            code,
        )),
        FinalSemanticAnalysisError::CharacterDialogueCustomFieldTypeMismatch {
            field,
            declared,
            actual,
            value_span,
            declaration_span,
        } => Some(character_dialogue_type_mismatch_diagnostic(
            field,
            declared,
            actual,
            value_span,
            declaration_span,
            code,
        )),
        FinalSemanticAnalysisError::CharacterDialogueApplicationOnlyField { field, field_span } => {
            Some(character_dialogue_application_only_diagnostic(
                field, field_span, code,
            ))
        }
        FinalSemanticAnalysisError::CharacterDialogueFieldNotClearable {
            field,
            field_span,
            declaration_span,
        } => Some(character_dialogue_not_clearable_diagnostic(
            field,
            field_span,
            declaration_span,
            code,
        )),
        _ => None,
    }
}

fn unknown_character_dialogue_field_diagnostic(
    name: &str,
    field_span: &SourceSpan,
    scope: &CanonicalModulePath,
    code: &'static str,
) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        format!("unknown CharacterDialogue custom field `{name}` in module {scope:?}"),
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        field_span.clone(),
        Some("no accepted custom-field binding matches this name".to_owned()),
    ))
}

fn duplicate_character_dialogue_field_diagnostic(
    coordinate: &CharacterDialogueFieldCoordinate,
    first_span: &SourceSpan,
    duplicate_span: &SourceSpan,
    code: &'static str,
) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        format!("CharacterDialogue field {coordinate:?} is configured more than once"),
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        duplicate_span.clone(),
        Some("this field repeats the same semantic coordinate".to_owned()),
    ))
    .with_label(DiagnosticLabel::secondary(
        first_span.clone(),
        Some("the coordinate was first configured here".to_owned()),
    ))
}

fn character_dialogue_type_mismatch_diagnostic(
    field: &CharacterDialogueCustomFieldId,
    declared: &TypeKind,
    actual: &TypeKind,
    value_span: &SourceSpan,
    declaration_span: &SourceSpan,
    code: &'static str,
) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        format!(
            "CharacterDialogue custom field `{field}` expects {}, found {}",
            declared.source_label(),
            actual.source_label(),
        ),
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        value_span.clone(),
        Some("this value does not match the accepted field type".to_owned()),
    ))
    .with_label(DiagnosticLabel::secondary(
        declaration_span.clone(),
        Some("the custom-field type is declared here".to_owned()),
    ))
}

fn character_dialogue_application_only_diagnostic(
    field: &str,
    field_span: &SourceSpan,
    code: &'static str,
) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        format!(
            "CharacterDialogue field `{field}` is only valid on an immediate content application"
        ),
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        field_span.clone(),
        Some("move this coordinate to the outer content application".to_owned()),
    ))
}

fn character_dialogue_not_clearable_diagnostic(
    field: &CharacterDialogueCustomFieldId,
    field_span: &SourceSpan,
    declaration_span: &SourceSpan,
    code: &'static str,
) -> Diagnostic {
    Diagnostic::new(
        DiagnosticSeverity::Error,
        format!("CharacterDialogue custom field `{field}` cannot be cleared"),
    )
    .with_code(code)
    .with_label(DiagnosticLabel::primary(
        field_span.clone(),
        Some("`None` requests Clear for this non-clearable field".to_owned()),
    ))
    .with_label(DiagnosticLabel::secondary(
        declaration_span.clone(),
        Some("the accepted custom-field descriptor is declared here".to_owned()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callable_effect_closure_preserves_control_and_algebra_error_causes() {
        use crate::effect_row::prepared::{PreparedEffectFailure, PreparedEffectInvariant};
        use std::error::Error;

        for original in [
            FinalSemanticAnalysisError::Cancelled,
            FinalSemanticAnalysisError::CallableEffectClosureWorkLimit { limit: 37 },
        ] {
            assert_eq!(
                FinalSemanticAnalysisError::from(PreparedEffectFailure::Control(original.clone())),
                original,
            );
        }
        assert_eq!(
            FinalSemanticAnalysisError::from(PreparedEffectFailure::Row(
                crate::effect_row::EffectRowError::UnknownRow
            )),
            FinalSemanticAnalysisError::EffectRow(crate::effect_row::EffectRowError::UnknownRow),
        );
        let error = FinalSemanticAnalysisError::from(PreparedEffectFailure::Invariant(
            PreparedEffectInvariant::SchemeState,
        ));
        let FinalSemanticAnalysisError::CallableEffectClosure(carrier) = error else {
            panic!("algebra invariant has its own public failure carrier");
        };
        let source = carrier.source().unwrap();
        assert!(matches!(
            source.downcast_ref::<PreparedEffectFailure<FinalSemanticAnalysisError>>(),
            Some(PreparedEffectFailure::Invariant(
                PreparedEffectInvariant::SchemeState
            )),
        ));
    }
}
