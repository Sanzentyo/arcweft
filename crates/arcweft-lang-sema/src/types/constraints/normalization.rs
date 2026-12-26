//! Canonical type projection, path normalization, and equality.

use crate::types::PreparedEffects;

use super::ConstraintSourceId;
use super::transaction::{ConstraintInferenceBranch, ConstraintOperand};

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use super::super::{ArrayLength, GenericConstReference, GenericTypeReference, TypeKind};
use super::application::ConstraintApplicationInventory;
use super::context::{TypeConstraintAccounting, TypeConstraintContext};
use super::{
    CheckedConstraintSourceProjection, ConstraintAcceptance, ConstraintDomain, SourceError,
    TypeConstraintAbort, TypeConstraintError, TypeConstraintInvariant, TypeConstraintRejection,
    TypeConstraintShape,
};

#[cfg(test)]
mod tests;

/// Closure phase used by the one typed projected-type visitor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConstraintClosurePolicy {
    /// Admit source type structure and scope without following active bindings.
    Validation {
        allow_omitted_effects: bool,
    },
    Hint,
    /// An owner-retained result annotation may omit function effects until
    /// the actual result has completed inference. It is never a source term.
    ResultAnnotation,
    ProjectionClosed,
    ProjectionFuture,
    /// Seal one constraint-group solution relative to its exact scope.
    /// Future-eligible atoms remain open for the next group; bindable atoms
    /// must be present in the completed solution.
    SolutionCompletion,
}

/// A kind-separated generic parameter remaining after one projection.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct RemainingConstraintParameter(super::ConstraintGenericParameterId);

impl RemainingConstraintParameter {
    pub(crate) const fn parameter(&self) -> &super::ConstraintGenericParameterId {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProjectedConstraintType {
    pub(crate) value: TypeKind<PreparedEffects>,
    pub(crate) remaining: Box<[RemainingConstraintParameter]>,
}

/// Read-only state of one path's scoped type/constant projection. Only the
/// path and its consuming normalization operation construct this view.
pub(crate) struct ConstraintProjectionView<'a, D: ConstraintDomain> {
    applications: &'a ConstraintApplicationInventory<D>,
    effects: &'a crate::effect_row::EffectConstraintEnvironment<PreparedEffects>,
    bindings: &'a BTreeMap<GenericTypeReference, ConstraintOperand<D>>,
    const_bindings: &'a BTreeMap<GenericConstReference, ConstraintOperand<D, ArrayLength>>,
}

/// A binding edge is rooted in its admitted application, including when that
/// owner is retained only by an imported lease. Raw map values never describe
/// the receiving occurrence's lexical frame.
pub(crate) struct ConstraintBindingView<'a, T> {
    pub(super) value: &'a T,
    pub(super) scope: &'a super::lexical::ConstraintLexicalScope,
}

impl<T> ConstraintBindingView<'_, T> {
    pub(crate) fn value(&self) -> &T {
        self.value
    }
    pub(crate) fn scope(&self) -> &super::super::GenericScope {
        self.scope.shape()
    }
}

impl<D: ConstraintDomain> Copy for ConstraintProjectionView<'_, D> {}

impl<D: ConstraintDomain> Clone for ConstraintProjectionView<'_, D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, D: ConstraintDomain> ConstraintProjectionView<'a, D> {
    pub(super) const fn applications(self) -> &'a ConstraintApplicationInventory<D> {
        self.applications
    }

    pub(super) const fn effects(
        self,
    ) -> &'a crate::effect_row::EffectConstraintEnvironment<PreparedEffects> {
        self.effects
    }

    pub(super) fn binding(
        self,
        parameter: &GenericTypeReference,
    ) -> Result<Option<&'a ConstraintOperand<D>>, TypeConstraintError> {
        self.bindings
            .get(parameter)
            .map(|value| {
                let parameter = parameter.clone().into();
                let scope = self.applications.binding_scope(&parameter).ok_or_else(|| {
                    TypeConstraintError::from(TypeConstraintRejection::EscapingInstantiation {
                        parameter,
                    })
                })?;
                if value.scope() != scope {
                    return Err(TypeConstraintInvariant::OriginalProducer.into());
                }
                Ok(value)
            })
            .transpose()
    }

    pub(super) fn const_binding(
        self,
        parameter: &GenericConstReference,
    ) -> Result<Option<&'a ConstraintOperand<D, ArrayLength>>, TypeConstraintError> {
        self.const_bindings
            .get(parameter)
            .map(|value| {
                let parameter = parameter.clone().into();
                let scope = self.applications.binding_scope(&parameter).ok_or_else(|| {
                    TypeConstraintError::from(TypeConstraintRejection::EscapingInstantiation {
                        parameter,
                    })
                })?;
                if value.scope() != scope {
                    return Err(TypeConstraintInvariant::OriginalProducer.into());
                }
                Ok(value)
            })
            .transpose()
    }
}

