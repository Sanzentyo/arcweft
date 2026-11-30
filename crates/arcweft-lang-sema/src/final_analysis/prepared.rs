//! Private, consumable semantic facts that require the project-wide C2 seal.

pub(crate) use super::model::PreparedResolvedExpression;
mod type_updates;
mod typed_binding;
use arcweft_id::PublicId;
use arcweft_lang_hir::{
    expr::{HirThreadExpr, HirThreadMode},
    identity::{ExprId, ItemId, LocalId, PatternId, ScopeId, StmtId},
    leaf::HirName,
    symbol::CallableDeclarationKey,
};
use arcweft_source::SourceSpan;
use std::{borrow::Cow, sync::Arc};
pub(super) use type_updates::PreparedExpressionTypeUpdates;
pub(crate) use typed_binding::{InitializerBindingProjection, PreparedTypedBindingPattern};

#[cfg(test)]
#[path = "prepared/record_pattern_tests.rs"]
mod record_pattern_tests;

use crate::{
    callable::{
        CallConstraintInvariant, CheckedFunctionSpecialization, ContentCallableIdentity,
        FunctionSpecializationSealFailure,
    },
    checked_text_proxy::CheckedCompileTimeScalar,
    effects::EffectSet,
    env::nominal::AcceptedEnvironmentRecord,
    types::{GenericScope, PreparedEffects, TypeKind, TypeProjectionControl},
};

pub(crate) use super::model::{PreparedVariantCaseSeed, PreparedVariantOwnerSeed};
use super::{
    CheckedExpressionResolution, CheckedPattern, CheckedTryCarrier, CheckedTypeSelection,
    FinalCallSealLocation, FinalSemanticAnalysisError, type_seal::PublicationSourceTypes,
};

#[path = "prepared/evaluated_effect.rs"]
mod evaluated_effect;
pub(crate) use evaluated_effect::PreparedEvaluatedEffect;
#[path = "prepared/dialogue.rs"]
mod dialogue;
pub(crate) use dialogue::{
    PreparedContentApplication, PreparedContentEmission, PreparedDialogueApplication,
    PreparedDialogueEffectOperation, PreparedDialogueEffectPlan, PreparedDialogueEffectSite,
    PreparedDialogueLineOutput,
};
#[path = "prepared/statement.rs"]
mod statement;
pub(crate) use statement::{
    PreparedAssignmentStatement, PreparedEventScrutineeProof, PreparedIncludeFlowProof,
    PreparedRegistryWrite, PreparedSelectBranchHeadProof, PreparedSelectScrutineeProof,
    PreparedStatementPayload, PreparedStatementScrutineeProof, PreparedTriggerScrutineeProof,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum PreparedNonValueExpressionResult {
    ContentEmission(ContentCallableIdentity),
    RegistryAddress(arcweft_lang_hir::identity::StmtId),
}

impl PreparedNonValueExpressionResult {}

/// The original expression type survives a checked specialization of one use.
/// The specialized arrow comes from the completed application, while its
/// producer's type can still refer to the original preparation graph.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedTypedExpressionResult {
    source: TypeKind<PreparedEffects>,
    type_selection: CheckedTypeSelection,
    specialization: Option<Box<PreparedFunctionUse>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PreparedFunctionUse {
    witness: Arc<CheckedFunctionSpecialization>,
    ty: TypeKind<PreparedEffects>,
}

impl PreparedTypedExpressionResult {
    pub(crate) const fn new(
        ty: TypeKind<PreparedEffects>,
        type_selection: CheckedTypeSelection,
    ) -> Self {
        Self {
            source: ty,
            type_selection,
            specialization: None,
        }
    }

    pub(crate) const fn ty(&self) -> &TypeKind<PreparedEffects> {
        match &self.specialization {
            Some(use_type) => &use_type.ty,
            None => &self.source,
        }
    }

    pub(crate) const fn source_type(&self) -> &TypeKind<PreparedEffects> {
        &self.source
    }

    pub(crate) const fn type_selection(&self) -> CheckedTypeSelection {
        self.type_selection
    }

    pub(super) fn attach_function_use<C: TypeProjectionControl>(
        &mut self,
        owner: ExprId,
        witness: Arc<CheckedFunctionSpecialization>,
        control: &mut C,
    ) -> Result<(), FunctionSpecializationSealFailure<C::Error>> {
        if witness.owner() != owner {
            return Err(CallConstraintInvariant::PreparedCallSiteMismatch.into());
        }
        if self.specialization.is_some()
            || !matches!(
                (&self.source, witness.source_type()),
                (TypeKind::Function { binder: original, .. }, TypeKind::Function { binder, .. })
                    if !original.is_empty() && original == binder
            )
        {
            return Err(CallConstraintInvariant::PreparedFunctionTypeMismatch.into());
        }
        // CheckedFunctionSpecialization issues its target with no ambient
        // bound frames. Free parameters retain their declaration identities.
        let ty = witness
            .specialized_type()
            .prepare_effects(&GenericScope::default(), control)?;
        self.specialization = Some(Box::new(PreparedFunctionUse { witness, ty }));
        self.type_selection = CheckedTypeSelection::Expected;
        Ok(())
    }

    fn function_specialization(&self) -> Option<&Arc<CheckedFunctionSpecialization>> {
        self.specialization
            .as_ref()
            .map(|specialization| &specialization.witness)
    }

    fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        visitor(self.source_type())?;
        if let Some(specialization) = &self.specialization {
            visitor(&specialization.ty)?;
        }
        Ok(())
    }

    pub(super) fn seal(
        self,
        owner: ExprId,
        types: &mut super::type_seal::PublicationSourceTypes<'_, '_>,
    ) -> Result<super::CheckedTypedExpressionResult, super::FinalSemanticAnalysisError> {
        let source = types.canonical(&self.source)?;
        let value = super::CheckedTypedExpressionResult::new(source, self.type_selection);
        let Some(specialized) = self.specialization else {
            return Ok(value);
        };
        if types.canonical(&specialized.ty)? != *specialized.witness.specialized_type() {
            return Err(super::FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        value
            .with_function_specialization(owner, specialized.witness)
            .map_err(|_| super::FinalSemanticAnalysisError::WrongPayloadFamily)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedExpressionResult {
    Value(PreparedTypedExpressionResult),
    NonValue(PreparedNonValueExpressionResult),
    Unavailable,
}

impl PreparedExpressionResult {
    pub(super) fn refine_call_type(
        &mut self,
        source: &TypeKind,
        types: &mut PublicationSourceTypes<'_, '_>,
        location: FinalCallSealLocation,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let Self::Value(value) = self else {
            return Err(location.failure(CallConstraintInvariant::PreparedFunctionTypeMismatch));
        };
        if types.canonical(value.source_type())? != *source {
            if value.specialization.is_some() {
                return Err(location.failure(CallConstraintInvariant::PreparedFunctionTypeMismatch));
            }
            value.source = types.retain_closed(source)?;
        }
        Ok(())
    }

    pub(super) fn seal(
        self,
        owner: ExprId,
        types: &mut super::type_seal::PublicationSourceTypes<'_, '_>,
    ) -> Result<super::CheckedExpressionResult, super::FinalSemanticAnalysisError> {
        use super::{CheckedExpressionResult, CheckedNonValueExpressionResult};
        Ok(match self {
            Self::Value(value) => CheckedExpressionResult::Value(value.seal(owner, types)?),
            Self::Unavailable => CheckedExpressionResult::Unavailable,
            Self::NonValue(result) => CheckedExpressionResult::NonValue(match result {
                PreparedNonValueExpressionResult::ContentEmission(identity) => {
                    CheckedNonValueExpressionResult::ContentEmission(identity)
                }
                PreparedNonValueExpressionResult::RegistryAddress(owner) => {
                    CheckedNonValueExpressionResult::RegistryAddress(owner)
                }
            }),
        })
    }

    fn function_specialization(&self) -> Option<&Arc<CheckedFunctionSpecialization>> {
        match self {
            Self::Value(value) => value.function_specialization(),
            Self::NonValue(_) | Self::Unavailable => None,
        }
    }

    pub(crate) const fn value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        match self {
            Self::Value(value) => Some(value.ty()),
            Self::NonValue(_) | Self::Unavailable => None,
        }
    }

    pub(crate) const fn type_selection(&self) -> Option<CheckedTypeSelection> {
        match self {
            Self::Value(value) => Some(value.type_selection()),
            Self::NonValue(_) | Self::Unavailable => None,
        }
    }

    pub(crate) const fn source_value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        match self {
            Self::Value(value) => Some(value.source_type()),
            Self::NonValue(_) | Self::Unavailable => None,
        }
    }

    pub(crate) const fn is_plain_value(&self) -> bool {
        matches!(self, Self::Value(value) if value.specialization.is_none())
    }

    pub(super) fn attach_function_use<C: TypeProjectionControl>(
        &mut self,
        owner: ExprId,
        witness: Arc<CheckedFunctionSpecialization>,
        control: &mut C,
    ) -> Result<(), FunctionSpecializationSealFailure<C::Error>> {
        let Self::Value(value) = self else {
            return Err(CallConstraintInvariant::PreparedFunctionTypeMismatch.into());
        };
        value.attach_function_use(owner, witness, control)
    }

    pub(super) fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Value(value) => value.visit_types(visitor),
            Self::NonValue(_) | Self::Unavailable => Ok(()),
        }
    }
}

