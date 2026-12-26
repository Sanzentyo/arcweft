//! Full declaration values projected through the shared callable resolver.

use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    Analyzer, CheckedExpressionResolution, CheckedTypeSelection, CheckedValueResolution, EffectSet,
    ExprId, FinalSemanticAnalysisError, HirModule, PreparedExpressionFact, TypeKind,
    expression_error::AnalyzerExpressionError,
};
use crate::{
    callable::{
        CallResolverAuthority, CallResolverContext, CallResolverRequest,
        CallableTerminalEffectProjection, CheckedCallableDeclaration, ResolveCallError,
        ResolveCallOutcome, ResolvedCallTarget, ResolverWork, resolve_callable_reference,
    },
    types::{PreparedEffects, TypeCompatibilityControl, TypeCompatibilityPolicy},
};

struct ReferenceTypeControl<'a> {
    work: &'a mut ResolverWork,
    cancellation: &'a AtomicBool,
}

impl TypeCompatibilityControl for ReferenceTypeControl<'_> {
    type Error = ResolveCallError;

    fn enter(&mut self, _: &TypeKind, _: &TypeKind) -> Result<(), Self::Error> {
        if self.cancellation.load(Ordering::Acquire) {
            return Err(ResolveCallError::Cancelled);
        }
        self.work.charge(1).map_err(ResolveCallError::Work)
    }
}