impl<D: ConstraintDomain, L> ConstraintInferenceBranch<D, L> {
    pub(crate) fn projection_view(&self) -> ConstraintProjectionView<'_, D> {
        ConstraintProjectionView {
            applications: &self.applications,
            effects: &self.effects.ambient,
            bindings: &self.bindings,
            const_bindings: &self.const_bindings,
        }
    }
}

mod alias;
pub(in crate::types) use alias::{
    ConstraintAliasResolution, resolve_const_alias, resolve_type_alias,
};

mod projection;
pub(in crate::types::constraints) use projection::ConstraintProjectionPhase;
#[cfg(test)]
pub(in crate::types::constraints) use projection::close_type_operand;
pub(in crate::types::constraints) use projection::project_const_operand;
pub(in crate::types::constraints) use projection::seal_type_operand;
mod effects;
pub(in crate::types) use effects::ConstraintClosedEffects;
pub(in crate::types::constraints) use effects::{
    BoundConstraintEffects, BranchEffectConstraints, ConstraintEffectCompletionContext,
    ConstraintEffectPrimitive, PreparedConstraintEffects,
};
pub(in crate::types::constraints) use effects::{
    ConstraintClosedEffectHeader, ConstraintEffectProjection, ConstraintProjectedEffectHeader,
};
use projection::project_array_length;
pub(super) use projection::project_type;
#[cfg(test)]
use projection::project_type_inner;
#[cfg(test)]
pub(in crate::types::constraints) use projection::{project_closed_operand, project_closed_type};