/// Common checked expression state retained while a projection-dependent row
/// is awaiting the one project-wide seal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedExpressionShell {
    result: PreparedExpressionResult,
    effects: EffectSet,
}

impl PreparedExpressionShell {
    pub(super) fn seal_value(
        self,
        owner: ExprId,
        types: &mut super::type_seal::PublicationSourceTypes<'_, '_>,
    ) -> Result<(super::CheckedTypedExpressionResult, EffectSet), super::FinalSemanticAnalysisError>
    {
        let (value, effects) = self
            .into_value_parts()
            .ok_or(super::FinalSemanticAnalysisError::WrongPayloadFamily)?;
        Ok((value.seal(owner, types)?, effects))
    }

    pub(crate) const fn value(
        ty: TypeKind<PreparedEffects>,
        type_selection: CheckedTypeSelection,
        effects: EffectSet,
    ) -> Self {
        Self {
            result: PreparedExpressionResult::Value(PreparedTypedExpressionResult::new(
                ty,
                type_selection,
            )),
            effects,
        }
    }

    pub(crate) const fn content_emission(
        callable: ContentCallableIdentity,
        effects: EffectSet,
    ) -> Self {
        Self {
            result: PreparedExpressionResult::NonValue(
                PreparedNonValueExpressionResult::ContentEmission(callable),
            ),
            effects,
        }
    }

    pub(crate) const fn result(&self) -> &PreparedExpressionResult {
        &self.result
    }

    pub(crate) const fn value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        self.result.value_type()
    }

    pub(crate) const fn type_selection(&self) -> Option<CheckedTypeSelection> {
        self.result.type_selection()
    }

    pub(crate) const fn effects(&self) -> &EffectSet {
        &self.effects
    }

    pub(crate) fn into_value_parts(self) -> Option<(PreparedTypedExpressionResult, EffectSet)> {
        let PreparedExpressionResult::Value(value) = self.result else {
            return None;
        };
        Some((value, self.effects))
    }

    pub(crate) fn source_value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        self.result.source_value_type()
    }

    fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        self.result.visit_types(visitor)
    }
}

/// One receiver-method callee awaiting the exact checked callable join.
///
/// This carrier never enters the public final model. The call owner consumes
/// it only after overload selection has fixed one accepted callable identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedMethodExpression {
    shell: PreparedExpressionShell,
    diagnostic_name: HirName,
}

impl PreparedMethodExpression {
    pub(crate) const fn new(shell: PreparedExpressionShell, diagnostic_name: HirName) -> Self {
        Self {
            shell,
            diagnostic_name,
        }
    }

    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }

    pub(crate) fn into_parts(self) -> (PreparedExpressionShell, HirName) {
        (self.shell, self.diagnostic_name)
    }
}

/// Closed family of expression resolutions whose final meaning needs one
/// accepted owner coordinate.  Additional owner-bound expression families can
/// be added here as they acquire the same atomic seal without introducing a
/// parallel prepared carrier.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedOwnerBoundResolution {
    ImplicitCallable(PreparedImplicitCallable),
    ImplicitNominalBody {
        identity: Arc<super::CheckedImplicitCallableIdentityEvidence>,
        body: Arc<PreparedExpressionFact>,
    },
    ImplicitParameter(PreparedImplicitParameter),
    Pipe(PreparedPipe),
    PipeLeft(PreparedPipeLeft),
    Try(PreparedTry),
    Thread(PreparedThread),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::final_analysis) struct PreparedThreadReturn {
    pub(in crate::final_analysis) statement: StmtId,
    pub(in crate::final_analysis) value: ExprId,
}

/// The result lives in the expression shell's ThreadHandle. The body retains
/// the source rows that must agree with that result after effect closure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedThread {
    pub(super) body: ScopeId,
    pub(super) mode: HirThreadMode,
    pub(super) returns: Box<[PreparedThreadReturn]>,
    pub(super) normal: super::completion::NormalContinuation,
    pub(super) expected: Option<Box<TypeKind<PreparedEffects>>>,
}

/// Prepared implicit callable body and its contextual function parts. A body
/// may itself be an owner-bound expression; both forms are closed by the same
/// atomic owner-bound seal after callable and pipe identities are issued.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedImplicitCallableBody {
    expression: Arc<PreparedExpressionFact>,
    value_results: Box<[super::model::CallableResultSource]>,
}

impl PreparedImplicitCallableBody {
    pub(super) fn new(
        expression: PreparedExpressionFact,
        value_results: Vec<super::model::CallableResultSource>,
    ) -> Result<Self, super::FinalSemanticAnalysisError> {
        if !matches!(
            expression,
            PreparedExpressionFact::Resolved(_)
                | PreparedExpressionFact::OwnerBound(_)
                | PreparedExpressionFact::ProjectField(_)
                | PreparedExpressionFact::ProjectRecord(_)
        ) {
            return Err(super::FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        Ok(Self {
            expression: Arc::new(expression),
            value_results: value_results.into_boxed_slice(),
        })
    }

    pub(super) fn expression(&self) -> &PreparedExpressionFact {
        &self.expression
    }

    pub(super) fn nominal_expression(&self) -> Option<Arc<PreparedExpressionFact>> {
        matches!(
            self.expression(),
            PreparedExpressionFact::ProjectField(_) | PreparedExpressionFact::ProjectRecord(_)
        )
        .then(|| Arc::clone(&self.expression))
    }

    pub(super) const fn value_results(&self) -> &[super::model::CallableResultSource] {
        &self.value_results
    }
}

/// Prepared implicit callable and its contextual function parts.  The body
/// remains closed over either a complete checked expression or the owner
/// placeholder marker above until the identity seal supplies its identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedImplicitCallable {
    parameter: TypeKind<PreparedEffects>,
    result: TypeKind<PreparedEffects>,
    body: PreparedImplicitCallableBody,
    parameter_occurrences: Box<[ExprId]>,
    expected_function: Option<Box<TypeKind<PreparedEffects>>>,
}

impl PreparedImplicitCallable {
    pub(crate) const fn parameter(&self) -> &TypeKind<PreparedEffects> {
        &self.parameter
    }

    pub(crate) const fn result(&self) -> &TypeKind<PreparedEffects> {
        &self.result
    }

    pub(crate) const fn body(&self) -> &PreparedImplicitCallableBody {
        &self.body
    }

    pub(crate) const fn parameter_occurrences(&self) -> &[ExprId] {
        &self.parameter_occurrences
    }

    pub(super) fn expected_function(&self) -> Option<&TypeKind<PreparedEffects>> {
        self.expected_function.as_deref()
    }
}

/// Prepared partial-application placeholder.  The callable owner is lookup
/// evidence only; the owner-bound seal joins it to an opaque callable identity
/// and a callable-local occurrence ordinal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedImplicitParameter {
    callable: ExprId,
    parameter: TypeKind<PreparedEffects>,
}

impl PreparedImplicitParameter {
    pub(crate) const fn callable(&self) -> ExprId {
        self.callable
    }

    pub(crate) const fn parameter(&self) -> &TypeKind<PreparedEffects> {
        &self.parameter
    }
}

/// Prepared carrier and lexical boundary for one prefix Try expression. The
/// operand remains a normal HIR child edge until the owner-bound seal issues
/// its exact checked evidence; this row retains the carrier and boundary
/// information that cannot be finalized before accepted coordinates and
/// callable identities exist.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedTry {
    carrier: CheckedTryCarrier<PreparedEffects>,
    boundary: PreparedTryBoundary,
    expected_success: Option<TypeKind<PreparedEffects>>,
}

impl PreparedTry {
    pub(crate) const fn carrier(&self) -> &CheckedTryCarrier<PreparedEffects> {
        &self.carrier
    }

    pub(crate) const fn boundary(&self) -> &PreparedTryBoundary {
        &self.boundary
    }

