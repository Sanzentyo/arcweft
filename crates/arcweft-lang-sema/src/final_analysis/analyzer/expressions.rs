//! Expression-family checking outside ordinary-call resolution.

#[path = "expressions/completion.rs"]
mod completion;
#[path = "expressions/control_results.rs"]
mod control_results;
#[path = "dialogue_line_plan.rs"]
pub(super) mod dialogue_line_plan;
#[path = "expressions/records.rs"]
mod records;
#[path = "expressions/source_effects.rs"]
mod source_effects;
#[path = "expressions/style.rs"]
mod style;
#[path = "expressions/thread.rs"]
mod thread;

use std::{rc::Rc, sync::Arc};

use super::pending_effects::SourceTypeDecisionUse;
use super::{
    Analyzer, ArrayLength, BTreeSet, BorrowKind, CandidateSemanticProjection, CheckedAwait,
    CheckedAwaitPendingObserver, CheckedChoice, CheckedChoiceGoto, CheckedChoicePlan,
    CheckedChoicePlanItem, CheckedChoicePlanKey, CheckedClosure, CheckedDialogueEffectSiteOrdinal,
    CheckedDialogueEffectTrigger, CheckedExpressionResolution, CheckedProjectItem,
    CheckedStageLook, CheckedTrigger, CheckedTryCarrier, CheckedTypeSelection,
    CheckedValueResolution, CheckedViewCall, EffectId, EffectSet, EntityKind, ExprId,
    FinalSemanticAnalysisError, HirAwaitBranchKind, HirBinaryOp, HirBorrowKind, HirCallArgument,
    HirChoiceCompactAction, HirChoiceItem, HirComputationBlockKind, HirExpr, HirExprKind, HirIdRef,
    HirIntegerLiteral, HirItemKind, HirLiteral, HirModule, HirPathRoot, HirPathSegment,
    HirPostfixBracket, HirPostfixBracketCandidates, HirRecordField, HirScopeKind, HirScopeOwner,
    HirSelectedMember, HirSourcePresence, HirSourceQuery, HirSourceSite, HirStmtKind,
    HirTypeSourceRole, HirUnaryOp, LocalLookup, PostfixBracketResolution,
    PreparedDialogueApplication, PreparedDialogueEffectPlan, PreparedDialogueEffectSite,
    PreparedExpressionFact, PreparedExpressionShell, PreparedImplicitCallableBody,
    PreparedOwnerBoundExpression, PreparedOwnerBoundResolution, PreparedResolvedExpression,
    PreparedTryBoundary, ProjectNominalBody, ProjectNominalDeclaration, ProjectNominalType,
    ProjectTypeTarget, ProjectValueLookup, RegisteredSemanticValueId, ScopeId, SourceSpan,
    TypeKind,
    calls::checked_character_dialogue_target,
    expression_types::{
        SourceTypePreparation, common_type, expected_item, indexed_item, literal_type,
        value_resolution_type,
    },
    patterns::resolve_closed_variant_path,
    statements::{enclosing_item, expression_span},
};
use crate::callable::{
    CallResolverAuthority, CallResolverRequest, CharacterDialoguePatchContext, CheckedCallSite,
    DialogueCallableId, DialogueCalleeIdentity, PreparedCallCallee, ResolveCallOutcome,
    ResolvedCallTarget, ResolverWork, SignatureOrigin, resolve_call_target,
};
use crate::effect_row::{DecisionControl, DecisionWork};
use crate::final_analysis::CheckedCompileTimeCallee;
use crate::final_analysis::prepared::{PreparedTryDiagnosticSites, TryDestination};
use crate::final_analysis::type_rules::{integer_suffix_type, nonnegative_integer_magnitude_fits};
use crate::registration::RegisteredExternalOwner;
use crate::types::PreparedEffects;
use arcweft_lang_hir::body_edges::{HirBodyChild, HirBodyKind};
use arcweft_lang_hir::expr::{
    HirChoicePlanItem, HirExpressionOwnedBodyRole, HirExpressionOwnedChild, HirPlaceholderKind,
    HirSelectExpr,
};
use arcweft_lang_hir::leaf::{HirPath, HirPathValue, HirStringLiteral};
use arcweft_lang_hir::project::HirSemanticPathLocation;
use arcweft_lang_hir::stmt::{HirStmtEvaluationPlan, HirStmtValuePlanKind, HirTrigger};
use arcweft_lang_hir::symbol::CallableDeclarationKey;

use crate::final_analysis::model::{
    CallableResultSource, CarrierResidualRelation, LifetimeLexicalActivation,
    RegistryWritePosition, is_same_stack_registry_callable,
};

use super::expression_error::{
    AnalyzerExpressionContext, AnalyzerExpressionError, AnalyzerExpressionFactAuthority,
};
use super::state::{
    CandidateFactOperationFailure, CandidateFactTransactionAction,
    CandidateFactTransactionAuthority, CandidateFactTransactionOutcome,
};

pub(super) enum ImplicitCallableSelection {
    Required(Box<[ExprId]>),
    Contextual(Box<[ExprId]>),
}

use super::entities::EntityReferenceResolutionError;

/// Typed contextual expectation carried from a parent lower source.
///
/// `Complete` and `Parametric` may constrain a nested call's result.
/// `Parametric` also exposes its shape to contextual syntax, including
/// constructor lookup. Its unbound inference parameters remain owned by the
/// parent constraint scope and are passed to child calls as rigid parameters.
/// Projecting the carrier to a child shape
/// intersects the exact sorted unbound inventory; a child with no remaining
/// outer parameters becomes complete.
#[derive(Clone, Debug)]
pub(super) enum AnalyzerExpressionExpectation<'a> {
    Unconstrained,
    Complete(&'a TypeKind<crate::types::PreparedEffects>),
    /// The binding owns compatibility with the initializer. Keep its
    /// contextual type on reads of the same initializer during body analysis.
    AnnotatedBinding(&'a TypeKind<crate::types::PreparedEffects>),
    ApplicationCallee(AnalyzerApplicationCalleeExpectation<'a>),
    /// A compile-time PublicId accepts a normalized HIR entity-reference token.
    /// This is deliberately narrower than ordinary
    /// `String` expectation: entity references elsewhere still resolve to
    /// their project item and never become strings by source spelling.
    CompileTimePublicId(&'a TypeKind<crate::types::PreparedEffects>),
    /// The parameter schema admits identifier tokens in this exact family.
    /// Its ordinary expected type remains authoritative for other values.
    PublicIdReference {
        expected: Box<Self>,
        family: arcweft_id::ProjectEntityReferenceFamily,
    },
    EnumConstructorHead(&'a TypeKind<crate::types::PreparedEffects>),
    /// The borrowed callable component owns the conversion. Expression
    /// checking supplies its original scheme; it never opens a second solver.
    FunctionValueSource(Box<Self>),
    Parametric {
        expected: &'a TypeKind<crate::types::PreparedEffects>,
        unbound: Arc<[crate::types::constraints::ConstraintGenericParameterId]>,
        scope_lease: Option<crate::types::constraints::ImportedGenericParameterScopeLease>,
    },
}

/// The next application constrains input and result types, but contributes
/// no new effect bound to the callable being selected.
#[derive(Clone, Copy, Debug)]
pub(super) enum AnalyzerApplicationCalleePurpose {
    Invocation,
    FunctionValue,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct AnalyzerApplicationCalleeExpectation<'a> {
    pub(super) purpose: AnalyzerApplicationCalleePurpose,
    pub(super) parameters: &'a [TypeKind<crate::types::PreparedEffects>],
    pub(super) result: Option<&'a TypeKind<crate::types::PreparedEffects>>,
    pub(super) scope_lease:
        Option<&'a crate::types::constraints::ImportedGenericParameterScopeLease>,
}

impl AnalyzerApplicationCalleeExpectation<'_> {
    pub(super) fn for_candidate(
        self,
        candidate: &TypeKind<crate::types::PreparedEffects>,
    ) -> Option<TypeKind<crate::types::PreparedEffects>> {
        let mut expected = candidate.clone();
        let TypeKind::Function {
            params,
            return_type,
            ..
        } = &mut expected
        else {
            return None;
        };
        *params = self.parameters.to_vec();
        if let Some(result) = self.result {
            *return_type = Box::new(result.clone());
        }
        Some(expected)
    }
}

impl<'a> AnalyzerExpressionExpectation<'a> {
    pub(super) fn application_callee(&self) -> Option<AnalyzerApplicationCalleeExpectation<'_>> {
        match self {
            Self::ApplicationCallee(expected) => Some(*expected),
            _ => {
                let TypeKind::Function {
                    params,
                    return_type,
                    ..
                } = self.function_value_target()?
                else {
                    return None;
                };
                Some(AnalyzerApplicationCalleeExpectation {
                    purpose: AnalyzerApplicationCalleePurpose::FunctionValue,
                    parameters: params,
                    result: Some(return_type),
                    scope_lease: self.nested_call_scope_lease(),
                })
            }
        }
    }
    pub(super) fn function_value_source(self) -> Self {
        if matches!(self, Self::FunctionValueSource(_)) {
            return self;
        }
        if matches!(self.contextual_shape(), Some(TypeKind::Function { binder, .. }) if binder.is_empty())
        {
            Self::FunctionValueSource(Box::new(self))
        } else {
            self
        }
    }

    pub(super) fn function_value_target(
        &self,
    ) -> Option<&'a TypeKind<crate::types::PreparedEffects>> {
        self.contextual_shape()
            .filter(|ty| matches!(ty, TypeKind::Function { binder, .. } if binder.is_empty()))
    }

    pub(super) fn specialization_target(
        &self,
        source: Option<&TypeKind<PreparedEffects>>,
    ) -> Option<&'a TypeKind<PreparedEffects>> {
        if self.defers_function_value_use()
            || !matches!(source, Some(TypeKind::Function { binder, .. }) if !binder.is_empty())
        {
            return None;
        }
        self.function_value_target()
    }

    pub(super) const fn defers_function_value_use(&self) -> bool {
        matches!(self, Self::FunctionValueSource(_))
    }

    pub(super) fn from_complete(
        expected: Option<&'a TypeKind<crate::types::PreparedEffects>>,
    ) -> Self {
        expected.map_or(Self::Unconstrained, Self::Complete)
    }

    pub(super) const fn enum_constructor_head(
        expected: &'a TypeKind<crate::types::PreparedEffects>,
    ) -> Self {
        Self::EnumConstructorHead(expected)
    }

    pub(super) fn parametric_with_scope_lease(
        expected: &'a TypeKind<crate::types::PreparedEffects>,
        unbound: &[crate::types::constraints::ConstraintGenericParameterId],
        scope_lease: crate::types::constraints::ImportedGenericParameterScopeLease,
    ) -> Option<Self> {
        if unbound != scope_lease.parameters() {
            return None;
        }
        Self::parametric(expected, unbound, Some(scope_lease))
    }

    fn parametric(
        expected: &'a TypeKind<crate::types::PreparedEffects>,
        unbound: &[crate::types::constraints::ConstraintGenericParameterId],
        scope_lease: Option<crate::types::constraints::ImportedGenericParameterScopeLease>,
    ) -> Option<Self> {
        if unbound.is_empty() || !unbound.windows(2).all(|pair| pair[0] < pair[1]) {
            return None;
        }
        Some(Self::Parametric {
            expected,
            unbound: Arc::from(unbound),
            scope_lease,
        })
    }

    pub(super) fn contextual_shape(&self) -> Option<&'a TypeKind<crate::types::PreparedEffects>> {
        match self {
            Self::Unconstrained | Self::ApplicationCallee(_) => None,
            Self::FunctionValueSource(expected) | Self::PublicIdReference { expected, .. } => {
                expected.contextual_shape()
            }
            Self::Complete(expected)
            | Self::AnnotatedBinding(expected)
            | Self::CompileTimePublicId(expected)
            | Self::EnumConstructorHead(expected) => Some(expected),
            Self::Parametric {
                expected, unbound, ..
            } if matches!(expected, TypeKind::GenericParam(parameter) if unbound.iter().any(|candidate| matches!(candidate, crate::types::constraints::ConstraintGenericParameterId::Type(candidate) if candidate == parameter))) => {
                None
            }
            Self::Parametric {
                expected,
                unbound,
                scope_lease,
                ..
            } if scope_lease.is_some()
                || unbound.iter().all(|parameter| {
                    matches!(
                        parameter,
                        crate::types::constraints::ConstraintGenericParameterId::Effect(_)
                    )
                }) =>
            {
                Some(expected)
            }
            Self::Parametric { .. } => None,
        }
    }

    /// Expectations usable by expression checks that require a closed result
    /// type. Nested calls use `nested_call_type` plus the retained scope lease.
    pub(super) fn complete_type(&self) -> Option<&'a TypeKind<crate::types::PreparedEffects>> {
        match self {
            Self::FunctionValueSource(expected) | Self::PublicIdReference { expected, .. } => {
                expected.complete_type()
            }
            Self::Complete(expected)
            | Self::AnnotatedBinding(expected)
            | Self::CompileTimePublicId(expected)
            | Self::EnumConstructorHead(expected) => Some(expected),
            Self::Unconstrained | Self::ApplicationCallee(_) | Self::Parametric { .. } => None,
        }
    }

    /// Result equation available to a nested call. Unlike `complete_type`, this
    /// preserves a parent-owned parametric expectation; the corresponding
    /// unbound parameters must accompany it as rigid enclosing parameters.
    pub(super) fn nested_call_type(&self) -> Option<&'a TypeKind<crate::types::PreparedEffects>> {
        match self {
            Self::PublicIdReference { expected, .. } => expected.nested_call_type(),
            Self::Complete(expected)
            | Self::AnnotatedBinding(expected)
            | Self::CompileTimePublicId(expected)
            | Self::EnumConstructorHead(expected) => Some(expected),
            Self::Parametric {
                expected, unbound, ..
            } if matches!(expected, TypeKind::GenericParam(parameter) if unbound.iter().any(|candidate| matches!(candidate, crate::types::constraints::ConstraintGenericParameterId::Type(candidate) if candidate == parameter))) =>
            {
                // A parent-owned unknown result is an inference output, not
                // a rigid result requirement on an independently checked
                // nested expression. The parent callback equation still
                // constrains the concrete result returned by that expression.
                None
            }
            Self::Parametric {
                expected,
                scope_lease: Some(_),
                ..
            } => Some(expected),
            Self::Unconstrained
            | Self::ApplicationCallee(_)
            | Self::Parametric { .. }
            | Self::FunctionValueSource(_) => None,
        }
    }

    pub(super) fn nested_call_scope_lease(
        &self,
    ) -> Option<&crate::types::constraints::ImportedGenericParameterScopeLease> {
        match self {
            Self::ApplicationCallee(expected) => expected.scope_lease,
            Self::PublicIdReference { expected, .. } => expected.nested_call_scope_lease(),
            Self::Parametric {
                scope_lease: Some(scope_lease),
                ..
            } => Some(scope_lease),
            _ => None,
        }
    }

    fn accepts_cached_with<E>(
        &self,
        checked: &super::PreparedExpressionFact,
        accepts: &mut impl FnMut(
            &TypeKind<PreparedEffects>,
            &TypeKind<PreparedEffects>,
        ) -> Result<bool, E>,
    ) -> Result<bool, E> {
        match self {
            Self::ApplicationCallee(expected) => {
                let Some(actual) = checked.value_type() else {
                    return Ok(false);
                };
                let Some(expected) = expected.for_candidate(actual) else {
                    return Ok(false);
                };
                accepts(&expected, actual)
            }
            Self::PublicIdReference { expected, .. } => {
                expected.accepts_cached_with(checked, accepts)
            }
            Self::FunctionValueSource(expected) => {
                if matches!(checked.value_type(), Some(TypeKind::Function { binder, .. }) if !binder.is_empty())
                {
                    return Ok(true);
                }
                expected.accepts_cached_with(checked, accepts)
            }
            Self::Complete(expected)
            | Self::AnnotatedBinding(expected)
            | Self::CompileTimePublicId(expected)
            | Self::EnumConstructorHead(expected) => match checked.value_type() {
                Some(actual) => accepts(expected, actual),
                None => Ok(false),
            },
            Self::Parametric { expected, .. } => {
                Ok(checked.reusable_for_parametric_expectation(expected))
            }
            Self::Unconstrained => Ok(true),
        }
    }

    pub(super) fn is_contextual(&self) -> bool {
        !matches!(self, Self::Unconstrained)
    }

    fn source_type_decision_use(&self) -> SourceTypeDecisionUse {
        match self {
            Self::AnnotatedBinding(_) => SourceTypeDecisionUse::AnnotatedBinding,
            Self::FunctionValueSource(expected) | Self::PublicIdReference { expected, .. } => {
                expected.source_type_decision_use()
            }
            _ => SourceTypeDecisionUse::RequireAcceptance,
        }
    }

    pub(super) const fn is_enum_constructor_head(&self) -> bool {
        matches!(self, Self::EnumConstructorHead(_))
    }

    pub(super) const fn compile_time_public_id(
        expected: &'a TypeKind<crate::types::PreparedEffects>,
    ) -> Self {
        Self::CompileTimePublicId(expected)
    }

    pub(super) fn public_id_reference(
        self,
        family: arcweft_id::ProjectEntityReferenceFamily,
    ) -> Self {
        Self::PublicIdReference {
            expected: Box::new(self),
            family,
        }
    }

    fn public_id_reference_family(&self) -> Option<arcweft_id::ProjectEntityReferenceFamily> {
        match self {
            Self::PublicIdReference { family, .. } => Some(*family),
            Self::FunctionValueSource(expected) => expected.public_id_reference_family(),
            _ => None,
        }
    }

    fn project<'b, E>(
        &self,
        expected: Option<&'b TypeKind<crate::types::PreparedEffects>>,
        uses: &mut impl FnMut(
            &TypeKind<crate::types::PreparedEffects>,
        ) -> Result<crate::types::TypeGenericReferenceUseInventory, E>,
    ) -> Result<AnalyzerExpressionExpectation<'b>, E> {
        let Some(expected) = expected else {
            return Ok(AnalyzerExpressionExpectation::Unconstrained);
        };
        if let Self::FunctionValueSource(source) = self {
            return source
                .project(Some(expected), uses)
                .map(AnalyzerExpressionExpectation::function_value_source);
        }
        if let Self::PublicIdReference {
            expected: source,
            family,
        } = self
        {
            return source
                .project(Some(expected), uses)
                .map(|projected| projected.public_id_reference(*family));
        }
        if matches!(self, Self::AnnotatedBinding(_)) {
            return Ok(AnalyzerExpressionExpectation::AnnotatedBinding(expected));
        }
        let Self::Parametric {
            unbound,
            scope_lease,
            ..
        } = self
        else {
            return Ok(AnalyzerExpressionExpectation::Complete(expected));
        };
        let inventory = uses(expected)?;
        let projected = unbound
            .iter()
            .filter(|parameter| inventory.contains(parameter))
            .cloned()
            .collect::<Vec<_>>();
        if projected.is_empty() {
            Ok(AnalyzerExpressionExpectation::Complete(expected))
        } else {
            Ok(AnalyzerExpressionExpectation::Parametric {
                expected,
                unbound: Arc::from(projected),
                scope_lease: scope_lease.clone(),
            })
        }
    }
}