pub(crate) fn const_occurs_in<A, D>(
    value: &ArrayLength,
    parameter: &GenericConstReference,
    view: ConstraintProjectionView<'_, D>,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<bool, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    let mut current = value;
    let mut visited = BTreeSet::new();
    loop {
        context.enter_node()?;
        let ArrayLength::Generic(candidate) = current else {
            return match current {
                ArrayLength::Const(_) => Ok(false),
                ArrayLength::Error(_) | ArrayLength::Inferred => {
                    Err(TypeConstraintRejection::UnresolvedType.into())
                }
                ArrayLength::Generic(_) => unreachable!("generic handled above"),
            };
        };
        if candidate == parameter {
            return Ok(true);
        }
        if !visited.insert(candidate.clone()) {
            return Ok(false);
        }
        let Some(bound) = view.const_binding(candidate)? else {
            return Ok(false);
        };
        // Constant occurs detection depends on inference identities, never on
        // de Bruijn indices. Bound formals are rigid and cannot be this key.
        current = bound.value();
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct KeyedConstraintProjection<A, P> {
    key: Arc<P>,
    value: CompletedProjectionValue,
    source: Option<super::completion::CompletedProjectionAddress<A, P>>,
    input: Option<super::solution::CompletedConstraintType>,
}

#[derive(Debug, Eq, PartialEq)]
enum CompletedProjectionValue {
    Canonical(super::solution::CompletedConstraintType),
    Retained(
        super::solution::CompletedConstraintType<crate::types::effect_domain::RetainedEffects>,
    ),
}

impl<A, P> KeyedConstraintProjection<A, P> {
    pub(super) fn new(key: Arc<P>, value: super::solution::CompletedConstraintType) -> Self {
        Self {
            key,
            value: CompletedProjectionValue::Canonical(value),
            source: None,
            input: None,
        }
    }

    pub(super) fn retained(
        key: Arc<P>,
        value: super::solution::CompletedConstraintType<
            crate::types::effect_domain::RetainedEffects,
        >,
    ) -> Self {
        Self {
            key,
            value: CompletedProjectionValue::Retained(value),
            source: None,
            input: None,
        }
    }

    pub(super) fn with_source(
        mut self,
        source: Option<super::completion::CompletedProjectionAddress<A, P>>,
        input: Option<super::solution::CompletedConstraintType>,
    ) -> Self {
        self.source = source;
        self.input = input;
        self
    }

    pub(crate) fn input_type(&self) -> Option<super::super::ScopedTypeView<'_>> {
        self.input
            .as_ref()
            .map(super::solution::CompletedConstraintType::view)
    }

    pub(crate) fn has_exact_input_match(&self) -> bool {
        match &self.value {
            CompletedProjectionValue::Canonical(value) => self.input.as_ref() == Some(value),
            CompletedProjectionValue::Retained(_) => false,
        }
    }

    pub(super) const fn source(
        &self,
    ) -> Option<&super::completion::CompletedProjectionAddress<A, P>> {
        self.source.as_ref()
    }

    pub(crate) fn key(&self) -> &P {
        &self.key
    }

    pub(crate) fn canonical_value(&self) -> Option<super::super::ScopedTypeView<'_>> {
        match &self.value {
            CompletedProjectionValue::Canonical(value) => Some(value.view()),
            CompletedProjectionValue::Retained(_) => None,
        }
    }

    #[cfg(test)]
    pub(super) fn value(&self) -> super::super::ScopedTypeView<'_> {
        self.canonical_value()
            .expect("canonical fixture projection")
    }

    pub(crate) fn to_quantified_type(
        &self,
    ) -> Result<TypeKind, super::solution::TypeInstantiationError> {
        match &self.value {
            CompletedProjectionValue::Canonical(value) => value.quantify(),
            CompletedProjectionValue::Retained(_) => {
                Err(super::solution::TypeInstantiationError::UnresolvedType)
            }
        }
    }

    pub(crate) fn to_retained_type(
        &self,
    ) -> Result<
        Option<TypeKind<crate::types::effect_domain::RetainedEffects>>,
        super::solution::TypeInstantiationError,
    > {
        match &self.value {
            CompletedProjectionValue::Canonical(_) => Ok(None),
            CompletedProjectionValue::Retained(value) => value.quantify().map(Some),
        }
    }

    pub(super) fn equal_value_with<C: TypeConstraintAccounting, D: ConstraintDomain>(
        &self,
        other: &Self,
        context: &mut TypeConstraintContext<'_, C, D>,
    ) -> Result<bool, TypeConstraintError> {
        match (&self.value, &other.value) {
            (
                CompletedProjectionValue::Canonical(left),
                CompletedProjectionValue::Canonical(right),
            ) => equal_scoped(left.view(), right.view(), context),
            (
                CompletedProjectionValue::Retained(left),
                CompletedProjectionValue::Retained(right),
            ) => equal_scoped(left.view(), right.view(), context),
            _ => Ok(false),
        }
    }
}

fn equal_scoped<
    C: TypeConstraintAccounting,
    D: ConstraintDomain,
    E: crate::types::effect_domain::RebindableEffects,
>(
    left: super::super::ScopedTypeView<'_, E>,
    right: super::super::ScopedTypeView<'_, E>,
    context: &mut TypeConstraintContext<'_, C, D>,
) -> Result<bool, TypeConstraintError> {
    Ok(left.scope() == right.scope()
        && completed_types_equal(left.value(), right.value(), context)?)
}

pub(crate) struct SolvedCandidate<D: ConstraintDomain> {
    pub(crate) component: super::CompletedConstraintComponent<D>,
    pub(crate) sealed_branch: D::SealedBranchValue,
    pub(crate) source_preparations: super::transaction::RetainedSourcePreparations<D>,
}

impl<D: ConstraintDomain> PartialEq for SolvedCandidate<D>
where
    D::SealedBranchValue: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.component == other.component && self.sealed_branch == other.sealed_branch
    }
}

impl<D: ConstraintDomain> Eq for SolvedCandidate<D> where D::SealedBranchValue: Eq {}