    pub(super) const fn expected_success(&self) -> Option<&TypeKind<PreparedEffects>> {
        self.expected_success.as_ref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedTryDiagnosticSites {
    pub(crate) operator: SourceSpan,
    pub(crate) result: SourceSpan,
}

impl PreparedTryDiagnosticSites {
    pub(crate) fn mismatch(
        &self,
        owner: ExprId,
        expected: TypeKind,
        actual: TypeKind,
    ) -> super::FinalSemanticAnalysisError {
        super::FinalSemanticAnalysisError::PropagationErrorMismatch {
            owner,
            operand_error: Box::new(actual),
            return_error: Box::new(expected),
            operator_source: self.operator.clone(),
            return_source: self.result.clone(),
        }
    }
}

/// Lookup-only boundary data retained until the owner-bound phase can issue
/// accepted expression coordinates, implicit callable identities, and
/// declaration-root identities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedTryBoundary {
    Infallible,
    Thread {
        lookup_owner: ExprId,
        boundary_type: TypeKind<PreparedEffects>,
    },
    CarrierBlock {
        lookup_owner: ExprId,
    },
    ExplicitFunctionSite {
        lookup_owner: ExprId,
        boundary_type: TypeKind<PreparedEffects>,
    },
    ImplicitFunctionSite {
        lookup_owner: ExprId,
        boundary_type: TypeKind<PreparedEffects>,
    },
    Callable {
        declaration: CallableDeclarationKey,
        sites: Box<PreparedTryDiagnosticSites>,
    },
}

/// Generation-local destination of a propagation before owner sealing.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum TryDestination<'a> {
    CarrierBlock(ExprId),
    ExplicitFunctionSite(ExprId),
    ImplicitFunctionSite(ExprId),
    Thread(ExprId),
    Declaration(Cow<'a, CallableDeclarationKey>),
}

impl TryDestination<'_> {
    pub(super) fn into_owned(self) -> TryDestination<'static> {
        match self {
            Self::CarrierBlock(owner) => TryDestination::CarrierBlock(owner),
            Self::ExplicitFunctionSite(owner) => TryDestination::ExplicitFunctionSite(owner),
            Self::ImplicitFunctionSite(owner) => TryDestination::ImplicitFunctionSite(owner),
            Self::Thread(owner) => TryDestination::Thread(owner),
            Self::Declaration(declaration) => {
                TryDestination::Declaration(Cow::Owned(declaration.into_owned()))
            }
        }
    }
}

impl PreparedTryBoundary {
    pub(crate) const fn boundary_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        match self {
            Self::ExplicitFunctionSite { boundary_type, .. }
            | Self::Thread { boundary_type, .. }
            | Self::ImplicitFunctionSite { boundary_type, .. } => Some(boundary_type),
            Self::Infallible | Self::CarrierBlock { .. } | Self::Callable { .. } => None,
        }
    }
}

/// Prepared once-only pipe binding awaiting its accepted owner coordinate and
/// opaque binding identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedPipe {
    lookup_left: ExprId,
    lookup_right: ExprId,
    left_value_type: TypeKind<PreparedEffects>,
    placeholders: Box<[ExprId]>,
}

impl PreparedPipe {
    pub(crate) fn new(
        lookup_left: ExprId,
        lookup_right: ExprId,
        left_value_type: TypeKind<PreparedEffects>,
        placeholders: impl Into<Box<[ExprId]>>,
    ) -> Self {
        Self {
            lookup_left,
            lookup_right,
            left_value_type,
            placeholders: placeholders.into(),
        }
    }

    pub(crate) const fn lookup_left(&self) -> ExprId {
        self.lookup_left
    }

    pub(crate) const fn lookup_right(&self) -> ExprId {
        self.lookup_right
    }

    pub(crate) const fn left_value_type(&self) -> &TypeKind<PreparedEffects> {
        &self.left_value_type
    }

    pub(crate) const fn placeholders(&self) -> &[ExprId] {
        &self.placeholders
    }
}

/// Prepared `^` occurrence awaiting the identity of its nearest pipe owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PreparedPipeLeft {
    pipe: ExprId,
}

impl PreparedPipeLeft {
    pub(crate) const fn new(pipe: ExprId) -> Self {
        Self { pipe }
    }

    pub(crate) const fn pipe(&self) -> ExprId {
        self.pipe
    }
}

impl PreparedOwnerBoundResolution {
    pub(in crate::final_analysis) fn thread(
        thread: &HirThreadExpr,
        returns: Box<[PreparedThreadReturn]>,
        normal: super::completion::NormalContinuation,
        expected: Option<TypeKind<PreparedEffects>>,
    ) -> Self {
        Self::Thread(PreparedThread {
            body: thread.scope(),
            mode: thread.mode(),
            returns,
            normal,
            expected: expected.map(Box::new),
        })
    }

    pub(crate) fn implicit_callable(
        parameter: TypeKind<PreparedEffects>,
        result: TypeKind<PreparedEffects>,
        body: PreparedImplicitCallableBody,
        parameter_occurrences: Box<[ExprId]>,
        expected_function: Option<TypeKind<PreparedEffects>>,
    ) -> Self {
        Self::ImplicitCallable(PreparedImplicitCallable {
            parameter,
            result,
            body,
            parameter_occurrences,
            expected_function: expected_function.map(Box::new),
        })
    }

    pub(crate) fn implicit_parameter(
        callable: ExprId,
        parameter: TypeKind<PreparedEffects>,
    ) -> Self {
        Self::ImplicitParameter(PreparedImplicitParameter {
            callable,
            parameter,
        })
    }

    pub(crate) fn pipe(
        lookup_left: ExprId,
        lookup_right: ExprId,
        left_value_type: TypeKind<PreparedEffects>,
        placeholders: impl Into<Box<[ExprId]>>,
    ) -> Self {
        Self::Pipe(PreparedPipe::new(
            lookup_left,
            lookup_right,
            left_value_type,
            placeholders,
        ))
    }

    pub(crate) const fn pipe_left(pipe: ExprId) -> Self {
        Self::PipeLeft(PreparedPipeLeft::new(pipe))
    }

    pub(crate) const fn try_expression(
        carrier: CheckedTryCarrier<PreparedEffects>,
        boundary: PreparedTryBoundary,
        expected_success: Option<TypeKind<PreparedEffects>>,
    ) -> Self {
        Self::Try(PreparedTry {
            carrier,
            boundary,
            expected_success,
        })
    }
}

/// Prepared expression whose resolution is closed only after the accepted
/// owner-bound coordinate phase.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedOwnerBoundExpression {
    shell: PreparedExpressionShell,
    resolution: PreparedOwnerBoundResolution,
}

impl PreparedOwnerBoundExpression {
    pub(crate) const fn new(
        shell: PreparedExpressionShell,
        resolution: PreparedOwnerBoundResolution,
    ) -> Self {
        Self { shell, resolution }
    }

    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }

    pub(crate) const fn resolution(&self) -> &PreparedOwnerBoundResolution {
        &self.resolution
    }

    pub(super) fn into_parts(self) -> (PreparedExpressionShell, PreparedOwnerBoundResolution) {
        (self.shell, self.resolution)
    }

    pub(crate) const fn value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        self.shell.value_type()
    }

    pub(crate) const fn effects(&self) -> &EffectSet {
        self.shell.effects()
    }

    pub(crate) fn checked_call_site(
        &self,
        owner: ExprId,
    ) -> Option<crate::callable::CheckedCallSite> {
        match self.resolution() {
            PreparedOwnerBoundResolution::ImplicitCallable(callable) => callable
                .body()
                .expression()
                .resolved()
                .and_then(|body| body.resolution().checked_call_site(owner)),
            PreparedOwnerBoundResolution::ImplicitNominalBody { .. }
            | PreparedOwnerBoundResolution::ImplicitParameter(_)
            | PreparedOwnerBoundResolution::Pipe(_)
            | PreparedOwnerBoundResolution::PipeLeft(_)
            | PreparedOwnerBoundResolution::Thread(_)
            | PreparedOwnerBoundResolution::Try(_) => None,
        }
    }

    pub(crate) fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        self.shell.visit_types(visitor)?;
        match self.resolution() {
            PreparedOwnerBoundResolution::ImplicitCallable(callable) => {
                visitor(callable.parameter())?;
                visitor(callable.result())?;
                if let Some(expected) = callable.expected_function() {
                    visitor(expected)?;
                }
                callable.body().expression().visit_types(visitor)
            }
            PreparedOwnerBoundResolution::ImplicitNominalBody { body, .. } => {
                body.visit_types(visitor)
            }
            PreparedOwnerBoundResolution::ImplicitParameter(parameter) => {
                visitor(parameter.parameter())
            }
            PreparedOwnerBoundResolution::Pipe(pipe) => {
                visitor(pipe.left_value_type())?;
                Ok(())
            }
            PreparedOwnerBoundResolution::PipeLeft(_) => Ok(()),
            PreparedOwnerBoundResolution::Thread(thread) => {
                if let Some(expected) = &thread.expected {
                    visitor(expected)?;
                }
                Ok(())
            }
            PreparedOwnerBoundResolution::Try(tried) => {
                tried.carrier().visit_types(visitor)?;
                if let Some(boundary_type) = tried.boundary().boundary_type() {
                    visitor(boundary_type)?;
                }
                if let Some(expected) = tried.expected_success() {
                    visitor(expected)?;
                }
                Ok(())
            }
        }
    }
}

/// Entry identity admitted during expression checking but not yet joined to
/// the checked Entry catalog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedEntryReference {
    diagnostic_public_id: PublicId,
    lookup_owner: ItemId,
}

impl PreparedEntryReference {
    pub(crate) const fn new(diagnostic_public_id: PublicId, lookup_owner: ItemId) -> Self {
        Self {
            diagnostic_public_id,
            lookup_owner,
        }
    }