impl Analyzer<'_, '_, '_> {
    pub(super) fn declaration_parametric_expectation<'b>(
        &self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expected: &'b TypeKind<crate::types::PreparedEffects>,
        unbound: &[crate::types::constraints::ConstraintGenericParameterId],
    ) -> Result<AnalyzerExpressionExpectation<'b>, FinalSemanticAnalysisError> {
        let uses = self.source_type_preparation(context.work())?.generic_uses(
            owner,
            expected,
            self.facts.effect_declarations()?.read(),
        )?;
        if !unbound.iter().all(|parameter| uses.contains(parameter)) {
            return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
        }
        AnalyzerExpressionExpectation::parametric(expected, unbound, None)
            .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)
    }

    pub(super) fn project_expression_expectation<'b>(
        &self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: &AnalyzerExpressionExpectation<'_>,
        expected: Option<&'b TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<AnalyzerExpressionExpectation<'b>, AnalyzerExpressionError> {
        expectation
            .project(expected, &mut |ty| {
                let declarations = self.facts.effect_declarations()?;
                self.source_type_preparation(context.work())?.generic_uses(
                    owner,
                    ty,
                    declarations.read(),
                )
            })
            .map_err(AnalyzerExpressionError::fatal)
    }

    /// An unselected call deliberately has no value type. Body-result validation
    /// may defer that one error to its retained, source-backed call diagnostic.
    pub(super) fn has_unselected_call_diagnostic(
        &self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
    ) -> Result<bool, super::CandidateFactTransactionViolation> {
        let fact = match context.authority() {
            AnalyzerExpressionFactAuthority::Published => {
                self.facts.expressions().get(&owner).cloned()
            }
            AnalyzerExpressionFactAuthority::Candidate(authority) => {
                self.facts.candidate_expression(authority, owner)?
            }
        };
        let Some(fact) = fact else {
            return Ok(false);
        };
        self.has_prepared_unselected_call_diagnostic(owner, &fact)
    }

    fn has_prepared_unselected_call_diagnostic(
        &self,
        owner: ExprId,
        fact: &PreparedExpressionFact,
    ) -> Result<bool, super::CandidateFactTransactionViolation> {
        if !matches!(fact, PreparedExpressionFact::Resolved(value)
            if matches!(value.result(), crate::final_analysis::prepared::PreparedExpressionResult::Unavailable)
                && matches!(value.resolution(), CheckedExpressionResolution::Call))
        {
            return Ok(false);
        }
        Ok(self
            .facts
            .prepared_calls()?
            .project_site_payload(
                crate::callable::CheckedCallSite::HirCall(owner),
                |_| false,
                |_| true,
            )
            .unwrap_or(false))
    }

    /// Root/publication entrypoint.  Recursive expression evaluation must use
    /// [`Self::evaluate_expression`] with the caller-owned context so a
    /// candidate never falls back to the published fact map.
    pub(super) fn check_expression_published(
        &mut self,
        owner: ExprId,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<super::PreparedExpressionFact, FinalSemanticAnalysisError> {
        let context = self.published_expression_context();
        self.evaluate_expression(&context, owner, expected)
            .map_err(|error| error.into_public(owner))
    }

    pub(super) fn evaluate_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<super::PreparedExpressionFact, AnalyzerExpressionError> {
        self.evaluate_expression_with_expectation(
            context,
            owner,
            AnalyzerExpressionExpectation::from_complete(expected),
        )
    }

    pub(super) fn evaluate_expression_with_expectation(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: AnalyzerExpressionExpectation<'_>,
    ) -> Result<super::PreparedExpressionFact, AnalyzerExpressionError> {
        self.evaluate_expression_with_probe_transaction(context, owner, expectation, None)
    }

    pub(super) fn evaluate_expression_with_probe_transaction(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: AnalyzerExpressionExpectation<'_>,
        transaction: Option<&CandidateFactTransactionAuthority<'_>>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        // Check the token domain before consulting candidate/published caches:
        // a prior string fact must not erase another parameter's family rule.
        if let Some(family) = expectation.public_id_reference_family() {
            let module = self
                .module(owner.module())
                .map_err(AnalyzerExpressionError::fatal)?;
            let expression = module.resolve_expr(owner).map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
            if let HirExprKind::EntityReference(reference) = expression.kind()
                && reference
                    .as_resolved()
                    .and_then(|reference| reference.project_entity_public_id(family))
                    .is_none()
            {
                return Err(AnalyzerExpressionError::rejected(owner));
            }
        }
        match self.cached_expression_fact(context, owner)? {
            Some(checked) => {
                self.evaluate_cached_expression(context, owner, expectation, checked, transaction)
            }
            None => self.evaluate_uncached_expression(context, owner, expectation, transaction),
        }
    }

    fn cached_expression_fact(
        &self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
    ) -> Result<Option<PreparedExpressionFact>, AnalyzerExpressionError> {
        let cached = match context.authority() {
            super::expression_error::AnalyzerExpressionFactAuthority::Published => {
                self.facts.expressions().get(&owner).cloned()
            }
            super::expression_error::AnalyzerExpressionFactAuthority::Candidate(authority) => self
                .facts
                .candidate_expression(authority, owner)
                .map_err(AnalyzerExpressionError::fact)?,
        };
        let cached = cached.filter(|checked| {
            !(context.consumer()
                == super::expression_error::AnalyzerExpressionConsumer::ViewFxProducer
                && matches!(checked.value_type(), Some(TypeKind::CompileTimeFx(_)))
                && matches!(
                    checked.checked_resolution(),
                    Some(CheckedExpressionResolution::Call)
                ))
        });
        let cached = cached.filter(|checked| {
            let PreparedExpressionFact::OwnerBound(prepared) = checked else {
                return true;
            };
            if matches!(
                prepared.resolution(),
                PreparedOwnerBoundResolution::ImplicitCallable(_)
                    | PreparedOwnerBoundResolution::ImplicitParameter(_)
                    | PreparedOwnerBoundResolution::PipeLeft(_)
            ) {
                return true;
            }
            let Some(region) = self.topology.module(owner.module()).and_then(|module| {
                module
                    .expression_uses()
                    .implicit_callable_region(owner)
                    .ok()
            }) else {
                return true;
            };
            if region.placeholders().next().is_none() {
                return true;
            }
            let inside_owner = self.implicit_callable_stack.iter().rev().any(|scope| {
                self.topology
                    .module(owner.module())
                    .and_then(|module| {
                        module
                            .expression_uses()
                            .implicit_callable_region(scope.owner)
                            .ok()
                    })
                    .is_some_and(|scope| scope.contains_expression(owner))
            });
            inside_owner
                && !self
                    .implicit_callable_stack
                    .iter()
                    .any(|scope| scope.owner == owner)
        });
        Ok(cached)
    }

    fn evaluate_cached_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: AnalyzerExpressionExpectation<'_>,
        mut checked: PreparedExpressionFact,
        transaction: Option<&CandidateFactTransactionAuthority<'_>>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let accepts = |analyzer: &mut Self, checked: &PreparedExpressionFact| {
            expectation.accepts_cached_with(checked, &mut |expected, actual| {
                analyzer.source_type_accepts(
                    context,
                    owner,
                    expected,
                    actual,
                    expectation.source_type_decision_use(),
                )
            })
        };
        let accepted = if expectation
            .specialization_target(checked.value_type())
            .is_some()
        {
            checked = self.with_expression_fact_edit(context.work(), transaction, |this, _| {
                let specialized =
                    this.specialize_checked_function_value(context, owner, checked, &expectation)?;
                if !accepts(this, &specialized)? {
                    return Err(AnalyzerExpressionError::rejected(owner).into());
                }
                this.facts
                    .replace_contextual_expression(owner, specialized.clone())
                    .map_err(|_| {
                        AnalyzerExpressionError::fact(
                            super::CandidateFactTransactionViolation::ProjectionUnavailable,
                        )
                    })?;
                Ok(specialized)
            })?;
            true
        } else {
            accepts(self, &checked)?
        };
        if accepted {
            self.record_implicit_capture_fact(owner, &checked)
                .map_err(AnalyzerExpressionError::fatal)?;
            self.record_implicit_capture_descendants(owner)
                .map_err(AnalyzerExpressionError::fatal)?;
            return Ok(checked);
        }
        let module = self
            .module(owner.module())
            .map_err(AnalyzerExpressionError::fatal)?;
        let expression = module.resolve_expr(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        if let (Some(expected), HirExprKind::Literal(literal)) =
            (expectation.contextual_shape(), expression.kind())
            && let Some((ty, selection)) = literal_type(literal, Some(expected))
        {
            let contextual = crate::final_analysis::prepared::PreparedResolvedExpression::value(
                ty,
                selection,
                checked.effects().clone(),
                CheckedExpressionResolution::Literal(literal.clone()),
            );
            return self.with_expression_fact_edit(context.work(), transaction, |this, _| {
                this.facts
                    .replace_contextual_expression(owner, contextual.clone())
                    .map_err(|_| {
                        AnalyzerExpressionError::fact(
                            super::CandidateFactTransactionViolation::ProjectionUnavailable,
                        )
                    })?;
                Ok(contextual.into())
            });
        }
        Err(AnalyzerExpressionError::rejected(owner))
    }

    fn evaluate_uncached_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: AnalyzerExpressionExpectation<'_>,
        transaction: Option<&CandidateFactTransactionAuthority<'_>>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        self.with_expression_guard(owner, |this| {
            this.with_expression_fact_edit(context.work(), transaction, |this, transaction| {
                let checked =
                    this.check_fresh_expression(context, owner, &expectation, transaction)?;
                this.finish_fresh_expression(context, owner, &expectation, checked)
            })
        })
    }

    fn with_expression_fact_edit<T>(
        &mut self,
        work: super::preparation_work::AnalyzerPreparationWork<'_>,
        probe_attempt: Option<&CandidateFactTransactionAuthority<'_>>,
        operation: impl FnOnce(
            &mut Self,
            &CandidateFactTransactionAuthority<'_>,
        ) -> Result<T, CandidateFactOperationFailure>,
    ) -> Result<T, AnalyzerExpressionError> {
        if let Some(transaction) = probe_attempt {
            // The argument attempt closes after the value and its evidence are checked.
            return operation(self, transaction)
                .map_err(CandidateFactOperationFailure::into_expression_error);
        }
        self.run_candidate_fact_transaction(work, |this, _, transaction| {
            operation(this, &transaction).map(CandidateFactTransactionAction::Commit)
        })?
        .into_committed()
        .map_err(AnalyzerExpressionError::fact)
    }

    fn check_fresh_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: &AnalyzerExpressionExpectation<'_>,
        transaction_authority: &CandidateFactTransactionAuthority<'_>,
    ) -> Result<PreparedExpressionFact, CandidateFactOperationFailure> {
        self.control.check().map_err(|error| match error {
            FinalSemanticAnalysisError::Cancelled => AnalyzerExpressionError::Abort(
                crate::types::constraints::TypeConstraintAbort::Cancelled,
            ),
            error => AnalyzerExpressionError::fatal(error),
        })?;
        let module = self
            .module(owner.module())
            .map_err(AnalyzerExpressionError::fatal)?;
        let expression = module.resolve_expr(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        if context.consumer() == super::expression_error::AnalyzerExpressionConsumer::ViewPartName {
            return self
                .check_view_part_name(context, owner, expression)
                .map(Into::into)
                .map_err(Into::into);
        }
        if let Some(checked) =
            self.check_style_expression_kind(context, module, owner, expression, expectation)?
        {
            return Ok(checked.into());
        }
        match self.implicit_callable_selection(context, module, owner, expectation)? {
            Some(ImplicitCallableSelection::Required(placeholders)) => {
                return self.check_implicit_callable_expression(
                    context,
                    module,
                    owner,
                    expression,
                    expectation,
                    placeholders,
                    transaction_authority,
                );
            }
            Some(ImplicitCallableSelection::Contextual(placeholders)) => {
                // An enclosing callable can supply a bare argument's value.
                // The same argument can independently be a callback when its
                // declared parameter requires a function.
                let outcome = self
                    .run_candidate_fact_transaction::<_, CandidateFactOperationFailure>(
                        context.work(),
                        |this, authority, transaction| {
                            let candidate_context = context.child_candidate(authority);
                            match this.check_implicit_callable_expression(
                                &candidate_context,
                                module,
                                owner,
                                expression,
                                expectation,
                                placeholders,
                                &transaction,
                            ) {
                                Ok(checked) => {
                                    Ok(CandidateFactTransactionAction::Commit(Some(checked)))
                                }
                                Err(CandidateFactOperationFailure::Expression(
                                    AnalyzerExpressionError::Rejected(_),
                                )) => Ok(CandidateFactTransactionAction::Rollback(None)),
                                Err(error) => Err(error),
                            }
                        },
                    )?;
                match outcome {
                    CandidateFactTransactionOutcome::Committed(Some(checked)) => {
                        return Ok(checked);
                    }
                    CandidateFactTransactionOutcome::RolledBack(None) => {}
                    _ => {
                        return Err(AnalyzerExpressionError::fact(
                            super::CandidateFactTransactionViolation::UnrecoverableLedger,
                        )
                        .into());
                    }
                }
            }
            None => {}
        }
        match self.check_prepared_expression_kind(
            context,
            module,
            owner,
            expression,
            expectation,
        )? {
            Some(prepared) => Ok(prepared),
            None => self
                .check_expression_kind::<CandidateFactOperationFailure>(
                    context,
                    module,
                    owner,
                    expression,
                    expectation,
                    transaction_authority,
                )
                .map(Into::into),
        }
    }

    pub(super) fn implicit_callable_selection(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Option<ImplicitCallableSelection>, AnalyzerExpressionError> {
        let expression_uses = self
            .topology
            .module(owner.module())
            .filter(|topology| topology.snapshot() == module.snapshot_id())
            .map(|topology| topology.expression_uses())
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
        let region = expression_uses
            .implicit_callable_region(owner)
            .map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
        let required = region.requires_abstraction();
        if !required
            && !matches!(expectation.contextual_shape(), Some(TypeKind::Function { params, .. }) if params.len() == 1)
        {
            return Ok(None);
        }
        let placeholders = region.placeholders().collect::<Vec<_>>().into_boxed_slice();
        if placeholders.is_empty() {
            return Ok(None);
        }
        if let Some(enclosing) = self.implicit_callable_stack.iter().rev().find(|context| {
            expression_uses
                .implicit_callable_region(context.owner)
                .is_ok_and(|region| region.contains_expression(owner))
        }) && enclosing.owner != owner
        {
            let starts_nested = if expression_uses
                .row(owner)
                .is_some_and(|row| row.is_bare_argument_placeholder())
                && let Some(expected @ TypeKind::Function { params, .. }) =
                    expectation.contextual_shape()
                && params.len() == 1
            {
                let declarations = self
                    .facts
                    .effect_declarations()
                    .map_err(AnalyzerExpressionError::fact)?;
                let parameter = self
                    .source_type_preparation(context.work())
                    .and_then(|types| {
                        types.retain_prepared(owner, &enclosing.parameter, declarations.read())
                    })
                    .map_err(AnalyzerExpressionError::fatal)?;
                !self.source_type_accepts(
                    context,
                    owner,
                    expected,
                    &parameter,
                    SourceTypeDecisionUse::SelectImplicitCallable,
                )?
            } else {
                false
            };
            if !starts_nested {
                return Ok(None);
            }
        }
        Ok(Some(if required {
            ImplicitCallableSelection::Required(placeholders)
        } else {
            ImplicitCallableSelection::Contextual(placeholders)
        }))
    }

    fn finish_fresh_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: &AnalyzerExpressionExpectation<'_>,
        checked: PreparedExpressionFact,
    ) -> Result<PreparedExpressionFact, CandidateFactOperationFailure> {
        let checked =
            self.specialize_checked_function_value(context, owner, checked, expectation)?;
        let checked = self.attach_nested_path_evidence(owner, checked)?;
        self.record_implicit_capture_fact(owner, &checked)
            .map_err(AnalyzerExpressionError::fatal)?;
        let write = if context.is_candidate() && self.facts.expressions().contains_key(&owner) {
            self.facts
                .replace_existing_expression(owner, checked.clone())
        } else {
            self.facts.publish_new_expression(owner, checked.clone())
        };
        if let Err(error) = write {
            return Err(match error {
                super::state::ExpressionFactWriteViolation::AlreadyPublished => {
                    AnalyzerExpressionError::invariant(FinalSemanticAnalysisError::DuplicateFact {
                        family: super::SemanticFactFamily::Expression,
                    })
                }
                super::state::ExpressionFactWriteViolation::MissingPublishedFact => {
                    AnalyzerExpressionError::invariant(
                        FinalSemanticAnalysisError::WrongPayloadFamily,
                    )
                }
                super::state::ExpressionFactWriteViolation::Candidate(violation) => {
                    AnalyzerExpressionError::fact(violation)
                }
            }
            .into());
        }
        Ok(checked)
    }

    fn with_expression_guard<T>(
        &mut self,
        owner: ExprId,
        operation: impl FnOnce(&mut Self) -> Result<T, AnalyzerExpressionError>,
    ) -> Result<T, AnalyzerExpressionError> {
        if !self
            .facts
            .begin_expression(owner)
            .map_err(AnalyzerExpressionError::fact)?
        {
            return Err(AnalyzerExpressionError::invariant(
                FinalSemanticAnalysisError::ExpressionCycle { owner },
            ));
        }
        let result = operation(self);
        self.facts.end_expression(owner);
        result
    }

    pub(super) fn attach_nested_path_evidence(
        &self,
        owner: ExprId,
        checked: super::PreparedExpressionFact,
    ) -> Result<super::PreparedExpressionFact, AnalyzerExpressionError> {
        let super::PreparedExpressionFact::Resolved(complete) = checked else {
            return Ok(checked);
        };
        let module = self
            .module(owner.module())
            .map_err(AnalyzerExpressionError::fatal)?;
        let expression = module.resolve_expr(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let edges = self
            .topology
            .expression_edges(owner)
            .iter()
            .filter_map(|edge| match edge {
                arcweft_lang_hir::project::HirExpressionEvaluationEdge::Expression {
                    role,
                    ownership: arcweft_lang_hir::expr::HirExpressionChildOwnership::Owning,
                    child,
                } => Some((*child, role.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        let Some(evidence) = crate::final_analysis::match_edges::build_nested_path_evidence(
            expression.kind(),
            complete.resolution(),
            &edges,
            self.facts.expressions(),
        ) else {
            return Ok(complete.into());
        };
        Ok(complete.with_nested_path_evidence(evidence).into())
    }

    fn check_implicit_callable_expression<E>(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
        placeholders: Box<[ExprId]>,
        transaction_authority: &CandidateFactTransactionAuthority<'_>,
    ) -> Result<PreparedExpressionFact, E>
    where
        E: From<AnalyzerExpressionError> + From<CandidateFactOperationFailure>,
    {
        let expected = expectation.contextual_shape();
        let contextual = match expected {
            Some(TypeKind::Function {
                params,
                return_type,
                ..
            }) if params.len() == 1 => Some((params[0].clone(), return_type.as_ref().clone())),
            Some(_) => {
                return Err(AnalyzerExpressionError::rejected(owner).into());
            }
            None => self
                .implicit_callable_stack
                .iter()
                .rev()
                .find(|scope_context| scope_context.owner == owner)
                .and_then(|scope_context| {
                    let prior = match context.authority() {
                        super::expression_error::AnalyzerExpressionFactAuthority::Published => {
                            self.facts.expressions().get(&owner).cloned()
                        }
                        super::expression_error::AnalyzerExpressionFactAuthority::Candidate(
                            authority,
                        ) => self
                            .facts
                            .candidate_expression(&authority, owner)
                            .ok()
                            .flatten(),
                    };
                    let result = scope_context.result.clone().or_else(|| {
                        prior.as_ref().and_then(|fact| match fact {
                            PreparedExpressionFact::OwnerBound(prepared) => {
                                match prepared.resolution() {
                                    PreparedOwnerBoundResolution::Try(tried) => {
                                        tried.boundary().boundary_type().cloned()
                                    }
                                    _ => None,
                                }
                            }
                            PreparedExpressionFact::Resolved(_)
                            | PreparedExpressionFact::CompileTimeScalar(_)
                            | PreparedExpressionFact::DialogueApplication(_)
                            | PreparedExpressionFact::ContentApplication(_)
                            | PreparedExpressionFact::Method(_)
                            | PreparedExpressionFact::Entry(_)
                            | PreparedExpressionFact::Variant(_)
                            | PreparedExpressionFact::ProjectField(_)
                            | PreparedExpressionFact::ProjectRecord(_)
                            | PreparedExpressionFact::ProjectNominalTypeValue(_) => None,
                        })
                    });
                    result.map(|result| (scope_context.parameter.clone(), result))
                }),
        };
        let parameter = contextual
            .as_ref()
            .map(|(parameter, _)| parameter.clone())
            .map_or_else(
                || self.infer_implicit_parameter(context, module, owner, expression, &placeholders),
                Ok,
            )?;
        let expected_result = contextual.as_ref().map(|(_, result)| result);
        let body_expectation =
            self.project_expression_expectation(context, owner, expectation, expected_result)?;
        let (body, result, body_effects, value_results) = if matches!(
            expression.kind(),
            HirExprKind::Placeholder(HirPlaceholderKind::PartialApplication)
        ) {
            if let Some(expected) = body_expectation.complete_type() {
                self.require_source_type(context, owner, expected, &parameter)?;
            }
            (
                PreparedExpressionFact::from(PreparedOwnerBoundExpression::new(
                    PreparedExpressionShell::value(
                        parameter.clone(),
                        CheckedTypeSelection::Expected,
                        EffectSet::new(),
                    ),
                    PreparedOwnerBoundResolution::implicit_parameter(owner, parameter.clone()),
                )),
                parameter.clone(),
                crate::effect_row::EffectRow::closed(EffectSet::new()),
                vec![CallableResultSource::Returned(owner)],
            )
        } else {
            self.implicit_callable_stack
                .push(super::ImplicitCallableContext {
                    owner,
                    parameter: parameter.clone(),
                    result: expected_result.cloned(),
                    placeholders: placeholders.clone(),
                });
            let body: Result<PreparedExpressionFact, E> = (|| {
                let body = match self.check_prepared_expression_kind(
                    context,
                    module,
                    owner,
                    expression,
                    &body_expectation,
                )? {
                    Some(
                        body @ (PreparedExpressionFact::OwnerBound(_)
                        | PreparedExpressionFact::ProjectField(_)
                        | PreparedExpressionFact::ProjectRecord(_)),
                    ) => body,
                    Some(other) => {
                        PreparedExpressionFact::from(other.into_resolved().map_err(|_| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::WrongPayloadFamily,
                            )
                        })?)
                    }
                    None => PreparedExpressionFact::from(self.check_expression_kind::<E>(
                        context,
                        module,
                        owner,
                        expression,
                        &body_expectation,
                        transaction_authority,
                    )?),
                };
                if matches!(
                    &body,
                    PreparedExpressionFact::ProjectField(_)
                        | PreparedExpressionFact::ProjectRecord(_)
                ) {
                    self.record_implicit_capture_fact(owner, &body)
                        .map_err(AnalyzerExpressionError::fatal)?;
                }
                Ok(body)
            })();
            let scope = self
                .implicit_callable_stack
                .pop()
                .expect("implicit callable context was just pushed");
            let body = body?;
            if body.value_type().is_none()
                && self
                    .has_prepared_unselected_call_diagnostic(owner, &body)
                    .map_err(AnalyzerExpressionError::fact)?
            {
                return Err(AnalyzerExpressionError::rejected(owner).into());
            }
            let body_type = body.value_type().cloned().ok_or_else(|| {
                AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                )
            })?;
            let wrapped_try = match body.try_propagation() {
                Some((TryDestination::ImplicitFunctionSite(site), carrier)) if site == owner => {
                    Some(carrier)
                }
                _ => None,
            };
            let completion = self.expression_body_completion(module, owner, owner, &body)?;
            let value_results = self.checked_implicit_value_sources(
                module,
                owner,
                wrapped_try.is_some(),
                &completion,
            )?;
            let result = if let Some(carrier) = wrapped_try {
                scope
                    .result
                    .clone()
                    .filter(|result| carrier.has_boundary_family(result))
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?
            } else if let Some(expected) = scope.result {
                if body_type == TypeKind::Never {
                    expected
                } else {
                    body_type
                }
            } else {
                self.completed_body_result(module, owner, body_type, completion)?
            };
            let effects = self
                .prepared_expression_body_effects(owner, &body)
                .map_err(AnalyzerExpressionError::fatal)?;
            (body, result, effects, value_results)
        };
        let parameter_occurrences = placeholders
            .into_vec()
            .into_iter()
            .filter(|occurrence| {
                *occurrence == owner
                    || self
                        .facts
                        .expressions()
                        .get(occurrence)
                        .and_then(PreparedExpressionFact::implicit_parameter_owner)
                        == Some(owner)
            })
            .collect::<Box<[_]>>();
        if parameter_occurrences.is_empty() {
            return Err(AnalyzerExpressionError::rejected(owner).into());
        }
        let ty = TypeKind::function_with_canonical_effects(
            [parameter.clone()],
            result.clone(),
            body_effects,
        );
        if let Some(expected) = expectation.complete_type() {
            self.check_prepared_contextual_type(context, owner, expected, &ty)?;
        }
        let body = PreparedImplicitCallableBody::new(body, value_results)
            .map_err(AnalyzerExpressionError::fatal)?;
        Ok(PreparedExpressionFact::from(
            PreparedOwnerBoundExpression::new(
                PreparedExpressionShell::value(
                    ty,
                    if expectation.is_contextual() {
                        CheckedTypeSelection::Expected
                    } else {
                        CheckedTypeSelection::Inferred
                    },
                    EffectSet::new(),
                ),
                PreparedOwnerBoundResolution::implicit_callable(
                    parameter,
                    result,
                    body,
                    parameter_occurrences,
                    expectation.complete_type().cloned(),
                ),
            ),
        ))
    }

    fn infer_implicit_parameter(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        placeholders: &[ExprId],
    ) -> Result<TypeKind<crate::types::PreparedEffects>, AnalyzerExpressionError> {
        let HirExprKind::Binary(binary) = expression.kind() else {
            return Err(AnalyzerExpressionError::rejected(owner));
        };
        let left_is_placeholder = placeholders.contains(&binary.left());
        let right_is_placeholder = placeholders.contains(&binary.right());
        if left_is_placeholder == right_is_placeholder {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let concrete_owner = if left_is_placeholder {
            binary.right()
        } else {
            binary.left()
        };
        let contains_nested_placeholder = self
            .topology
            .module(concrete_owner.module())
            .filter(|topology| topology.snapshot() == module.snapshot_id())
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?
            .expression_uses()
            .implicit_callable_region(concrete_owner)
            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
            .placeholders()
            .next()
            .is_some();
        if contains_nested_placeholder {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let concrete = self.evaluate_expression(context, concrete_owner, None)?;
        concrete.value_type().cloned().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: concrete_owner,
            })
        })
    }

    fn record_implicit_capture(
        &mut self,
        site: super::super::CheckedLocalUseSite,
        local: super::LocalId,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let expression = site
            .expression_owner()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        let topology = self
            .topology
            .module(expression.module())
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        let expression_uses = topology.expression_uses();
        let binding = topology
            .local_origins()
            .binding(local)
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        let callable_owners = self
            .implicit_callable_stack
            .iter()
            .rev()
            .map(|context| context.owner)
            .collect::<Vec<_>>();
        for &callable in &callable_owners {
            let region = expression_uses
                .implicit_callable_region(callable)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let is_implicit_callable = |owner| {
                callable_owners.contains(&owner)
                    || self
                        .facts
                        .expressions()
                        .get(&owner)
                        .is_some_and(PreparedExpressionFact::creates_implicit_callable)
            };
            if !region.contains_executed_expression(expression, &is_implicit_callable) {
                continue;
            }
            if region.contains_executed_binding(binding, &is_implicit_callable) {
                continue;
            }
            self.facts
                .record_implicit_capture_use(callable, site, local)?;
        }
        Ok(())
    }

    pub(super) fn record_implicit_capture_fact(
        &mut self,
        expression: ExprId,
        fact: &super::PreparedExpressionFact,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let access = self
            .topology
            .module(expression.module())
            .and_then(|module| module.expression_uses().row(expression))
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?
            .capture_access();
        let inputs = super::super::free_capture::CheckedCaptureExpression::from_prepared(
            expression,
            fact,
            |local| self.facts.locals().get(&local),
            |child| {
                self.facts
                    .expressions()
                    .get(&child)
                    .and_then(PreparedExpressionFact::local_place_source)
            },
            access,
        )?;
        let uses = inputs
            .sources()
            .map(|input| (input.site(), input.local()))
            .collect::<Vec<_>>();
        for (site, local) in uses {
            self.record_implicit_capture(site, local)?;
        }
        Ok(())
    }

    /// Replays capture events hidden beneath a cached structural fact. The
    /// inference pass may have prepared a composite body before the callable
    /// scope was active; reusing that typed fact must not hide its direct
    /// `Value(Local)` descendants from the ledger. All local classification
    /// still comes from the prepared fact map; the HIR edge graph supplies
    /// only the already-authenticated child traversal.
    fn record_implicit_capture_descendants(
        &mut self,
        owner: ExprId,
    ) -> Result<(), FinalSemanticAnalysisError> {
        if self.implicit_callable_stack.is_empty() {
            return Ok(());
        }
        let mut pending = vec![owner];
        let mut seen = BTreeSet::from([owner]);
        while let Some(parent) = pending.pop() {
            if parent != owner
                && let Some(fact) = self.facts.expressions().get(&parent).cloned()
            {
                self.record_implicit_capture_fact(parent, &fact)?;
            }
            let children = self
                .topology
                .expression_edges(parent)
                .iter()
                .filter_map(|edge| match edge {
                    arcweft_lang_hir::project::HirExpressionEvaluationEdge::Expression {
                        ownership: arcweft_lang_hir::expr::HirExpressionChildOwnership::Owning,
                        child,
                        ..
                    } => Some(*child),
                    _ => None,
                })
                .collect::<Vec<_>>();
            for child in children.into_iter().rev() {
                if !seen.insert(child) {
                    continue;
                }
                pending.push(child);
            }
        }
        Ok(())
    }

    /// Produces only rows whose final identity depends on the project-wide C2
    /// seal. Ordinary checked expressions continue through the closed family
    /// dispatcher below; this boundary never projects a runtime nominal.
    fn check_prepared_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Option<PreparedExpressionFact>, AnalyzerExpressionError> {
        let expected = expectation.contextual_shape();
        match expression.kind() {
            HirExprKind::Try(operation) => self
                .prepare_try_expression(
                    context,
                    module,
                    owner,
                    expression.scope(),
                    operation,
                    expectation,
                )
                .map(Some),
            HirExprKind::Thread(thread) => self
                .prepare_thread_expression(context, module, owner, thread, expectation)
                .map(Some),
            HirExprKind::Pipe(pipe) => self
                .prepare_pipe_expression(context, owner, pipe, expectation)
                .map(Some),
            HirExprKind::Placeholder(HirPlaceholderKind::PipeLeft) => {
                let pipe_owner = self
                    .topology
                    .module(owner.module())
                    .ok_or_else(|| {
                        AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                    })?
                    .expression_uses()
                    .pipe_left_owner(owner)
                    .map_err(|_| {
                        AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                    })?;
                let pipe = self
                    .pipe_stack
                    .iter()
                    .rev()
                    .find(|context| pipe_owner == Some(context.owner))
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                if let Some(expected) = expectation.complete_type() {
                    let mismatch = self
                        .source_type_preparation(context.work())
                        .and_then(|types| {
                            types.contextual_type_mismatch(owner, expected, &pipe.value)
                        })
                        .map_err(AnalyzerExpressionError::fatal)?;
                    if mismatch {
                        return Err(AnalyzerExpressionError::rejected(owner));
                    }
                }
                let prepared = PreparedOwnerBoundExpression::new(
                    PreparedExpressionShell::value(
                        pipe.value.clone(),
                        CheckedTypeSelection::Expected,
                        EffectSet::new(),
                    ),
                    PreparedOwnerBoundResolution::pipe_left(pipe.owner),
                );
                Ok(Some(PreparedExpressionFact::from(prepared)))
            }
            HirExprKind::Placeholder(HirPlaceholderKind::PartialApplication) => {
                let enclosing = self
                    .implicit_callable_stack
                    .iter()
                    .rev()
                    .find(|context| context.placeholders.contains(&owner))
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                let implicit_owner = enclosing.owner;
                let declarations = self
                    .facts
                    .effect_declarations()
                    .map_err(AnalyzerExpressionError::fact)?;
                let parameter = self
                    .source_type_preparation(context.work())
                    .and_then(|types| {
                        types.retain_prepared(owner, &enclosing.parameter, declarations.read())
                    })
                    .map_err(AnalyzerExpressionError::fatal)?;
                if let Some(expected) = expectation.complete_type() {
                    self.require_source_type(context, owner, expected, &parameter)?;
                }
                let prepared = PreparedOwnerBoundExpression::new(
                    PreparedExpressionShell::value(
                        parameter.clone(),
                        CheckedTypeSelection::Expected,
                        EffectSet::new(),
                    ),
                    PreparedOwnerBoundResolution::implicit_parameter(implicit_owner, parameter),
                );
                Ok(Some(PreparedExpressionFact::from(prepared)))
            }
            HirExprKind::AttachedContentApplication(application) => self
                .prepare_dialogue_content_application(
                    context,
                    module,
                    owner,
                    application,
                    expectation,
                )
                .map(Some),
            HirExprKind::EntityReference(reference)
                if reference
                    .as_resolved()
                    .and_then(|reference| {
                        reference.project_entity_public_id(
                            arcweft_id::ProjectEntityReferenceFamily::Entry,
                        )
                    })
                    .is_some() =>
            {
                let reference = reference.as_resolved().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
                })?;
                self.prepare_entry_reference(context, module, owner, reference, expected)
                    .map(Some)
            }
            HirExprKind::ShortVariant(_) => self.prepare_variant_expression_kind(
                context.work(),
                owner,
                expression,
                expected,
                expectation.is_enum_constructor_head(),
            ),
            HirExprKind::Path(path) => self
                .prepare_path_expression(context, module, owner, expression, path, expected)
                .map(Some),
            HirExprKind::Record(record) => {
                let declaration = match self
                    .symbols
                    .resolve_hir_type_target(
                        module.key().path(),
                        record.path(),
                        expression_span(module, owner).map_err(AnalyzerExpressionError::fatal)?,
                    )
                    .map_err(|_| AnalyzerExpressionError::rejected(owner))?
                {
                    ProjectTypeTarget::Nominal(declaration) => declaration.clone(),
                    ProjectTypeTarget::External(_) => {
                        return Err(AnalyzerExpressionError::rejected(owner));
                    }
                };
                self.prepare_project_record_expression(
                    context,
                    owner,
                    &declaration,
                    record.fields(),
                    expectation,
                )
                .map(Some)
            }
            HirExprKind::RecordLiteral(record) => {
                let Some(TypeKind::ProjectNominal(expected_nominal)) = expected else {
                    return Err(AnalyzerExpressionError::rejected(owner));
                };
                let declaration = self
                    .symbols
                    .nominal(expected_nominal.declaration())
                    .cloned()
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                self.prepare_project_record_expression(
                    context,
                    owner,
                    &declaration,
                    record.fields(),
                    expectation,
                )
                .map(Some)
            }
            HirExprKind::Select(select) => {
                if let Some(variant) =
                    self.prepare_qualified_variant_select(context, module, owner, select, expected)?
                {
                    return Ok(Some(variant));
                }
                if let Some(callable) =
                    self.prepare_declared_callable_value(context, module, owner, expected)?
                {
                    return Ok(Some(callable));
                }
                self.check_select_expression(context, owner, select)
                    .map(Some)
            }
            _ => Ok(None),
        }
    }

    fn prepare_try_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        scope: ScopeId,
        operation: &arcweft_lang_hir::expr::HirTryExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let operand = self.evaluate_expression(context, operation.operand(), None)?;
        let Some(operand_type) = operand.value_type() else {
            if self
                .has_prepared_unselected_call_diagnostic(operation.operand(), &operand)
                .map_err(AnalyzerExpressionError::fact)?
            {
                return Err(AnalyzerExpressionError::rejected(owner));
            }
            return Err(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                    owner: operation.operand(),
                },
            ));
        };
        let carrier = CheckedTryCarrier::from_operand_type(operand_type)
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        let types = self
            .source_type_preparation(context.work())
            .map_err(AnalyzerExpressionError::fatal)?;
        let boundary =
            self.resolve_prepared_try_boundary(&types, module, owner, scope, &carrier)?;
        let wrapped = match &boundary {
            PreparedTryBoundary::ImplicitFunctionSite { lookup_owner, .. } => {
                *lookup_owner == owner
            }
            PreparedTryBoundary::ExplicitFunctionSite { lookup_owner, .. } => {
                let site = module.resolve_expr(*lookup_owner).map_err(|_| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                })?;
                matches!(site.kind(), HirExprKind::Closure(closure) if closure.body() == owner)
            }
            _ => false,
        };
        let expected = if wrapped {
            boundary
                .boundary_type()
                .and_then(|ty| carrier.wrapped_success(ty))
        } else {
            expectation
                .complete_type()
                .filter(|ty| !carrier.has_boundary_family(ty))
        };
        if let Some(expected) = expected
            && types
                .contextual_type_mismatch(owner, expected, carrier.success())
                .map_err(AnalyzerExpressionError::fatal)?
        {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let expected = expected.cloned();
        Ok(PreparedExpressionFact::from(
            PreparedOwnerBoundExpression::new(
                PreparedExpressionShell::value(
                    carrier.success().clone(),
                    expectation
                        .contextual_shape()
                        .map_or(CheckedTypeSelection::Inferred, |_| {
                            CheckedTypeSelection::Expected
                        }),
                    operand.effects().clone(),
                ),
                PreparedOwnerBoundResolution::try_expression(carrier, boundary, expected),
            ),
        ))
    }

    fn prepare_project_record_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        declaration: &ProjectNominalDeclaration,
        fields: &[HirRecordField],
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let (nominal, type_selection, fields) =
            self.check_project_record_fields(context, owner, declaration, fields, expectation)?;
        let nominal = crate::final_analysis::prepared::PreparedProjectNominal::new(nominal);
        let effects = self
            .facts
            .effect_declarations()
            .map_err(AnalyzerExpressionError::fact)?;
        let shell_type = self
            .source_type_preparation(context.work())
            .and_then(|source| source.retain_prepared(owner, nominal.ty(), effects.read()))
            .map_err(AnalyzerExpressionError::fatal)?;
        Ok(PreparedExpressionFact::from(
            crate::final_analysis::PreparedProjectRecordExpression::new(
                PreparedExpressionShell::value(shell_type, type_selection, EffectSet::new()),
                nominal,
                fields,
            ),
        ))
    }

    fn prepare_entry_reference(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        reference: &HirIdRef,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let family = arcweft_id::ProjectEntityReferenceFamily::Entry;
        let public_id = reference.project_entity_public_id(family).ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                owner,
            })
        })?;
        let mut matches = self.executable.items().filter_map(|item| {
            let HirItemKind::Entry(entry) = item.item().kind() else {
                return None;
            };
            let candidate = entry
                .id()
                .value()?
                .as_resolved()?
                .project_entity_public_id(family)?;
            (candidate == public_id).then_some(item.id())
        });
        let local = matches.next();
        let imported = self
            .imported_graph_candidate(
                module,
                reference,
                expression_span(module, owner).map_err(AnalyzerExpressionError::fatal)?,
                family,
            )
            .map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                    owner,
                })
            })?;
        if matches.next().is_some() || local.is_some() && imported.is_some() {
            return Err(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::ValueResolutionFailed { owner },
            ));
        }
        let type_selection = if expected.is_some() {
            CheckedTypeSelection::Expected
        } else {
            CheckedTypeSelection::Inferred
        };
        if let Some(imported) = imported {
            let ty = self.prepare_catalog_entity_type(context, owner, &imported.ty(), expected)?;
            return Ok(PreparedExpressionFact::from(
                crate::final_analysis::prepared::PreparedResolvedExpression::value(
                    ty,
                    type_selection,
                    EffectSet::new(),
                    CheckedExpressionResolution::Value(
                        CheckedValueResolution::ImportedProjectEntity(imported),
                    ),
                ),
            ));
        }
        let lookup_owner = local.ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                owner,
            })
        })?;
        let prepared = super::PreparedEntryExpression::new(
            super::PreparedEntryReference::new(public_id, lookup_owner),
            type_selection,
        );
        if let Some(expected) = expected {
            let actual = prepared.shell().value_type().ok_or_else(|| {
                AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                )
            })?;
            self.check_prepared_contextual_type(context, owner, expected, actual)?;
        }
        Ok(PreparedExpressionFact::from(prepared))
    }

    fn prepare_catalog_entity_type(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        ty: &TypeKind,
        expected: Option<&TypeKind<PreparedEffects>>,
    ) -> Result<TypeKind<PreparedEffects>, AnalyzerExpressionError> {
        let ty = self
            .retain_source_value_type(context, owner, ty)
            .map_err(AnalyzerExpressionError::fatal)?;
        if let Some(expected) = expected {
            self.require_source_type(context, owner, expected, &ty)?;
        }
        Ok(ty)
    }

    fn prepare_project_variant_owner(
        &mut self,
        work: super::preparation_work::AnalyzerPreparationWork<'_>,
        owner: ExprId,
        expected_nominal: &crate::types::ProjectNominalType<crate::types::PreparedEffects>,
    ) -> Result<
        super::PreparedVariantOwnerSeed<crate::types::PreparedEffects>,
        AnalyzerExpressionError,
    > {
        let declaration = self
            .symbols
            .nominal(expected_nominal.declaration())
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        let ProjectNominalBody::Enum { .. } = declaration.body() else {
            return Err(AnalyzerExpressionError::rejected(owner));
        };
        let source = super::expression_types::SourceTypePreparation::new(
            &self.types,
            &self
                .staged_callables
                .as_ref()
                .ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::CheckedCallableCatalog,
                    )
                })?
                .builder,
            &self.topology,
            work.clone(),
        );
        let (graph, _) = self
            .facts
            .prepared_calls_mut()
            .map_err(|error| AnalyzerExpressionError::fatal(error.into()))?
            .effect_declarations_mut()
            .map_err(|error| AnalyzerExpressionError::Call {
                owner,
                failure: super::calls::CallAnalysisFailure::Invariant(
                    super::calls::CallAnalysisInvariant::Constraint(error),
                ),
            })?
            .relation();
        source
            .project_variant_owner(owner, declaration, expected_nominal, graph)
            .map_err(|error| match error {
                FinalSemanticAnalysisError::SourceTypeRetention {
                    error:
                        crate::final_analysis::SourceTypeRetentionFailure::Type(
                            crate::types::TypeInstantiationError::TypeArgumentCount { .. }
                            | crate::types::TypeInstantiationError::NominalDeclarationMismatch,
                        ),
                    ..
                } => AnalyzerExpressionError::rejected(owner),
                error => AnalyzerExpressionError::fatal(error),
            })
    }

    fn check_expression_kind<E>(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
        transaction_authority: &CandidateFactTransactionAuthority<'_>,
    ) -> Result<PreparedResolvedExpression, E>
    where
        E: From<AnalyzerExpressionError> + From<CandidateFactOperationFailure>,
    {
        if expression.is_poisoned() {
            return Err(
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner).into(),
            );
        }
        match expression.kind() {
            HirExprKind::Block(block) => self
                .check_control_block_expression(context, module, owner, block, expectation)
                .map_err(E::from),
            HirExprKind::ComputationBlock(block) => self
                .check_control_computation_block_expression(
                    context,
                    module,
                    owner,
                    block,
                    expectation,
                )
                .map_err(E::from),
            HirExprKind::NamedBlock(block) => self
                .check_control_named_block_expression(context, module, owner, block, expectation)
                .map_err(E::from),
            HirExprKind::Loop(loop_expression) => self
                .check_control_loop_expression(context, module, owner, loop_expression, expectation)
                .map_err(E::from),
            HirExprKind::If(conditional) => self
                .check_control_if_expression(context, owner, conditional, expectation)
                .map_err(E::from),
            HirExprKind::IfLet(conditional) => self
                .check_control_if_let_expression(context, module, owner, conditional, expectation)
                .map_err(E::from),
            HirExprKind::Match(match_expr) => self
                .check_control_match_expression(context, module, owner, match_expr, expectation)
                .map_err(E::from),
            _ => self.check_noncontrol_expression_kind::<E>(
                context,
                module,
                owner,
                expression,
                expectation,
                transaction_authority,
            ),
        }
    }

    fn check_noncontrol_expression_kind<E>(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
        transaction_authority: &CandidateFactTransactionAuthority<'_>,
    ) -> Result<PreparedResolvedExpression, E>
    where
        E: From<AnalyzerExpressionError> + From<CandidateFactOperationFailure>,
    {
        let expected = expectation.contextual_shape();
        if let Some(checked) =
            self.check_leaf_expression_kind(context, owner, expression, expected)?
        {
            return Ok(checked);
        }
        if let Some(checked) =
            self.check_sequence_expression_kind(context, owner, expression, expectation)?
        {
            return Ok(checked);
        }
        if let Some(checked) = self.check_binary_expression_kind(
            context,
            module,
            owner,
            expression,
            expectation.complete_type(),
        )? {
            return Ok(checked);
        }
        if let Some(checked) =
            self.check_unary_expression_kind(context, module, owner, expression, expectation)?
        {
            return Ok(checked);
        }
        if let Some(checked) =
            self.check_closure_expression_kind(context, module, owner, expression, expectation)?
        {
            return Ok(checked);
        }
        if let Some(checked) =
            self.check_flow_expression_kind(context, module, owner, expression, expectation)?
        {
            return Ok(checked);
        }
        if let Some(checked) =
            self.check_aggregate_expression_kind(context, module, owner, expression, expectation)?
        {
            return Ok(checked);
        }
        self.check_entity_expression_kind::<E>(
            context,
            module,
            owner,
            expression,
            expectation,
            transaction_authority,
        )?
        .ok_or_else(|| AnalyzerExpressionError::rejected(owner))
        .map_err(E::from)
    }
    fn prepare_path_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        path: &arcweft_lang_hir::leaf::HirPathValue,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let path = path.as_resolved().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
        })?;
        if let Some(resolution) = self
            .resolve_path_value(module, owner, expression.scope(), path)
            .map_err(AnalyzerExpressionError::fatal)?
        {
            let ty = match &resolution {
                CheckedValueResolution::Local(local) => self.facts.locals().get(local).cloned(),
                CheckedValueResolution::ProjectCallable(callable) => {
                    Some(self.prepare_named_callable_value_type(context, callable)?)
                }
                _ => value_resolution_type(self.catalogs.world, &resolution)
                    .map(|ty| self.retain_source_value_type(context, owner, &ty))
                    .transpose()
                    .map_err(AnalyzerExpressionError::fatal)?,
            }
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
            return Ok(
                crate::final_analysis::prepared::PreparedResolvedExpression::value(
                    ty,
                    CheckedTypeSelection::Inferred,
                    EffectSet::new(),
                    CheckedExpressionResolution::Value(resolution),
                )
                .into(),
            );
        }
        if let Some(callable) =
            self.prepare_declared_callable_value(context, module, owner, expected)?
        {
            return Ok(callable);
        }
        if let Some(field) = self.prepare_project_field_path_receiver(
            context.work(),
            module,
            owner,
            expression.scope(),
            path,
        )? {
            return Ok(field);
        }
        let (ty, variant_owner, ordinal, selection) = if let (
            Some(expected),
            HirPathRoot::ImplicitCrate,
            [HirPathSegment::Identifier(name)],
        ) =
            (expected, path.root(), path.segments())
        {
            if let TypeKind::CompileTimeEnum(enum_type) = expected {
                let value = self.resolve_closed_enum_value(owner, *enum_type, name)?;
                return Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        expected.clone(),
                        CheckedTypeSelection::Expected,
                        EffectSet::new(),
                        CheckedExpressionResolution::CompileTimeEnum(value),
                    )
                    .into(),
                );
            }
            let (seed, ordinal) =
                self.resolve_short_variant(context.work(), owner, expected, name, false)?;
            (
                expected.clone(),
                seed,
                ordinal,
                CheckedTypeSelection::Expected,
            )
        } else {
            let resolved = resolve_closed_variant_path(
                &self
                    .source_type_preparation(context.work())
                    .map_err(AnalyzerExpressionError::fatal)?,
                self.catalogs.world.environment().typecheck_env(),
                path,
                owner,
            )
            .map_err(AnalyzerExpressionError::fatal)?;
            let Some((ty, seed, ordinal)) = resolved else {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::UnknownValuePath {
                        owner,
                        path: Box::new(path.clone()),
                        path_source: expression_span(module, owner)
                            .map_err(AnalyzerExpressionError::fatal)?,
                    },
                ));
            };
            (ty, seed, ordinal, CheckedTypeSelection::Inferred)
        };
        let prepared = super::PreparedVariantExpression::try_new(
            super::PreparedExpressionShell::value(ty, selection, EffectSet::new()),
            variant_owner,
            ordinal,
        )
        .ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidNominalOwner)
        })?;
        Ok(PreparedExpressionFact::from(prepared))
    }

    fn check_leaf_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expression: &HirExpr,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        match expression.kind() {
            HirExprKind::Unit => Ok(structural_expression(
                TypeKind::Unit,
                CheckedTypeSelection::Inferred,
            )),
            HirExprKind::Literal(literal) => {
                if matches!(literal, HirLiteral::String(_))
                    && let Some(expected @ TypeKind::CompileTimeScalar(scalar)) = expected
                    && scalar.kind() == crate::types::CompileTimeScalarKind::FontFamily
                {
                    crate::checked_text_proxy::reduce_scalar_literal(
                        literal,
                        &crate::checked_text_proxy::CheckedCompileTimeScalarKind::FontFamily,
                    )
                    .map_err(|_| AnalyzerExpressionError::rejected(owner))?;
                    return Ok(Some(
                        crate::final_analysis::prepared::PreparedResolvedExpression::value(
                            expected.clone(),
                            CheckedTypeSelection::Expected,
                            EffectSet::new(),
                            CheckedExpressionResolution::Literal(literal.clone()),
                        ),
                    ));
                }
                if let HirLiteral::UnitNumber(arcweft_lang_hir::leaf::HirUnitNumberLiteral::Value {
                    unit,
                    ..
                }) = literal
                    && let Some(kind) = super::expression_types::unit_scalar_kind(*unit, expected)
                {
                    use crate::checked_text_proxy::CheckedCompileTimeScalarKind;
                    let checked_kind = match kind {
                        crate::types::CompileTimeScalarKind::Length => {
                            CheckedCompileTimeScalarKind::Length
                        }
                        crate::types::CompileTimeScalarKind::Ratio => {
                            CheckedCompileTimeScalarKind::Ratio
                        }
                        crate::types::CompileTimeScalarKind::Angle => {
                            CheckedCompileTimeScalarKind::Angle
                        }
                        _ => return Err(AnalyzerExpressionError::rejected(owner)),
                    };
                    crate::checked_text_proxy::reduce_scalar_literal(literal, &checked_kind)
                        .map_err(|_| AnalyzerExpressionError::rejected(owner))?;
                    let (ty, selection) = match literal_type(literal, expected) {
                        Some(pair) => pair,
                        None => (
                            self.retain_source_value_type(
                                context,
                                owner,
                                &self.compile_time_scalar_type(&checked_kind),
                            )
                            .map_err(AnalyzerExpressionError::fatal)?,
                            CheckedTypeSelection::Inferred,
                        ),
                    };
                    return Ok(Some(
                        crate::final_analysis::prepared::PreparedResolvedExpression::value(
                            ty,
                            selection,
                            EffectSet::new(),
                            CheckedExpressionResolution::Literal(literal.clone()),
                        ),
                    ));
                }
                let (ty, selection) = literal_type(literal, expected)
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        ty,
                        selection,
                        EffectSet::new(),
                        CheckedExpressionResolution::Literal(literal.clone()),
                    ),
                )
            }
            _ => return Ok(None),
        }
        .map(Some)
    }
    fn check_sequence_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        let expected = expectation.contextual_shape();
        match expression.kind() {
            HirExprKind::Tuple(tuple) => {
                let contextual = match expected {
                    Some(TypeKind::Tuple(items)) if items.len() == tuple.elements().len() => {
                        Some(items)
                    }
                    _ => None,
                };
                let children = tuple
                    .elements()
                    .iter()
                    .enumerate()
                    .map(|(index, child)| {
                        self.evaluate_expression_with_expectation(
                            context,
                            *child,
                            self.project_expression_expectation(
                                context,
                                owner,
                                expectation,
                                contextual.map(|items| &items[index]),
                            )?,
                        )
                    })
                    .collect::<Result<Vec<_>, AnalyzerExpressionError>>()?;
                let child_types = children
                    .iter()
                    .map(|value| {
                        value.value_type().cloned().ok_or_else(|| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(structural_expression(
                    TypeKind::Tuple(child_types),
                    CheckedTypeSelection::Inferred,
                ))
            }
            HirExprKind::BracketSequence(sequence) => {
                let item_expectation = self.project_expression_expectation(
                    context,
                    owner,
                    expectation,
                    expected_item(expected),
                )?;
                let children =
                    self.check_expressions(context, sequence.elements(), &item_expectation)?;
                let child_types = children
                    .iter()
                    .map(|value| {
                        value.value_type().ok_or_else(|| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let item = common_type(child_types, item_expectation.contextual_shape())
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                self.checked_bracket_sequence_expression(
                    context,
                    owner,
                    expectation,
                    item,
                    sequence.elements().len(),
                    if expected.is_some() {
                        CheckedTypeSelection::Expected
                    } else {
                        CheckedTypeSelection::Inferred
                    },
                )
            }
            HirExprKind::NumericBracketSequence(sequence) => {
                let item = integer_suffix_type(sequence.common_suffix())
                    .or_else(|| expected_item(expected).cloned())
                    .unwrap_or(TypeKind::I32);
                for (ordinal, element) in sequence.elements().iter().enumerate() {
                    if !nonnegative_integer_magnitude_fits(element.magnitude(), &item) {
                        let item = self
                            .observe_source_type_with_dependencies(context, owner, &item)
                            .map_err(AnalyzerExpressionError::fatal)?;
                        return Err(AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::CompactNumericElementOutOfRange {
                                owner,
                                ordinal: u32::try_from(ordinal).map_err(|_| {
                                    AnalyzerExpressionError::fatal(
                                        FinalSemanticAnalysisError::AccountingOverflow,
                                    )
                                })?,
                                item: Box::new(item),
                            },
                        ));
                    }
                }
                self.checked_bracket_sequence_expression(
                    context,
                    owner,
                    expectation,
                    item,
                    sequence.elements().len(),
                    if sequence.common_suffix().is_some() {
                        CheckedTypeSelection::Explicit
                    } else if expected.is_some() {
                        CheckedTypeSelection::Expected
                    } else {
                        CheckedTypeSelection::DefaultNumericFallback
                    },
                )
            }
            HirExprKind::ArrayRepeat(repeat) => {
                let value = self.evaluate_expression_with_expectation(
                    context,
                    repeat.value(),
                    self.project_expression_expectation(
                        context,
                        owner,
                        expectation,
                        expected_item(expected),
                    )?,
                )?;
                let length =
                    self.evaluate_expression(context, repeat.length(), Some(&TypeKind::USize))?;
                let length = array_repeat_length(&length)
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                let value_type = value.value_type().cloned().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: repeat.value(),
                        },
                    )
                })?;
                let ty = TypeKind::Array {
                    item: Box::new(value_type),
                    len: ArrayLength::Const(length),
                };
                if let Some(expected) = expectation.complete_type() {
                    self.require_source_type(context, owner, expected, &ty)?;
                }
                Ok(structural_expression(
                    ty,
                    if expected.is_some() {
                        CheckedTypeSelection::Expected
                    } else {
                        CheckedTypeSelection::Inferred
                    },
                ))
            }
            HirExprKind::Range(range) => {
                let item_expectation = self.project_expression_expectation(
                    context,
                    owner,
                    expectation,
                    expected_item(expected),
                )?;
                let mut bounds = Vec::new();
                if let Some(start) = range.start() {
                    bounds.push(self.evaluate_expression_with_expectation(
                        context,
                        start,
                        item_expectation.clone(),
                    )?);
                }
                if let Some(end) = range.end() {
                    bounds.push(self.evaluate_expression_with_expectation(
                        context,
                        end,
                        item_expectation.clone(),
                    )?);
                }
                let bound_types = bounds
                    .iter()
                    .map(|value| {
                        value.value_type().ok_or_else(|| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let item = common_type(bound_types, item_expectation.complete_type())
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                Ok(structural_expression(
                    TypeKind::Range(Box::new(item)),
                    CheckedTypeSelection::Inferred,
                ))
            }
            _ => return Ok(None),
        }
        .map(Some)
    }
    fn checked_bracket_sequence_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expectation: &AnalyzerExpressionExpectation<'_>,
        item: TypeKind<PreparedEffects>,
        element_count: usize,
        selection: CheckedTypeSelection,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let ty = if matches!(expectation.contextual_shape(), Some(TypeKind::Array { .. })) {
            TypeKind::Array {
                item: Box::new(item),
                len: ArrayLength::Const(element_count),
            }
        } else {
            TypeKind::Vec(Box::new(item))
        };
        if let Some(expected) = expectation.complete_type() {
            self.require_source_type(context, owner, expected, &ty)?;
        }
        Ok(structural_expression(ty, selection))
    }

    fn check_binary_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        _module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        match expression.kind() {
            HirExprKind::Binary(binary) => {
                let left = self.evaluate_expression(context, binary.left(), None)?;
                let left_type = left.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: binary.left(),
                        },
                    )
                })?;
                let right = self.evaluate_expression(context, binary.right(), Some(left_type))?;
                let right_type = right.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: binary.right(),
                        },
                    )
                })?;
                let ty = match binary.operator() {
                    HirBinaryOp::Implies
                    | HirBinaryOp::Or
                    | HirBinaryOp::And
                    | HirBinaryOp::In
                    | HirBinaryOp::Equal
                    | HirBinaryOp::NotEqual
                    | HirBinaryOp::GreaterOrEqual
                    | HirBinaryOp::LessOrEqual
                    | HirBinaryOp::Greater
                    | HirBinaryOp::Less => TypeKind::Bool,
                    HirBinaryOp::Merge
                    | HirBinaryOp::Add
                    | HirBinaryOp::Subtract
                    | HirBinaryOp::Multiply
                    | HirBinaryOp::Divide
                    | HirBinaryOp::Remainder => common_type([left_type, right_type], expected)
                        .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?,
                };
                Ok(structural_expression(ty, CheckedTypeSelection::Inferred))
            }
            _ => return Ok(None),
        }
        .map(Some)
    }

    fn check_unary_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        match expression.kind() {
            HirExprKind::Unary(unary) => {
                let operand = self.evaluate_expression_with_expectation(
                    context,
                    unary.operand(),
                    expectation.clone(),
                )?;
                let operand_type = operand.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: unary.operand(),
                        },
                    )
                })?;
                let ty = match unary.operator() {
                    HirUnaryOp::Not => TypeKind::Bool,
                    HirUnaryOp::Negate => operand_type.clone(),
                };
                Ok(structural_expression(ty, CheckedTypeSelection::Inferred))
            }
            HirExprKind::Borrow(borrow) => {
                let operand = self.evaluate_expression(context, borrow.operand(), None)?;
                if borrow.kind() == HirBorrowKind::Mutable
                    && let PreparedExpressionFact::ProjectField(field) = &operand
                    && self.record_invariants.protects(field)
                {
                    return Err(AnalyzerExpressionError::rejected(owner));
                }
                let kind = match borrow.kind() {
                    HirBorrowKind::Shared => BorrowKind::Shared,
                    HirBorrowKind::Mutable => BorrowKind::Mutable,
                };
                let operand_type = operand.value_type().cloned().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: borrow.operand(),
                        },
                    )
                })?;
                Ok(structural_expression(
                    TypeKind::BorrowRef {
                        kind,
                        lifetime: None,
                        inner: Box::new(operand_type),
                    },
                    CheckedTypeSelection::Inferred,
                ))
            }
            HirExprKind::Dereference(dereference) => {
                let operand = self.evaluate_expression(context, dereference.operand(), None)?;
                let operand_type = operand.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: dereference.operand(),
                        },
                    )
                })?;
                let TypeKind::BorrowRef { inner, .. } = operand_type else {
                    return Err(AnalyzerExpressionError::rejected(owner));
                };
                Ok(structural_expression(
                    inner.as_ref().clone(),
                    CheckedTypeSelection::Inferred,
                ))
            }
            HirExprKind::Index(index) => {
                let target = self.evaluate_expression(context, index.target(), None)?;
                let target_type = target.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: index.target(),
                        },
                    )
                })?;
                let ty = indexed_item(target_type)
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                self.evaluate_expression(context, index.index(), None)?;
                Ok(structural_expression(ty, CheckedTypeSelection::Inferred))
            }
            HirExprKind::Try(_) => return Ok(None),
            HirExprKind::Await(operation) => {
                let operand = self.evaluate_expression(context, operation.operand(), None)?;
                let operand_type = operand.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: operation.operand(),
                        },
                    )
                })?;
                let ty = match operand_type {
                    TypeKind::Need(item) | TypeKind::ThreadHandle(item) => item.as_ref().clone(),
                    _ => {
                        return Err(AnalyzerExpressionError::rejected(owner));
                    }
                };
                let observers =
                    self.check_await_pending_observers(context, module, operation.branches())?;
                let resolution = CheckedExpressionResolution::Await(CheckedAwait::new(
                    operation.operand(),
                    observers,
                ));
                let mut effects = EffectSet::new();
                effects.insert(EffectId::control_suspend());
                Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        ty,
                        CheckedTypeSelection::Inferred,
                        effects,
                        resolution,
                    ),
                )
            }
            _ => return Ok(None),
        }
        .map(Some)
    }

    fn check_await_pending_observers(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        branches: &[arcweft_lang_hir::expr::HirAwaitBranch],
    ) -> Result<Vec<CheckedAwaitPendingObserver>, AnalyzerExpressionError> {
        branches
            .iter()
            .map(|branch| {
                if branch.kind() == HirAwaitBranchKind::Recovered {
                    return Err(AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::RecoveredOwner,
                    ));
                }
                if branch.kind() != HirAwaitBranchKind::Pending {
                    return Err(AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::WrongPayloadFamily,
                    ));
                }
                let pattern = branch.pattern().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
                })?;
                self.seed_contextual_pattern_locals(context, module, pattern, &TypeKind::Progress)
                    .map_err(AnalyzerExpressionError::fatal)?;
                // An enclosing call may seal its effect graph immediately.
                // Complete the observer in the Await owner's transaction,
                // after its Progress binding and before that call is checked.
                match branch.body() {
                    arcweft_lang_hir::stmt::HirContextualStmtBody::Ordinary {
                        statements, ..
                    } => self.evaluate_block_statement_uses(context, module, statements)?,
                    arcweft_lang_hir::stmt::HirContextualStmtBody::Thread(body) => {
                        self.evaluate_thread_body_uses(context, module, body)?;
                    }
                }
                Ok(CheckedAwaitPendingObserver::new(pattern))
            })
            .collect()
    }

    /// The body continuation and exact receiving callable are derived from the
    /// typed HIR evaluation/transfer rows. Named scopes never intercept Return.
    fn completed_body_result(
        &self,
        module: &HirModule,
        body: ExprId,
        body_type: TypeKind<crate::types::PreparedEffects>,
        continuation: completion::BodyCompletion,
    ) -> Result<TypeKind<crate::types::PreparedEffects>, AnalyzerExpressionError> {
        let returns = continuation
            .returns()
            .iter()
            .map(|&statement| {
                let value = Self::return_operand(module, statement)?;
                Ok::<_, AnalyzerExpressionError>((value, self.return_operand_type(value)?))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if returns.is_empty() && !continuation.continues() {
            return Ok(body_type);
        }
        let results = returns
            .iter()
            .map(|(_, ty)| *ty)
            .chain(continuation.continues().then_some(&body_type));
        if let Some(result) = common_type(results, None) {
            return Ok(result);
        }
        Self::reject_body_result_join(
            module,
            body,
            returns.into_iter().map(|(value, _)| value),
            continuation.continues(),
        )
    }

    fn return_operand(
        module: &HirModule,
        statement: super::StmtId,
    ) -> Result<ExprId, AnalyzerExpressionError> {
        let source = module.resolve_stmt(statement).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        match source.kind().evaluation_plan() {
            HirStmtEvaluationPlan::Value {
                kind: HirStmtValuePlanKind::Return,
                expression: Some(value),
                ..
            } => Ok(value),
            _ => Err(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::WrongPayloadFamily,
            )),
        }
    }

    fn return_operand_type(
        &self,
        value: ExprId,
    ) -> Result<&TypeKind<PreparedEffects>, AnalyzerExpressionError> {
        self.facts
            .expressions()
            .get(&value)
            .and_then(PreparedExpressionFact::value_type)
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner: value },
                )
            })
    }

    fn reject_body_result_join<T>(
        module: &HirModule,
        body: ExprId,
        returns: impl IntoIterator<Item = ExprId>,
        falls_through: bool,
    ) -> Result<T, AnalyzerExpressionError> {
        let source_span = expression_span(module, body).map_err(AnalyzerExpressionError::fatal)?;
        let mut result_sources = returns
            .into_iter()
            .map(|value| expression_span(module, value).map_err(AnalyzerExpressionError::fatal))
            .collect::<Result<Vec<_>, _>>()?;
        if falls_through {
            result_sources.push(source_span.clone());
        }
        Err(AnalyzerExpressionError::Rejected(
            super::expression_error::AnalyzerExpressionRejection::ResultJoin {
                owner: body,
                source_span,
                result_sources: result_sources.into_boxed_slice(),
            },
        ))
    }

    fn check_control_block_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        block: &arcweft_lang_hir::expr::HirBlockExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        self.evaluate_block_statement_uses(context, module, block.statements())?;
        let returns = !self
            .block_statements_completion(module, block.statements(), None)?
            .continues();
        let tail = self.evaluate_expression_with_expectation(
            context,
            block.tail(),
            if returns {
                AnalyzerExpressionExpectation::Unconstrained
            } else {
                expectation.clone()
            },
        )?;
        if context.is_candidate()
            && tail.value_type().is_none()
            && self
                .has_unselected_call_diagnostic(context, block.tail())
                .map_err(AnalyzerExpressionError::fact)?
        {
            // The enclosing candidate owns this contextual rejection.
            // Preserve its call diagnostic instead of turning a known
            // rejected tail into a missing expression-type invariant.
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let tail_type = tail.value_type().cloned().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: block.tail(),
            })
        })?;
        let tail_selection = tail.type_selection().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: block.tail(),
            })
        })?;
        Ok(structural_expression(
            if returns { TypeKind::Never } else { tail_type },
            tail_selection,
        ))
    }

    fn check_control_computation_block_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        block: &arcweft_lang_hir::expr::HirComputationBlockExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let expected = expectation.contextual_shape();
        self.evaluate_block_statement_uses(context, module, block.statements())?;
        let statements = block
            .kind()
            .is_carrier()
            .then(|| self.block_statements_completion(module, block.statements(), None))
            .transpose()?;
        let expected_success = match (block.kind(), expected) {
            (HirComputationBlockKind::Result, Some(TypeKind::Result { ok, .. })) => {
                Some(ok.as_ref())
            }
            (HirComputationBlockKind::Option, Some(TypeKind::Option(item))) => Some(item.as_ref()),
            _ => None,
        };
        let tail = self.evaluate_expression_with_expectation(
            context,
            block.tail(),
            if statements
                .as_ref()
                .is_some_and(|statements| !statements.continues())
            {
                AnalyzerExpressionExpectation::Unconstrained
            } else {
                self.project_expression_expectation(context, owner, expectation, expected_success)?
            },
        )?;
        let mut tail_type = tail.value_type().cloned().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: block.tail(),
            })
        })?;
        let delivery = statements
            .map(|statements| self.carrier_body_delivery(module, owner, statements, block.tail()))
            .transpose()?;
        if delivery.is_some_and(|(delivers_success, _)| !delivers_success) {
            tail_type = expected_success.cloned().unwrap_or(TypeKind::Never);
        }
        let mut residual_relation = CarrierResidualRelation::Directional;
        let ty = match block.kind() {
            HirComputationBlockKind::Result => {
                let expected_error = match expected {
                    Some(TypeKind::Result { error, .. }) => Some(error.as_ref()),
                    _ => None,
                };
                let error_expectation = self.project_expression_expectation(
                    context,
                    owner,
                    expectation,
                    expected_error,
                )?;
                let residuals = self.try_residuals_for_block(owner);
                let error = if let Some(expected) = error_expectation.complete_type() {
                    let types = self
                        .source_type_preparation(context.work())
                        .map_err(AnalyzerExpressionError::fatal)?;
                    for residual in residuals {
                        if types
                            .contextual_type_mismatch(owner, expected, residual)
                            .map_err(AnalyzerExpressionError::fatal)?
                        {
                            return Err(AnalyzerExpressionError::rejected(owner));
                        }
                    }
                    expected.clone()
                } else {
                    residual_relation = CarrierResidualRelation::Unified;
                    let mut work = context.work();
                    residuals
                        .into_iter()
                        .try_fold(TypeKind::Never, |joined, residual| {
                            if let Some(join) = common_type([&joined, residual], None) {
                                return Ok(join);
                            }
                            let deferred = joined
                                .may_equal_after_effect_closure(residual, &mut work)
                                .map_err(|error| {
                                    AnalyzerExpressionError::fatal(
                                        FinalSemanticAnalysisError::source_type_projection(
                                            owner.into(),
                                            error,
                                        ),
                                    )
                                })?;
                            if deferred {
                                Ok(joined)
                            } else {
                                Err(AnalyzerExpressionError::rejected(owner))
                            }
                        })?
                };
                TypeKind::Result {
                    ok: Box::new(tail_type.clone()),
                    error: Box::new(error),
                }
            }
            HirComputationBlockKind::Option => TypeKind::Option(Box::new(tail_type.clone())),
            HirComputationBlockKind::Seq => TypeKind::Seq(Box::new(tail_type.clone())),
            HirComputationBlockKind::Stream => TypeKind::Stream {
                item: Box::new(tail_type),
                error: Box::new(TypeKind::Unit),
            },
        };
        if let Some((_, delivery)) = delivery {
            let carrier =
                crate::final_analysis::CheckedCarrierBlock::new(ty, delivery, residual_relation);
            Ok(
                structural_expression(carrier.result_type(), CheckedTypeSelection::Inferred)
                    .with_carrier_block(carrier),
            )
        } else {
            Ok(structural_expression(ty, CheckedTypeSelection::Inferred))
        }
    }

    fn check_control_named_block_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        block: &arcweft_lang_hir::expr::HirNamedBlockExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        self.evaluate_block_statement_uses(context, module, block.statements())?;
        let returns = !self
            .block_statements_completion(module, block.statements(), None)?
            .continues();
        let tail = self.evaluate_expression_with_expectation(
            context,
            block.tail(),
            if returns {
                AnalyzerExpressionExpectation::Unconstrained
            } else {
                expectation.clone()
            },
        )?;
        let tail_type = tail.value_type().cloned().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: block.tail(),
            })
        })?;
        let tail_selection = tail.type_selection().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: block.tail(),
            })
        })?;
        let namespace = module
            .scope_namespace(block.scope())
            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::WrongPayloadFamily)
            })?;
        let name =
            arcweft_id::DeclarationName::try_new(namespace.name().as_str()).map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
            })?;
        Ok(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                if returns { TypeKind::Never } else { tail_type },
                tail_selection,
                EffectSet::new(),
                CheckedExpressionResolution::Scope(
                    crate::final_analysis::CheckedScopeIdentity::Named(name),
                ),
            ),
        )
    }

    fn check_control_loop_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        loop_expression: &arcweft_lang_hir::expr::HirLoopExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        self.evaluate_block_statement_uses(context, module, loop_expression.statements())?;
        self.evaluate_expression(context, loop_expression.tail(), None)?;
        let mut exits = Vec::new();
        for (statement_id, statement) in module.statements() {
            let HirStmtKind::Break { value, .. } = statement.kind() else {
                continue;
            };
            let transfer = self.topology.control_transfer(statement_id).map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
            let target = transfer.target().map_err(|error| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ControlTransfer(*error))
            })?;
            if target
                .loop_body_owner()
                .and_then(|body| body.expression_owner())
                != Some(owner)
            {
                continue;
            }
            if let Some(value) = value {
                exits.push(self.evaluate_expression_with_expectation(
                    context,
                    *value,
                    expectation.clone(),
                )?);
            } else {
                exits.push(
                    structural_expression(TypeKind::Unit, CheckedTypeSelection::Inferred).into(),
                );
            }
        }
        let (ty, selection) = if exits.is_empty() {
            (TypeKind::Never, CheckedTypeSelection::Inferred)
        } else {
            let exit_types = exits
                .iter()
                .map(|value| {
                    value.value_type().ok_or_else(|| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let ty = common_type(exit_types, expectation.complete_type())
                .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
            (ty, CheckedTypeSelection::Inferred)
        };
        Ok(structural_expression(ty, selection))
    }

    fn check_control_if_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        conditional: &arcweft_lang_hir::expr::HirIfExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        self.evaluate_expression(context, conditional.condition(), Some(&TypeKind::Bool))?;
        self.check_control_branch_pair(
            context,
            owner,
            conditional.then_branch(),
            conditional.else_branch(),
            expectation,
        )
    }

    fn check_control_if_let_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        conditional: &arcweft_lang_hir::expr::HirIfLetExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let scrutinee = self.evaluate_expression(context, conditional.scrutinee(), None)?;
        let scrutinee_type = scrutinee.value_type().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: conditional.scrutinee(),
            })
        })?;
        self.seed_contextual_pattern_locals(context, module, conditional.pattern(), scrutinee_type)
            .map_err(AnalyzerExpressionError::fatal)?;
        if let Some(guard) = conditional.guard() {
            self.evaluate_expression(context, guard, Some(&TypeKind::Bool))?;
        }
        self.check_control_branch_pair(
            context,
            owner,
            conditional.then_branch(),
            conditional.else_branch(),
            expectation,
        )
    }

    fn check_control_match_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        match_expr: &arcweft_lang_hir::expr::HirMatchExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let scrutinee = self.evaluate_expression(context, match_expr.scrutinee(), None)?;
        let scrutinee_type = scrutinee.value_type().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: match_expr.scrutinee(),
            })
        })?;
        for arm in match_expr.arms() {
            self.seed_contextual_pattern_locals(context, module, arm.pattern(), scrutinee_type)
                .map_err(AnalyzerExpressionError::fatal)?;
        }
        let inferred = self.infer_control_branch_type(
            context,
            owner,
            expectation,
            match_expr.arms().iter().map(|arm| arm.value()),
        )?;
        let branch_expectation = if let Some(inferred) = inferred.as_ref() {
            self.project_expression_expectation(context, owner, expectation, Some(inferred))?
        } else {
            expectation.clone()
        };
        let mut values = Vec::new();
        let mut arms = Vec::with_capacity(match_expr.arms().len());
        for arm in match_expr.arms() {
            if let Some(guard) = arm.guard() {
                self.evaluate_expression(context, guard, Some(&TypeKind::Bool))?;
            }
            values.push(self.evaluate_expression_with_expectation(
                context,
                arm.value(),
                branch_expectation.clone(),
            )?);
            arms.push(crate::final_analysis::CheckedMatchArmFact::new(
                arm.guard(),
                arm.value(),
            ));
        }
        let value_types = values
            .iter()
            .zip(match_expr.arms())
            .map(|(value, arm)| {
                value
                    .value_type()
                    .map(|ty| (arm.value(), ty))
                    .ok_or_else(|| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let ty = if value_types.is_empty() {
            TypeKind::Never
        } else {
            self.join_control_branch_values(context, owner, &value_types)?
        };
        Ok(
            structural_expression(ty, CheckedTypeSelection::Inferred).with_match_fact(
                crate::final_analysis::CheckedMatchFact::new(
                    match_expr.scrutinee(),
                    arms.into_boxed_slice(),
                ),
            ),
        )
    }

    pub(super) fn evaluate_block_statement_uses(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        statements: &[super::StmtId],
    ) -> Result<(), AnalyzerExpressionError> {
        self.evaluate_block_statement_uses_with_out_expectation(context, module, statements, None)
            .map(|_| ())
    }

    pub(super) fn evaluate_block_statement_uses_with_out_expectation(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        statements: &[super::StmtId],
        out_expectation: Option<(ExprId, Option<&TypeKind<crate::types::PreparedEffects>>)>,
    ) -> Result<Vec<super::StmtId>, AnalyzerExpressionError> {
        enum Work {
            Statement(super::StmtId),
            Expression(ExprId),
        }
        let mut pending = statements
            .iter()
            .rev()
            .copied()
            .map(Work::Statement)
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        let mut line_outs = Vec::new();
        while let Some(work) = pending.pop() {
            match work {
                Work::Expression(expression) => {
                    self.evaluate_expression(context, expression, None)?;
                }
                Work::Statement(statement) => {
                    if !seen.insert(statement) {
                        return Err(AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::WrongPayloadFamily,
                        ));
                    }
                    let owner = statement;
                    let statement = module.resolve_stmt(owner).map_err(|_| {
                        AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                    })?;
                    let requests = super::statement_scrutinee::expression_requests_for_statement(
                        module,
                        owner,
                        statement.kind(),
                    )
                    .map_err(AnalyzerExpressionError::fatal)?;
                    let mut requested = BTreeSet::new();
                    for request in requests {
                        let expected = request
                            .expected()
                            .as_ref()
                            .map(|ty| self.retain_source_value_type(context, request.owner(), ty))
                            .transpose()
                            .map_err(AnalyzerExpressionError::fatal)?;
                        self.evaluate_expression(context, request.owner(), expected.as_ref())?;
                        requested.insert(request.owner());
                    }
                    let source_context = super::expression_types::SourceTypePreparation::new(
                        &self.types,
                        &self
                            .staged_callables
                            .as_ref()
                            .ok_or_else(|| {
                                AnalyzerExpressionError::fatal(
                                    FinalSemanticAnalysisError::CheckedCallableCatalog,
                                )
                            })?
                            .builder,
                        &self.topology,
                        context.work(),
                    );
                    super::statement_scrutinee::seed_dynamic_scrutinee(
                        module,
                        &source_context,
                        self.symbols,
                        self.catalogs.world.environment().typecheck_env(),
                        owner,
                        statement.kind(),
                        &mut self.facts,
                    )
                    .map_err(AnalyzerExpressionError::fatal)?;
                    drop(source_context);
                    self.evaluate_statement_bindings(context, owner, statement.kind())?;
                    let thread_return = if let HirStmtKind::Return { value } = statement.kind() {
                        let transfer = self.topology.control_transfer_row(owner).map_err(|_| {
                            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                        })?;
                        match transfer.target().map_err(|error| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::ControlTransfer(*error),
                            )
                        })? {
                            arcweft_lang_hir::project::HirControlTransferTarget::Return {
                                context: arcweft_lang_hir::project::HirReturnContext::Thread(thread),
                            } => self
                                .function_site_stack
                                .iter()
                                .rev()
                                .find(|frame| frame.owner == *thread)
                                .map(|frame| (*value, frame.result.clone())),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let contextual_value = if let Some((value, expected)) = thread_return {
                        let checked = self.evaluate_expression(context, value, Some(&expected))?;
                        let actual = checked
                            .value_type()
                            .ok_or_else(|| AnalyzerExpressionError::rejected(value))?;
                        self.check_prepared_contextual_type(context, value, &expected, actual)?;
                        Some(value)
                    } else if let (Some((application, expected)), HirStmtKind::Out { value, .. }) =
                        (out_expectation, statement.kind())
                    {
                        let transfer = self.topology.control_transfer_row(owner).map_err(|_| {
                            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                        })?;
                        let target = transfer.target().map_err(|error| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::ControlTransfer(*error),
                            )
                        })?;
                        if target.output_application() == Some(application) {
                            line_outs.push(owner);
                            if let Some(expected) = expected {
                                let checked =
                                    self.evaluate_expression(context, *value, Some(expected))?;
                                let actual = checked
                                    .value_type()
                                    .ok_or_else(|| AnalyzerExpressionError::rejected(*value))?;
                                self.check_prepared_contextual_type(
                                    context, *value, expected, actual,
                                )?;
                                Some(*value)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    for body in statement
                        .kind()
                        .body_projections()
                        .map_err(|_| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::RecoveredOwner,
                            )
                        })?
                        .into_iter()
                        .rev()
                    {
                        if body.kind() != HirBodyKind::Thread {
                            continue;
                        }
                        for edge in body.children().iter().rev() {
                            pending.push(match edge.child() {
                                HirBodyChild::Expression(expression) => {
                                    Work::Expression(expression)
                                }
                                HirBodyChild::Statement(statement) => Work::Statement(statement),
                            });
                        }
                    }
                    let edges = statement.kind().try_child_edges().map_err(|_| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::AccountingOverflow,
                        )
                    })?;
                    for edge in edges.into_iter().rev() {
                        match edge.child() {
                            arcweft_lang_hir::stmt::HirStatementChild::Expression(expression) => {
                                if contextual_value != Some(expression)
                                    && !requested.contains(&expression)
                                {
                                    pending.push(Work::Expression(expression));
                                }
                            }
                            arcweft_lang_hir::stmt::HirStatementChild::Statement(statement) => {
                                pending.push(Work::Statement(statement));
                            }
                            arcweft_lang_hir::stmt::HirStatementChild::Pattern(_)
                            | arcweft_lang_hir::stmt::HirStatementChild::Type(_)
                            | arcweft_lang_hir::stmt::HirStatementChild::Local(_) => {}
                        }
                    }
                }
            }
        }
        Ok(line_outs)
    }

    fn try_residuals_for_block(
        &self,
        owner: ExprId,
    ) -> Vec<&TypeKind<crate::types::PreparedEffects>> {
        self.facts
            .expressions()
            .values()
            .filter_map(|fact| match fact.try_propagation() {
                Some((TryDestination::CarrierBlock(target), carrier)) if target == owner => {
                    carrier.residual()
                }
                _ => None,
            })
            .collect()
    }

    fn resolve_prepared_try_boundary(
        &self,
        types: &SourceTypePreparation<'_>,
        module: &HirModule,
        owner: ExprId,
        mut scope: ScopeId,
        carrier: &CheckedTryCarrier<PreparedEffects>,
    ) -> Result<PreparedTryBoundary, AnalyzerExpressionError> {
        if carrier.is_infallible() {
            return Ok(PreparedTryBoundary::Infallible);
        }
        loop {
            let current = module.resolve_scope(scope).map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
            match current.owner() {
                HirScopeOwner::Expr(expression) => {
                    let expression_kind = module
                        .resolve_expr(*expression)
                        .map_err(|_| {
                            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                        })?
                        .kind();
                    if let HirExprKind::ComputationBlock(block) = expression_kind {
                        let matches = matches!(
                            (block.kind(), carrier),
                            (
                                HirComputationBlockKind::Result,
                                CheckedTryCarrier::Result { .. }
                            ) | (
                                HirComputationBlockKind::Option,
                                CheckedTryCarrier::Option { .. }
                            )
                        );
                        return matches
                            .then_some(PreparedTryBoundary::CarrierBlock {
                                lookup_owner: *expression,
                            })
                            .ok_or_else(|| AnalyzerExpressionError::rejected(owner));
                    }
                    if current.kind() == HirScopeKind::Closure
                        || matches!(expression_kind, HirExprKind::Thread(_))
                    {
                        let context = self
                            .function_site_stack
                            .iter()
                            .rev()
                            .find(|context| context.owner == *expression)
                            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                        Self::check_prepared_try_boundary_type(
                            types,
                            owner,
                            carrier,
                            &context.result,
                        )?;
                        let boundary = if matches!(expression_kind, HirExprKind::Thread(_)) {
                            PreparedTryBoundary::Thread {
                                lookup_owner: context.owner,
                                boundary_type: context.result.clone(),
                            }
                        } else {
                            PreparedTryBoundary::ExplicitFunctionSite {
                                lookup_owner: context.owner,
                                boundary_type: context.result.clone(),
                            }
                        };
                        return Ok(boundary);
                    }
                }
                HirScopeOwner::Item(item) => {
                    let expression_uses = self
                        .topology
                        .module(owner.module())
                        .ok_or_else(|| {
                            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                        })?
                        .expression_uses();
                    if let Some(context) =
                        self.implicit_callable_stack.iter().rev().find(|context| {
                            expression_uses
                                .implicit_callable_region(context.owner)
                                .is_ok_and(|region| region.contains_expression(owner))
                        })
                    {
                        let boundary = context
                            .result
                            .as_ref()
                            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                        Self::check_prepared_try_boundary_type(types, owner, carrier, boundary)?;
                        return Ok(PreparedTryBoundary::ImplicitFunctionSite {
                            lookup_owner: context.owner,
                            boundary_type: boundary.clone(),
                        });
                    }
                    return self.resolve_item_try_boundary(types, module, owner, *item, carrier);
                }
                HirScopeOwner::Module(_) | HirScopeOwner::Stmt(_) => {}
            }
            let Some(parent) = current.parent() else {
                return Err(AnalyzerExpressionError::rejected(owner));
            };
            scope = parent;
        }
    }

    fn check_prepared_try_boundary_type(
        types: &SourceTypePreparation<'_>,
        owner: ExprId,
        carrier: &CheckedTryCarrier<PreparedEffects>,
        boundary: &TypeKind<PreparedEffects>,
    ) -> Result<(), AnalyzerExpressionError> {
        if !carrier.has_boundary_family(boundary) {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        if let Some((expected, actual)) = carrier.residual_types(boundary)
            && types
                .contextual_type_mismatch(owner, expected, actual)
                .map_err(AnalyzerExpressionError::fatal)?
        {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        Ok(())
    }

    pub(super) fn require_source_type(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expected: &TypeKind<PreparedEffects>,
        actual: &TypeKind<PreparedEffects>,
    ) -> Result<(), AnalyzerExpressionError> {
        if !self.source_type_accepts(
            context,
            owner,
            expected,
            actual,
            SourceTypeDecisionUse::RequireAcceptance,
        )? {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        Ok(())
    }

    fn check_prepared_contextual_type(
        &self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expected: &TypeKind<PreparedEffects>,
        actual: &TypeKind<PreparedEffects>,
    ) -> Result<(), AnalyzerExpressionError> {
        let types = self
            .source_type_preparation(context.work())
            .map_err(AnalyzerExpressionError::fatal)?;
        if types
            .contextual_type_mismatch(owner, expected, actual)
            .map_err(AnalyzerExpressionError::fatal)?
        {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        Ok(())
    }

    fn resolve_item_try_boundary(
        &self,
        types: &SourceTypePreparation<'_>,
        module: &HirModule,
        owner: ExprId,
        item: super::ItemId,
        carrier: &CheckedTryCarrier<PreparedEffects>,
    ) -> Result<PreparedTryBoundary, AnalyzerExpressionError> {
        use arcweft_lang_hir::{
            item::HirImplMember, project::HirSemanticPathRoot, source_index::HirCallableSourceOwner,
        };
        let location = self
            .topology
            .semantic_path(owner.into())
            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        let HirSemanticPathRoot::Declaration(declaration) = location.root() else {
            return Err(AnalyzerExpressionError::rejected(owner));
        };
        let symbol = self
            .symbols
            .callable(declaration)
            .filter(|symbol| symbol.source_item() == item)
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidCallableOwner)
            })?;
        let item_kind = module
            .resolve_item(item)
            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
            .kind();
        let return_type = match (symbol.source_owner(), item_kind) {
            (HirCallableSourceOwner::Item, HirItemKind::Function(function)) => {
                function.return_type()
            }
            (HirCallableSourceOwner::Item, HirItemKind::Flow(flow)) => {
                flow.result().authored_type()
            }
            (
                HirCallableSourceOwner::ImplFunction { member },
                HirItemKind::Impl(implementation),
            ) => {
                let Some(HirImplMember::Function(function)) =
                    implementation.members().get(usize::from(member))
                else {
                    return Err(AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::InvalidCallableOwner,
                    ));
                };
                function.return_type()
            }
            _ => None,
        }
        .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        let boundary = types
            .annotation(owner, return_type)
            .map_err(AnalyzerExpressionError::fatal)?;
        if !carrier.has_boundary_family(&boundary) {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let sites = PreparedTryDiagnosticSites {
            operator: source_span_for_role(
                module,
                HirSourceQuery::Expr {
                    owner,
                    role: arcweft_lang_hir::source_index::HirExprSourceRole::Operator,
                },
            )
            .map_err(AnalyzerExpressionError::fatal)?,
            result: source_span_for_role(
                module,
                HirSourceQuery::Type {
                    owner: return_type,
                    role: HirTypeSourceRole::Whole,
                },
            )
            .map_err(AnalyzerExpressionError::fatal)?,
        };
        if let Some((expected, actual)) = carrier.residual_types(&boundary)
            && types
                .contextual_type_mismatch(owner, expected, actual)
                .map_err(AnalyzerExpressionError::fatal)?
        {
            if let (Some(expected), Some(actual)) = (
                types
                    .project_annotations(owner, expected)
                    .map_err(AnalyzerExpressionError::fatal)?,
                types
                    .project_annotations(owner, actual)
                    .map_err(AnalyzerExpressionError::fatal)?,
            ) {
                return Err(AnalyzerExpressionError::fatal(
                    sites.mismatch(owner, expected, actual),
                ));
            }
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        Ok(PreparedTryBoundary::Callable {
            declaration: declaration.clone(),
            sites: Box::new(sites),
        })
    }
    fn check_closure_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        let expected = expectation.contextual_shape();
        match expression.kind() {
            HirExprKind::Closure(closure) => {
                let contextual_function = match expected {
                    Some(TypeKind::Function {
                        params,
                        return_type,
                        ..
                    }) if params.len() == closure.parameters().len() => {
                        Some((params.as_slice(), return_type.as_ref()))
                    }
                    Some(TypeKind::Function { .. }) | None => None,
                    Some(_) => {
                        return Err(AnalyzerExpressionError::rejected(owner));
                    }
                };
                if expected.is_some() && contextual_function.is_none() {
                    return Err(AnalyzerExpressionError::rejected(owner));
                }
                let mut parameters = Vec::with_capacity(closure.parameters().len());
                for (index, parameter) in closure.parameters().iter().enumerate() {
                    let annotated = parameter
                        .ty()
                        .map(|annotation| {
                            self.retain_source_annotation_type(context, owner, annotation)
                        })
                        .transpose()
                        .map_err(AnalyzerExpressionError::fatal)?;
                    let contextual = self.project_expression_expectation(
                        context,
                        owner,
                        expectation,
                        contextual_function.map(|(params, _)| &params[index]),
                    )?;
                    let parameter_ty = match (annotated, contextual.contextual_shape()) {
                        (Some(annotated), _) => {
                            if let Some(expected) = contextual.complete_type() {
                                self.require_source_type(context, owner, expected, &annotated)?;
                            }
                            annotated
                        }
                        (None, Some(contextual)) => contextual.clone(),
                        (None, None) => self
                            .pattern_type_hint(context, module, parameter.pattern())
                            .map_err(AnalyzerExpressionError::fatal)?
                            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?,
                    };
                    self.seed_contextual_pattern_locals(
                        context,
                        module,
                        parameter.pattern(),
                        &parameter_ty,
                    )
                    .map_err(AnalyzerExpressionError::fatal)?;
                    parameters.push(parameter_ty);
                }
                let declared_result = closure
                    .result_type()
                    .map(|annotation| {
                        self.retain_source_annotation_type(context, owner, annotation)
                    })
                    .transpose()
                    .map_err(AnalyzerExpressionError::fatal)?;
                let contextual_result = self.project_expression_expectation(
                    context,
                    owner,
                    expectation,
                    contextual_function.map(|(_, result)| result),
                )?;
                if let (Some(declared), Some(contextual)) =
                    (declared_result.as_ref(), contextual_result.complete_type())
                {
                    self.require_source_type(context, owner, contextual, declared)?;
                }
                let body_expectation = declared_result
                    .as_ref()
                    .map_or(contextual_result, AnalyzerExpressionExpectation::Complete);
                let body_expected = body_expectation.contextual_shape();
                if let Some(result) = body_expected {
                    self.function_site_stack.push(super::FunctionSiteContext {
                        owner,
                        result: result.clone(),
                    });
                }
                let body = self.evaluate_expression_with_expectation(
                    context,
                    closure.body(),
                    body_expectation.clone(),
                );
                if body_expected.is_some() {
                    self.function_site_stack
                        .pop()
                        .expect("function-site context was just pushed");
                }
                let body = body?;
                let wrapped_try = match body.try_propagation() {
                    Some((TryDestination::ExplicitFunctionSite(site), carrier))
                        if site == owner =>
                    {
                        Some(carrier)
                    }
                    _ => None,
                };
                let result = if let Some(carrier) = wrapped_try {
                    body_expected
                        .cloned()
                        .filter(|result| carrier.has_boundary_family(result))
                        .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?
                } else {
                    if body.value_type().is_none()
                        && self
                            .has_unselected_call_diagnostic(context, closure.body())
                            .map_err(AnalyzerExpressionError::fact)?
                    {
                        // The body's retained rejection is a candidate mismatch,
                        // not a missing checker fact. Its enclosing callback
                        // application owns the rejected contextual contract.
                        return Err(AnalyzerExpressionError::rejected(owner));
                    }
                    body.value_type().cloned().ok_or_else(|| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                                owner: closure.body(),
                            },
                        )
                    })?
                };
                let completion =
                    self.expression_body_completion(module, closure.body(), owner, &body)?;
                let value_results = self.checked_closure_value_sources(
                    module,
                    owner,
                    closure.body(),
                    wrapped_try.is_some(),
                    &completion,
                )?;
                let result = if let Some(expected) = body_expected {
                    if result == TypeKind::Never {
                        expected.clone()
                    } else {
                        result
                    }
                } else {
                    self.completed_body_result(module, closure.body(), result, completion)?
                };
                let ty = TypeKind::function_with_canonical_effects(
                    parameters,
                    result,
                    self.prepared_expression_body_effects(closure.body(), &body)
                        .map_err(AnalyzerExpressionError::fatal)?,
                );
                if let Some(expected) = expectation.complete_type() {
                    self.check_prepared_contextual_type(context, owner, expected, &ty)?;
                }
                let checked_closure = CheckedClosure::seal(
                    Arc::clone(&self.topology),
                    owner,
                    value_results.into_boxed_slice(),
                    |selector| {
                        self.facts
                            .expressions()
                            .get(&selector)?
                            .selected_postfix_candidate()
                    },
                )
                .map_err(|violation| {
                    AnalyzerExpressionError::invariant(FinalSemanticAnalysisError::from(violation))
                })?;
                Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        ty,
                        if expected.is_some() {
                            CheckedTypeSelection::Expected
                        } else {
                            CheckedTypeSelection::Inferred
                        },
                        EffectSet::new(),
                        CheckedExpressionResolution::Closure(checked_closure),
                    ),
                )
            }
            _ => return Ok(None),
        }
        .map(Some)
    }

    fn prepare_pipe_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        pipe: &arcweft_lang_hir::expr::HirPipeExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let left = self.evaluate_expression(context, pipe.left(), None)?;
        let left_type = left.value_type().cloned().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: pipe.left(),
            })
        })?;
        let placeholders = self.pipe_placeholders(owner)?;
        self.pipe_stack.push(super::PipeContext {
            owner,
            left: pipe.left(),
            right: pipe.right(),
            value: left_type.clone(),
        });
        let right =
            self.evaluate_expression_with_expectation(context, pipe.right(), expectation.clone());
        self.pipe_stack.pop().expect("pipe context was just pushed");
        let right = right?;
        let right_type = right.value_type().cloned().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: pipe.right(),
            })
        })?;
        let right_selection = right.type_selection().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: pipe.right(),
            })
        })?;
        let mut effects = left.effects().clone();
        effects.union_with(right.effects());
        Ok(PreparedExpressionFact::from(
            PreparedOwnerBoundExpression::new(
                PreparedExpressionShell::value(right_type, right_selection, effects),
                PreparedOwnerBoundResolution::pipe(
                    pipe.left(),
                    pipe.right(),
                    left_type,
                    placeholders,
                ),
            ),
        ))
    }

    fn pipe_placeholders(&self, owner: ExprId) -> Result<Box<[ExprId]>, AnalyzerExpressionError> {
        let module = self.modules.get(&owner.module()).copied().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let topology = self
            .topology
            .module(owner.module())
            .filter(|topology| topology.snapshot() == module.snapshot_id())
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
        let region = topology
            .expression_uses()
            .pipe_left_region(owner)
            .map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
        let placeholders = region
            .placeholders()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
        Ok(placeholders.into_boxed_slice())
    }

    fn check_flow_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        match expression.kind() {
            HirExprKind::ForSynthetic(synthetic) => {
                let input = self.evaluate_expression_with_expectation(
                    context,
                    synthetic.input(),
                    expectation.clone(),
                )?;
                let input_type = input.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                            owner: synthetic.input(),
                        },
                    )
                })?;
                let ty = match synthetic {
                    arcweft_lang_hir::expr::HirForSyntheticExpr::Iterator { .. } => {
                        let iteration = self
                            .select_iteration(context, synthetic.input(), input_type)
                            .map_err(AnalyzerExpressionError::fatal)?;
                        let ty = iteration.iterator_type();
                        let replaced = self
                            .facts
                            .set_iteration_fact(owner, iteration)
                            .map_err(AnalyzerExpressionError::fact)?;
                        // A candidate re-evaluates the synthetic owner against its
                        // own inputs; the fact ledger journals the previous
                        // published selection for rollback or projection.
                        if replaced
                            && matches!(
                                context.authority(),
                                super::expression_error::AnalyzerExpressionFactAuthority::Published
                            )
                        {
                            return Err(AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::WrongPayloadFamily,
                            ));
                        }
                        ty
                    }
                    arcweft_lang_hir::expr::HirForSyntheticExpr::NextValue { .. } => {
                        let iteration = self
                            .facts
                            .iteration_facts()
                            .get(&synthetic.input())
                            .ok_or_else(|| AnalyzerExpressionError::rejected(synthetic.input()))?;
                        iteration.item_type().clone()
                    }
                };
                Ok(structural_expression(ty, CheckedTypeSelection::Inferred))
            }
            HirExprKind::Choice(choice) => self.check_choice_expression(
                context,
                module,
                owner,
                expression,
                choice,
                expectation,
            ),
            _ => return Ok(None),
        }
        .map(Some)
    }

    fn check_choice_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        choice: &arcweft_lang_hir::expr::HirChoiceExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let public_id = choice
            .id()
            .map(|id| {
                super::super::choice_identity::public_id(
                    self.symbols,
                    module,
                    expression.scope(),
                    id,
                )
                .map_err(AnalyzerExpressionError::fatal)
            })
            .transpose()?;
        let mut option_ids = Vec::with_capacity(choice.body().items().len());
        let mut gotos = Vec::new();
        let mut outputs = Vec::new();
        let mut effects = EffectSet::new();
        for (arm, item) in choice.body().items().iter().enumerate() {
            let HirChoiceItem::CompactArm(candidate) = item else {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::WrongPayloadFamily,
                ));
            };
            option_ids.push(
                super::super::choice_identity::option_id(candidate.id(), public_id.as_ref())
                    .map_err(AnalyzerExpressionError::fatal)?,
            );
            let label =
                self.evaluate_expression(context, candidate.label(), Some(&TypeKind::String))?;
            effects.union_with(label.effects());
            if let Some(condition) = candidate.condition() {
                let condition =
                    self.evaluate_expression(context, condition, Some(&TypeKind::Bool))?;
                effects.union_with(condition.effects());
            }
            match candidate.action() {
                HirChoiceCompactAction::Goto(target) => {
                    let ordinal = u32::try_from(arm).map_err(|_| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::AccountingOverflow,
                        )
                    })?;
                    let target = super::super::choice_identity::goto(
                        self.symbols,
                        module,
                        owner,
                        ordinal,
                        target,
                    )
                    .map_err(AnalyzerExpressionError::fatal)?;
                    gotos.push(CheckedChoiceGoto::new(
                        u32::try_from(arm).map_err(|_| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::AccountingOverflow,
                            )
                        })?,
                        target,
                    ));
                }
                HirChoiceCompactAction::Out(value_id) => {
                    let value = self.evaluate_expression_with_expectation(
                        context,
                        *value_id,
                        expectation.clone(),
                    )?;
                    effects.union_with(value.effects());
                    outputs.push(value.value_type().cloned().ok_or_else(|| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                                owner: *value_id,
                            },
                        )
                    })?);
                }
                HirChoiceCompactAction::Missing => {
                    return Err(AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::RecoveredOwner,
                    ));
                }
            }
        }
        let ty = if outputs.is_empty() {
            TypeKind::Never
        } else {
            common_type(outputs.iter(), expectation.complete_type())
                .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?
        };
        if let Some(expected) = expectation.complete_type() {
            self.require_source_type(context, owner, expected, &ty)?;
        }
        self.validate_choice_owned_plan_patterns(expression, choice)?;
        let plan = choice
            .plan()
            .map(|plan| {
                plan.items()
                    .iter()
                    .map(|item| {
                        let checked = match item {
                            HirChoicePlanItem::Assignment { key, value } => {
                                let key =
                                    CheckedChoicePlanKey::from_hir_name(key).ok_or_else(|| {
                                        AnalyzerExpressionError::fatal(
                                            FinalSemanticAnalysisError::WrongPayloadFamily,
                                        )
                                    })?;
                                let checked = self.evaluate_expression(context, *value, None)?;
                                if checked.value_type().is_none() {
                                    return Err(AnalyzerExpressionError::rejected(*value));
                                }
                                effects.union_with(checked.effects());
                                CheckedChoicePlanItem::Assignment(key)
                            }
                            HirChoicePlanItem::Timeout { duration, body } => {
                                let checked = self.evaluate_expression(
                                    context,
                                    *duration,
                                    Some(&TypeKind::Duration),
                                )?;
                                if checked.value_type() != Some(&TypeKind::Duration) {
                                    return Err(AnalyzerExpressionError::rejected(*duration));
                                }
                                effects.union_with(checked.effects());
                                self.evaluate_thread_body_uses(context, module, body)?;
                                CheckedChoicePlanItem::Timeout
                            }
                            HirChoicePlanItem::Cancel { trigger, body } => {
                                let trigger = self.check_choice_cancel_trigger(
                                    context,
                                    module,
                                    trigger,
                                    &mut effects,
                                )?;
                                self.evaluate_thread_body_uses(context, module, body)?;
                                CheckedChoicePlanItem::Cancel(trigger)
                            }
                            HirChoicePlanItem::OnSelect { body, .. } => {
                                self.evaluate_thread_body_uses(context, module, body)?;
                                CheckedChoicePlanItem::OnSelect
                            }
                            HirChoicePlanItem::Error(_) => {
                                return Err(AnalyzerExpressionError::fatal(
                                    FinalSemanticAnalysisError::RecoveredOwner,
                                ));
                            }
                        };
                        Ok(checked)
                    })
                    .collect::<Result<Vec<_>, AnalyzerExpressionError>>()
                    .map(CheckedChoicePlan::new)
            })
            .transpose()?;
        Ok(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                ty,
                if expectation.is_contextual() {
                    CheckedTypeSelection::Expected
                } else {
                    CheckedTypeSelection::Inferred
                },
                effects,
                CheckedExpressionResolution::Choice(CheckedChoice::new(
                    public_id, option_ids, gotos, plan,
                )),
            ),
        )
    }

    fn check_choice_cancel_trigger(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        trigger: &HirTrigger,
        effects: &mut EffectSet,
    ) -> Result<CheckedTrigger, AnalyzerExpressionError> {
        let ingress = self.catalogs.world.environment().statement_ingress();
        let checked = match trigger {
            HirTrigger::Input(pattern) => {
                self.require_choice_trigger_pattern(context, *pattern, ingress.input())?;
                CheckedTrigger::input()
            }
            HirTrigger::Event(pattern) => {
                if self.facts.patterns().get(pattern).is_none() {
                    return Err(AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::PatternTypeUnavailable { owner: *pattern },
                    ));
                }
                CheckedTrigger::event()
            }
            HirTrigger::Signal { target, value } => {
                let checked = self.evaluate_expression(context, *target, None)?;
                effects.union_with(checked.effects());
                let target_type = checked.value_type().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner: *target },
                    )
                })?;
                let payload = target_type
                    .signal_reference_payload()
                    .ok_or_else(|| AnalyzerExpressionError::rejected(*target))?;
                if let Some(pattern) = value {
                    self.seed_choice_trigger_pattern(context, module, *pattern, payload)?;
                }
                CheckedTrigger::signal()
            }
            HirTrigger::Timeout(duration) => {
                let checked =
                    self.evaluate_expression(context, *duration, Some(&TypeKind::Duration))?;
                if checked.value_type() != Some(&TypeKind::Duration) {
                    return Err(AnalyzerExpressionError::rejected(*duration));
                }
                effects.union_with(checked.effects());
                CheckedTrigger::timeout()
            }
            HirTrigger::Mark(_) | HirTrigger::Recovered(_) => {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::RecoveredOwner,
                ));
            }
            HirTrigger::Select(pattern) => {
                self.require_choice_trigger_pattern(
                    context,
                    *pattern,
                    &TypeKind::entity_ref(EntityKind::ChoiceOption),
                )?;
                CheckedTrigger::select()
            }
            HirTrigger::Task(pattern) => {
                self.require_choice_trigger_pattern(context, *pattern, ingress.task())?;
                CheckedTrigger::task()
            }
            HirTrigger::Scope(pattern) => {
                self.require_choice_trigger_pattern(context, *pattern, ingress.scope())?;
                CheckedTrigger::scope()
            }
            HirTrigger::Expression(expression) => {
                let checked =
                    self.evaluate_expression(context, *expression, Some(&TypeKind::Bool))?;
                if checked.value_type() != Some(&TypeKind::Bool) {
                    return Err(AnalyzerExpressionError::rejected(*expression));
                }
                effects.union_with(checked.effects());
                CheckedTrigger::expression()
            }
        };
        Ok(checked)
    }

    fn require_choice_trigger_pattern(
        &self,
        context: &AnalyzerExpressionContext<'_>,
        pattern: arcweft_lang_hir::identity::PatternId,
        expected: &TypeKind,
    ) -> Result<(), AnalyzerExpressionError> {
        let expected = self
            .source_type_preparation(context.work())
            .and_then(|types| types.retain(pattern, expected))
            .map_err(AnalyzerExpressionError::fatal)?;
        (self.facts.patterns().get(&pattern) == Some(&expected))
            .then_some(())
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::PatternTypeUnavailable {
                    owner: pattern,
                })
            })
    }

    fn seed_choice_trigger_pattern(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        pattern: arcweft_lang_hir::identity::PatternId,
        expected: &TypeKind<crate::types::PreparedEffects>,
    ) -> Result<(), AnalyzerExpressionError> {
        let mut locals = std::collections::BTreeMap::new();
        let mut patterns = std::collections::BTreeMap::new();
        self.with_pattern_seed_context(module, context.work(), |seed_context, graph, _observed| {
            super::patterns::seed_pattern_locals(
                seed_context,
                graph,
                pattern,
                expected,
                &mut locals,
                &mut patterns,
            )
        })
        .map_err(AnalyzerExpressionError::fatal)?;
        for (owner, ty) in locals {
            self.facts
                .set_local_type(owner, ty)
                .map_err(|error| AnalyzerExpressionError::fatal(error.into()))?;
        }
        for (owner, ty) in patterns {
            self.facts
                .set_pattern_type(owner, ty)
                .map_err(|error| AnalyzerExpressionError::fatal(error.into()))?;
        }
        Ok(())
    }

    fn validate_choice_owned_plan_patterns(
        &self,
        expression: &HirExpr,
        choice: &arcweft_lang_hir::expr::HirChoiceExpr,
    ) -> Result<(), AnalyzerExpressionError> {
        let expected = TypeKind::Ref(crate::types::EntityType::new(
            EntityKind::ChoiceOption,
            None,
        ));
        let edges = expression
            .kind()
            .expression_owned_child_edges()
            .map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
            })?;
        for edge in edges {
            if !matches!(
                edge.role(),
                HirExpressionOwnedBodyRole::ChoicePlanOnSelectPattern { .. }
            ) {
                continue;
            }
            let HirExpressionOwnedChild::Pattern(pattern) = edge.child() else {
                continue;
            };
            if self.facts.patterns().get(&pattern) != Some(&expected) {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::PatternTypeUnavailable { owner: pattern },
                ));
            }
            let locals = choice.plan().and_then(|plan| {
                plan.items().iter().find_map(|item| match item {
                    HirChoicePlanItem::OnSelect {
                        pattern: candidate,
                        locals,
                        ..
                    } if *candidate == pattern => Some(locals.as_ref()),
                    HirChoicePlanItem::Assignment { .. }
                    | HirChoicePlanItem::Timeout { .. }
                    | HirChoicePlanItem::Cancel { .. }
                    | HirChoicePlanItem::OnSelect { .. }
                    | HirChoicePlanItem::Error(_) => None,
                })
            });
            let locals = locals.ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::WrongPayloadFamily)
            })?;
            for local in locals {
                if self.facts.locals().get(local) != Some(&expected) {
                    return Err(AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::LocalTypeUnavailable { owner: *local },
                    ));
                }
            }
        }
        Ok(())
    }

    /// Residualizes selected `rgb` calls after the candidate graph is sealed.
    /// At this cut the exact builtin application is available and the outer
    /// expression transaction can publish the prepared scalar replacement.
    pub(super) fn residualize_runtime_rgb_colors(
        &mut self,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let kind = crate::checked_text_proxy::CheckedCompileTimeScalarKind::Color;
        let TypeKind::CompileTimeScalar(color_type) = self.compile_time_scalar_type(&kind) else {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        };
        let owners = self
            .facts
            .expressions()
            .iter()
            .filter_map(|(owner, fact)| {
                (matches!(fact, PreparedExpressionFact::Resolved(_))
                    && matches!(fact.value_type(), Some(TypeKind::CompileTimeScalar(ty)) if ty == &color_type)
                    && matches!(
                        fact.checked_resolution(),
                        Some(CheckedExpressionResolution::Call)
                    )
                    && self.is_exact_rgb_call(*owner))
                .then_some(*owner)
            })
            .collect::<Vec<_>>();

        for owner in owners {
            let module = self.module(owner.module())?;
            let fact = self
                .facts
                .expressions()
                .get(&owner)
                .cloned()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            self.materialize_compile_time_scalar_fact(
                module,
                owner,
                &kind,
                TypeKind::CompileTimeScalar(color_type.clone()),
                fact,
            )
            .map_err(|error| error.into_public(owner))?;
        }
        Ok(())
    }

    fn check_aggregate_expression_kind(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        match expression.kind() {
            HirExprKind::ViewBodyApplication(application) => {
                self.check_view_container_body(context, module, owner, expression, application)
            }
            HirExprKind::Call(call) => {
                if let Some(relation) =
                    self.check_lifetime_outlives_expression(context, module, owner, call)?
                {
                    return Ok(Some(relation));
                }
                if let Some(promotion) =
                    self.check_lifetime_promotion_expression(context, module, owner, call)?
                {
                    return Ok(Some(promotion));
                }
                if let Some(checked) =
                    self.check_view_call_expression(context, module, owner, expression, call)?
                {
                    Ok(checked)
                } else {
                    self.check_call_expression_in_context(
                        context,
                        module,
                        owner,
                        call,
                        expectation,
                        None,
                    )
                }
            }
            _ => return Ok(None),
        }
        .map(Some)
    }

    pub(super) fn prepare_project_field_path_receiver(
        &mut self,
        work: super::preparation_work::AnalyzerPreparationWork<'_>,
        module: &HirModule,
        owner: ExprId,
        scope: ScopeId,
        path: &arcweft_lang_hir::leaf::HirPath,
    ) -> Result<Option<PreparedExpressionFact>, AnalyzerExpressionError> {
        if path.root() != HirPathRoot::ImplicitCrate || path.segments().len() < 2 {
            return Ok(None);
        }
        let mut root_path = path.clone();
        let mut names = Vec::new();
        while root_path.segments().len() > 1 {
            let Some((root, HirPathSegment::Identifier(name))) = root_path.split_terminal_segment()
            else {
                return Ok(None);
            };
            names.push(name);
            root_path = root;
        }
        let Some(CheckedValueResolution::Local(base)) = self
            .resolve_path_value(module, owner, scope, &root_path)
            .map_err(AnalyzerExpressionError::fatal)?
        else {
            return Ok(None);
        };
        let Some(ty) = self.facts.locals().get(&base) else {
            return Ok(None);
        };
        let root_ty = self
            .source_type_preparation(work.clone())
            .map_err(AnalyzerExpressionError::fatal)?
            .retain_prepared(
                owner,
                ty,
                self.facts
                    .effect_declarations()
                    .map_err(|error| AnalyzerExpressionError::fatal(error.into()))?
                    .read(),
            )
            .map_err(AnalyzerExpressionError::fatal)?;
        let mut selected: Option<super::super::prepared::PreparedProjectFieldExpression> = None;
        for name in names.into_iter().rev() {
            let ty = selected
                .as_ref()
                .map(|field| field.field_type())
                .unwrap_or(&root_ty);
            if !matches!(ty, TypeKind::ProjectNominal(_)) {
                return Ok(None);
            }
            let PreparedExpressionFact::ProjectField(field) = self
                .prepare_project_nominal_field_expression(
                    work.clone(),
                    owner,
                    ty,
                    Some(base),
                    crate::final_analysis::CheckedFieldReceiver::Binding(base),
                    EffectSet::new(),
                    &name,
                )?
            else {
                return Ok(None);
            };
            selected = Some(match selected {
                Some(prefix) => field.prepend(prefix.into_fields()),
                None => *field,
            });
        }
        Ok(selected.map(PreparedExpressionFact::from))
    }

    pub(super) fn path_has_local_prefix(
        &self,
        module: &HirModule,
        owner: ExprId,
        scope: ScopeId,
        path: &arcweft_lang_hir::leaf::HirPath,
    ) -> Result<bool, AnalyzerExpressionError> {
        if path.root() != HirPathRoot::ImplicitCrate {
            return Ok(false);
        }
        let mut prefix = path.clone();
        while let Some((shorter, _)) = prefix.split_terminal_segment() {
            if matches!(
                self.resolve_path_value(module, owner, scope, &shorter)
                    .map_err(AnalyzerExpressionError::fatal)?,
                Some(CheckedValueResolution::Local(_))
            ) {
                return Ok(true);
            }
            prefix = shorter;
        }
        Ok(false)
    }

    fn prepare_project_nominal_field_expression(
        &mut self,
        work: super::preparation_work::AnalyzerPreparationWork<'_>,
        owner: ExprId,
        target_type: &TypeKind<crate::types::PreparedEffects>,
        mutable_base: Option<arcweft_lang_hir::identity::LocalId>,
        receiver: crate::final_analysis::CheckedFieldReceiver,
        effects: EffectSet,
        name: &arcweft_lang_hir::leaf::HirName,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let TypeKind::ProjectNominal(target_nominal) = target_type else {
            return Err(AnalyzerExpressionError::rejected(owner));
        };
        let declaration = self
            .symbols
            .nominal(target_nominal.declaration())
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        let ProjectNominalBody::Struct { fields } = declaration.body() else {
            return Err(AnalyzerExpressionError::rejected(owner));
        };
        let (ordinal, field) = fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.name().as_str() == name.as_str())
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        let ordinal = u32::try_from(ordinal).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner,
            })
        })?;
        let mutable_base = mutable_base.filter(|_| {
            !self
                .record_invariants
                .get(declaration.id())
                .iter()
                .any(|invariant| invariant.field().zero_based() == ordinal)
        });
        let source = super::expression_types::SourceTypePreparation::new(
            &self.types,
            &self
                .staged_callables
                .as_ref()
                .ok_or_else(|| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::CheckedCallableCatalog,
                    )
                })?
                .builder,
            &self.topology,
            work,
        );
        let (graph, _) = self
            .facts
            .effect_declarations_mut()
            .map_err(|error| AnalyzerExpressionError::fatal(error.into()))?
            .relation();
        source
            .with_nominal_type_arguments(
                owner,
                declaration,
                target_nominal,
                graph,
                |nominal, projection| {
                    projection.visit_binding()?;
                    let ty = projection.annotation(field.ty())?;
                    let shell_type = projection.retain(&ty)?;
                    Ok(PreparedExpressionFact::from(
                        crate::final_analysis::PreparedProjectFieldExpression::new(
                            PreparedExpressionShell::value(
                                shell_type,
                                CheckedTypeSelection::Inferred,
                                effects,
                            ),
                            crate::final_analysis::prepared::PreparedProjectNominal::new(nominal),
                            mutable_base,
                            receiver,
                            ordinal,
                            ty,
                            name.clone(),
                        ),
                    ))
                },
            )
            .map_err(|error| match error {
                FinalSemanticAnalysisError::SourceTypeRetention {
                    error:
                        crate::final_analysis::SourceTypeRetentionFailure::Type(
                            crate::types::TypeInstantiationError::TypeArgumentCount { .. }
                            | crate::types::TypeInstantiationError::NominalDeclarationMismatch,
                        ),
                    ..
                } => AnalyzerExpressionError::rejected(owner),
                error => AnalyzerExpressionError::fatal(error),
            })
    }
    fn check_select_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        select: &arcweft_lang_hir::expr::HirSelectExpr,
    ) -> Result<PreparedExpressionFact, AnalyzerExpressionError> {
        let target = self.evaluate_expression(context, select.target(), None)?;
        let target_type = target.value_type().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: select.target(),
            })
        })?;
        let HirSelectedMember::Name(name) = select.member() else {
            return Err(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::RecoveredOwner,
            ));
        };
        if name.as_str() == "stage"
            && matches!(
                target_type,
                TypeKind::Ref(entity) if entity.kind() == &EntityKind::Character
            )
            && let Some(CheckedExpressionResolution::Value(receiver)) = target.checked_resolution()
            && let Some(character) = receiver.character()
        {
            return Ok(PreparedExpressionFact::from(
                crate::final_analysis::prepared::PreparedResolvedExpression::value(
                    TypeKind::StageApi(character.clone()),
                    CheckedTypeSelection::Inferred,
                    target.effects().clone(),
                    CheckedExpressionResolution::Value(CheckedValueResolution::CharacterField {
                        receiver: Box::new(receiver.clone()),
                        character,
                        field: crate::types::CharacterField::Stage,
                    }),
                ),
            ));
        }
        let (ty, resolution) = if let Some((field, ty)) =
            target_type.agent_field_type(name.as_str())
        {
            (
                ty,
                super::CheckedSelectResolution::AgentField {
                    field,
                    receiver: select.target(),
                },
            )
        } else if let Some((field, ty)) = target_type.progress_field(name.as_str()) {
            (
                ty,
                super::CheckedSelectResolution::ProgressField {
                    field,
                    receiver: select.target(),
                },
            )
        } else {
            match target_type {
                TypeKind::ProjectNominal(_) => {
                    let mutable_base = match target.checked_resolution() {
                        Some(CheckedExpressionResolution::Value(
                            CheckedValueResolution::Local(local),
                        )) => Some(*local),
                        _ => match &target {
                            PreparedExpressionFact::ProjectField(field) => field.mutable_base(),
                            _ => None,
                        },
                    };
                    return self.prepare_project_nominal_field_expression(
                        context.work(),
                        owner,
                        target_type,
                        mutable_base,
                        crate::final_analysis::CheckedFieldReceiver::Expression(select.target()),
                        target.effects().clone(),
                        name,
                    );
                }
                _ => self.prepare_environment_field(
                    context,
                    owner,
                    select.target(),
                    target_type,
                    name,
                )?,
            }
        };
        Ok(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                ty,
                CheckedTypeSelection::Inferred,
                target.effects().clone(),
                CheckedExpressionResolution::Select(resolution),
            )
            .into(),
        )
    }

    fn prepare_environment_field(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        receiver: ExprId,
        target: &TypeKind<PreparedEffects>,
        name: &arcweft_lang_hir::leaf::HirName,
    ) -> Result<(TypeKind<PreparedEffects>, super::CheckedSelectResolution), AnalyzerExpressionError>
    {
        // The catalog owns the semantic lookup key. Final field validation
        // matches its receiver and result against the types closed for C2.
        let target = self
            .observe_source_type_with_dependencies(context, receiver, target)
            .map_err(AnalyzerExpressionError::fatal)?;
        let environment = self.catalogs.world.environment().typecheck_env();
        let catalog = environment.nominal_catalog();
        let (record, type_name) = match &target {
            TypeKind::Named(name) => (
                environment
                    .environment_record(name.as_str())
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?,
                name.as_str(),
            ),
            target_type => {
                let accepted = if let TypeKind::AcceptedNominal(nominal) = target_type {
                    catalog
                        .exact(nominal.declaration().canonical_path())
                        .filter(|record| record.id() == nominal.declaration())
                        .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?
                } else {
                    let semantic_type = target_type
                        .semantic_identity_digest_in_scope_with_control(
                            &crate::types::GenericScope::default(),
                            &mut context.work(),
                        )
                        .map_err(|error| match error {
                            crate::types::TypeProjectionError::Control(error) => {
                                AnalyzerExpressionError::fatal(error)
                            }
                            _ => AnalyzerExpressionError::rejected(owner),
                        })?;
                    let Some(accepted) =
                        catalog.environment_record_for_semantic_type(semantic_type)
                    else {
                        let member_source = self.module(owner.module())
                            .map_err(AnalyzerExpressionError::fatal)?
                            .source_anchor(HirSourceQuery::Expr {
                                owner,
                                role: arcweft_lang_hir::source_index::HirExprSourceRole::SelectedMember,
                            })
                            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
                            .ok_or_else(|| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?;
                        return Err(AnalyzerExpressionError::Rejected(
                            super::expression_error::AnalyzerExpressionRejection::UnknownMember {
                                owner,
                                receiver: Box::new(target),
                                member: name.clone(),
                                member_source,
                            },
                        ));
                    };
                    accepted
                };
                let record = accepted
                    .environment_record()
                    .filter(|record| record.ty() == target_type)
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                let type_name = crate::types::direct_type_name(accepted.id().canonical_path())
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                (record, type_name)
            }
        };
        let (ty, resolution) = checked_environment_field_selection(
            environment,
            record,
            type_name,
            name,
            owner,
            receiver,
        )?;
        let ty = self
            .retain_source_value_type(context, owner, ty)
            .map_err(AnalyzerExpressionError::fatal)?;
        Ok((ty, resolution))
    }

    fn prepare_qualified_variant_select(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        select: &HirSelectExpr,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<Option<PreparedExpressionFact>, AnalyzerExpressionError> {
        let HirSelectedMember::Name(case_name) = select.member() else {
            return Ok(None);
        };
        let target_expression = module.resolve_expr(select.target()).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let HirExprKind::Path(HirPathValue::Resolved(type_path)) = target_expression.kind() else {
            return Ok(None);
        };

        let source =
            expression_span(module, select.target()).map_err(AnalyzerExpressionError::fatal)?;
        match module.lookup_path_local(target_expression.scope(), type_path, &source) {
            Ok(LocalLookup::NotFound) => {}
            Ok(LocalLookup::Found(_) | LocalLookup::AmbiguousPoisoned(_)) => return Ok(None),
            Err(_) => {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ValueResolutionFailed { owner },
                ));
            }
        }
        match self
            .symbols
            .resolve_hir_type_target(module.key().path(), type_path, source.clone())
        {
            Ok(ProjectTypeTarget::Nominal(declaration)) => {
                let ProjectNominalBody::Enum { variants } = declaration.body() else {
                    return Ok(None);
                };
                let Some((ordinal, selected)) = variants
                    .iter()
                    .enumerate()
                    .find(|(_, variant)| variant.name().as_str() == case_name.as_str())
                else {
                    return Err(AnalyzerExpressionError::rejected(owner));
                };
                if !matches!(
                    selected.payload(),
                    arcweft_lang_hir::symbol::nominal::ProjectNominalVariantPayload::Unit
                ) {
                    return Err(AnalyzerExpressionError::rejected(owner));
                }
                let nominal = match expected {
                    Some(TypeKind::ProjectNominal(nominal))
                        if nominal.declaration() == declaration.id() =>
                    {
                        nominal.clone()
                    }
                    _ if declaration.type_parameters().is_empty() => ProjectNominalType::new(
                        declaration.id().clone(),
                        Vec::<TypeKind<crate::types::PreparedEffects>>::new(),
                    ),
                    _ => return Err(AnalyzerExpressionError::rejected(owner)),
                };
                let ty = TypeKind::ProjectNominal(nominal.clone());
                let seed = self.prepare_project_variant_owner(context.work(), owner, &nominal)?;
                let ordinal = u32::try_from(ordinal).map_err(|_| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::AccountingOverflow)
                })?;
                let prepared = super::PreparedVariantExpression::try_new(
                    PreparedExpressionShell::value(
                        ty,
                        CheckedTypeSelection::Inferred,
                        EffectSet::new(),
                    ),
                    seed,
                    ordinal,
                )
                .ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidNominalOwner)
                })?;
                Ok(Some(PreparedExpressionFact::from(prepared)))
            }
            Ok(ProjectTypeTarget::External(_)) => Ok(None),
            Err(arcweft_lang_hir::symbol::ProjectTypeLookupError::Unknown { .. }) => self
                .prepare_environment_variant_select(context, owner, type_path, case_name.as_str()),
            Err(arcweft_lang_hir::symbol::ProjectTypeLookupError::WrongKind { .. }) => Ok(None),
            Err(_) => Err(AnalyzerExpressionError::rejected(owner)),
        }
    }

    fn prepare_environment_variant_select(
        &self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        type_path: &HirPath,
        case_name: &str,
    ) -> Result<Option<PreparedExpressionFact>, AnalyzerExpressionError> {
        let [HirPathSegment::Identifier(type_name)] = type_path.segments() else {
            return Ok(None);
        };
        if type_path.root() != HirPathRoot::ImplicitCrate {
            return Ok(None);
        }
        let environment = self.catalogs.world.environment().typecheck_env();
        let Some((declared_ty, schema)) = environment.closed_enum_by_owner(type_name.as_str())
        else {
            return Ok(None);
        };
        let Some((ordinal, selected)) = schema
            .variants()
            .iter()
            .enumerate()
            .find(|(_, variant)| variant.name() == case_name)
        else {
            return Err(AnalyzerExpressionError::rejected(owner));
        };
        if !matches!(selected.payload(), crate::env::EnumVariantPayload::Unit) {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let (ty, seed) = self
            .retain_environment_variant(context, owner, schema, declared_ty)
            .map_err(AnalyzerExpressionError::fatal)?;
        let ordinal = u32::try_from(ordinal).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::AccountingOverflow)
        })?;
        let prepared = super::PreparedVariantExpression::try_new(
            PreparedExpressionShell::value(ty, CheckedTypeSelection::Inferred, EffectSet::new()),
            seed,
            ordinal,
        )
        .ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidNominalOwner)
        })?;
        Ok(Some(PreparedExpressionFact::from(prepared)))
    }

    fn check_view_part_name(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expression: &HirExpr,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let name = match expression.kind() {
            HirExprKind::Path(HirPathValue::Resolved(path)) => {
                if path.root() != HirPathRoot::ImplicitCrate
                    || path
                        .segments()
                        .iter()
                        .any(|segment| matches!(segment, HirPathSegment::ProjectSymbol(_)))
                {
                    return Err(AnalyzerExpressionError::rejected(owner));
                }
                arcweft_view::ViewPartLocalName::try_from_segments(
                    path.segments().iter().filter_map(|segment| match segment {
                        HirPathSegment::Identifier(name) => Some(name.as_str()),
                        HirPathSegment::ProjectSymbol(_) => None,
                    }),
                )
            }
            HirExprKind::Select(select) => {
                let HirSelectedMember::Name(member) = select.member() else {
                    return Err(AnalyzerExpressionError::rejected(owner));
                };
                let prefix = self.evaluate_expression(context, select.target(), None)?;
                let Some(CheckedExpressionResolution::ViewPartName(prefix)) =
                    prefix.checked_resolution()
                else {
                    return Err(AnalyzerExpressionError::rejected(owner));
                };
                arcweft_view::ViewPartLocalName::try_from_segments([
                    prefix.as_str(),
                    member.as_str(),
                ])
            }
            _ => return Err(AnalyzerExpressionError::rejected(owner)),
        }
        .map_err(|_| AnalyzerExpressionError::rejected(owner))?;
        let ty = self
            .catalogs
            .world
            .environment()
            .compile_time_scalars()
            .type_for(crate::registration::CompileTimeScalarTypeRoleId::PublicId);
        let ty = self
            .retain_source_value_type(context, owner, ty)
            .map_err(AnalyzerExpressionError::fatal)?;
        Ok(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                ty,
                CheckedTypeSelection::Expected,
                EffectSet::new(),
                CheckedExpressionResolution::ViewPartName(name),
            ),
        )
    }

    fn check_view_call_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        call: &arcweft_lang_hir::expr::HirCallInvocation,
    ) -> Result<Option<PreparedResolvedExpression>, AnalyzerExpressionError> {
        let Some(item) =
            enclosing_item(module, expression.scope()).map_err(AnalyzerExpressionError::fatal)?
        else {
            return Ok(None);
        };
        let HirItemKind::View(_) = module
            .resolve_item(item)
            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
            .kind()
        else {
            return Ok(None);
        };

        let mut classification = match call.callee() {
            super::HirCallCallee::Value { value } => {
                let Some(callee) = self.view_direct_callee(module, *value)? else {
                    return Ok(None);
                };
                self.facts
                    .publish_new_expression(
                        *value,
                        crate::final_analysis::prepared::PreparedResolvedExpression::value(
                            TypeKind::CompileTimeCallable(
                                crate::types::CompileTimeCallableType::View(callee),
                            ),
                            super::CheckedTypeSelection::Inferred,
                            EffectSet::new(),
                            CheckedExpressionResolution::CompileTimeCallee(
                                CheckedCompileTimeCallee::View(callee),
                            ),
                        ),
                    )
                    .map_err(|_| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::WrongPayloadFamily,
                        )
                    })?;
                match callee {
                    crate::types::ViewCallableId::Element(element) => CheckedViewCall::Element(
                        crate::final_analysis::CheckedViewElementCall::new(element, Vec::new()),
                    ),
                    crate::types::ViewCallableId::Text => CheckedViewCall::Text,
                    crate::types::ViewCallableId::RichText => CheckedViewCall::RichText,
                }
            }
            super::HirCallCallee::UnresolvedDot { .. }
            | super::HirCallCallee::Associated { .. } => return Ok(None),
        };

        let mut effects = EffectSet::new();
        let mut arguments = Vec::new();
        let mut seen = BTreeSet::new();
        let mut positional = 0;
        for argument in call.arguments() {
            let role = if let CheckedViewCall::Element(element) = &classification {
                use arcweft_view::ViewElementArgumentRole;
                let role = match argument {
                    HirCallArgument::Positional { .. } => {
                        let role =
                            ViewElementArgumentRole::positional(element.element(), positional);
                        positional += 1;
                        role
                    }
                    HirCallArgument::Named { name, .. } => name
                        .resolved()
                        .and_then(|name| ViewElementArgumentRole::from_source_name(name.as_str())),
                    HirCallArgument::Spread { .. } => None,
                }
                .filter(|role| role.accepts_element(element.element()))
                .ok_or_else(|| AnalyzerExpressionError::rejected(argument.value()))?;
                if !seen.insert(role) {
                    return Err(AnalyzerExpressionError::rejected(argument.value()));
                }
                Some(role)
            } else {
                None
            };
            let expected = role.map(|role| match role {
                arcweft_view::ViewElementArgumentRole::Label
                | arcweft_view::ViewElementArgumentRole::Placeholder
                | arcweft_view::ViewElementArgumentRole::Value => TypeKind::String,
                arcweft_view::ViewElementArgumentRole::Enabled => TypeKind::Bool,
                arcweft_view::ViewElementArgumentRole::Spacing => TypeKind::I32,
                arcweft_view::ViewElementArgumentRole::Purpose
                | arcweft_view::ViewElementArgumentRole::EnterKey => {
                    TypeKind::CompileTimeEnum(crate::types::CompileTimeEnumType::any(
                        role.compile_time_enum_domain()
                            .expect("input policy roles own a closed enum domain"),
                    ))
                }
                arcweft_view::ViewElementArgumentRole::Part
                | arcweft_view::ViewElementArgumentRole::Target => self
                    .catalogs
                    .world
                    .environment()
                    .compile_time_scalars()
                    .type_for(crate::registration::CompileTimeScalarTypeRoleId::PublicId)
                    .clone(),
                _ => self
                    .catalogs
                    .world
                    .environment()
                    .compile_time_scalars()
                    .type_for(crate::registration::CompileTimeScalarTypeRoleId::Length)
                    .clone(),
            });
            let prepared_expected = expected
                .as_ref()
                .map(|ty| self.retain_source_value_type(context, argument.value(), ty))
                .transpose()
                .map_err(AnalyzerExpressionError::fatal)?;
            let part_context;
            let argument_context = if role == Some(arcweft_view::ViewElementArgumentRole::Part) {
                part_context = context.for_consumer(
                    super::expression_error::AnalyzerExpressionConsumer::ViewPartName,
                );
                &part_context
            } else {
                context
            };
            let checked = if role == Some(arcweft_view::ViewElementArgumentRole::Target) {
                let kind = crate::checked_compile_time::CheckedCompileTimeScalarKind::PublicId;
                let exact_type = prepared_expected
                    .as_ref()
                    .ok_or_else(|| AnalyzerExpressionError::rejected(argument.value()))?;
                let fact = self.evaluate_compile_time_scalar_source(
                    argument_context,
                    argument.value(),
                    &kind,
                    exact_type,
                )?;
                self.materialize_compile_time_scalar_fact(
                    module,
                    argument.value(),
                    &kind,
                    exact_type.clone(),
                    fact,
                )?
            } else {
                self.evaluate_expression(
                    argument_context,
                    argument.value(),
                    prepared_expected.as_ref(),
                )?
            };
            if let Some(expected) = &expected {
                let owner = argument.value();
                let actual = checked
                    .value_type()
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                let actual = self
                    .source_type_preparation(argument_context.work())
                    .and_then(|types| types.project_annotations(owner, actual))
                    .map_err(AnalyzerExpressionError::fatal)?;
                if !actual.is_some_and(|ty| expected.accepts(&ty)) {
                    return Err(AnalyzerExpressionError::rejected(argument.value()));
                }
            }
            if role.is_some_and(|role| {
                matches!(
                    role,
                    arcweft_view::ViewElementArgumentRole::X
                        | arcweft_view::ViewElementArgumentRole::Y
                        | arcweft_view::ViewElementArgumentRole::Width
                        | arcweft_view::ViewElementArgumentRole::Height
                        | arcweft_view::ViewElementArgumentRole::Spacing
                )
            }) {
                let scalar_kind = if role == Some(arcweft_view::ViewElementArgumentRole::Spacing) {
                    crate::checked_text_proxy::CheckedCompileTimeScalarKind::Int
                } else {
                    crate::checked_text_proxy::CheckedCompileTimeScalarKind::Length
                };
                self.materialize_compile_time_scalar_fact(
                    module,
                    argument.value(),
                    &scalar_kind,
                    prepared_expected
                        .clone()
                        .ok_or_else(|| AnalyzerExpressionError::rejected(argument.value()))?,
                    self.facts
                        .expressions()
                        .get(&argument.value())
                        .cloned()
                        .ok_or_else(|| AnalyzerExpressionError::rejected(argument.value()))?,
                )?;
            }
            effects.union_with(checked.effects());
            if let Some(role) = role {
                if role == arcweft_view::ViewElementArgumentRole::Value {
                    let place = checked
                        .resolved()
                        .and_then(|checked| checked.mutable_place())
                        .filter(|place| place.fields().is_empty())
                        .ok_or_else(|| AnalyzerExpressionError::rejected(argument.value()))?;
                    let declaration = self
                        .topology
                        .module(place.local().module())
                        .and_then(|module| module.local_origins().binding(place.local()))
                        .ok_or_else(|| AnalyzerExpressionError::rejected(argument.value()))?;
                    if !declaration.is_mutable_binding()
                        || declaration.storage()
                            != arcweft_lang_hir::stmt::HirBindingStorage::RetainedState
                    {
                        return Err(AnalyzerExpressionError::rejected(argument.value()));
                    }
                    arguments.push(
                        crate::final_analysis::CheckedViewElementArgument::retained_string_input(
                            argument.value(),
                            place.local(),
                        ),
                    );
                } else {
                    arguments.push(crate::final_analysis::CheckedViewElementArgument::new(
                        role,
                        argument.value(),
                    ));
                }
            }
        }
        if let CheckedViewCall::Element(element) = &mut classification {
            if element.element().is_text_input()
                && !arguments
                    .iter()
                    .any(|argument| argument.retained_input().is_some())
            {
                return Err(AnalyzerExpressionError::rejected(owner));
            }
            *element =
                crate::final_analysis::CheckedViewElementCall::new(element.element(), arguments);
        }
        Ok(Some(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                TypeKind::ViewValue,
                super::CheckedTypeSelection::Inferred,
                effects,
                CheckedExpressionResolution::ViewCall(classification),
            ),
        ))
    }

    fn check_view_container_body(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        application: &arcweft_lang_hir::expr::HirViewBodyApplication,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let item = enclosing_item(module, expression.scope())
            .map_err(AnalyzerExpressionError::fatal)?
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        if !matches!(
            module
                .resolve_item(item)
                .map_err(|_| AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::InvalidOwner
                ))?
                .kind(),
            HirItemKind::View(_)
        ) {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let header = application.header();
        let checked_header = if let Some(crate::types::ViewCallableId::Element(element)) =
            self.view_direct_callee(module, header)?
        {
            if !element.is_layout_container() {
                return Err(AnalyzerExpressionError::rejected(header));
            }
            let checked = crate::final_analysis::prepared::PreparedResolvedExpression::value(
                TypeKind::CompileTimeCallable(crate::types::CompileTimeCallableType::View(
                    crate::types::ViewCallableId::Element(element),
                )),
                super::CheckedTypeSelection::Inferred,
                EffectSet::new(),
                CheckedExpressionResolution::CompileTimeCallee(CheckedCompileTimeCallee::View(
                    crate::types::ViewCallableId::Element(element),
                )),
            );
            self.facts
                .publish_new_expression(header, checked.clone())
                .map_err(|_| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::WrongPayloadFamily)
                })?;
            checked
        } else {
            self.evaluate_expression(context, header, None)?
                .resolved()
                .cloned()
                .ok_or_else(|| AnalyzerExpressionError::rejected(header))?
        };
        let is_layout_container = match checked_header.resolution() {
            CheckedExpressionResolution::ViewCall(CheckedViewCall::Element(element)) => {
                element.element().is_layout_container()
            }
            CheckedExpressionResolution::CompileTimeCallee(CheckedCompileTimeCallee::View(
                crate::types::ViewCallableId::Element(element),
            )) => element.is_layout_container(),
            _ => false,
        };
        if !is_layout_container {
            return Err(AnalyzerExpressionError::rejected(header));
        }
        let body = self.evaluate_expression(context, application.body(), None)?;
        if !matches!(
            body.value_type(),
            Some(TypeKind::ViewValue | TypeKind::Unit | TypeKind::Never)
        ) {
            return Err(AnalyzerExpressionError::rejected(application.body()));
        }
        let mut effects = checked_header.effects().clone();
        effects.union_with(body.effects());
        Ok(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                if body.value_type() == Some(&TypeKind::Never) {
                    TypeKind::Never
                } else {
                    TypeKind::ViewValue
                },
                super::CheckedTypeSelection::Inferred,
                effects,
                CheckedExpressionResolution::ViewCall(CheckedViewCall::ContainerBody(
                    crate::final_analysis::CheckedViewContainerBody::new(
                        header,
                        application.body(),
                    ),
                )),
            ),
        )
    }

    fn direct_callee_name(
        module: &HirModule,
        owner: ExprId,
    ) -> Result<Option<String>, AnalyzerExpressionError> {
        let expression = module.resolve_expr(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let HirExprKind::Path(path) = expression.kind() else {
            return Ok(None);
        };
        let Some(path) = path.as_resolved() else {
            return Ok(None);
        };
        if path.root() != super::HirPathRoot::ImplicitCrate || path.segments().len() != 1 {
            return Ok(None);
        }
        let super::HirPathSegment::Identifier(name) = &path.segments()[0] else {
            return Ok(None);
        };
        Ok(Some(name.as_str().to_owned()))
    }

    fn view_direct_callee(
        &self,
        module: &HirModule,
        owner: ExprId,
    ) -> Result<Option<crate::types::ViewCallableId>, AnalyzerExpressionError> {
        let expression = module.resolve_expr(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let HirExprKind::Path(path) = expression.kind() else {
            return Ok(None);
        };
        let Some(path) = path.as_resolved() else {
            return Ok(None);
        };
        if self
            .resolve_path_value(module, owner, expression.scope(), path)
            .map_err(AnalyzerExpressionError::fatal)?
            .is_some()
        {
            return Ok(None);
        }
        if path.root() != super::HirPathRoot::ImplicitCrate || path.segments().len() != 1 {
            return Ok(None);
        }
        let super::HirPathSegment::Identifier(name) = &path.segments()[0] else {
            return Ok(None);
        };
        Ok(Some(match name.as_str() {
            "Text" => crate::types::ViewCallableId::Text,
            "RichText" => crate::types::ViewCallableId::RichText,
            value => match arcweft_view::ViewElementKind::from_source_name(value) {
                Some(element) => crate::types::ViewCallableId::Element(element),
                None => return Ok(None),
            },
        }))
    }
    pub(super) fn prepare_variant_expression_kind(
        &mut self,
        work: super::preparation_work::AnalyzerPreparationWork<'_>,
        owner: ExprId,
        expression: &HirExpr,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
        constructor_head: bool,
    ) -> Result<Option<PreparedExpressionFact>, AnalyzerExpressionError> {
        match expression.kind() {
            HirExprKind::ShortVariant(name) => {
                let name = name.as_resolved().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
                })?;
                let Some(expected) = expected else {
                    return Err(AnalyzerExpressionError::rejected(owner));
                };
                if let TypeKind::CharacterNominal(
                    nominal @ crate::types::CharacterNominalType::Look { character },
                ) = expected
                {
                    let manifest = self
                        .catalogs
                        .world
                        .environment()
                        .character_manifest(character)
                        .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                    let look = CheckedStageLook::try_from_registered_manifest(
                        nominal,
                        manifest,
                        name.clone(),
                    )
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                    return Ok(Some(
                        crate::final_analysis::prepared::PreparedResolvedExpression::value(
                            expected.clone(),
                            CheckedTypeSelection::Expected,
                            EffectSet::new(),
                            CheckedExpressionResolution::StageLook(look),
                        )
                        .into(),
                    ));
                }
                if let TypeKind::CompileTimeEnum(enum_type) = expected {
                    let value = self.resolve_closed_enum_value(owner, *enum_type, name)?;
                    return Ok(Some(
                        crate::final_analysis::prepared::PreparedResolvedExpression::value(
                            expected.clone(),
                            CheckedTypeSelection::Expected,
                            EffectSet::new(),
                            CheckedExpressionResolution::CompileTimeEnum(value),
                        )
                        .into(),
                    ));
                }
                let (variant_owner, ordinal) =
                    self.resolve_short_variant(work, owner, expected, name, constructor_head)?;
                super::PreparedVariantExpression::try_new(
                    super::PreparedExpressionShell::value(
                        expected.clone(),
                        CheckedTypeSelection::Expected,
                        EffectSet::new(),
                    ),
                    variant_owner,
                    ordinal,
                )
                .map(PreparedExpressionFact::from)
                .ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidNominalOwner)
                })
            }
            _ => return Ok(None),
        }
        .map(Some)
    }

    fn resolve_short_variant(
        &mut self,
        work: super::preparation_work::AnalyzerPreparationWork<'_>,
        owner: ExprId,
        expected: &TypeKind<crate::types::PreparedEffects>,
        name: &arcweft_lang_hir::leaf::HirName,
        constructor_head: bool,
    ) -> Result<
        (
            super::PreparedVariantOwnerSeed<crate::types::PreparedEffects>,
            u32,
        ),
        AnalyzerExpressionError,
    > {
        let seed = match expected {
            TypeKind::ProjectNominal(nominal) => {
                self.prepare_project_variant_owner(work, owner, nominal)?
            }
            TypeKind::CharacterNominal(nominal) => {
                let variants = self
                    .catalogs
                    .world
                    .environment()
                    .character_enum_variants(nominal)
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                super::PreparedVariantOwnerSeed::try_character_nominal(
                    nominal.clone(),
                    variants.iter().cloned(),
                )?
            }
            TypeKind::Option(item) => super::PreparedVariantOwnerSeed::option((**item).clone()),
            TypeKind::Result { ok, error } => {
                super::PreparedVariantOwnerSeed::result((**ok).clone(), (**error).clone())
            }
            ty => {
                let source = self
                    .source_type_preparation(work)
                    .map_err(AnalyzerExpressionError::fatal)?;
                let authored = source
                    .project_annotations(owner, ty)
                    .map_err(AnalyzerExpressionError::fatal)?
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                let schema = self
                    .catalogs
                    .world
                    .environment()
                    .typecheck_env()
                    .closed_enum(&authored)
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                source
                    .environment_variant(owner, schema, &authored)
                    .map_err(AnalyzerExpressionError::fatal)?
                    .1
            }
        };
        let selected = seed
            .cases()
            .iter()
            .find(|case| case.diagnostic_name() == Some(name.as_str()))
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        if !constructor_head && selected.payload().is_some() {
            return Err(AnalyzerExpressionError::rejected(owner));
        }
        let ordinal = selected.ordinal();
        Ok((seed, ordinal))
    }
    fn check_entity_expression_kind<E>(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expression: &HirExpr,
        expectation: &AnalyzerExpressionExpectation<'_>,
        transaction_authority: &CandidateFactTransactionAuthority<'_>,
    ) -> Result<Option<PreparedResolvedExpression>, E>
    where
        E: From<AnalyzerExpressionError> + From<CandidateFactOperationFailure>,
    {
        let expected = expectation.contextual_shape();
        match expression.kind() {
            HirExprKind::EntityReference(reference)
                if expectation.public_id_reference_family().is_some() =>
            {
                let family = expectation
                    .public_id_reference_family()
                    .expect("guarded family");
                let value = reference
                    .as_resolved()
                    .and_then(|reference| reference.project_entity_public_id(family))
                    .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                let literal = HirLiteral::String(HirStringLiteral::Value(
                    value.as_str().to_owned().into_boxed_str(),
                ));
                Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        TypeKind::String,
                        CheckedTypeSelection::Expected,
                        EffectSet::new(),
                        CheckedExpressionResolution::Value(CheckedValueResolution::Constant(
                            literal,
                        )),
                    ),
                )
            }
            HirExprKind::EntityReference(reference)
                if matches!(
                    expectation,
                    AnalyzerExpressionExpectation::CompileTimePublicId(_)
                ) =>
            {
                let reference = reference.as_resolved().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
                })?;
                let value = match reference {
                    HirIdRef::Absolute(reference) => {
                        arcweft_id::PublicId::try_new(reference.as_str().to_owned())
                    }
                    HirIdRef::Relative(reference) if reference.parent_depth() == 0 => {
                        arcweft_id::PublicId::try_new(reference.suffix().as_str().to_owned())
                    }
                    HirIdRef::FamilyRelative(reference)
                        if reference.relative().parent_depth() == 0 =>
                    {
                        let mut value = String::from(reference.family().as_str());
                        value.push('.');
                        value.push_str(reference.relative().suffix().as_str());
                        arcweft_id::PublicId::try_new(value)
                    }
                    HirIdRef::Relative(_) | HirIdRef::FamilyRelative(_) => {
                        return Err(AnalyzerExpressionError::rejected(owner).into());
                    }
                }
                .map_err(|_| AnalyzerExpressionError::rejected(owner))?;
                let literal = HirLiteral::String(HirStringLiteral::Value(
                    value.as_str().to_owned().into_boxed_str(),
                ));
                Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        TypeKind::String,
                        CheckedTypeSelection::Expected,
                        EffectSet::new(),
                        CheckedExpressionResolution::Value(CheckedValueResolution::Constant(
                            literal,
                        )),
                    ),
                )
            }
            HirExprKind::EntityReference(reference) => {
                let reference = reference.as_resolved().ok_or_else(|| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
                })?;
                // Catalog assets and source declarations are disjoint identity
                // domains. Select the domain from the admitted HIR reference
                // before invoking a declaration resolver; no failed-lookup
                // fallback or source spelling reader participates here.
                if let Some(asset) = reference.catalog_resource_id() {
                    let voice_policy = arcweft_dialogue::CharacterDialoguePolicyVariantOwner::Voice;
                    if let (
                        Some(TypeKind::Named(name)),
                        arcweft_id::CatalogResourceId::Voice(voice),
                    ) = (expected, &asset)
                        && name == voice_policy.language_type_name()
                    {
                        return Ok(Some(PreparedResolvedExpression::value(
                            TypeKind::Named(name.clone()),
                            CheckedTypeSelection::Expected,
                            EffectSet::new(),
                            CheckedExpressionResolution::Value(
                                CheckedValueResolution::DialogueVoiceReference(voice.clone()),
                            ),
                        )));
                    }
                    let ty = crate::final_analysis::entity_value::catalog_asset_type(&asset);
                    if let AnalyzerExpressionExpectation::Complete(expected)
                    | AnalyzerExpressionExpectation::AnnotatedBinding(expected) = expectation
                    {
                        self.check_prepared_contextual_type(context, owner, expected, &ty)?;
                    }
                    return Ok(Some(
                        crate::final_analysis::prepared::PreparedResolvedExpression::value(
                            ty,
                            CheckedTypeSelection::Inferred,
                            EffectSet::new(),
                            CheckedExpressionResolution::Value(
                                CheckedValueResolution::CatalogAsset(asset),
                            ),
                        ),
                    ));
                }
                if matches!(
                    expected,
                    Some(TypeKind::Ref(entity))
                        if entity.kind() == &EntityKind::DialogueLine
                ) {
                    return self
                        .check_dialogue_line_reference(context, module, owner, reference, expected)
                        .map(Some)
                        .map_err(E::from);
                }
                let source =
                    expression_span(module, owner).map_err(AnalyzerExpressionError::fatal)?;
                let item = self
                    .resolve_checked_entity_reference(module, reference, source)
                    .map_err(|error| match error {
                        EntityReferenceResolutionError::Lookup => AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::ValueResolutionFailed { owner },
                        ),
                        EntityReferenceResolutionError::WrongFamily => {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::WrongPayloadFamily,
                            )
                        }
                    })?;
                let expected = match expectation {
                    AnalyzerExpressionExpectation::Complete(ty)
                    | AnalyzerExpressionExpectation::AnnotatedBinding(ty) => Some(*ty),
                    _ => None,
                };
                let ty = self.prepare_catalog_entity_type(context, owner, &item.ty(), expected)?;
                Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        ty,
                        CheckedTypeSelection::Inferred,
                        EffectSet::new(),
                        CheckedExpressionResolution::Value(item.into_value()),
                    ),
                )
            }
            HirExprKind::PostfixBracket(postfix) => self
                .check_postfix_bracket(context, owner, postfix, expectation, transaction_authority)
                .map_err(E::from),
            HirExprKind::LifetimePath(path) => {
                let Some(path) = path
                    .as_resolved()
                    .filter(|path| path.scope_selector().is_none())
                else {
                    return Err(AnalyzerExpressionError::rejected(owner).into());
                };
                if path.optional() && expected.is_some_and(|ty| !matches!(ty, TypeKind::Option(_)))
                {
                    return Err(AnalyzerExpressionError::rejected(owner).into());
                }
                // A partial callable expectation can identify Option without
                // supplying its item type. Use the reached registry's source
                // witness before publishing an expression type into that call.
                let expected = expectation.complete_type();
                let (read, location, activation) =
                    super::super::CheckedRegistryRead::from_path(&self.topology, owner, path)
                        .map_err(AnalyzerExpressionError::fatal)?;
                let (ty, selection) = match expected {
                    Some(expected) => {
                        // Candidate admission checks the reached source before
                        // publishing a type supplied by the parameter.
                        if context.is_candidate()
                            && !path.optional()
                            && let Some(item) = self.infer_registry_item(
                                module,
                                location,
                                activation,
                                read.key(),
                                context.work(),
                            )?
                        {
                            let effects = self
                                .facts
                                .effect_declarations()
                                .map_err(AnalyzerExpressionError::fact)?;
                            let actual = self
                                .source_type_preparation(context.work())
                                .and_then(|source| {
                                    source.retain_prepared(owner, item, effects.read())
                                })
                                .map_err(AnalyzerExpressionError::fatal)?;
                            self.require_source_type(context, owner, expected, &actual)?;
                        }
                        (expected.clone(), CheckedTypeSelection::Expected)
                    }
                    None => {
                        let ty = self
                            .infer_registry_item(
                                module,
                                location,
                                activation,
                                read.key(),
                                context.work(),
                            )?
                            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
                        let effects = self
                            .facts
                            .effect_declarations()
                            .map_err(AnalyzerExpressionError::fact)?;
                        let ty = self
                            .source_type_preparation(context.work())
                            .and_then(|source| source.retain_prepared(owner, ty, effects.read()))
                            .map_err(AnalyzerExpressionError::fatal)?;
                        let ty = if path.optional() {
                            TypeKind::Option(Box::new(ty))
                        } else {
                            ty
                        };
                        (ty, CheckedTypeSelection::Inferred)
                    }
                };
                Ok(
                    crate::final_analysis::prepared::PreparedResolvedExpression::value(
                        ty,
                        selection,
                        EffectSet::new(),
                        CheckedExpressionResolution::Value(CheckedValueResolution::RegistryRead(
                            read,
                        )),
                    ),
                )
            }
            HirExprKind::Choice(_) => Err(AnalyzerExpressionError::rejected(owner).into()),
            HirExprKind::Error(_) => Err(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::RecoveredOwner,
            )
            .into()),
            _ => return Ok(None),
        }
        .map(Some)
    }

    fn infer_registry_item(
        &self,
        module: &HirModule,
        location: HirSemanticPathLocation<'_>,
        activation: LifetimeLexicalActivation<'_>,
        key: &arcweft_id::LifetimeRegistryKey,
        mut work: super::preparation_work::AnalyzerPreparationWork<'_>,
    ) -> Result<Option<&TypeKind<crate::types::PreparedEffects>>, AnalyzerExpressionError> {
        let paths = self
            .topology
            .module(module.module_id())
            .into_iter()
            .flat_map(|module| module.entries())
            .flat_map(|entry| {
                std::iter::once(entry.paths()).chain(entry.body().map(|body| body.paths()))
            })
            .find(|paths| paths.root() == location.root())
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
        let mut witnesses = Vec::new();
        let mut latest: Option<RegistryWritePosition<'_>> = None;
        let read = location.path().steps();
        for target in paths.expression_owners() {
            self.control
                .check()
                .map_err(AnalyzerExpressionError::fatal)?;
            let Some(CheckedExpressionResolution::RegistryAddress(address)) = self
                .facts
                .expressions()
                .get(&target)
                .and_then(PreparedExpressionFact::checked_resolution)
            else {
                continue;
            };
            if address.key() != key {
                continue;
            }
            let path = paths.statement(address.statement()).ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
            if LifetimeLexicalActivation::at(path.steps(), key.scope()) != Some(activation) {
                continue;
            }
            let Some(ty) = self.registry_write_type(module, address.statement())? else {
                continue;
            };
            let position = RegistryWritePosition::new(path.steps());
            if position.precedes(read)
                && latest.is_none_or(|previous| previous.precedes(position.steps()))
            {
                latest = Some(position);
            }
            witnesses.push((position, ty));
        }
        if key.scope() == &arcweft_id::LifetimeScopeKind::Flow {
            for site in paths.expression_owners() {
                self.control
                    .check()
                    .map_err(AnalyzerExpressionError::fatal)?;
                let Some(path) = paths.expression(site).map(|path| path.steps()) else {
                    continue;
                };
                if LifetimeLexicalActivation::at(path, key.scope()) != Some(activation) {
                    continue;
                }
                let Some(position) = RegistryWritePosition::for_application(path) else {
                    continue;
                };
                if !position.precedes(read) {
                    continue;
                }
                let Some(target) = self.prepared_registry_callee(site)? else {
                    continue;
                };
                let Some(ty) = self.registry_callee_write_type(target, key, &mut work)? else {
                    continue;
                };
                if latest.is_none_or(|previous| previous.precedes(position.steps())) {
                    latest = Some(position);
                }
                witnesses.push((position, ty));
            }
        }

        // Drop superseded type witnesses along the ordered path to the read.
        // Other paths remain candidates. The ownership CFG still proves both
        // registration and type on every reaching execution path.
        let mut inferred = None;
        for (position, ty) in witnesses {
            if latest.is_some_and(|latest| position.precedes(latest.steps())) {
                continue;
            }
            if inferred.is_some_and(|prior| prior != ty) {
                return Ok(None);
            }
            inferred = Some(ty);
        }
        Ok(inferred)
    }

    fn registry_write_type(
        &self,
        module: &HirModule,
        statement: arcweft_lang_hir::identity::StmtId,
    ) -> Result<Option<&TypeKind<PreparedEffects>>, AnalyzerExpressionError> {
        let statement = module.resolve_stmt(statement).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let HirStmtKind::LifetimeSet { value, .. } = statement.kind() else {
            return Err(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::WrongPayloadFamily,
            ));
        };
        Ok(self
            .facts
            .expressions()
            .get(value)
            .and_then(PreparedExpressionFact::value_type)
            .filter(|ty| !matches!(ty, TypeKind::Never | TypeKind::Error(_))))
    }

    fn prepared_registry_callee(
        &self,
        site: ExprId,
    ) -> Result<Option<CallableDeclarationKey>, AnalyzerExpressionError> {
        let calls = self
            .facts
            .prepared_calls()
            .map_err(AnalyzerExpressionError::fact)?;
        Ok(calls
            .project_site_payload(
                CheckedCallSite::HirCall(site),
                |prefix| {
                    let application = prefix.application();
                    let selected = application.selected();
                    let parameters = selected.schema().generic_inventory();
                    if application.retains_inputs()
                        || selected.requires_value_callee()
                        || !parameters.types().is_empty()
                        || !parameters.consts().is_empty()
                    {
                        return None;
                    }
                    let SignatureOrigin::Project { declaration, .. } = selected.origin() else {
                        return None;
                    };
                    is_same_stack_registry_callable(declaration).then(|| declaration.clone())
                },
                |_| None,
            )
            .flatten())
    }

    /// Prepared statements supply candidate item types. The final ownership
    /// graph still verifies the call, all normal returns and the reaching key.
    fn registry_callee_write_type(
        &self,
        target: CallableDeclarationKey,
        key: &arcweft_id::LifetimeRegistryKey,
        work: &mut super::preparation_work::AnalyzerPreparationWork<'_>,
    ) -> Result<Option<&TypeKind<PreparedEffects>>, AnalyzerExpressionError> {
        let mut pending = BTreeSet::from([target]);
        let mut visited = BTreeSet::new();
        let mut inferred = None;
        while let Some(declaration) = pending.pop_first() {
            self.control
                .check()
                .map_err(AnalyzerExpressionError::fatal)?;
            if !visited.insert(declaration.clone()) {
                continue;
            }
            let Ok(view) = self.topology.declaration(&declaration) else {
                continue;
            };
            let paths = view.body().paths();
            for owner in paths.expression_owners() {
                work.charge(DecisionWork::Visit)
                    .map_err(AnalyzerExpressionError::fatal)?;
                let Some(path) = paths.expression(owner) else {
                    continue;
                };
                if !LifetimeLexicalActivation::in_same_stack_body(path.steps()) {
                    continue;
                }
                if let Some(callee) = self.prepared_registry_callee(owner)? {
                    pending.insert(callee);
                }
                let Some(CheckedExpressionResolution::RegistryAddress(address)) = self
                    .facts
                    .expressions()
                    .get(&owner)
                    .and_then(PreparedExpressionFact::checked_resolution)
                    .filter(|fact| matches!(fact, CheckedExpressionResolution::RegistryAddress(address) if address.key() == key))
                else {
                    continue;
                };
                let module = self.modules[&view.module().module()];
                let Some(ty) = self.registry_write_type(module, address.statement())? else {
                    continue;
                };
                if inferred.is_some_and(|prior| prior != ty) {
                    return Ok(None);
                }
                inferred = Some(ty);
            }
        }
        Ok(inferred)
    }

    fn check_dialogue_line_reference(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        reference: &HirIdRef,
        expected: Option<&TypeKind<crate::types::PreparedEffects>>,
    ) -> Result<PreparedResolvedExpression, AnalyzerExpressionError> {
        let family = arcweft_id::ProjectEntityReferenceFamily::DialogueLine;
        let public_id = reference.project_entity_public_id(family).ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                owner,
            })
        })?;
        let imported = self
            .imported_graph_candidate(
                module,
                reference,
                expression_span(module, owner).map_err(AnalyzerExpressionError::fatal)?,
                family,
            )
            .map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                    owner,
                })
            })?;
        if let Some(imported) = imported {
            let ty = self.prepare_catalog_entity_type(context, owner, &imported.ty(), expected)?;
            return Ok(
                crate::final_analysis::prepared::PreparedResolvedExpression::value(
                    ty,
                    CheckedTypeSelection::Expected,
                    EffectSet::new(),
                    CheckedExpressionResolution::Value(
                        CheckedValueResolution::ImportedProjectEntity(imported),
                    ),
                ),
            );
        }
        let target =
            arcweft_id::dialogue::DialogueLineId::try_new(public_id.as_str()).map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                    owner,
                })
            })?;
        // Existence is a post-selection project fact.  During expression
        // preparation only the typed `say.*` identity can be checked; the
        // selected-line seal validates that the reference names an accepted
        // line without consulting a pre-sema catalog.
        let ty = TypeKind::Ref(crate::types::EntityType::new(
            EntityKind::DialogueLine,
            None,
        ));
        if let Some(expected) = expected {
            self.check_prepared_contextual_type(context, owner, expected, &ty)?;
        }
        Ok(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                ty,
                CheckedTypeSelection::Expected,
                EffectSet::new(),
                CheckedExpressionResolution::DialogueLineReference(target),
            ),
        )
    }

    fn check_postfix_bracket(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        postfix: &HirPostfixBracket,
        expectation: &AnalyzerExpressionExpectation<'_>,
        transaction_authority: &CandidateFactTransactionAuthority<'_>,
    ) -> Result<PreparedResolvedExpression, CandidateFactOperationFailure> {
        let HirPostfixBracketCandidates::Ambiguous { index, dialogue } = postfix.candidates()
        else {
            return Err(AnalyzerExpressionError::unresolved_postfix(owner).into());
        };
        let index_id = *index;
        let dialogue_id = *dialogue;
        // Probe the dialogue interpretation first. A target call may contain
        // application-only `id`/`text_key` coordinates; when this bracket is
        // the dialogue interpretation those coordinates are passed through
        // the immediate-content call context. Probing the index interpretation
        // first would incorrectly reject the shared target before that
        // context is available.
        let dialogue_probe = self.probe_postfix_candidate(context, dialogue_id, expectation);
        let index_probe = self.probe_postfix_candidate(context, index_id, expectation);
        let (checked, projection, resolution) = match (dialogue_probe, index_probe) {
            (
                Ok((_dialogue_checked, dialogue_projection)),
                Ok((_index_checked, index_projection)),
            ) => {
                self.facts
                    .discard_candidate_projection(index_projection)
                    .map_err(AnalyzerExpressionError::fact)?;
                self.facts
                    .discard_candidate_projection(dialogue_projection)
                    .map_err(AnalyzerExpressionError::fact)?;
                return Err(AnalyzerExpressionError::ambiguous_postfix(owner).into());
            }
            (Ok((checked, projection)), Err(index_error))
                if matches!(&index_error, AnalyzerExpressionError::Rejected(_))
                    || matches!(
                        &index_error,
                        AnalyzerExpressionError::Fatal(error)
                            if matches!(
                                error.as_ref(),
                                FinalSemanticAnalysisError::CharacterDialogueApplicationOnlyField {
                                    ..
                                }
                            )
                    ) =>
            {
                (
                    checked,
                    projection,
                    PostfixBracketResolution::Dialogue {
                        candidate: dialogue_id,
                    },
                )
            }
            (Err(dialogue_error), Ok((checked, projection)))
                if matches!(&dialogue_error, AnalyzerExpressionError::Rejected(_)) =>
            {
                (
                    checked,
                    projection,
                    PostfixBracketResolution::Index {
                        candidate: index_id,
                    },
                )
            }
            (Err(dialogue_error), Err(index_error))
                if matches!(&dialogue_error, AnalyzerExpressionError::Rejected(_))
                    && matches!(&index_error, AnalyzerExpressionError::Rejected(_)) =>
            {
                return Err(AnalyzerExpressionError::unresolved_postfix(owner).into());
            }
            (Err(dialogue_error), _) => return Err(dialogue_error.into()),
            (Ok(_), Err(index_error)) => return Err(index_error.into()),
        };
        self.facts
            .apply_candidate_projection(transaction_authority, projection, &mut context.work())
            .map_err(|failure| CandidateFactOperationFailure::Projection(Box::new(failure)))?;
        let checked_type = checked.value_type().cloned().ok_or_else(|| {
            CandidateFactOperationFailure::Expression(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
            ))
        })?;
        let checked_selection = checked.type_selection().ok_or_else(|| {
            CandidateFactOperationFailure::Expression(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
            ))
        })?;
        Ok(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                checked_type,
                checked_selection,
                checked.effects().clone(),
                CheckedExpressionResolution::PostfixBracket(resolution),
            ),
        )
    }

    fn probe_postfix_candidate(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        candidate: ExprId,
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<(super::PreparedExpressionFact, CandidateSemanticProjection), AnalyzerExpressionError>
    {
        let module = self
            .module(candidate.module())
            .map_err(AnalyzerExpressionError::fatal)?;
        let region = module
            .candidate_provenance()
            .region(candidate)
            .ok_or_else(|| {
                AnalyzerExpressionError::invariant(FinalSemanticAnalysisError::InvalidOwner)
            })?;
        if region.recovery_status() == arcweft_lang_syntax::incremental::ParseStatus::Recovered
            || module.recovered_owners().any(|owner| {
                module
                    .candidate_provenance()
                    .owner_region(owner)
                    .is_some_and(|region| region.root() == candidate)
            })
        {
            return Err(AnalyzerExpressionError::recovered_interpretation(candidate));
        }
        for (owner, root) in module.candidate_provenance().owners() {
            let arcweft_lang_hir::identity::SyntheticOwner::Stmt(statement) = owner else {
                continue;
            };
            if root != candidate {
                continue;
            }
            let payload = module.resolve_stmt(statement).map_err(|_| {
                AnalyzerExpressionError::invariant(FinalSemanticAnalysisError::InvalidOwner)
            })?;
            if arcweft_lang_hir::project::HirControlTransferKind::from_statement(payload.kind())
                .is_some()
            {
                let row = self.topology.control_transfer_row(statement).map_err(|_| {
                    AnalyzerExpressionError::invariant(FinalSemanticAnalysisError::InvalidOwner)
                })?;
                if let Err(error) = row.target() {
                    return Err(AnalyzerExpressionError::rejected_control(*error));
                }
            }
        }
        let outcome = self.run_candidate_fact_transaction(
            context.work(),
            |this, authority, _transaction| {
                this.resolve_region_types(Some(candidate))
                    .map_err(|error| match error {
                        FinalSemanticAnalysisError::TypeResolutionFailed { owner }
                            if module
                                .candidate_provenance()
                                .owner_region(arcweft_lang_hir::identity::SyntheticOwner::Type(
                                    owner,
                                ))
                                .is_some_and(|region| region.root() == candidate) =>
                        {
                            AnalyzerExpressionError::rejected_type(owner)
                        }
                        error => AnalyzerExpressionError::fatal(error),
                    })?;
                let child_context = context.child_candidate(authority);
                this.seed_local_types(&child_context, Some(candidate))
                    .map_err(AnalyzerExpressionError::fatal)?;
                let result = this.evaluate_expression_with_expectation(
                    &child_context,
                    candidate,
                    expectation.clone(),
                );
                drop(child_context);
                result.map(CandidateFactTransactionAction::Extract)
            },
        )?;
        outcome
            .into_extracted()
            .map_err(AnalyzerExpressionError::fact)
    }

    fn check_expressions(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owners: &[ExprId],
        expectation: &AnalyzerExpressionExpectation<'_>,
    ) -> Result<Vec<super::PreparedExpressionFact>, AnalyzerExpressionError> {
        owners
            .iter()
            .map(|owner| {
                self.evaluate_expression_with_expectation(context, *owner, expectation.clone())
            })
            .collect()
    }

    pub(super) fn resolve_path_value(
        &self,
        module: &HirModule,
        owner: ExprId,
        scope: ScopeId,
        path: &arcweft_lang_hir::leaf::HirPath,
    ) -> Result<Option<CheckedValueResolution>, FinalSemanticAnalysisError> {
        let source = expression_span(module, owner)?;
        match module
            .lookup_path_local(scope, path, &source)
            .map_err(|_| FinalSemanticAnalysisError::ValueResolutionFailed { owner })?
        {
            LocalLookup::Found(local) => {
                return Ok(Some(CheckedValueResolution::Local(local)));
            }
            LocalLookup::AmbiguousPoisoned(_) => {
                return Err(FinalSemanticAnalysisError::ValueResolutionFailed { owner });
            }
            LocalLookup::NotFound => {}
        }
        let project_value = match module
            .lookup_path_root_local(scope, path, &source)
            .map_err(|_| FinalSemanticAnalysisError::ValueResolutionFailed { owner })?
        {
            LocalLookup::Found(_) => ProjectValueLookup::Absent,
            LocalLookup::AmbiguousPoisoned(_) => {
                return Err(FinalSemanticAnalysisError::ValueResolutionFailed { owner });
            }
            LocalLookup::NotFound => self
                .symbols
                .resolve_hir_value_target(module.key().path(), path, source)
                .map_err(|_| FinalSemanticAnalysisError::ValueResolutionFailed { owner })?,
        };
        match project_value {
            ProjectValueLookup::Callable(callable) => Ok(Some(
                CheckedValueResolution::ProjectCallable(super::CheckedProjectCallable::new(
                    callable.declaration().clone(),
                    callable.source_item(),
                )),
            )),
            ProjectValueLookup::Retained(symbol) => {
                let item = CheckedProjectItem::try_new_retained(
                    symbol.public_id().clone(),
                    symbol.family(),
                    symbol.owner(),
                    self.retained_entity_value_type(symbol.owner())
                        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?,
                )
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                return Ok(Some(CheckedValueResolution::ProjectItem(item)));
            }
            ProjectValueLookup::External(symbol) => {
                let owner = self
                    .catalogs
                    .world
                    .environment()
                    .bound_external_owner(self.symbols, symbol.declaration())
                    .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
                return Ok(Some(match owner {
                    RegisteredExternalOwner::Character(character) => {
                        CheckedValueResolution::ProjectItem(
                            CheckedProjectItem::new_external_character(
                                symbol.declaration(),
                                character.clone(),
                            ),
                        )
                    }
                    RegisteredExternalOwner::ProjectEntity(entity) => {
                        CheckedValueResolution::ImportedProjectEntity(
                            crate::final_analysis::CheckedImportedProjectEntity::new(
                                symbol.declaration(),
                                entity.clone(),
                                Arc::clone(self.topology.generation()),
                            ),
                        )
                    }
                    RegisteredExternalOwner::Environment(environment) => {
                        CheckedValueResolution::Registered(
                            RegisteredSemanticValueId::for_environment_binding(
                                environment.value_binding().clone(),
                            ),
                        )
                    }
                }));
            }
            ProjectValueLookup::Absent => {
                if let Some((receiver_path, member)) = path.split_terminal_segment()
                    && let Some(receiver) =
                        self.resolve_path_value(module, owner, scope, &receiver_path)?
                {
                    // This lookup reads only the closed entity-family tag.
                    // No value type crosses the preparation boundary here.
                    let receiver_is_character = match &receiver {
                        CheckedValueResolution::Local(local) => {
                            self.facts.locals().get(local).is_some_and(|ty| {
                                matches!(ty, TypeKind::Ref(entity)
                                if entity.kind() == &EntityKind::Character)
                            })
                        }
                        _ => value_resolution_type(self.catalogs.world, &receiver).is_some_and(
                            |ty| {
                                matches!(ty, TypeKind::Ref(entity)
                                if entity.kind() == &EntityKind::Character)
                            },
                        ),
                    };
                    let member = match &member {
                        HirPathSegment::Identifier(name) => name.as_str(),
                        HirPathSegment::ProjectSymbol(name) => name.as_str(),
                    };
                    if receiver_is_character
                        && let Some(character) = receiver.character()
                        && let Some(field) = crate::types::CharacterField::from_name(member)
                    {
                        return Ok(Some(CheckedValueResolution::CharacterField {
                            receiver: Box::new(receiver),
                            character,
                            field,
                        }));
                    }
                }
                let Some(binding) = environment_binding_for_path(path) else {
                    return Ok(None);
                };
                if self
                    .catalogs
                    .world
                    .environment()
                    .environment_binding(&binding)
                    .is_none()
                {
                    return Ok(None);
                }
                Ok(Some(CheckedValueResolution::Registered(
                    RegisteredSemanticValueId::for_environment_binding(binding),
                )))
            }
        }
    }
}