impl<D: ConstraintDomain> fmt::Debug for SolvedCandidate<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SolvedCandidate")
            .field("solution", self.component.selected().solution())
            .field("application_count", &self.component.applications().len())
            .field(
                "projection_count",
                &self.component.selected().projections().len(),
            )
            .field("closed_source_count", &self.component.sources().all().len())
            .finish()
    }
}

/// Exact lower-owned source relation that eliminated one candidate frontier.
///
/// The callback supplies only the actual and selected semantic alternative.
/// Lower derives the closed source projection and projected expectation, then
/// retains both here when their directional relation rejects. Domain owners
/// may map this proof to a terminal authored diagnostic without rechecking the
/// expression or duplicating type compatibility.
pub(crate) struct RejectedConstraintSourceProjection<D: ConstraintDomain> {
    source: ConstraintSourceId<D::Source>,
    alternative: Option<D::AlternativeIndex>,
    source_projection: CheckedConstraintSourceProjection,
    acceptance: ConstraintAcceptance,
    expected: TypeKind,
    actual: TypeKind,
}

impl<D: ConstraintDomain> RejectedConstraintSourceProjection<D> {
    pub(super) fn new(
        source: ConstraintSourceId<D::Source>,
        alternative: Option<D::AlternativeIndex>,
        source_projection: CheckedConstraintSourceProjection,
        acceptance: ConstraintAcceptance,
        expected: TypeKind,
        actual: TypeKind,
    ) -> Self {
        Self {
            source,
            alternative,
            source_projection,
            acceptance,
            expected,
            actual,
        }
    }

    pub(crate) const fn source(&self) -> ConstraintSourceId<D::Source> {
        self.source
    }

    pub(crate) const fn alternative(&self) -> Option<D::AlternativeIndex> {
        self.alternative
    }

    pub(crate) const fn source_projection(&self) -> &CheckedConstraintSourceProjection {
        &self.source_projection
    }

    pub(crate) const fn acceptance(&self) -> ConstraintAcceptance {
        self.acceptance
    }

    pub(crate) const fn expected(&self) -> &TypeKind {
        &self.expected
    }

    pub(crate) const fn actual(&self) -> &TypeKind {
        &self.actual
    }

    #[cfg(test)]
    pub(crate) fn test_new(
        source: ConstraintSourceId<D::Source>,
        alternative: Option<D::AlternativeIndex>,
        source_projection: CheckedConstraintSourceProjection,
        acceptance: ConstraintAcceptance,
        expected: TypeKind,
        actual: TypeKind,
    ) -> Self {
        Self::new(
            source,
            alternative,
            source_projection,
            acceptance,
            expected,
            actual,
        )
    }
}

impl<D: ConstraintDomain> fmt::Debug for RejectedConstraintSourceProjection<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RejectedConstraintSourceProjection")
            .field("source", &"<domain source>")
            .field(
                "alternative_ordinal",
                &self.alternative.map(|index| D::alternative_ordinal(&index)),
            )
            .field("source_projection", &self.source_projection)
            .field("acceptance", &self.acceptance)
            .field("expected", &self.expected)
            .field("actual", &self.actual)
            .finish()
    }
}

pub(crate) enum TypeConstraintCandidateFailure<D: ConstraintDomain> {
    Constraint(TypeConstraintRejection),
    Source(Box<SourceError<ConstraintSourceId<D::Source>, Box<[D::SourceErrorCause]>>>),
    SourceProjection(Box<RejectedConstraintSourceProjection<D>>),
}

impl<D: ConstraintDomain> fmt::Debug for TypeConstraintCandidateFailure<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Constraint(error) => formatter.debug_tuple("Constraint").field(error).finish(),
            Self::Source(error) => formatter
                .debug_struct("Source")
                .field("source_phase", &error.phase())
                .finish(),
            Self::SourceProjection(rejection) => formatter
                .debug_tuple("SourceProjection")
                .field(rejection)
                .finish(),
        }
    }
}

pub(crate) enum TypeConstraintFailureInvariant<D: ConstraintDomain> {
    Constraint(TypeConstraintInvariant),
    Client(Box<D::ClientInvariant>),
}