    pub(crate) const fn diagnostic_public_id(&self) -> &PublicId {
        &self.diagnostic_public_id
    }

    pub(crate) fn into_parts(self) -> (PublicId, ItemId) {
        (self.diagnostic_public_id, self.lookup_owner)
    }
}

/// One Entry-reference expression awaiting the consuming Entry join.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedEntryExpression {
    reference: PreparedEntryReference,
    shell: PreparedExpressionShell,
}

impl PreparedEntryExpression {
    pub(crate) fn new(
        reference: PreparedEntryReference,
        type_selection: CheckedTypeSelection,
    ) -> Self {
        let ty = TypeKind::Ref(crate::types::EntityType::new(
            crate::types::EntityKind::Entry,
            None,
        ));
        Self {
            reference,
            shell: PreparedExpressionShell::value(ty, type_selection, EffectSet::new()),
        }
    }

    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }

    pub(crate) fn into_parts(self) -> (PreparedEntryReference, PreparedExpressionShell) {
        (self.reference, self.shell)
    }
}

/// One variant expression awaiting completed type and case identity sealing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedVariantExpression {
    shell: PreparedExpressionShell,
    owner: PreparedVariantOwnerSeed<PreparedEffects>,
    selected_ordinal: u32,
}

impl PreparedVariantExpression {
    pub(crate) fn try_map_types<E: From<super::CheckedVariantOwnerError>>(
        &self,
        map: &mut impl FnMut(&TypeKind<PreparedEffects>) -> Result<TypeKind<PreparedEffects>, E>,
    ) -> Result<Self, E> {
        let owner = self.owner.try_map_types(map)?;
        let shell = PreparedExpressionShell::value(
            owner.ty(),
            self.shell
                .type_selection()
                .expect("variant expressions always carry a value type"),
            self.shell.effects().clone(),
        );
        Ok(Self {
            shell,
            owner,
            selected_ordinal: self.selected_ordinal,
        })
    }

    pub(crate) fn try_new(
        shell: PreparedExpressionShell,
        owner: PreparedVariantOwnerSeed<PreparedEffects>,
        selected_ordinal: u32,
    ) -> Option<Self> {
        if shell.value_type() != Some(&owner.ty()) {
            return None;
        }
        owner
            .cases()
            .get(usize::try_from(selected_ordinal).ok()?)
            .filter(|case| case.ordinal() == selected_ordinal)?;
        Some(Self {
            shell,
            owner,
            selected_ordinal,
        })
    }

    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }

    pub(crate) const fn owner(&self) -> &PreparedVariantOwnerSeed<PreparedEffects> {
        &self.owner
    }

    pub(crate) const fn selected_ordinal(&self) -> u32 {
        self.selected_ordinal
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        PreparedExpressionShell,
        PreparedVariantOwnerSeed<PreparedEffects>,
        u32,
    ) {
        (self.shell, self.owner, self.selected_ordinal)
    }
}

/// One project nominal root awaiting joint effect and definition sealing.
/// Owns the nominal root so visitors can borrow it without copying arguments.
/// This phase carries no canonical identity or semantic definition seal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedProjectNominal {
    ty: TypeKind<PreparedEffects>,
}

impl PreparedProjectNominal {
    pub(crate) fn new(nominal: crate::types::ProjectNominalType<PreparedEffects>) -> Self {
        Self {
            ty: TypeKind::ProjectNominal(nominal),
        }
    }

    pub(crate) fn nominal(&self) -> &crate::types::ProjectNominalType<PreparedEffects> {
        let TypeKind::ProjectNominal(nominal) = &self.ty else {
            unreachable!("a prepared project nominal owns its exact nominal root")
        };
        nominal
    }

    pub(crate) fn ty(&self) -> &TypeKind<PreparedEffects> {
        &self.ty
    }

    pub(crate) fn declaration(
        &self,
    ) -> &arcweft_lang_hir::symbol::nominal::ProjectNominalDeclarationId {
        self.nominal().declaration()
    }

    pub(crate) fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        visitor(&self.ty)
    }
}

/// Source-selected field schemas waiting for final nominal/field admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedProjectFieldSelection {
    pub(super) nominal: PreparedProjectNominal,
    pub(super) declaration_ordinal: u32,
    pub(super) field_type: TypeKind<PreparedEffects>,
    pub(super) diagnostic_name: HirName,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedProjectFieldExpression {
    shell: PreparedExpressionShell,
    mutable_base: Option<LocalId>,
    receiver: super::CheckedFieldReceiver,
    fields: Vec<PreparedProjectFieldSelection>,
}
impl PreparedProjectFieldExpression {
    pub(crate) fn new(
        shell: PreparedExpressionShell,
        nominal: PreparedProjectNominal,
        mutable_base: Option<LocalId>,
        receiver: super::CheckedFieldReceiver,
        declaration_ordinal: u32,
        field_type: TypeKind<PreparedEffects>,
        diagnostic_name: HirName,
    ) -> Self {
        Self {
            shell,
            mutable_base,
            receiver,
            fields: vec![PreparedProjectFieldSelection {
                nominal,
                declaration_ordinal,
                field_type,
                diagnostic_name,
            }],
        }
    }
    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }
    pub(crate) const fn mutable_base(&self) -> Option<LocalId> {
        self.mutable_base
    }
    pub(crate) const fn receiver(&self) -> super::CheckedFieldReceiver {
        self.receiver
    }
    pub(crate) fn declaration_fields(
        &self,
    ) -> impl DoubleEndedIterator<
        Item = (
            &arcweft_lang_hir::symbol::nominal::ProjectNominalDeclarationId,
            u32,
        ),
    > {
        self.fields
            .iter()
            .map(|field| (field.nominal.declaration(), field.declaration_ordinal))
    }
    pub(crate) fn field_type(&self) -> &TypeKind<PreparedEffects> {
        &self
            .fields
            .last()
            .expect("prepared field path is nonempty")
            .field_type
    }
    pub(crate) fn into_fields(self) -> Vec<PreparedProjectFieldSelection> {
        self.fields
    }
    pub(crate) fn prepend(mut self, mut fields: Vec<PreparedProjectFieldSelection>) -> Self {
        fields.append(&mut self.fields);
        self.fields = fields;
        self
    }
    pub(crate) fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        self.shell.visit_types(visitor)?;
        for field in &self.fields {
            field.nominal.visit_types(visitor)?;
            visitor(&field.field_type)?;
        }
        Ok(())
    }
    pub(crate) fn into_parts(
        self,
    ) -> (
        PreparedExpressionShell,
        super::CheckedFieldReceiver,
        Vec<PreparedProjectFieldSelection>,
    ) {
        (self.shell, self.receiver, self.fields)
    }
}

/// One project-nominal type value awaiting the single project-wide semantic
/// catalog seal.
///
/// A type value is semantic-only: it has the meta-type of its exact nominal,
/// carries no effects, and must not be represented as a checked resolution
/// before the catalog owner has issued its semantic-definition digest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedProjectNominalTypeValueExpression {
    shell: PreparedExpressionShell,
    nominal: PreparedProjectNominal,
}

impl PreparedProjectNominalTypeValueExpression {
    pub(crate) fn try_new(
        nominal: PreparedProjectNominal,
        meta_type: TypeKind<PreparedEffects>,
    ) -> Option<Self> {
        // This verifies the same retained operational root, not semantic equality.
        if !matches!(&meta_type, TypeKind::MetaType(inner) if inner.as_ref() == nominal.ty()) {
            return None;
        }
        Some(Self {
            shell: PreparedExpressionShell::value(
                meta_type,
                CheckedTypeSelection::Expected,
                EffectSet::new(),
            ),
            nominal,
        })
    }

    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }

    pub(crate) const fn nominal(&self) -> &PreparedProjectNominal {
        &self.nominal
    }

    pub(crate) fn into_parts(self) -> (PreparedExpressionShell, PreparedProjectNominal) {
        (self.shell, self.nominal)
    }
}