fn checked_environment_field_selection<'a>(
    environment: &crate::env::TypeCheckEnv,
    record: &'a crate::env::nominal::AcceptedEnvironmentRecordSemantics,
    type_name: &str,
    name: &arcweft_lang_hir::leaf::HirName,
    owner: ExprId,
    receiver: ExprId,
) -> Result<(&'a TypeKind, super::CheckedSelectResolution), AnalyzerExpressionError> {
    let field = record
        .field(name.as_str())
        .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
    let ty = field.ty();
    let selection = crate::final_analysis::CheckedFieldSelection::try_new(
        record.semantic_type(),
        crate::record_field::CheckedRecordFieldSemanticId::Environment(field.semantic_id()),
        field.ordinal(),
        None,
        field.type_digest(),
        name.clone(),
    )
    .expect("accepted environment record fields have canonical semantic rows");
    let resolution = if let Some(projection) = environment
        .dialogue_view_models()
        .projection(type_name, name.as_str())
    {
        super::CheckedSelectResolution::DialogueView {
            projection,
            field: selection,
            receiver,
        }
    } else {
        super::CheckedSelectResolution::Field(crate::final_analysis::CheckedFieldAccess::new(
            selection,
            crate::final_analysis::CheckedFieldReceiver::Expression(receiver),
        ))
    };
    Ok((ty, resolution))
}