impl<D: ConstraintDomain> fmt::Debug for TypeConstraintFailureInvariant<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Constraint(error) => formatter.debug_tuple("Constraint").field(error).finish(),
            Self::Client(_) => formatter.write_str("Client(..)"),
        }
    }
}

pub(crate) enum TypeConstraintFailure<D: ConstraintDomain> {
    Rejected(TypeConstraintCandidateFailure<D>),
    FatalSource(Box<SourceError<ConstraintSourceId<D::Source>, D::SourceErrorCause>>),
    Abort(TypeConstraintAbort),
    Invariant(TypeConstraintFailureInvariant<D>),
}

impl<D: ConstraintDomain> TypeConstraintFailure<D> {
    pub(crate) fn rejected(error: TypeConstraintCandidateFailure<D>) -> Self {
        Self::Rejected(error)
    }

    pub(crate) fn fatal_source(
        error: SourceError<ConstraintSourceId<D::Source>, D::SourceErrorCause>,
    ) -> Self {
        Self::FatalSource(Box::new(error))
    }

    pub(crate) fn client_invariant(invariant: D::ClientInvariant) -> Self {
        Self::Invariant(TypeConstraintFailureInvariant::Client(Box::new(invariant)))
    }
}

impl<D: ConstraintDomain> fmt::Debug for TypeConstraintFailure<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(error) => formatter.debug_tuple("Rejected").field(error).finish(),
            Self::FatalSource(error) => formatter
                .debug_struct("FatalSource")
                .field("source_phase", &error.phase())
                .finish(),
            Self::Abort(error) => formatter.debug_tuple("Abort").field(error).finish(),
            Self::Invariant(error) => match error {
                TypeConstraintFailureInvariant::Constraint(error) => formatter
                    .debug_tuple("Invariant::Constraint")
                    .field(error)
                    .finish(),
                TypeConstraintFailureInvariant::Client(_) => {
                    formatter.write_str("Invariant::Client(..)")
                }
            },
        }
    }
}

impl<D: ConstraintDomain> From<TypeConstraintError> for TypeConstraintFailure<D> {
    fn from(error: TypeConstraintError) -> Self {
        match error {
            TypeConstraintError::Rejected(error) => {
                Self::rejected(TypeConstraintCandidateFailure::Constraint(error))
            }
            TypeConstraintError::Abort(error) => Self::Abort(error),
            TypeConstraintError::Invariant(error) => {
                Self::Invariant(TypeConstraintFailureInvariant::Constraint(error))
            }
        }
    }
}

impl<D: ConstraintDomain>
    From<crate::effect_row::prepared::PreparedEffectFailure<TypeConstraintError>>
    for TypeConstraintFailure<D>
{
    fn from(
        error: crate::effect_row::prepared::PreparedEffectFailure<TypeConstraintError>,
    ) -> Self {
        TypeConstraintError::from(error).into()
    }
}

impl<D: ConstraintDomain> From<super::MaterializationImmediateFailure<D>>
    for TypeConstraintFailure<D>
{
    fn from(error: super::MaterializationImmediateFailure<D>) -> Self {
        match error {
            super::MaterializationImmediateFailure::Abort(error) => Self::Abort(error),
            super::MaterializationImmediateFailure::Invariant(error) => Self::Invariant(error),
        }
    }
}

impl<D: ConstraintDomain> fmt::Debug for super::MaterializationImmediateFailure<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Abort(error) => formatter.debug_tuple("Abort").field(error).finish(),
            Self::Invariant(error) => formatter.debug_tuple("Invariant").field(error).finish(),
        }
    }
}

pub(super) fn validate_selected_call_self<A, D>(
    value: &TypeKind,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<(), TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    let accepted = value
        .accepts_with(
            value,
            super::super::compatibility::TypeCompatibilityPolicy::SelectedCall,
            context,
        )
        .map_err(super::super::compatibility::binding_plan::map_compatibility_error)?;
    accepted.then_some(()).ok_or(TypeConstraintError::Rejected(
        TypeConstraintRejection::Mismatch,
    ))
}

