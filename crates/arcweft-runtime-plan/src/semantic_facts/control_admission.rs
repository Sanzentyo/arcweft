//! Validation of control-flow edges against the complete, unpublished fact inventory.
use super::{
    BTreeMap, CheckedLocalUseAuthority, HirExprKind, HirModule, HirModuleId, HirPlaceholderKind,
    HirValueTypeOwner, RuntimeCarrierBlock, RuntimeFlowFact, RuntimeImplicitCallableFact,
    RuntimePlanSemanticFacts, RuntimeProjectItemOwner, RuntimeScopeFact, RuntimeScopeOwner,
    RuntimeSemanticFactFamily, RuntimeSemanticFactsError, RuntimeSemanticOwnerSet,
    RuntimeTryBoundaryOwner, RuntimeTryCarrierFact, RuntimeTypeShape, all_unique, lexical_scope,
    require_runtime_expression_owner, resolve_expr, try_boundary_type_matches, validate_choice,
};

impl RuntimePlanSemanticFacts {
    pub(super) fn validate_control_flow(
        &self,
        modules: &BTreeMap<HirModuleId, &HirModule>,
        owners: RuntimeSemanticOwnerSet<'_>,
    ) -> Result<(), RuntimeSemanticFactsError> {
        self.validate_choices(modules, owners)?;
        self.validate_awaits(modules, owners)?;
        self.validate_implicit_callables(modules, owners)?;
        self.validate_pipes(modules, owners)?;
        self.validate_tries(modules, owners)?;
        self.validate_scope_exits(modules)
    }