impl Analyzer<'_, '_, '_> {
    fn resolve_closed_enum_value(
        &self,
        owner: ExprId,
        expected: crate::types::CompileTimeEnumType,
        name: &arcweft_lang_hir::leaf::HirName,
    ) -> Result<arcweft_id::closed_enum::ClosedEnumValueId, AnalyzerExpressionError> {
        let value = self
            .catalogs
            .world
            .environment()
            .closed_enum_domains()
            .resolve(expected.domain(), name.as_str())
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        let actual = crate::types::CompileTimeEnumType::exact(value.domain(), value.variant());
        expected
            .accepts(actual)
            .then_some(value)
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))
    }
}

fn environment_binding_for_path(
    path: &arcweft_lang_hir::leaf::HirPath,
) -> Option<crate::env::identity::EnvironmentBindingId> {
    if path.root() != HirPathRoot::ImplicitCrate {
        return None;
    }
    let mut canonical = String::new();
    for (index, segment) in path.segments().iter().enumerate() {
        if index != 0 {
            canonical.push('.');
        }
        canonical.push_str(match segment {
            HirPathSegment::Identifier(name) => name.as_str(),
            HirPathSegment::ProjectSymbol(name) => name.as_str(),
        });
    }
    crate::env::identity::EnvironmentBindingId::try_new(canonical).ok()
}