pub(crate) fn validate_type<A, D>(
    ty: &TypeKind<PreparedEffects>,
    view: ConstraintProjectionView<'_, D>,
    graph: crate::effect_row::prepared::PreparedEffectReadView<'_>,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<(), TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    projection::validate_type_structure(ty, view, graph, context)
}

pub(crate) fn occurs_in_shape<A, D>(
    shape: TypeConstraintShape<'_, PreparedEffects>,
    parameter: &GenericTypeReference,
    view: ConstraintProjectionView<'_, D>,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<bool, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    occurs_in_shape_inner(shape, parameter, view, context, &mut BTreeSet::new())
}

fn occurs_in_shape_inner<A, D>(
    shape: TypeConstraintShape<'_, PreparedEffects>,
    parameter: &GenericTypeReference,
    view: ConstraintProjectionView<'_, D>,
    context: &mut TypeConstraintContext<'_, A, D>,
    aliases: &mut BTreeSet<GenericTypeReference>,
) -> Result<bool, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    context.validate_type_header(shape, view)?;
    match shape {
        TypeConstraintShape::Unresolved(_) => Err(TypeConstraintRejection::UnresolvedType.into()),
        TypeConstraintShape::Generic(candidate) => {
            if candidate == parameter {
                return Ok(true);
            }
            if !aliases.insert(candidate.clone()) {
                return Ok(false);
            }
            let Some(bound) = view.binding(candidate)? else {
                aliases.remove(candidate);
                return Ok(false);
            };
            let result = context.with_original_scope(bound.scope().clone(), |context| {
                occurs_in_type_inner(bound.value(), parameter, view, context, aliases)
            });
            aliases.remove(candidate);
            result
        }
        shape => context.with_binder(shape.binder(), |context| {
            for child in shape.children() {
                if occurs_in_type_inner(child, parameter, view, context, aliases)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }),
    }
}

#[cfg(test)]
pub(crate) fn occurs_in_type<A, D>(
    ty: &TypeKind<PreparedEffects>,
    parameter: &GenericTypeReference,
    view: ConstraintProjectionView<'_, D>,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<bool, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    occurs_in_type_inner(ty, parameter, view, context, &mut BTreeSet::new())
}

fn occurs_in_type_inner<A, D>(
    ty: &TypeKind<PreparedEffects>,
    parameter: &GenericTypeReference,
    view: ConstraintProjectionView<'_, D>,
    context: &mut TypeConstraintContext<'_, A, D>,
    aliases: &mut BTreeSet<GenericTypeReference>,
) -> Result<bool, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    context.enter_node()?;
    occurs_in_shape_inner(ty.constraint_shape(), parameter, view, context, aliases)
}

pub(crate) fn seal_path<A, D, L>(
    path: ConstraintInferenceBranch<D, L>,
    graph: &mut crate::effect_row::prepared::PreparedEffectGraph,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<ConstraintInferenceBranch<D, L>, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    if path.bindings.is_empty() && path.const_bindings.is_empty() {
        return Ok(path);
    }
    let mut sealed = path;
    let source_applications = Arc::clone(&sealed.applications);
    // Rewrite only bindings. The original source lineage, projections and
    // probe ownership stay in their consumed path, including on failure.
    let source = std::mem::take(&mut sealed.bindings);
    let const_source = std::mem::take(&mut sealed.const_bindings);
    for (parameter, value) in &source {
        let mut visiting = BTreeSet::new();
        // Authenticate the stored root before entering its scope. The key
        // establishes the binding owner, never the replacement's provenance.
        ConstraintProjectionView {
            applications: &source_applications,
            effects: &sealed.effects.ambient,
            bindings: &source,
            const_bindings: &const_source,
        }
        .binding(parameter)?;
        context.with_original_scope(value.scope().clone(), |context| {
            let source_view = ConstraintProjectionView {
                applications: &source_applications,
                effects: &sealed.effects.ambient,
                bindings: &source,
                const_bindings: &const_source,
            };
            let projected = projection::seal_type_operand(
                value.view(),
                source_view,
                &mut visiting,
                graph,
                context,
            )?;
            context.add_sealed_binding(&mut sealed, parameter.clone(), projected, graph)
        })?;
    }
    for (parameter, value) in &const_source {
        let mut visiting = BTreeSet::new();
        ConstraintProjectionView {
            applications: &source_applications,
            effects: &sealed.effects.ambient,
            bindings: &source,
            const_bindings: &const_source,
        }
        .const_binding(parameter)?;
        context.with_original_scope(value.scope().clone(), |context| {
            let source_view = ConstraintProjectionView {
                applications: &source_applications,
                effects: &sealed.effects.ambient,
                bindings: &source,
                const_bindings: &const_source,
            };
            let projected = projection::project_const_operand(
                value.view(),
                source_view,
                ConstraintClosurePolicy::Hint,
                &mut visiting,
                context,
            )?;
            context.add_sealed_const_binding(&mut sealed, parameter.clone(), projected)
        })?;
    }
    Ok(sealed)
}