    fn validate_choices(
        &self,
        modules: &BTreeMap<HirModuleId, &HirModule>,
        runtime_owners: RuntimeSemanticOwnerSet<'_>,
    ) -> Result<(), RuntimeSemanticFactsError> {
        for (expression, fact) in &self.choices {
            require_runtime_expression_owner(
                runtime_owners,
                *expression,
                RuntimeSemanticFactFamily::Choice,
            )?;
            validate_choice(
                modules,
                *expression,
                fact,
                resolve_expr(modules, *expression)?,
            )?;
            for target in fact.targets() {
                let RuntimeProjectItemOwner::StructuralFlow { owner, runtime } = target.owner()
                else {
                    return Err(RuntimeSemanticFactsError::InvalidChoiceFact {
                        expression: *expression,
                    });
                };
                if self.flows.get(owner).map(RuntimeFlowFact::identity) != Some(runtime) {
                    return Err(RuntimeSemanticFactsError::InvalidChoiceFact {
                        expression: *expression,
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_awaits(
        &self,
        modules: &BTreeMap<HirModuleId, &HirModule>,
        runtime_owners: RuntimeSemanticOwnerSet<'_>,
    ) -> Result<(), RuntimeSemanticFactsError> {
        for (expression, fact) in &self.awaits {
            require_runtime_expression_owner(
                runtime_owners,
                *expression,
                RuntimeSemanticFactFamily::Await,
            )?;
            fact.validate(
                *expression,
                resolve_expr(modules, *expression)?,
                self.expression_type(fact.operand()),
                self.expression_type(*expression),
                |pattern| self.pattern_type(pattern),
            )?;
        }
        Ok(())
    }

    fn validate_implicit_callables(
        &self,
        modules: &BTreeMap<HirModuleId, &HirModule>,
        runtime_owners: RuntimeSemanticOwnerSet<'_>,
    ) -> Result<(), RuntimeSemanticFactsError> {
        for (expression, fact) in &self.implicit_callables {
            require_runtime_expression_owner(
                runtime_owners,
                *expression,
                RuntimeSemanticFactFamily::ImplicitCallable,
            )?;
            let Some(expression_type) = self.expression_type(*expression) else {
                return Err(RuntimeSemanticFactsError::InvalidImplicitCallableFact {
                    expression: *expression,
                });
            };
            let RuntimeTypeShape::Function {
                parameters, result, ..
            } = expression_type.shape()
            else {
                return Err(RuntimeSemanticFactsError::InvalidImplicitCallableFact {
                    expression: *expression,
                });
            };
            if parameters.len() != 1
                || &parameters[0] != fact.parameter()
                || result.as_ref() != fact.result()
                || fact.placeholders().is_empty()
                || !all_unique(fact.placeholders())
                || fact.definition().owner() != *expression
                || fact.call_result().is_some() != self.calls.contains_key(expression)
                || !matches!(fact.formal().authority(), CheckedLocalUseAuthority::Global(catalog)
                    if self.checked_local_uses.as_ref() == Some(catalog))
            {
                return Err(RuntimeSemanticFactsError::InvalidImplicitCallableFact {
                    expression: *expression,
                });
            }
            let kind = resolve_expr(modules, *expression)?;
            if matches!(kind, HirExprKind::Record(_) | HirExprKind::RecordLiteral(_))
                && self.nominal_records.get(expression).is_none_or(|record| {
                    record.nominal().nominal().identity() != fact.result().identity()
                })
                || matches!(kind, HirExprKind::Select(_)) && !self.selects.contains_key(expression)
            {
                return Err(RuntimeSemanticFactsError::InvalidImplicitCallableFact {
                    expression: *expression,
                });
            }
            for placeholder in fact.placeholders() {
                if !matches!(
                    resolve_expr(modules, *placeholder)?,
                    HirExprKind::Placeholder(HirPlaceholderKind::PartialApplication)
                ) || (*placeholder != *expression
                    && self.expression_type(*placeholder) != Some(fact.parameter()))
                    || self.checked_local_uses.as_ref().and_then(|catalog|catalog.synthetic_at(*placeholder)).is_none_or(|row| {
                        row.owner()
                            != arcweft_lang_sema::final_analysis::CheckedSyntheticUseOwner::ImplicitParameter(
                                fact.identity(),
                            )
                    })
                {
                    return Err(RuntimeSemanticFactsError::InvalidImplicitCallableFact {
                        expression: *expression,
                    });
                }
            }
            for capture in fact.captures() {
                if !self
                    .type_projections
                    .contains_key(&HirValueTypeOwner::Local(capture.local()))
                    || self
                        .checked_local_uses
                        .as_ref()
                        .and_then(|catalog| {
                            catalog.value_transfer_at(
                                arcweft_lang_sema::final_analysis::CheckedLocalUseSite::Capture {
                                    owner: *expression,
                                    local: capture.local(),
                                },
                            )
                        })
                        .as_ref()
                        != Some(capture.transfer())
                {
                    return Err(RuntimeSemanticFactsError::InvalidImplicitCallableFact {
                        expression: *expression,
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_pipes(
        &self,
        modules: &BTreeMap<HirModuleId, &HirModule>,
        runtime_owners: RuntimeSemanticOwnerSet<'_>,
    ) -> Result<(), RuntimeSemanticFactsError> {
        for (expression, fact) in &self.pipes {
            require_runtime_expression_owner(
                runtime_owners,
                *expression,
                RuntimeSemanticFactFamily::Pipe,
            )?;
            let HirExprKind::Pipe(pipe) = resolve_expr(modules, *expression)? else {
                return Err(RuntimeSemanticFactsError::InvalidPipeFact {
                    expression: *expression,
                });
            };
            let Some(left_type) = self.expression_type(fact.left()) else {
                return Err(RuntimeSemanticFactsError::InvalidPipeFact {
                    expression: *expression,
                });
            };
            if pipe.left() != fact.left()
                || pipe.right() != fact.right()
                || !all_unique(fact.placeholders())
            {
                return Err(RuntimeSemanticFactsError::InvalidPipeFact {
                    expression: *expression,
                });
            }
            for placeholder in fact.placeholders() {
                if !matches!(
                    resolve_expr(modules, *placeholder)?,
                    HirExprKind::Placeholder(HirPlaceholderKind::PipeLeft)
                ) || self.expression_type(*placeholder) != Some(left_type)
                    || self.checked_local_uses.as_ref().and_then(|catalog|catalog.synthetic_at(*placeholder)).is_none_or(|row| {
                        row.owner()
                            != arcweft_lang_sema::final_analysis::CheckedSyntheticUseOwner::Pipe(
                                fact.binding_identity(),
                            )
                    })
                {
                    return Err(RuntimeSemanticFactsError::InvalidPipeFact {
                        expression: *expression,
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_tries(
        &self,
        modules: &BTreeMap<HirModuleId, &HirModule>,
        runtime_owners: RuntimeSemanticOwnerSet<'_>,
    ) -> Result<(), RuntimeSemanticFactsError> {
        for (expression, fact) in &self.tries {
            require_runtime_expression_owner(
                runtime_owners,
                *expression,
                RuntimeSemanticFactFamily::Try,
            )?;
            let HirExprKind::Try(tried) = resolve_expr(modules, *expression)? else {
                return Err(RuntimeSemanticFactsError::InvalidTryFact {
                    expression: *expression,
                });
            };
            let result_matches = self.implicit_callables.get(expression).map_or_else(
                || self.expression_type(*expression) == Some(fact.carrier().success()),
                |callable| fact.matches_implicit_body_result(*expression, callable.result()),
            );
            if tried.operand() != fact.operand() || !result_matches {
                return Err(RuntimeSemanticFactsError::InvalidTryFact {
                    expression: *expression,
                });
            }
            let Some(operand) = self.expression_type(fact.operand()) else {
                return Err(RuntimeSemanticFactsError::InvalidTryFact {
                    expression: *expression,
                });
            };
            if operand != fact.carrier_type() {
                return Err(RuntimeSemanticFactsError::InvalidTryFact {
                    expression: *expression,
                });
            }
            let carrier_matches = match (fact.carrier(), operand.shape()) {
                (
                    RuntimeTryCarrierFact::Result { success, residual },
                    RuntimeTypeShape::Result { value, error, .. },
                ) => success == value.as_ref() && residual.as_ref() == error.as_ref(),
                (
                    RuntimeTryCarrierFact::Option { success },
                    RuntimeTypeShape::Option { item, .. },
                ) => success == item.as_ref(),
                _ => false,
            };
            if !carrier_matches || !try_boundary_type_matches(fact) {
                return Err(RuntimeSemanticFactsError::InvalidTryFact {
                    expression: *expression,
                });
            }
            match fact.boundary() {
                RuntimeTryBoundaryOwner::Infallible => {
                    if !matches!(
                        fact.carrier(),
                            RuntimeTryCarrierFact::Result { residual, .. }
                                if matches!(residual.shape(), RuntimeTypeShape::Never)
                    ) {
                        return Err(RuntimeSemanticFactsError::InvalidTryFact {
                            expression: *expression,
                        });
                    }
                }
                RuntimeTryBoundaryOwner::CarrierBlock(boundary) => {
                    let HirExprKind::ComputationBlock(block) = resolve_expr(modules, boundary)?
                    else {
                        return Err(RuntimeSemanticFactsError::InvalidTryFact {
                            expression: *expression,
                        });
                    };
                    let family_matches = matches!(
                        (block.kind(), fact.carrier()),
                        (
                            arcweft_lang_hir::expr::HirComputationBlockKind::Result,
                            RuntimeTryCarrierFact::Result { .. }
                        ) | (
                            arcweft_lang_hir::expr::HirComputationBlockKind::Option,
                            RuntimeTryCarrierFact::Option { .. }
                        )
                    );
                    let carrier = self
                        .expression_scopes
                        .get(&boundary)
                        .and_then(RuntimeScopeFact::carrier_block);
                    if !family_matches
                        || carrier.map(RuntimeCarrierBlock::carrier_type)
                            != Some(fact.boundary_type())
                    {
                        return Err(RuntimeSemanticFactsError::InvalidTryFact {
                            expression: *expression,
                        });
                    }
                }
                RuntimeTryBoundaryOwner::Thread(boundary) => {
                    let kind = resolve_expr(modules, boundary)?;
                    let result = self
                        .expression_type(boundary)
                        .and_then(|ty| match ty.shape() {
                            RuntimeTypeShape::ThreadHandle(result) => Some(result.as_ref()),
                            _ => None,
                        });
                    if !matches!(kind, HirExprKind::Thread(_))
                        || result != Some(fact.boundary_type())
                    {
                        return Err(RuntimeSemanticFactsError::InvalidTryFact {
                            expression: *expression,
                        });
                    }
                }
                RuntimeTryBoundaryOwner::ExplicitFunctionSite(boundary) => {
                    let kind = resolve_expr(modules, boundary)?;
                    let valid_owner = matches!(kind, HirExprKind::Closure(_));
                    let boundary_result =
                        self.expression_type(boundary)
                            .and_then(|ty| match ty.shape() {
                                RuntimeTypeShape::Function { result, .. } => Some(result.as_ref()),
                                _ => None,
                            });
                    if !valid_owner || boundary_result != Some(fact.boundary_type()) {
                        return Err(RuntimeSemanticFactsError::InvalidTryFact {
                            expression: *expression,
                        });
                    }
                }
                RuntimeTryBoundaryOwner::ImplicitFunctionSite(boundary) => {
                    if self
                        .implicit_callables
                        .get(&boundary)
                        .is_none_or(|callable| callable.result() != fact.boundary_type())
                    {
                        return Err(RuntimeSemanticFactsError::InvalidTryFact {
                            expression: *expression,
                        });
                    }
                }
                RuntimeTryBoundaryOwner::Callable(boundary) => {
                    if !boundary.as_bytes().iter().any(|byte| *byte != 0) {
                        return Err(RuntimeSemanticFactsError::InvalidTryFact {
                            expression: *expression,
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_scope_exits(
        &self,
        modules: &BTreeMap<HirModuleId, &HirModule>,
    ) -> Result<(), RuntimeSemanticFactsError> {
        let mut checks = lexical_scope::ContinuationChecks::default();
        for (owner, fact) in &self.expression_scopes {
            let semantic = self
                .type_projections
                .get(&HirValueTypeOwner::Expression(*owner))
                .is_some_and(|projection| projection.semantic_value_type().is_some());
            lexical_scope::validate_semantic_result(modules, *owner, fact, semantic)?;
            let implicit = self.implicit_callables.get(owner);
            lexical_scope::validate_carrier_block(
                modules,
                *owner,
                fact,
                implicit,
                self.expression_type(*owner),
            )?;
            checks.register(
                modules,
                RuntimeScopeOwner::Expression(*owner),
                fact,
                fact.semantic_unit()
                    .or_else(|| {
                        self.implicit_callables
                            .get(owner)
                            .map(RuntimeImplicitCallableFact::result)
                    })
                    .or_else(|| self.expression_type(*owner)),
            )?;
        }
        for (owner, fact) in &self.statement_scopes {
            checks.register(modules, RuntimeScopeOwner::Statement(*owner), fact, None)?;
        }
        checks.finish(
            modules,
            self.tries.iter().map(|(owner, tried)| (*owner, tried)),
        )?;
        Ok(())
    }
}