fn structural_expression(
    ty: TypeKind<crate::types::PreparedEffects>,
    selection: CheckedTypeSelection,
) -> PreparedResolvedExpression {
    crate::final_analysis::prepared::PreparedResolvedExpression::value(
        ty,
        selection,
        EffectSet::new(),
        CheckedExpressionResolution::Structural,
    )
}

fn array_repeat_length(length: &PreparedExpressionFact) -> Option<usize> {
    let CheckedExpressionResolution::Literal(HirLiteral::Integer(HirIntegerLiteral::Value {
        magnitude,
        ..
    })) = length.checked_resolution()?
    else {
        return None;
    };
    magnitude.to_decimal_string().parse().ok()
}

fn source_span_for_role(
    module: &HirModule,
    query: HirSourceQuery,
) -> Result<SourceSpan, FinalSemanticAnalysisError> {
    let lookup = module
        .source_site(module.provenance().source_identity(), query)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    match lookup.presence() {
        HirSourcePresence::Present(HirSourceSite::Span(span)) => Ok(span.clone()),
        HirSourcePresence::Present(HirSourceSite::Insertion(_))
        | HirSourcePresence::AbsentOptional => Err(FinalSemanticAnalysisError::RecoveredOwner),
    }
}

#[cfg(test)]
mod expectation_tests {
    use super::*;
    use crate::effect_row::{
        DecisionControl, DecisionWork, EffectPredicate, EffectRow,
        prepared::{
            PreparedEffectGraph, PreparedEffectPredicate, PreparedEffectReadView, PreparedEffectRow,
        },
    };
    use crate::types::{
        GenericEffectParameterId, GenericEffectReference, GenericParameterOwnerId, GenericScope,
        GenericTypeParameterId, PreparedGenericUseFailure, TypeGenericReferenceUseCollector,
        TypeGenericReferenceUseInventory, constraints::ConstraintGenericParameterId,
    };