#[cfg(test)]
pub(crate) fn seal_type<A, D>(
    ty: &TypeKind<PreparedEffects>,
    view: ConstraintProjectionView<'_, D>,
    visiting: &mut BTreeSet<GenericTypeReference>,
    graph: &mut crate::effect_row::prepared::PreparedEffectGraph,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<TypeKind<PreparedEffects>, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    let mut remaining = BTreeSet::new();
    project_type_inner(
        ty,
        view,
        ConstraintClosurePolicy::Hint,
        graph,
        context,
        visiting,
        &mut remaining,
    )
}

pub(in crate::types::constraints) fn seal_const<A, D>(
    value: &ArrayLength,
    view: ConstraintProjectionView<'_, D>,
    visiting: &mut BTreeSet<GenericConstReference>,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<ArrayLength, TypeConstraintError>
where
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
{
    let mut remaining = BTreeSet::new();
    project_array_length(
        value,
        view,
        ConstraintClosurePolicy::Hint,
        context,
        visiting,
        &mut remaining,
    )
}

/// Completed terms have already passed their own lexical-scope seal. Equality
/// still visits every compared type and effect node using the live work owner.
pub(in crate::types) fn completed_types_equal<
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
    E: crate::types::effect_domain::RebindableEffects,
>(
    left: &TypeKind<E>,
    right: &TypeKind<E>,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<bool, TypeConstraintError> {
    context.enter_node()?;
    type_shapes_equal(left.constraint_shape(), right.constraint_shape(), context)
}

fn type_shapes_equal<
    A: TypeConstraintAccounting,
    D: ConstraintDomain,
    E: crate::types::effect_domain::RebindableEffects,
>(
    left_shape: TypeConstraintShape<'_, E>,
    right_shape: TypeConstraintShape<'_, E>,
    context: &mut TypeConstraintContext<'_, A, D>,
) -> Result<bool, TypeConstraintError> {
    if matches!(left_shape, TypeConstraintShape::Unresolved(_))
        || matches!(right_shape, TypeConstraintShape::Unresolved(_))
    {
        return Err(TypeConstraintRejection::UnresolvedType.into());
    }
    if let (
        TypeConstraintShape::Function {
            effects: left_effects,
            predicate: left_predicate,
            ..
        },
        TypeConstraintShape::Function {
            effects: right_effects,
            predicate: right_predicate,
            ..
        },
    ) = (left_shape, right_shape)
    {
        if !E::same_header(left_effects, right_effects) {
            return Ok(false);
        }
        for (left, right) in E::rows(left_effects).iter().zip(E::rows(right_effects)) {
            if !left.equal_with(right, context)? {
                return Ok(false);
            }
        }
        if !left_predicate.equal_with(right_predicate, context)? {
            return Ok(false);
        }
    }
    if !left_shape.same_header(right_shape) {
        return Ok(false);
    }
    context.with_binder(left_shape.binder(), |context| {
        let mut left_children = left_shape.children();
        let mut right_children = right_shape.children();
        loop {
            match (left_children.next(), right_children.next()) {
                (Some(left), Some(right)) => {
                    context.enter_node()?;
                    if !type_shapes_equal(
                        left.constraint_shape(),
                        right.constraint_shape(),
                        context,
                    )? {
                        return Ok(false);
                    }
                }
                (Some(_), None) | (None, Some(_)) => return Ok(false),
                (None, None) => return Ok(true),
            }
        }
    })
}