/// Analyzer-owned source of one authored record value.
///
/// These generation-local owners remain cloneable while candidate
/// transactions are live. The project-wide draft seal consumes them into
/// issuer-backed stable coordinates before final publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreparedRecordValueSource {
    Expression(ExprId),
    Local(LocalId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedProjectRecordExpressionField {
    source_ordinal: u32,
    declaration_ordinal: u32,
    field_type: TypeKind<PreparedEffects>,
    source: PreparedRecordValueSource,
}

impl PreparedProjectRecordExpressionField {
    pub(crate) const fn new(
        source_ordinal: u32,
        declaration_ordinal: u32,
        field_type: TypeKind<PreparedEffects>,
        source: PreparedRecordValueSource,
    ) -> Self {
        Self {
            source_ordinal,
            declaration_ordinal,
            field_type,
            source,
        }
    }
    pub(crate) const fn source_ordinal(&self) -> u32 {
        self.source_ordinal
    }
    pub(crate) const fn declaration_ordinal(&self) -> u32 {
        self.declaration_ordinal
    }
    pub(crate) const fn field_type(&self) -> &TypeKind<PreparedEffects> {
        &self.field_type
    }
    pub(crate) const fn source(&self) -> PreparedRecordValueSource {
        self.source
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedProjectRecordExpression {
    shell: PreparedExpressionShell,
    nominal: PreparedProjectNominal,
    fields: Box<[PreparedProjectRecordExpressionField]>,
}

impl PreparedProjectRecordExpression {
    pub(crate) const fn new(
        shell: PreparedExpressionShell,
        nominal: PreparedProjectNominal,
        fields: Box<[PreparedProjectRecordExpressionField]>,
    ) -> Self {
        Self {
            shell,
            nominal,
            fields,
        }
    }
    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }
    pub(crate) const fn nominal(&self) -> &PreparedProjectNominal {
        &self.nominal
    }
    pub(crate) const fn fields(&self) -> &[PreparedProjectRecordExpressionField] {
        &self.fields
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        PreparedExpressionShell,
        PreparedProjectNominal,
        Box<[PreparedProjectRecordExpressionField]>,
    ) {
        (self.shell, self.nominal, self.fields)
    }
}

/// Prepared scalar evidence. The shell owns the exact contextual scalar type;
/// the original fact retains only source-shaped resolution/call authority and
/// any projection-dependent work that still has to pass through the C2 seal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedCompileTimeScalarExpression {
    shell: PreparedExpressionShell,
    value: CheckedCompileTimeScalar,
    original: PreparedExpressionFact,
}

impl PreparedCompileTimeScalarExpression {
    pub(crate) fn try_new(
        shell: PreparedExpressionShell,
        value: CheckedCompileTimeScalar,
        original: PreparedExpressionFact,
    ) -> Option<Self> {
        if !shell.effects().is_empty()
            || shell.effects() != original.effects()
            || matches!(original, PreparedExpressionFact::CompileTimeScalar(_))
        {
            return None;
        }
        Some(Self {
            shell,
            value,
            original,
        })
    }

    pub(crate) const fn shell(&self) -> &PreparedExpressionShell {
        &self.shell
    }

    pub(crate) const fn value(&self) -> &CheckedCompileTimeScalar {
        &self.value
    }

    pub(crate) const fn original(&self) -> &PreparedExpressionFact {
        &self.original
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        PreparedExpressionShell,
        CheckedCompileTimeScalar,
        PreparedExpressionFact,
    ) {
        (self.shell, self.value, self.original)
    }

    fn try_map_original(
        self,
        map: impl FnOnce(
            PreparedExpressionFact,
        ) -> Result<PreparedExpressionFact, FinalSemanticAnalysisError>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let (shell, value, original) = self.into_parts();
        Self::try_new(shell, value, map(original)?)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
    }
}

/// Analyzer-owned expression facts retain open types in every value-bearing
/// variant. Resolved metadata is source evidence; the joint project seal must
/// consume the value type before any checked expression can be published.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedExpressionFact {
    Resolved(super::model::PreparedResolvedExpression),
    OwnerBound(Box<PreparedOwnerBoundExpression>),
    CompileTimeScalar(Box<PreparedCompileTimeScalarExpression>),
    DialogueApplication(Box<PreparedDialogueApplication>),
    ContentApplication(Box<PreparedContentApplication>),
    Method(Box<PreparedMethodExpression>),
    Entry(Box<PreparedEntryExpression>),
    Variant(Box<PreparedVariantExpression>),
    ProjectField(Box<PreparedProjectFieldExpression>),
    ProjectRecord(Box<PreparedProjectRecordExpression>),
    ProjectNominalTypeValue(Box<PreparedProjectNominalTypeValueExpression>),
}

impl From<super::model::PreparedResolvedExpression> for PreparedExpressionFact {
    fn from(value: super::model::PreparedResolvedExpression) -> Self {
        Self::Resolved(value)
    }
}

impl From<PreparedOwnerBoundExpression> for PreparedExpressionFact {
    fn from(value: PreparedOwnerBoundExpression) -> Self {
        Self::OwnerBound(Box::new(value))
    }
}

impl From<PreparedCompileTimeScalarExpression> for PreparedExpressionFact {
    fn from(value: PreparedCompileTimeScalarExpression) -> Self {
        Self::CompileTimeScalar(Box::new(value))
    }
}

impl From<PreparedDialogueApplication> for PreparedExpressionFact {
    fn from(value: PreparedDialogueApplication) -> Self {
        Self::DialogueApplication(Box::new(value))
    }
}

impl From<PreparedContentApplication> for PreparedExpressionFact {
    fn from(value: PreparedContentApplication) -> Self {
        Self::ContentApplication(Box::new(value))
    }
}

impl From<PreparedMethodExpression> for PreparedExpressionFact {
    fn from(value: PreparedMethodExpression) -> Self {
        Self::Method(Box::new(value))
    }
}

impl From<PreparedEntryExpression> for PreparedExpressionFact {
    fn from(value: PreparedEntryExpression) -> Self {
        Self::Entry(Box::new(value))
    }
}

impl From<PreparedVariantExpression> for PreparedExpressionFact {
    fn from(value: PreparedVariantExpression) -> Self {
        Self::Variant(Box::new(value))
    }
}

impl From<PreparedProjectFieldExpression> for PreparedExpressionFact {
    fn from(value: PreparedProjectFieldExpression) -> Self {
        Self::ProjectField(Box::new(value))
    }
}

impl From<PreparedProjectRecordExpression> for PreparedExpressionFact {
    fn from(value: PreparedProjectRecordExpression) -> Self {
        Self::ProjectRecord(Box::new(value))
    }
}

impl From<PreparedProjectNominalTypeValueExpression> for PreparedExpressionFact {
    fn from(value: PreparedProjectNominalTypeValueExpression) -> Self {
        Self::ProjectNominalTypeValue(Box::new(value))
    }
}

impl PreparedExpressionFact {
    pub(super) fn refine_call_callee_type(
        &mut self,
        source: &TypeKind,
        types: &mut PublicationSourceTypes<'_, '_>,
        location: FinalCallSealLocation,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let result = match self {
            Self::Resolved(value) => value.result_mut(),
            Self::OwnerBound(value) => &mut value.shell.result,
            Self::Method(value) => &mut value.shell.result,
            Self::Entry(value) => &mut value.shell.result,
            Self::ProjectField(value) => &mut value.shell.result,
            Self::CompileTimeScalar(value) => {
                let Self::Resolved(original) = &mut value.original else {
                    return Err(FinalSemanticAnalysisError::UnsealedPreparedC2Owner);
                };
                original.result_mut()
            }
            Self::DialogueApplication(_)
            | Self::ContentApplication(_)
            | Self::Variant(_)
            | Self::ProjectRecord(_)
            | Self::ProjectNominalTypeValue(_) => {
                return Err(FinalSemanticAnalysisError::UnsealedPreparedC2Owner);
            }
        };
        result.refine_call_type(source, types, location)
    }

    pub(super) fn with_sealed_call_result(
        self,
        owner: ExprId,
        source: &TypeKind,
        effects: EffectSet,
        resolution: CheckedExpressionResolution,
        types: &mut PublicationSourceTypes<'_, '_>,
        location: FinalCallSealLocation,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        match self {
            Self::Resolved(value) => Ok(value
                .with_sealed_application(owner, source, effects, resolution, types, location)?
                .into()),
            Self::CompileTimeScalar(value) => Ok(value
                .try_map_original(|original| {
                    original.with_sealed_call_result(
                        owner, source, effects, resolution, types, location,
                    )
                })?
                .into()),
            _ => Err(FinalSemanticAnalysisError::WrongPayloadFamily),
        }
    }