    struct Work(u64);

    impl DecisionControl for Work {
        type Error = ();

        fn charge(&mut self, _: DecisionWork) -> Result<(), Self::Error> {
            self.0 = self.0.checked_sub(1).ok_or(())?;
            Ok(())
        }
    }

    fn inventory(
        ty: &TypeKind<PreparedEffects>,
        graph: PreparedEffectReadView<'_>,
        work: &mut Work,
    ) -> Result<TypeGenericReferenceUseInventory, PreparedGenericUseFailure<()>> {
        TypeGenericReferenceUseCollector::collect_prepared(
            ty,
            &GenericScope::default(),
            graph,
            work,
        )
    }

    fn expectation<'a>(
        expected: &'a TypeKind<PreparedEffects>,
        unbound: &[ConstraintGenericParameterId],
    ) -> Option<AnalyzerExpressionExpectation<'a>> {
        let graph = PreparedEffectGraph::default();
        let uses = inventory(expected, graph.read(), &mut Work(1000)).ok()?;
        if !unbound.iter().all(|parameter| uses.contains(parameter)) {
            return None;
        }
        AnalyzerExpressionExpectation::parametric(expected, unbound, None)
    }

    fn generic(owner: u64) -> GenericTypeParameterId {
        GenericTypeParameterId::new(
            GenericParameterOwnerId::Detached(crate::types::DetachedGenericOwnerId::new(owner)),
            0,
        )
    }

    #[test]
    fn child_expectation_preserves_effect_arguments_of_unfinished_declaration_terms() {
        let effect = |ordinal| {
            GenericEffectReference::Free(GenericEffectParameterId::new(
                GenericParameterOwnerId::Detached(crate::types::DetachedGenericOwnerId::new(7)),
                ordinal,
            ))
        };
        let actual = effect(0);
        let formal = effect(1);
        let mut graph = PreparedEffectGraph::default();
        let mut work = Work(1000);
        let scheme = graph
            .declare(
                vec![formal.clone()],
                EffectPredicate::unconstrained(),
                &mut work,
            )
            .unwrap();
        let terminal = graph
            .application(
                &scheme,
                vec![PreparedEffectRow::Canonical(EffectRow::open(
                    EffectSet::new(),
                    actual.clone(),
                ))],
                &mut work,
            )
            .unwrap();
        let callback = TypeKind::Function {
            binder: crate::types::GenericBinder::EMPTY,
            predicate: PreparedEffectPredicate::Canonical(EffectPredicate::unconstrained()),
            params: vec![TypeKind::I64],
            return_type: Box::new(TypeKind::I64),
            effects: terminal,
        };
        let parent = TypeKind::Tuple(vec![callback.clone(), TypeKind::I64]);
        let parameter = ConstraintGenericParameterId::Effect(actual.clone());
        let uses = inventory(&parent, graph.read(), &mut work).unwrap();
        assert_eq!(uses.effects(), &[actual]);
        assert!(!uses.contains(&ConstraintGenericParameterId::Effect(formal)));
        let hint = AnalyzerExpressionExpectation::parametric(
            &parent,
            std::slice::from_ref(&parameter),
            None,
        )
        .unwrap();
        let projected = hint
            .project(Some(&callback), &mut |ty| {
                inventory(ty, graph.read(), &mut work)
            })
            .unwrap();
        let AnalyzerExpressionExpectation::Parametric { unbound, .. } = projected else {
            panic!("the callback retains its parent-owned effect parameter");
        };
        assert_eq!(unbound.as_ref(), &[parameter]);
        assert!(matches!(
            inventory(&parent, graph.read(), &mut Work(0)),
            Err(PreparedGenericUseFailure::Control(()))
        ));
    }

    #[test]
    fn parametric_expectation_seals_sorted_owned_unbound_inventory() {
        let owned = generic(1);
        let foreign = generic(2);
        let expected = TypeKind::Option(Box::new(TypeKind::GenericParam(
            crate::types::GenericTypeReference::Free(owned.clone()),
        )));
        assert!(expectation(&expected, &[owned.clone().into()]).is_some());
        assert!(
            expectation(&expected, &[foreign.into()]).is_none(),
            "an unbound identity absent from the shape cannot be admitted"
        );
        assert!(
            expectation(&expected, &[owned.clone().into(), owned.into()],).is_none(),
            "duplicate/unordered unbound rows are not canonical"
        );
    }

    #[test]
    fn parametric_projection_intersects_children_without_dropping_failures() {
        let parameter = generic(3);
        let graph = PreparedEffectGraph::default();
        let expected = TypeKind::Tuple(vec![
            TypeKind::GenericParam(crate::types::GenericTypeReference::Free(parameter.clone())),
            TypeKind::I64,
        ]);
        let expectation = expectation(&expected, &[parameter.clone().into()])
            .expect("canonical parametric expectation");
        assert!(matches!(
            expectation
                .project(
                    Some(&TypeKind::GenericParam(
                        crate::types::GenericTypeReference::Free(parameter)
                    )),
                    &mut |ty| inventory(ty, graph.read(), &mut Work(1000))
                )
                .expect("valid generic child"),
            AnalyzerExpressionExpectation::Parametric { .. }
        ));
        assert!(matches!(
            expectation
                .project(Some(&TypeKind::I64), &mut |ty| inventory(
                    ty,
                    graph.read(),
                    &mut Work(1000)
                ))
                .expect("valid concrete child"),
            AnalyzerExpressionExpectation::Complete(TypeKind::I64)
        ));
    }

    #[test]
    fn expected_dependent_cache_requires_the_same_parametric_semantic_shape() {
        let parameter = generic(4);
        let first = TypeKind::Option(Box::new(TypeKind::GenericParam(
            crate::types::GenericTypeReference::Free(parameter.clone()),
        )));
        let second = TypeKind::Probe(Box::new(TypeKind::GenericParam(
            crate::types::GenericTypeReference::Free(parameter.clone()),
        )));
        let checked: super::PreparedExpressionFact =
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                first.clone(),
                CheckedTypeSelection::Expected,
                EffectSet::new(),
                CheckedExpressionResolution::Structural,
            )
            .into();
        let first_expectation =
            expectation(&first, &[parameter.clone().into()]).expect("first expectation");
        let second_expectation =
            expectation(&second, &[parameter.into()]).expect("second expectation");
        let mut accepts = |_: &TypeKind<PreparedEffects>, _: &TypeKind<PreparedEffects>| {
            panic!("parametric cache reuse must inspect the original selection")
        };
        assert_eq!(
            first_expectation.accepts_cached_with::<()>(&checked, &mut accepts),
            Ok(true)
        );
        assert_eq!(
            second_expectation.accepts_cached_with::<()>(&checked, &mut accepts),
            Ok(false)
        );

        let inferred: super::PreparedExpressionFact =
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                TypeKind::Bool,
                CheckedTypeSelection::Inferred,
                EffectSet::new(),
                CheckedExpressionResolution::Structural,
            )
            .into();
        assert_eq!(
            second_expectation.accepts_cached_with::<()>(&inferred, &mut accepts),
            Ok(true)
        );
    }
}