impl Analyzer<'_, '_, '_> {
    pub(super) fn prepare_qualified_value(
        &mut self,
        context: &super::expression_error::AnalyzerExpressionContext<'_>,
        module: &HirModule,
        owner: ExprId,
        expected: Option<&TypeKind<PreparedEffects>>,
    ) -> Result<Option<PreparedExpressionFact>, AnalyzerExpressionError> {
        let authority = CallResolverAuthority::accepted(
            self.project,
            module,
            self.symbols,
            self.catalogs.world,
        );
        let Some(reference) = authority
            .prepare_callable_reference(owner, &self.catalogs.callable_limits)
            .map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                    owner,
                })
            })?
        else {
            return Ok(None);
        };
        let expression = module.resolve_expr(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let source = super::statements::expression_span(module, owner)
            .map_err(AnalyzerExpressionError::fatal)?;
        // A lexical receiver shadows a project namespace before the complete
        // HIR reference is queried. Namespace prefixes themselves are not values.
        match module
            .lookup_path_root_local(expression.scope(), reference.path(), &source)
            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
        {
            arcweft_lang_hir::scope::LocalLookup::Found(_) => return Ok(None),
            arcweft_lang_hir::scope::LocalLookup::AmbiguousPoisoned(_) => {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ValueResolutionFailed { owner },
                ));
            }
            arcweft_lang_hir::scope::LocalLookup::NotFound => {}
        }
        if let Some(resolution) = self
            .resolve_path_value(module, owner, expression.scope(), reference.path())
            .map_err(AnalyzerExpressionError::fatal)?
        {
            let ty = match &resolution {
                CheckedValueResolution::ProjectCallable(callable) => {
                    self.prepare_named_callable_value_type(context, callable)?
                }
                _ => {
                    let ty = super::expression_types::value_resolution_type(
                        self.catalogs.world,
                        &resolution,
                    )
                    .ok_or_else(|| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::ValueResolutionFailed { owner },
                        )
                    })?;
                    self.retain_source_value_type(context, owner, &ty)
                        .map_err(AnalyzerExpressionError::fatal)?
                }
            };
            return Ok(Some(
                crate::final_analysis::prepared::PreparedResolvedExpression::value(
                    ty,
                    CheckedTypeSelection::Inferred,
                    EffectSet::new(),
                    CheckedExpressionResolution::Value(resolution),
                )
                .into(),
            ));
        }
        let standard = crate::callable::StdFloatMember::resolve(reference.callable_path());
        if !matches!(standard, Some(crate::callable::StdFloatMember::Constant(_)))
            && self
                .catalogs
                .world
                .environment()
                .callable_catalog()
                .free(reference.callable_path())
                .is_none()
        {
            return Ok(None);
        }
        // Real lexical/project/environment values retain precedence over a
        // free declaration at every prefix. No receiver is evaluated here.
        let mut prefix = reference.path().clone();
        while let Some((shorter, _)) = prefix.split_terminal_segment() {
            if self
                .resolve_path_value(module, owner, expression.scope(), &shorter)
                .map_err(AnalyzerExpressionError::fatal)?
                .is_some()
            {
                return Ok(None);
            }
            prefix = shorter;
        }
        if let Some(crate::callable::StdFloatMember::Constant(constant)) = standard {
            let ty = self
                .retain_source_value_type(context, owner, &TypeKind::Float(constant.format()))
                .map_err(AnalyzerExpressionError::fatal)?;
            return Ok(Some(
                crate::final_analysis::prepared::PreparedResolvedExpression::value(
                    ty,
                    CheckedTypeSelection::Inferred,
                    EffectSet::new(),
                    CheckedExpressionResolution::Value(CheckedValueResolution::StandardFloat(
                        constant,
                    )),
                )
                .into(),
            ));
        }
        let staged = self.staged_callables.as_ref().ok_or_else(|| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::CheckedCallableCatalog)
        })?;
        let failed = |error| {
            AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::CallableReferenceResolution {
                    owner,
                    error: Box::new(error),
                },
            )
        };
        let mut work = ResolverWork::new(self.catalogs.callable_limits.max_query_work());
        let request = CallResolverRequest::try_new_reference(
            &reference,
            &CallResolverContext {
                authority,
                checked: (&staged.builder).into(),
                presentation_character_owner: None,
                expression: owner,
                cancellation: self.control.cancellation(),
                prepared_continuations: self
                    .facts
                    .prepared_calls()
                    .map_err(AnalyzerExpressionError::fact)?,
                limits: &self.catalogs.callable_limits,
            },
            &mut work,
        )
        .map_err(failed)?;
        let candidates = match resolve_callable_reference(request) {
            ResolveCallOutcome::Resolved(ResolvedCallTarget::Candidates(candidates)) => {
                candidates.into_shared().map_err(failed)?
            }
            ResolveCallOutcome::Rejected(error) => return Err(failed(error)),
            ResolveCallOutcome::Invariant(_) => {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::CheckedCallableCatalog,
                ));
            }
            _ => return Ok(None),
        };
        let mut environment_candidates = candidates
            .iter()
            .filter_map(|candidate| {
                candidate
                    .checked()
                    .filter(|checked| {
                        matches!(
                            checked.declaration(),
                            CheckedCallableDeclaration::Environment(_)
                        )
                    })
                    .map(|checked| (candidate, checked))
            })
            .peekable();
        if environment_candidates.peek().is_none() {
            return Ok(None);
        }
        let expected = if candidates.len() > 1 {
            let expected = expected.ok_or_else(|| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ValueResolutionFailed {
                    owner,
                })
            })?;
            Some(
                self.observe_source_type_with_dependencies(context, owner, expected)
                    .map_err(AnalyzerExpressionError::fatal)?,
            )
        } else {
            None
        };
        let mut selected = None;
        for (candidate, checked) in environment_candidates {
            let CallableTerminalEffectProjection::Known {
                effects,
                result_schema: None,
            } = self
                .source_callable_terminal_effects(candidate)
                .map_err(AnalyzerExpressionError::fatal)?
            else {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::CheckedCallableCatalog,
                ));
            };
            let ty = candidate
                .schema()
                .declared_function_value_type(effects)
                .map_err(|_| {
                    AnalyzerExpressionError::fatal(
                        FinalSemanticAnalysisError::CheckedCallableCatalog,
                    )
                })?;
            if let Some(expected) = &expected {
                let mut control = ReferenceTypeControl {
                    work: &mut work,
                    cancellation: self.control.cancellation(),
                };
                match expected.accepts_with(
                    &ty,
                    TypeCompatibilityPolicy::SelectedCall,
                    &mut control,
                ) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(crate::types::TypeCompatibilityFailure::Control(error)) => {
                        return Err(failed(error));
                    }
                    Err(crate::types::TypeCompatibilityFailure::Forbidden { .. }) => {
                        return Err(AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::ValueResolutionFailed { owner },
                        ));
                    }
                }
            }
            if selected.replace((checked.clone(), ty)).is_some() {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ValueResolutionFailed { owner },
                ));
            }
        }
        let Some((checked, ty)) = selected else {
            return Ok(None);
        };
        let prepared = self
            .retain_source_value_type(context, owner, &ty)
            .map_err(AnalyzerExpressionError::fatal)?;
        Ok(Some(
            crate::final_analysis::prepared::PreparedResolvedExpression::value(
                prepared,
                CheckedTypeSelection::Inferred,
                EffectSet::new(),
                CheckedExpressionResolution::Value(CheckedValueResolution::EnvironmentCallable(
                    checked,
                )),
            )
            .into(),
        ))
    }
}