    pub(super) fn visit_canonical_types<E>(
        &self,
        visitor: &mut impl FnMut(&TypeKind) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Resolved(value) => value.visit_canonical_metadata_types(visitor),
            Self::CompileTimeScalar(value) => value.original().visit_canonical_types(visitor),
            Self::OwnerBound(value) => {
                if let Some(body) = self.implicit_body_expression() {
                    body.visit_canonical_types(visitor)?;
                }
                if let PreparedOwnerBoundResolution::ImplicitNominalBody { identity, .. } =
                    value.resolution()
                {
                    identity.visit_types(visitor)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) fn project_record_body(&self) -> Option<&PreparedProjectRecordExpression> {
        match self.implicit_body_expression().unwrap_or(self) {
            Self::ProjectRecord(record) => Some(record),
            _ => None,
        }
    }

    /// Attach the completed use to the fact whose source was supplied to the
    /// specialization application. The caller authenticates that source
    /// against the completed component before this local state transition.
    pub(crate) fn with_function_specialization<C: TypeProjectionControl>(
        mut self,
        owner: ExprId,
        witness: Arc<CheckedFunctionSpecialization>,
        control: &mut C,
    ) -> Result<Self, FunctionSpecializationSealFailure<C::Error>> {
        let result = match &mut self {
            Self::Resolved(value) => {
                value.attach_function_use(owner, witness, control)?;
                return Ok(self);
            }
            Self::OwnerBound(value) => &mut value.shell.result,
            Self::Method(value) => &mut value.shell.result,
            Self::Entry(value) => &mut value.shell.result,
            Self::ProjectField(value) => &mut value.shell.result,
            Self::CompileTimeScalar(_)
            | Self::DialogueApplication(_)
            | Self::ContentApplication(_)
            | Self::Variant(_)
            | Self::ProjectRecord(_)
            | Self::ProjectNominalTypeValue(_) => {
                return Err(CallConstraintInvariant::PreparedFunctionTypeMismatch.into());
            }
        };
        result.attach_function_use(owner, witness, control)?;
        Ok(self)
    }

    pub(super) fn implicit_body_expression(&self) -> Option<&Self> {
        let Self::OwnerBound(value) = self else {
            return None;
        };
        match value.resolution() {
            PreparedOwnerBoundResolution::ImplicitCallable(callable) => {
                Some(callable.body().expression())
            }
            PreparedOwnerBoundResolution::ImplicitNominalBody { body, .. } => Some(body),
            _ => None,
        }
    }

    pub(super) fn implicit_callable(&self) -> Option<&PreparedImplicitCallable> {
        let Self::OwnerBound(value) = self else {
            return None;
        };
        let PreparedOwnerBoundResolution::ImplicitCallable(callable) = value.resolution() else {
            return None;
        };
        Some(callable)
    }

    pub(crate) const fn implicit_parameter_owner(&self) -> Option<ExprId> {
        if let Self::OwnerBound(value) = self
            && let PreparedOwnerBoundResolution::ImplicitParameter(parameter) = value.resolution()
        {
            return Some(parameter.callable());
        }
        None
    }

    pub(crate) fn carrier_block(&self) -> Option<&super::CheckedCarrierBlock<PreparedEffects>> {
        match self {
            Self::Resolved(value) => value.carrier_block(),
            Self::OwnerBound(value) => match value.resolution() {
                PreparedOwnerBoundResolution::ImplicitCallable(callable) => {
                    callable.body().expression().carrier_block()
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn prepared_try(&self) -> Option<&PreparedTry> {
        let Self::OwnerBound(value) = self else {
            return None;
        };
        let PreparedOwnerBoundResolution::Try(tried) = value.resolution() else {
            return None;
        };
        Some(tried)
    }

    pub(super) fn try_propagation(
        &self,
    ) -> Option<(TryDestination<'_>, &CheckedTryCarrier<PreparedEffects>)> {
        let tried = self.prepared_try()?;
        let destination = match tried.boundary() {
            PreparedTryBoundary::Infallible => return None,
            PreparedTryBoundary::CarrierBlock { lookup_owner } => {
                TryDestination::CarrierBlock(*lookup_owner)
            }
            PreparedTryBoundary::ExplicitFunctionSite { lookup_owner, .. } => {
                TryDestination::ExplicitFunctionSite(*lookup_owner)
            }
            PreparedTryBoundary::ImplicitFunctionSite { lookup_owner, .. } => {
                TryDestination::ImplicitFunctionSite(*lookup_owner)
            }
            PreparedTryBoundary::Thread { lookup_owner, .. } => {
                TryDestination::Thread(*lookup_owner)
            }
            PreparedTryBoundary::Callable { declaration, .. } => {
                TryDestination::Declaration(Cow::Borrowed(declaration))
            }
        };
        Some((destination, tried.carrier()))
    }

    pub(crate) fn try_carrier(&self) -> Option<&CheckedTryCarrier<PreparedEffects>> {
        self.prepared_try().map(PreparedTry::carrier)
    }

    pub(crate) fn supports_place_access(&self) -> bool {
        match self {
            Self::Resolved(value) => value.mutable_place().is_some(),
            Self::ProjectField(field) => field.mutable_base.is_some(),
            _ => false,
        }
    }

    /// Returns the execution-local use represented directly by this prepared
    /// expression fact.
    ///
    /// Only a completed fact with a direct `Value(Local)` resolution is an
    /// execution use. In particular, this does not unwrap
    /// `CompileTimeScalar`'s retained source fact.
    pub(crate) const fn execution_local_use(&self) -> Option<LocalId> {
        match self {
            Self::Resolved(value) => value.execution_local_use(),
            Self::OwnerBound(_)
            | Self::CompileTimeScalar(_)
            | Self::DialogueApplication(_)
            | Self::ContentApplication(_)
            | Self::Method(_)
            | Self::Entry(_)
            | Self::Variant(_)
            | Self::ProjectField(_)
            | Self::ProjectRecord(_)
            | Self::ProjectNominalTypeValue(_) => None,
        }
    }

    /// Runtime value type contributed by this prepared expression, if any.
    /// Semantic-only scalar/type/callee facts and non-value content carriers
    /// remain available to semantic sealing but cannot seed runtime nominal
    /// projection.
    pub(crate) const fn runtime_value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        match self {
            Self::OwnerBound(value) => value.shell().value_type(),
            Self::CompileTimeScalar(_) | Self::DialogueApplication(_) | Self::Method(_) => None,
            Self::ContentApplication(value) => match value.emission() {
                PreparedContentEmission::ContentResult => value.shell().value_type(),
                PreparedContentEmission::ObjectSpan(_)
                | PreparedContentEmission::LanguageCallable(_) => None,
            },
            Self::Resolved(value) => match value.execution_plan() {
                Some(plan) => match plan.value() {
                    super::CheckedRuntimeValueDisposition::Retain => value.value_type(),
                    super::CheckedRuntimeValueDisposition::Omit => None,
                },
                None => None,
            },
            Self::Entry(value) => value.shell().value_type(),
            Self::Variant(value) => value.shell().value_type(),
            Self::ProjectField(value) => value.shell().value_type(),
            Self::ProjectRecord(value) => value.shell().value_type(),
            Self::ProjectNominalTypeValue(_) => None,
        }
    }

    const fn result(&self) -> &PreparedExpressionResult {
        match self {
            Self::Resolved(value) => value.result(),
            Self::OwnerBound(value) => value.shell().result(),
            Self::CompileTimeScalar(value) => value.shell().result(),
            Self::DialogueApplication(value) => value.shell().result(),
            Self::ContentApplication(value) => value.shell().result(),
            Self::Method(value) => value.shell().result(),
            Self::Entry(value) => value.shell().result(),
            Self::Variant(value) => value.shell().result(),
            Self::ProjectField(value) => value.shell().result(),
            Self::ProjectRecord(value) => value.shell().result(),
            Self::ProjectNominalTypeValue(value) => value.shell().result(),
        }
    }

    pub(crate) const fn value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        self.result().value_type()
    }

    /// The producer's type before a particular function value is specialized.
    pub(crate) const fn source_value_type(&self) -> Option<&TypeKind<PreparedEffects>> {
        self.result().source_value_type()
    }

    pub(crate) fn function_specialization(&self) -> Option<&Arc<CheckedFunctionSpecialization>> {
        self.result().function_specialization()
    }

    /// Continuation supplied by the accepted result grammar, independently
    /// of whether this expression publishes a runtime value. An unavailable
    /// checked expression grants no continuation evidence.
    pub(crate) fn normal_continuation(&self) -> Option<super::completion::NormalContinuation> {
        super::completion::NormalContinuation::from_prepared_result(self.result())
    }

    pub(crate) const fn type_selection(&self) -> Option<CheckedTypeSelection> {
        self.result().type_selection()
    }

    pub(crate) fn required_type_selection(
        &self,
        owner: ExprId,
    ) -> Result<CheckedTypeSelection, super::FinalSemanticAnalysisError> {
        self.type_selection()
            .ok_or(super::FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })
    }

    pub(crate) const fn effects(&self) -> &EffectSet {
        match self {
            Self::Resolved(value) => value.effects(),
            Self::OwnerBound(value) => value.effects(),
            Self::CompileTimeScalar(value) => value.shell().effects(),
            Self::DialogueApplication(value) => value.shell().effects(),
            Self::ContentApplication(value) => value.shell().effects(),
            Self::Method(value) => value.shell().effects(),
            Self::Entry(value) => value.shell().effects(),
            Self::Variant(value) => value.shell().effects(),
            Self::ProjectField(value) => value.shell().effects(),
            Self::ProjectRecord(value) => value.shell().effects(),
            Self::ProjectNominalTypeValue(value) => value.shell().effects(),
        }
    }

    pub(crate) const fn resolved(&self) -> Option<&super::model::PreparedResolvedExpression> {
        match self {
            Self::Resolved(value) => Some(value),
            Self::OwnerBound(_) => None,
            Self::CompileTimeScalar(_) => None,
            Self::Method(_)
            | Self::DialogueApplication(_)
            | Self::ContentApplication(_)
            | Self::Entry(_)
            | Self::Variant(_)
            | Self::ProjectField(_)
            | Self::ProjectRecord(_)
            | Self::ProjectNominalTypeValue(_) => None,
        }
    }

    /// Returns the dedicated pre-C2 project-nominal type-value carrier.
    ///
    /// This accessor intentionally does not expose it through
    /// [`Self::checked_resolution`]: the final `TypeValue` resolution exists
    /// only after the nominal semantic catalog has issued its opaque digest.
    pub(crate) const fn project_nominal_type_value(
        &self,
    ) -> Option<&PreparedProjectNominalTypeValueExpression> {
        match self {
            Self::ProjectNominalTypeValue(value) => Some(value),
            Self::Resolved(_)
            | Self::OwnerBound(_)
            | Self::CompileTimeScalar(_)
            | Self::DialogueApplication(_)
            | Self::ContentApplication(_)
            | Self::Method(_)
            | Self::Entry(_)
            | Self::Variant(_)
            | Self::ProjectField(_)
            | Self::ProjectRecord(_) => None,
        }
    }

    pub(crate) fn into_resolved(self) -> Result<super::model::PreparedResolvedExpression, Self> {
        match self {
            Self::Resolved(value) => Ok(value),
            Self::OwnerBound(value) => Err(Self::OwnerBound(value)),
            Self::CompileTimeScalar(value) => {
                let (shell, scalar, original) = value.into_parts();
                let Some((value, effects)) = shell.clone().into_value_parts() else {
                    return Err(Self::from(PreparedCompileTimeScalarExpression {
                        shell,
                        value: scalar,
                        original,
                    }));
                };
                match original.into_resolved() {
                    Ok(complete) => {
                        let resolution = CheckedExpressionResolution::CompileTimeScalar(
                            super::CheckedCompileTimeScalarExpression::new(
                                scalar,
                                complete.resolution().clone(),
                            ),
                        );
                        Ok(super::model::PreparedResolvedExpression::typed_value(
                            value, effects, resolution,
                        ))
                    }
                    Err(original) => Err(Self::from(PreparedCompileTimeScalarExpression {
                        shell,
                        value: scalar,
                        original,
                    })),
                }
            }
            Self::DialogueApplication(value) => Err(Self::DialogueApplication(value)),
            Self::ContentApplication(value) => Err(Self::ContentApplication(value)),
            Self::Method(value) => Err(Self::Method(value)),
            Self::Entry(value) => Err(Self::Entry(value)),
            Self::Variant(value) => Err(Self::Variant(value)),
            Self::ProjectField(value) => Err(Self::ProjectField(value)),
            Self::ProjectRecord(value) => Err(Self::ProjectRecord(value)),
            Self::ProjectNominalTypeValue(value) => Err(Self::ProjectNominalTypeValue(value)),
        }
    }

    pub(crate) const fn checked_resolution(&self) -> Option<&CheckedExpressionResolution> {
        match self {
            Self::Resolved(value) => Some(value.resolution()),
            Self::OwnerBound(_) => None,
            Self::CompileTimeScalar(value) => value.original().checked_resolution(),
            Self::DialogueApplication(_)
            | Self::ContentApplication(_)
            | Self::Method(_)
            | Self::Entry(_)
            | Self::Variant(_)
            | Self::ProjectField(_)
            | Self::ProjectRecord(_)
            | Self::ProjectNominalTypeValue(_) => None,
        }
    }

    pub(crate) fn structural_call_disposition(
        &self,
    ) -> arcweft_lang_hir::project::HirSelectedCallExpressionDisposition {
        use arcweft_lang_hir::project::HirSelectedCallExpressionDisposition;
        match self.checked_resolution() {
            Some(CheckedExpressionResolution::LifetimePromotion(request)) => {
                HirSelectedCallExpressionDisposition::LifetimeReceiver {
                    receiver: request.receiver(),
                }
            }
            Some(CheckedExpressionResolution::LifetimeOutlives(relation)) => {
                HirSelectedCallExpressionDisposition::LifetimeReceiver {
                    receiver: relation.receiver(),
                }
            }
            _ => HirSelectedCallExpressionDisposition::Structural,
        }
    }

    /// Value creation remains latent in both the owner-bound and completed
    /// phases. Absence of a completed resolution never authorizes execution
    /// of the implicit callable's body.
    pub(crate) fn creates_implicit_callable(&self) -> bool {
        match self {
            Self::OwnerBound(value) => matches!(
                value.resolution(),
                PreparedOwnerBoundResolution::ImplicitCallable(_)
                    | PreparedOwnerBoundResolution::ImplicitNominalBody { .. }
            ),
            Self::CompileTimeScalar(value) => value.original().creates_implicit_callable(),
            _ => matches!(
                self.checked_resolution(),
                Some(CheckedExpressionResolution::ImplicitCallable(_))
            ),
        }
    }

    /// A direct nominal field place reads its base through the selected field
    /// expression. The retained path child is source/type evidence, not a
    /// second transfer of that same local.
    pub(crate) fn inspection_receiver(&self) -> Option<super::CheckedFieldReceiver> {
        match self {
            Self::Resolved(value) => value.inspection_receiver(),
            Self::CompileTimeScalar(value) => value.original().inspection_receiver(),
            _ => None,
        }
    }

    pub(crate) fn inspection_root(
        &self,
        source: impl Fn(ExprId) -> Option<super::CheckedFieldReceiver>,
    ) -> Option<LocalId> {
        self.inspection_receiver()?.local_root(source)
    }

    pub(crate) fn local_place_source(&self) -> Option<super::CheckedFieldReceiver> {
        match self {
            Self::ProjectField(field) => Some(field.receiver()),
            Self::Resolved(value) => value.local_place_source(),
            Self::CompileTimeScalar(value) => value.original().local_place_source(),
            _ => None,
        }
    }

    pub(crate) fn field_root(
        &self,
        source: impl Fn(ExprId) -> Option<super::CheckedFieldReceiver>,
    ) -> Option<LocalId> {
        match self {
            Self::ProjectField(field) => field.receiver().local_root(source),
            Self::Resolved(value) => value.field_root(source),
            Self::CompileTimeScalar(value) => value.original().field_root(source),
            _ => None,
        }
    }

    pub(crate) const fn is_variant_expression(&self) -> bool {
        matches!(self, Self::Variant(_))
            || matches!(
                self.checked_resolution(),
                Some(CheckedExpressionResolution::Variant(_))
            )
    }

    pub(crate) const fn select_target_disposition(
        &self,
    ) -> Option<arcweft_lang_hir::project::HirSelectedSelectTargetDisposition> {
        if matches!(self, Self::Variant(_)) {
            Some(arcweft_lang_hir::project::HirSelectedSelectTargetDisposition::StaticQualifier)
        } else if let Some(resolution) = self.checked_resolution() {
            resolution.select_target_disposition()
        } else {
            None
        }
    }

    pub(crate) fn reusable_for_parametric_expectation(
        &self,
        expected: &TypeKind<PreparedEffects>,
    ) -> bool {
        let Some(value_type) = self.value_type() else {
            return false;
        };
        // A cache hit preserves the original expectation. Different live
        // terms must go back through the owning candidate relation even when
        // their shapes are identical.
        self.type_selection() != Some(CheckedTypeSelection::Expected) || value_type == expected
    }

    pub(crate) fn checked_call_site(
        &self,
        owner: ExprId,
    ) -> Option<crate::callable::CheckedCallSite> {
        match self.checked_resolution() {
            Some(resolution) => resolution.checked_call_site(owner),
            None => match self {
                Self::OwnerBound(value) => value.checked_call_site(owner),
                Self::CompileTimeScalar(value) => value.original().checked_call_site(owner),
                Self::DialogueApplication(_) => Some(
                    crate::callable::CheckedCallSite::AttachedContentApplication {
                        expression: owner,
                        family:
                            crate::callable::CheckedAttachedContentApplicationFamily::DialogueLine,
                    },
                ),
                Self::ContentApplication(_) => Some(
                    crate::callable::CheckedCallSite::AttachedContentApplication {
                        expression: owner,
                        family:
                            crate::callable::CheckedAttachedContentApplicationFamily::ContentCall,
                    },
                ),
                Self::Resolved(_)
                | Self::Method(_)
                | Self::Entry(_)
                | Self::Variant(_)
                | Self::ProjectField(_)
                | Self::ProjectRecord(_)
                | Self::ProjectNominalTypeValue(_) => None,
            },
        }
    }

    pub(crate) const fn selected_postfix_candidate(&self) -> Option<ExprId> {
        match self {
            Self::Resolved(value) => value.selected_postfix_candidate(),
            Self::OwnerBound(_) => None,
            Self::CompileTimeScalar(value) => value.original().selected_postfix_candidate(),
            Self::DialogueApplication(_)
            | Self::ContentApplication(_)
            | Self::Method(_)
            | Self::Entry(_)
            | Self::Variant(_)
            | Self::ProjectField(_)
            | Self::ProjectRecord(_)
            | Self::ProjectNominalTypeValue(_) => None,
        }
    }

    /// Visit the types that can still carry terms of the original effect graph.
    pub(crate) fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Resolved(value) => value.visit_prepared_types(visitor),
            Self::OwnerBound(value) => value.visit_types(visitor),
            Self::CompileTimeScalar(value) => {
                value.shell().visit_types(visitor)?;
                value.original().visit_types(visitor)
            }
            Self::DialogueApplication(value) => {
                value.shell().visit_types(visitor)?;
                visitor(value.line_result())
            }
            Self::ContentApplication(value) => value.shell().visit_types(visitor),
            Self::Method(value) => value.shell().visit_types(visitor),
            Self::Entry(value) => value.shell().visit_types(visitor),
            Self::Variant(value) => {
                value.shell().visit_types(visitor)?;
                value.owner().visit_payload_types(visitor)
            }
            Self::ProjectField(value) => value.visit_types(visitor),
            Self::ProjectRecord(value) => {
                value.shell().visit_types(visitor)?;
                value.nominal().visit_types(visitor)?;
                for field in value.fields() {
                    visitor(field.field_type())?;
                }
                Ok(())
            }
            Self::ProjectNominalTypeValue(value) => {
                value.shell().visit_types(visitor)?;
                value.nominal().visit_types(visitor)
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedVariantPattern {
    ty: TypeKind<PreparedEffects>,
    owner: PreparedVariantOwnerSeed<PreparedEffects>,
    selected_ordinal: u32,
}

impl PreparedVariantPattern {
    pub(crate) fn try_new(
        ty: TypeKind<PreparedEffects>,
        owner: PreparedVariantOwnerSeed<PreparedEffects>,
        selected_ordinal: u32,
    ) -> Option<Self> {
        if ty != owner.ty() {
            return None;
        }
        owner
            .cases()
            .get(usize::try_from(selected_ordinal).ok()?)
            .filter(|case| case.ordinal() == selected_ordinal)?;
        Some(Self {
            ty,
            owner,
            selected_ordinal,
        })
    }
    pub(crate) const fn ty(&self) -> &TypeKind<PreparedEffects> {
        &self.ty
    }
    pub(crate) const fn owner(&self) -> &PreparedVariantOwnerSeed<PreparedEffects> {
        &self.owner
    }
    pub(crate) fn into_parts(
        self,
    ) -> (
        TypeKind<PreparedEffects>,
        PreparedVariantOwnerSeed<PreparedEffects>,
        u32,
    ) {
        (self.ty, self.owner, self.selected_ordinal)
    }
}

/// Analyzer-owned source of one authored record-pattern field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreparedRecordPatternSource {
    Pattern(PatternId),
    Binding(LocalId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreparedRecordPatternRest {
    Absent,
    Ignore,
    Binding(LocalId),
}

/// A declaration-ordered coordinate in the prepared record owner's schema.
/// Stable field identities are issued only by the consuming final seal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PreparedRecordPatternFieldCoordinate(u32);

impl PreparedRecordPatternFieldCoordinate {
    pub(crate) const fn new(declaration_ordinal: u32) -> Self {
        Self(declaration_ordinal)
    }
    pub(crate) const fn declaration_ordinal(self) -> u32 {
        self.0
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedRecordPatternField {
    source_ordinal: u32,
    coordinate: PreparedRecordPatternFieldCoordinate,
    field_type: TypeKind<PreparedEffects>,
    source: PreparedRecordPatternSource,
}

impl PreparedRecordPatternField {
    pub(crate) const fn new(
        source_ordinal: u32,
        coordinate: PreparedRecordPatternFieldCoordinate,
        field_type: TypeKind<PreparedEffects>,
        source: PreparedRecordPatternSource,
    ) -> Self {
        Self {
            source_ordinal,
            coordinate: coordinate,
            field_type,
            source,
        }
    }
    pub(crate) const fn source_ordinal(&self) -> u32 {
        self.source_ordinal
    }
    pub(crate) const fn coordinate(&self) -> PreparedRecordPatternFieldCoordinate {
        self.coordinate
    }
    pub(crate) const fn field_type(&self) -> &TypeKind<PreparedEffects> {
        &self.field_type
    }
    pub(crate) const fn source(&self) -> PreparedRecordPatternSource {
        self.source
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        u32,
        PreparedRecordPatternFieldCoordinate,
        TypeKind<PreparedEffects>,
        PreparedRecordPatternSource,
    ) {
        (
            self.source_ordinal,
            self.coordinate,
            self.field_type,
            self.source,
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedRecordPatternOwner {
    Project(PreparedProjectNominal),
    Environment {
        record: AcceptedEnvironmentRecord,
    },
    VariantPayload {
        payload: crate::types::VariantPayloadType<PreparedEffects>,
        field_count: u32,
    },
}

impl PreparedRecordPatternOwner {
    pub(crate) const fn project_nominal(&self) -> Option<&PreparedProjectNominal> {
        match self {
            Self::Project(nominal) => Some(nominal),
            Self::Environment { .. } | Self::VariantPayload { .. } => None,
        }
    }

    pub(crate) const fn field_count(&self) -> Option<u32> {
        match self {
            Self::Project(_) => None,
            Self::Environment { record } => Some(record.field_count()),
            Self::VariantPayload { field_count, .. } => Some(*field_count),
        }
    }

    pub(crate) fn variant_payload(
        payload: crate::types::VariantPayloadType<PreparedEffects>,
    ) -> Option<Self> {
        let fields = payload.shape().record_fields()?;
        let field_count = u32::try_from(fields.len()).ok()?;
        Some(Self::VariantPayload {
            payload,
            field_count,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedRecordPattern {
    ty: TypeKind<PreparedEffects>,
    owner: PreparedRecordPatternOwner,
    fields: Box<[PreparedRecordPatternField]>,
    rest: PreparedRecordPatternRest,
}

impl PreparedRecordPattern {
    pub(crate) fn try_new(
        ty: TypeKind<PreparedEffects>,
        owner: PreparedRecordPatternOwner,
        fields: Box<[PreparedRecordPatternField]>,
        rest: PreparedRecordPatternRest,
    ) -> Option<Self> {
        // Preparation validates inventory shape. Root, field, source, and rest
        // type agreement remains an obligation of joint completion and C2 seal.
        if owner.field_count().is_some_and(|field_count| {
            usize::try_from(field_count).ok().is_none_or(|field_count| {
                fields.len() > field_count
                    || (matches!(rest, PreparedRecordPatternRest::Absent)
                        && fields.len() != field_count)
            })
        }) {
            return None;
        }
        Some(Self {
            ty,
            owner,
            fields,
            rest,
        })
    }
    pub(crate) const fn ty(&self) -> &TypeKind<PreparedEffects> {
        &self.ty
    }
    pub(crate) const fn owner(&self) -> &PreparedRecordPatternOwner {
        &self.owner
    }
    pub(crate) const fn fields(&self) -> &[PreparedRecordPatternField] {
        &self.fields
    }
    pub(crate) const fn rest(&self) -> PreparedRecordPatternRest {
        self.rest
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        TypeKind<PreparedEffects>,
        PreparedRecordPatternOwner,
        Box<[PreparedRecordPatternField]>,
        PreparedRecordPatternRest,
    ) {
        (self.ty, self.owner, self.fields, self.rest)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedPatternFact {
    Resolved(super::model::PreparedResolvedPattern),
    TypedBinding(PreparedTypedBindingPattern),
    Variant(PreparedVariantPattern),
    Record(PreparedRecordPattern),
}

impl From<super::model::PreparedResolvedPattern> for PreparedPatternFact {
    fn from(value: super::model::PreparedResolvedPattern) -> Self {
        Self::Resolved(value)
    }
}

impl PreparedPatternFact {
    pub(crate) const fn ty(&self) -> &TypeKind<PreparedEffects> {
        match self {
            Self::Resolved(value) => value.ty(),
            Self::TypedBinding(value) => value.ty(),
            Self::Variant(value) => value.ty(),
            Self::Record(value) => value.ty(),
        }
    }

    pub(crate) fn into_resolved(self) -> Result<super::model::PreparedResolvedPattern, Self> {
        match self {
            Self::Resolved(value) => Ok(value),
            other => Err(other),
        }
    }

    pub(crate) fn visit_types<'a, E>(
        &'a self,
        visitor: &mut impl FnMut(&'a TypeKind<PreparedEffects>) -> Result<(), E>,
    ) -> Result<(), E> {
        visitor(self.ty())?;
        match self {
            Self::Resolved(_) | Self::TypedBinding(_) => Ok(()),
            Self::Variant(value) => value.owner().visit_payload_types(visitor),
            Self::Record(value) => {
                match value.owner() {
                    PreparedRecordPatternOwner::Project(nominal) => nominal.visit_types(visitor)?,
                    PreparedRecordPatternOwner::VariantPayload { payload, .. } => {
                        visitor(payload.owner_type())?;
                        payload.shape().visit_types(visitor)?;
                    }
                    PreparedRecordPatternOwner::Environment { .. } => {}
                }
                for field in value.fields() {
                    visitor(field.field_type())?;
                }
                Ok(())
            }
        }
    }
}
