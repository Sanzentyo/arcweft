//! Continuation typing through the sole HIR evaluation/transfer algebra.
//! This bounded source inventory query publishes no execution edge or proof.
//! The same Unit/Never continuation algebra is used by the ownership CFG fold.
use super::{
    Analyzer, AnalyzerExpressionContext, AnalyzerExpressionError, ExprId,
    FinalSemanticAnalysisError, HirExprKind, HirModule, PreparedExpressionFact,
};
use crate::final_analysis::{
    completion::NormalContinuation, model::CallableResultSource, prepared::TryDestination,
};
use arcweft_lang_hir::body_edges::HirBodyChild;
use arcweft_lang_hir::expr::{
    HirComputationBlockKind, HirExpressionChildOwnership, HirExpressionChildRole,
    HirExpressionOwnedBodyRole, HirExpressionOwnedChild,
};
use arcweft_lang_hir::identity::{ItemId, StmtId};
use arcweft_lang_hir::project::{
    HirControlTransferTarget, HirExpressionEvaluationEdge, HirLoopTargetFamily, HirReturnContext,
    HirSelectedCallExpressionDisposition, HirSelectedExpressionInventoryError,
    HirSemanticBodyOwner,
};
use arcweft_lang_hir::source_index::{HirExprSourceRole, HirSourceQuery, HirStmtSourceRole};
use arcweft_lang_hir::stmt::{
    HirConditionalElseBranch, HirContextualStmtBody, HirStatementBodyRole, HirStmtEvaluationPlan,
    HirStmtMatchArmBody, HirStmtSelectEvaluationPlan, HirStmtValuePlanKind,
};
use arcweft_lang_hir::symbol::CallableDeclarationKey;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Clone, Copy)]
enum NormalExit {
    UnmatchedCondition(ExprId),
    Break(StmtId),
}

pub(in crate::final_analysis::analyzer) struct BodyCompletion {
    witness: Option<NormalExit>,
    normal: NormalContinuation,
    returns: BTreeSet<StmtId>,
    // Exact source rows, not copied targets. Only a matching receiving boundary
    // may consume a reachable transfer. Dead operands are still type checked.
    escaping: BTreeSet<StmtId>,
    // An Option failure has no payload. Keep its destination with an empty
    // source set so that it still participates in control completion.
    try_residuals: BTreeMap<TryDestination<'static>, BTreeSet<ExprId>>,
}

pub(in crate::final_analysis::analyzer) struct CarrierValueSources {
    pub(in crate::final_analysis::analyzer) success: Option<ExprId>,
    pub(in crate::final_analysis::analyzer) residuals: BTreeSet<ExprId>,
}

impl BodyCompletion {
    fn unit() -> Self {
        Self {
            witness: None,
            normal: NormalContinuation::Unit,
            returns: BTreeSet::new(),
            escaping: BTreeSet::new(),
            try_residuals: BTreeMap::new(),
        }
    }
    fn never() -> Self {
        Self {
            witness: None,
            normal: NormalContinuation::Never,
            returns: BTreeSet::new(),
            escaping: BTreeSet::new(),
            try_residuals: BTreeMap::new(),
        }
    }
    pub(in crate::final_analysis::analyzer) const fn continues(&self) -> bool {
        self.normal.is_unit()
    }
    /// One reachable edge that explains how control reached this endpoint.
    pub(in crate::final_analysis::analyzer) fn witness(
        &self,
    ) -> Option<(HirSourceQuery, &'static str)> {
        if !self.continues() {
            return None;
        }
        self.witness.map(|site| match site {
            NormalExit::UnmatchedCondition(owner) => (
                HirSourceQuery::Expr {
                    owner,
                    role: HirExprSourceRole::Whole,
                },
                "when this condition does not match, execution can reach the end",
            ),
            NormalExit::Break(owner) => (
                HirSourceQuery::Stmt {
                    owner,
                    role: HirStmtSourceRole::Whole,
                },
                "this break exits the loop and can reach the end",
            ),
        })
    }
    pub(super) const fn normal(&self) -> NormalContinuation {
        self.normal
    }
    pub(super) fn returns(&self) -> &BTreeSet<StmtId> {
        &self.returns
    }
    fn sequence(&mut self, child: Self) {
        if self.continues() {
            self.witness = child.witness.or(self.witness);
            self.escaping.extend(child.escaping);
            self.extend_try_residuals(child.try_residuals);
        }
        self.normal = self.normal.then(child.normal);
        self.returns.extend(child.returns);
    }
    fn branch(&mut self, child: Self) {
        if !self.continues() {
            self.witness = None;
        }
        if child.continues() {
            self.witness = self.witness.or(child.witness);
        }
        self.normal = self.normal.join(child.normal);
        self.returns.extend(child.returns);
        self.escaping.extend(child.escaping);
        self.extend_try_residuals(child.try_residuals);
    }
    fn evidence(&mut self, child: Self) {
        self.returns.extend(child.returns);
        if self.continues() {
            self.escaping.extend(child.escaping);
            self.extend_try_residuals(child.try_residuals);
        }
    }

    fn extend_try_residuals(&mut self, tries: BTreeMap<TryDestination<'static>, BTreeSet<ExprId>>) {
        for (target, operands) in tries {
            self.try_residuals
                .entry(target)
                .or_default()
                .extend(operands);
        }
    }

    fn receive_carrier(&mut self, owner: ExprId) -> BTreeSet<ExprId> {
        if let Some(operands) = self
            .try_residuals
            .remove(&TryDestination::CarrierBlock(owner))
        {
            self.normal = self.normal.join(NormalContinuation::Unit);
            operands
        } else {
            BTreeSet::new()
        }
    }

    fn operand_evidence(&mut self, child: Self, prefix: &mut NormalContinuation) {
        if prefix.is_unit() {
            *prefix = child.normal;
            self.evidence(child);
        } else {
            self.returns.extend(child.returns);
        }
    }
}
#[derive(Clone, Copy)]
enum CompletionQueryPurpose<'a> {
    CheckedResults,
    DeclarationResultTyping(&'a AnalyzerExpressionContext<'a>),
}

#[derive(Clone, Copy)]
struct CompletionQuery<'a> {
    purpose: CompletionQueryPurpose<'a>,
    callable: Option<ExprId>,
    // The checker owns this exact prepared result before fact publication.
    // Recursive child reads still require their own existing prepared facts.
    current_expression: Option<(ExprId, &'a PreparedExpressionFact)>,
}
impl Analyzer<'_, '_, '_> {
    pub(super) fn prepared_body_expression_edges(
        &self,
        owner: ExprId,
        current: Option<(ExprId, &PreparedExpressionFact)>,
    ) -> Result<Box<[HirExpressionEvaluationEdge]>, FinalSemanticAnalysisError> {
        let module = self.module(owner.module())?;
        let expression = module
            .resolve_expr(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        self.completion_expression_edges(
            module,
            owner,
            expression.kind(),
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable: None,
                current_expression: current,
            },
        )
        .map_err(|error| error.into_public(owner))
    }

    pub(super) fn thread_body_completion(
        &self,
        module: &HirModule,
        body: &arcweft_lang_hir::expr::HirThreadBody,
        callable: ExprId,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        self.execution_body_completion(
            module,
            body,
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable: Some(callable),
                current_expression: None,
            },
        )
    }

    pub(in crate::final_analysis::analyzer) fn flow_body_completion(
        &self,
        module: &HirModule,
        body: &arcweft_lang_hir::expr::HirThreadBody,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        self.execution_body_completion(
            module,
            body,
            CompletionQuery {
                purpose: CompletionQueryPurpose::DeclarationResultTyping(
                    &self.published_expression_context(),
                ),
                callable: None,
                current_expression: None,
            },
        )
    }

    fn execution_body_completion(
        &self,
        module: &HirModule,
        body: &arcweft_lang_hir::expr::HirThreadBody,
        query: CompletionQuery<'_>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        let projection = body.try_body_projection().map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
        })?;
        let mut result = BodyCompletion::unit();
        for edge in projection.children() {
            result.sequence(match edge.child() {
                HirBodyChild::Statement(statement) => {
                    self.statement_body_completion(module, statement, query)?
                }
                HirBodyChild::Expression(expression) => {
                    self.expression_body_completion_in(module, expression, query)?
                }
            });
        }
        Ok(result)
    }

    pub(super) fn block_statements_completion(
        &self,
        module: &HirModule,
        statements: &[StmtId],
        callable: Option<ExprId>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        self.block_statements_completion_in(
            module,
            statements,
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable,
                current_expression: None,
            },
        )
    }

    pub(super) fn carrier_body_delivery(
        &self,
        module: &HirModule,
        owner: ExprId,
        mut statements: BodyCompletion,
        tail: ExprId,
    ) -> Result<(bool, NormalContinuation), AnalyzerExpressionError> {
        statements.sequence(self.expression_body_completion_in(
            module,
            tail,
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable: None,
                current_expression: None,
            },
        )?);
        let delivers_success = statements.continues();
        statements.receive_carrier(owner);
        Ok((delivers_success, statements.normal))
    }

    /// The normal value and residual operands delivered to this exact carrier.
    /// A nested carrier consumes its own failures while computing completion.
    pub(in crate::final_analysis::analyzer) fn checked_carrier_value_sources(
        &self,
        module: &HirModule,
        owner: ExprId,
        block: &arcweft_lang_hir::expr::HirComputationBlockExpr,
    ) -> Result<CarrierValueSources, AnalyzerExpressionError> {
        let mut completion = self.block_body_completion(
            module,
            block.statements(),
            block.tail(),
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable: None,
                current_expression: None,
            },
        )?;
        Ok(CarrierValueSources {
            success: completion.continues().then_some(block.tail()),
            residuals: completion.receive_carrier(owner),
        })
    }

    /// Projects the value-producing exits of an already typed body. The
    /// statement result inventory also contains unreachable returns for type
    /// checking, so only the live escaping edges are eligible here.
    pub(in crate::final_analysis::analyzer) fn checked_body_value_sources(
        &self,
        module: &HirModule,
        statements: &[StmtId],
        tail: ExprId,
        receives: impl Fn(&HirControlTransferTarget) -> bool,
        include_normal: bool,
    ) -> Result<Vec<ExprId>, AnalyzerExpressionError> {
        let completion = self.block_body_completion(
            module,
            statements,
            tail,
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable: None,
                current_expression: None,
            },
        )?;
        self.completion_value_sources(
            module,
            (include_normal && completion.continues()).then_some(tail),
            &completion,
            receives,
        )
    }

    pub(in crate::final_analysis::analyzer) fn checked_function_value_sources(
        &self,
        module: &HirModule,
        (item, declaration): (ItemId, &CallableDeclarationKey),
        statements: &[StmtId],
        tail: ExprId,
    ) -> Result<Vec<CallableResultSource>, AnalyzerExpressionError> {
        let completion = self.block_body_completion(
            module,
            statements,
            tail,
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable: None,
                current_expression: None,
            },
        )?;
        self.callable_result_sources(
            module,
            CallableResultSource::Returned(tail),
            &completion,
            HirReturnContext::Item(item),
            TryDestination::Declaration(Cow::Borrowed(declaration)),
        )
    }

    pub(super) fn checked_closure_value_sources(
        &self,
        module: &HirModule,
        closure: ExprId,
        body: ExprId,
        wraps_try_success: bool,
        completion: &BodyCompletion,
    ) -> Result<Vec<CallableResultSource>, AnalyzerExpressionError> {
        self.checked_function_site_value_sources(
            module,
            closure,
            body,
            wraps_try_success,
            completion,
            TryDestination::ExplicitFunctionSite(closure),
        )
    }

    pub(super) fn checked_implicit_value_sources(
        &self,
        module: &HirModule,
        owner: ExprId,
        wraps_try_success: bool,
        completion: &BodyCompletion,
    ) -> Result<Vec<CallableResultSource>, AnalyzerExpressionError> {
        self.checked_function_site_value_sources(
            module,
            owner,
            owner,
            wraps_try_success,
            completion,
            TryDestination::ImplicitFunctionSite(owner),
        )
    }

    fn checked_function_site_value_sources(
        &self,
        module: &HirModule,
        site: ExprId,
        body: ExprId,
        wraps_try_success: bool,
        completion: &BodyCompletion,
        try_destination: TryDestination<'_>,
    ) -> Result<Vec<CallableResultSource>, AnalyzerExpressionError> {
        let normal = if wraps_try_success {
            CallableResultSource::TrySuccess(body)
        } else {
            CallableResultSource::Returned(body)
        };
        self.callable_result_sources(
            module,
            normal,
            completion,
            HirReturnContext::FunctionSite(site),
            try_destination,
        )
    }

    fn callable_result_sources(
        &self,
        module: &HirModule,
        normal: CallableResultSource,
        completion: &BodyCompletion,
        return_context: HirReturnContext,
        try_destination: TryDestination<'_>,
    ) -> Result<Vec<CallableResultSource>, AnalyzerExpressionError> {
        let returns = self.completion_value_sources(
            module,
            None,
            completion,
            |target| matches!(target, HirControlTransferTarget::Return { context } if *context == return_context),
        )?;
        let mut values = Vec::new();
        if completion.continues() {
            values.push(normal);
        }
        values.extend(returns.into_iter().map(CallableResultSource::Returned));
        if let Some(residuals) = completion.try_residuals.get(&try_destination) {
            values.extend(
                residuals
                    .iter()
                    .copied()
                    .map(CallableResultSource::ResultResidual),
            );
        }
        Ok(values)
    }

    fn completion_value_sources(
        &self,
        module: &HirModule,
        normal: Option<ExprId>,
        completion: &BodyCompletion,
        receives: impl Fn(&HirControlTransferTarget) -> bool,
    ) -> Result<Vec<ExprId>, AnalyzerExpressionError> {
        let mut values = Vec::new();
        values.extend(normal);
        for &owner in &completion.escaping {
            let statement = module.resolve_stmt(owner).map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
            if let HirStmtEvaluationPlan::Value {
                kind: HirStmtValuePlanKind::Return | HirStmtValuePlanKind::Break,
                expression: Some(value),
                ..
            } = statement.kind().evaluation_plan()
                && receives(self.completion_transfer_target(owner)?)
            {
                values.push(value);
            }
        }
        Ok(values)
    }

    /// Declaration-result typing keeps a rejected Call's issued diagnostic.
    /// Its possible resumption constrains the tail but grants no execution
    /// evidence; checked expression queries still require an available result.
    pub(in crate::final_analysis::analyzer) fn function_statements_result_context<'a>(
        &self,
        context: &'a AnalyzerExpressionContext<'a>,
        module: &HirModule,
        statements: &[StmtId],
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        self.block_statements_completion_in(
            module,
            statements,
            CompletionQuery {
                purpose: CompletionQueryPurpose::DeclarationResultTyping(context),
                callable: None,
                current_expression: None,
            },
        )
    }
    pub(super) fn expression_body_completion(
        &self,
        module: &HirModule,
        body: ExprId,
        callable: ExprId,
        body_fact: &PreparedExpressionFact,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        self.expression_body_completion_in(
            module,
            body,
            CompletionQuery {
                purpose: CompletionQueryPurpose::CheckedResults,
                callable: Some(callable),
                current_expression: Some((body, body_fact)),
            },
        )
    }

    /// Borrows the same exact live mapper/callee inventory as final publication.
    /// A raw owning callee edge may be a static namespace/type spelling that
    /// the selected application intentionally does not publish as a value.
    fn completion_call_disposition(
        &self,
        owner: ExprId,
        query: CompletionQuery<'_>,
    ) -> Result<HirSelectedCallExpressionDisposition, AnalyzerExpressionError> {
        let site = crate::callable::CheckedCallSite::HirCall(owner);
        let fact = self.completion_expression_fact(owner, query)?;
        let checked_site = fact.checked_call_site(owner);
        let graph = self
            .facts
            .prepared_calls()
            .map_err(AnalyzerExpressionError::fact)?;
        if let Some(disposition) = graph.project_site_payload(
            site,
            |prefix| {
                prefix
                    .selected_expression_inventory()
                    .map(HirSelectedCallExpressionDisposition::Callable)
            },
            |unselected| Ok(unselected.source_expression_disposition()),
        ) {
            if checked_site != Some(site) {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::CallSeal(
                        crate::final_analysis::FinalCallSealFailure::new(
                            crate::final_analysis::FinalCallSealLocation::Site(site),
                            crate::callable::CallConstraintInvariant::PreparedCallSiteMismatch,
                        ),
                    ),
                ));
            }
            return disposition.map_err(|failure| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::CallSeal(
                    crate::final_analysis::FinalCallSealFailure::new(
                        crate::final_analysis::FinalCallSealLocation::Site(site),
                        failure,
                    ),
                ))
            });
        }
        // Only an exact checked structural resolution grants ordinary Call
        // traversal. Missing or stale callable state remains fatal.
        if checked_site.is_none() {
            return Ok(fact.structural_call_disposition());
        }
        Err(AnalyzerExpressionError::fatal(
            FinalSemanticAnalysisError::CallSeal(crate::final_analysis::FinalCallSealFailure::new(
                crate::final_analysis::FinalCallSealLocation::Site(site),
                crate::callable::CallConstraintInvariant::MissingOrStalePreparedNode,
            )),
        ))
    }

    fn completion_expression_fact<'a>(
        &'a self,
        owner: ExprId,
        query: CompletionQuery<'a>,
    ) -> Result<&'a PreparedExpressionFact, AnalyzerExpressionError> {
        query
            .current_expression
            .filter(|(current, _)| *current == owner)
            .map(|(_, fact)| fact)
            .or_else(|| self.facts.expressions().get(&owner))
            .ok_or_else(|| {
                AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                )
            })
    }

    /// Reads the same selected owning edges as final semantic publication.
    /// Alternative candidates and static qualifiers are omitted by HIR's
    /// exact checked projection, never by absent child facts or Unit defaults.
    fn completion_expression_edges(
        &self,
        module: &HirModule,
        owner: ExprId,
        kind: &HirExprKind,
        query: CompletionQuery<'_>,
    ) -> Result<Box<[HirExpressionEvaluationEdge]>, AnalyzerExpressionError> {
        let fact = self.completion_expression_fact(owner, query)?;
        let call = if matches!(kind, HirExprKind::Call(_)) {
            Some(self.completion_call_disposition(owner, query)?)
        } else {
            None
        };
        let edges = self
            .topology
            .selected_expression_child_edges(
                module,
                owner,
                fact.selected_postfix_candidate(),
                call,
                fact.select_target_disposition(),
            )
            .map_err(|error| {
                AnalyzerExpressionError::fatal(match error {
                    HirSelectedExpressionInventoryError::TopologyMismatch
                    | HirSelectedExpressionInventoryError::UnknownModule { .. }
                    | HirSelectedExpressionInventoryError::UnresolvedExpression { .. } => {
                        FinalSemanticAnalysisError::InvalidOwner
                    }
                    HirSelectedExpressionInventoryError::RecoveredOwner { .. } => {
                        FinalSemanticAnalysisError::RecoveredOwner
                    }
                    HirSelectedExpressionInventoryError::MissingSelectedCallEdges {
                        expression,
                    } => FinalSemanticAnalysisError::CallSeal(
                        crate::final_analysis::FinalCallSealFailure::new(
                            crate::final_analysis::FinalCallSealLocation::Site(
                                crate::callable::CheckedCallSite::HirCall(expression),
                            ),
                            crate::callable::CallConstraintInvariant::MissingOrStalePreparedNode,
                        ),
                    ),
                    HirSelectedExpressionInventoryError::InvalidSelectedCallCallee {
                        expression,
                        ..
                    } => FinalSemanticAnalysisError::CallSeal(
                        crate::final_analysis::FinalCallSealFailure::new(
                            crate::final_analysis::FinalCallSealLocation::Site(
                                crate::callable::CheckedCallSite::HirCall(expression),
                            ),
                            crate::callable::CallConstraintInvariant::PreparedCallSiteMismatch,
                        ),
                    ),
                    HirSelectedExpressionInventoryError::InvalidSelectedCallArguments {
                        expression,
                    } => FinalSemanticAnalysisError::CallSeal(
                        crate::final_analysis::FinalCallSealFailure::new(
                            crate::final_analysis::FinalCallSealLocation::Site(
                                crate::callable::CheckedCallSite::HirCall(expression),
                            ),
                            crate::callable::CallConstraintInvariant::MalformedMapperSeal,
                        ),
                    ),
                    _ => FinalSemanticAnalysisError::WrongPayloadFamily,
                })
            })?;
        Ok(edges)
    }

    fn completion_transfer_target(
        &self,
        owner: StmtId,
    ) -> Result<&HirControlTransferTarget, AnalyzerExpressionError> {
        self.topology
            .control_transfer_row(owner)
            .map_err(|_| AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner))?
            .target()
            .map_err(|error| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::ControlTransfer(*error))
            })
    }
    fn receive_completion_transfers(
        &self,
        module: &HirModule,
        completion: &mut BodyCompletion,
        receives: impl Fn(&HirControlTransferTarget) -> bool,
    ) -> Result<bool, AnalyzerExpressionError> {
        let mut resumes = false;
        let mut received = Vec::new();
        for statement in &completion.escaping {
            let kind = module
                .resolve_stmt(*statement)
                .map_err(|_| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
                })?
                .kind()
                .evaluation_plan();
            // Goto has its own Flow target owner; no expression/loop boundary
            // consumes it and there is no HIR Return/Output/Loop row to invent.
            if matches!(
                kind,
                HirStmtEvaluationPlan::Value {
                    kind: HirStmtValuePlanKind::Goto,
                    ..
                }
            ) {
                continue;
            }
            if receives(self.completion_transfer_target(*statement)?) {
                received.push(*statement);
                if matches!(
                    kind,
                    HirStmtEvaluationPlan::Value {
                        kind: HirStmtValuePlanKind::Break,
                        ..
                    }
                ) {
                    completion.witness = Some(NormalExit::Break(*statement));
                }
                resumes |= !matches!(kind, HirStmtEvaluationPlan::Continue { .. });
            }
        }
        for statement in received {
            completion.escaping.remove(&statement);
        }
        Ok(resumes)
    }
    fn receive_loop_completion(
        &self,
        module: &HirModule,
        completion: &mut BodyCompletion,
        family: HirLoopTargetFamily,
        body: HirSemanticBodyOwner,
    ) -> Result<(), AnalyzerExpressionError> {
        if self.receive_completion_transfers(module, completion, |target| matches!(target, HirControlTransferTarget::Loop { family: target_family, body_owner, .. } if *target_family == family && *body_owner == body))? {
            completion.normal = completion.normal.join(NormalContinuation::Unit);
        }
        Ok(())
    }
    fn block_statements_completion_in(
        &self,
        module: &HirModule,
        statements: &[StmtId],
        query: CompletionQuery<'_>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        let mut result = BodyCompletion::unit();
        // Dead statements remain checked and constrain Return values, while a
        // preceding Never continuation cannot be revived by their completion.
        for statement in statements {
            result.sequence(self.statement_body_completion(module, *statement, query)?);
        }
        Ok(result)
    }
    fn contextual_body_completion(
        &self,
        module: &HirModule,
        body: &HirContextualStmtBody,
        query: CompletionQuery<'_>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        let mut result = BodyCompletion::unit();
        for edge in body.try_child_edges().map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::RecoveredOwner)
        })? {
            result.sequence(match edge.child() {
                HirBodyChild::Statement(statement) => {
                    self.statement_body_completion(module, statement, query)?
                }
                HirBodyChild::Expression(expression) => {
                    self.expression_body_completion_in(module, expression, query)?
                }
            });
        }
        Ok(result)
    }
    fn else_body_completion(
        &self,
        module: &HirModule,
        conditional: ExprId,
        branch: Option<&HirConditionalElseBranch>,
        query: CompletionQuery<'_>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        match branch {
            Some(HirConditionalElseBranch::Body(body)) => {
                self.contextual_body_completion(module, body, query)
            }
            Some(HirConditionalElseBranch::ElseIf(statement)) => {
                self.statement_body_completion(module, *statement, query)
            }
            None => Ok(BodyCompletion {
                witness: Some(NormalExit::UnmatchedCondition(conditional)),
                ..BodyCompletion::unit()
            }),
        }
    }
    fn block_body_completion(
        &self,
        module: &HirModule,
        statements: &[StmtId],
        tail: ExprId,
        query: CompletionQuery<'_>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        let mut result = self.block_statements_completion_in(module, statements, query)?;
        result.sequence(self.expression_body_completion_in(module, tail, query)?);
        Ok(result)
    }
    fn expression_body_completion_in(
        &self,
        module: &HirModule,
        owner: ExprId,
        query: CompletionQuery<'_>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        self.control
            .check()
            .map_err(AnalyzerExpressionError::fatal)?;
        let expression = module.resolve_expr(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        if matches!(
            expression.kind(),
            HirExprKind::Closure(_) | HirExprKind::Thread(_)
        ) || (Some(owner) != query.callable
            && self
                .facts
                .expressions()
                .get(&owner)
                .is_some_and(PreparedExpressionFact::creates_implicit_callable))
            || matches!(expression.kind(), HirExprKind::ComputationBlock(block) if matches!(block.kind(), HirComputationBlockKind::Seq | HirComputationBlockKind::Stream))
        {
            // Creating a callable, generator or child does not run its body.
            return Ok(BodyCompletion::unit());
        }
        let mut result = match expression.kind() {
            HirExprKind::Block(block) => {
                self.block_body_completion(module, block.statements(), block.tail(), query)?
            }
            HirExprKind::NamedBlock(block) => {
                self.block_body_completion(module, block.statements(), block.tail(), query)?
            }
            HirExprKind::ComputationBlock(block) => {
                let mut body =
                    self.block_body_completion(module, block.statements(), block.tail(), query)?;
                body.receive_carrier(owner);
                body
            }
            HirExprKind::Try(tried) => {
                let mut operand =
                    self.expression_body_completion_in(module, tried.operand(), query)?;
                if operand.continues()
                    && let Some((target, carrier)) = self
                        .completion_expression_fact(owner, query)?
                        .try_propagation()
                {
                    let sources = operand
                        .try_residuals
                        .entry(target.into_owned())
                        .or_default();
                    if carrier.residual().is_some() {
                        sources.insert(tried.operand());
                    }
                }
                operand
            }
            HirExprKind::Binary(binary) if binary.operator().short_circuit().is_some() => {
                let mut left = self.expression_body_completion_in(module, binary.left(), query)?;
                let mut after_left = BodyCompletion::unit();
                after_left.branch(self.expression_body_completion_in(
                    module,
                    binary.right(),
                    query,
                )?);
                left.sequence(after_left);
                left
            }
            HirExprKind::If(branch) => {
                let mut condition =
                    self.expression_body_completion_in(module, branch.condition(), query)?;
                let mut branches =
                    self.expression_body_completion_in(module, branch.then_branch(), query)?;
                branches.branch(self.expression_body_completion_in(
                    module,
                    branch.else_branch(),
                    query,
                )?);
                condition.sequence(branches);
                condition
            }
            HirExprKind::IfLet(branch) => {
                let mut scrutinee =
                    self.expression_body_completion_in(module, branch.scrutinee(), query)?;
                let mut branches = branch
                    .guard()
                    .map(|guard| self.expression_body_completion_in(module, guard, query))
                    .transpose()?
                    .unwrap_or_else(BodyCompletion::unit);
                branches.sequence(self.expression_body_completion_in(
                    module,
                    branch.then_branch(),
                    query,
                )?);
                branches.branch(self.expression_body_completion_in(
                    module,
                    branch.else_branch(),
                    query,
                )?);
                scrutinee.sequence(branches);
                scrutinee
            }
            HirExprKind::Match(matched) => {
                let mut scrutinee =
                    self.expression_body_completion_in(module, matched.scrutinee(), query)?;
                let mut branches = BodyCompletion::never();
                for arm in matched.arms() {
                    let mut branch = arm
                        .guard()
                        .map(|guard| self.expression_body_completion_in(module, guard, query))
                        .transpose()?
                        .unwrap_or_else(BodyCompletion::unit);
                    branch.sequence(self.expression_body_completion_in(
                        module,
                        arm.value(),
                        query,
                    )?);
                    branches.branch(branch);
                }
                scrutinee.sequence(branches);
                scrutinee
            }
            HirExprKind::Loop(block) => {
                let mut result =
                    self.block_body_completion(module, block.statements(), block.tail(), query)?;
                self.receive_loop_completion(
                    module,
                    &mut result,
                    HirLoopTargetFamily::LoopExpression,
                    HirSemanticBodyOwner::direct_expression(owner),
                )?;
                result
            }
            _ => {
                let mut result = BodyCompletion::unit();
                let mut operand_prefix = NormalContinuation::Unit;
                // HIR selects the owning operands that execute in source order.
                // Semantic reference edges stay outside this continuation.
                for edge in
                    self.completion_expression_edges(module, owner, expression.kind(), query)?
                {
                    if let HirExpressionEvaluationEdge::Expression {
                        ownership: HirExpressionChildOwnership::Owning,
                        child,
                        role,
                    } = edge
                    {
                        if let HirExpressionChildRole::Argument { ordinal } = role
                            && matches!(expression.kind(), HirExprKind::Call(_))
                        {
                            let sources = self
                                .facts
                                .prepared_calls()
                                .map_err(AnalyzerExpressionError::fact)?
                                .project_site_payload(
                                    crate::callable::CheckedCallSite::HirCall(owner),
                                    |prefix| {
                                        prefix.expanded_argument_expression_sources(ordinal, child)
                                    },
                                    |_| None,
                                )
                                .flatten();
                            if let Some(sources) = sources {
                                for source in sources {
                                    result.operand_evidence(
                                        self.expression_body_completion_in(module, source, query)?,
                                        &mut operand_prefix,
                                    );
                                }
                                continue;
                            }
                        }
                        let child = self.expression_body_completion_in(module, child, query)?;
                        if matches!(expression.kind(), HirExprKind::Choice(_)) {
                            // Candidate edges can belong to independent Choice arms.
                            result.evidence(child);
                        } else {
                            result.operand_evidence(child, &mut operand_prefix);
                        }
                    }
                }

                result.normal = operand_prefix;
                for edge in expression
                    .kind()
                    .expression_owned_child_edges()
                    .map_err(|_| {
                        AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::AccountingOverflow,
                        )
                    })?
                {
                    let child = match edge.child() {
                        HirExpressionOwnedChild::Statement(statement) => {
                            Some(self.statement_body_completion(module, statement, query)?)
                        }
                        HirExpressionOwnedChild::Body(edge) => Some(match edge.child() {
                            HirBodyChild::Statement(statement) => {
                                self.statement_body_completion(module, statement, query)?
                            }
                            HirBodyChild::Expression(expression) => {
                                self.expression_body_completion_in(module, expression, query)?
                            }
                        }),
                        HirExpressionOwnedChild::Pattern(_) => None,
                    };
                    if let Some(child) = child {
                        if matches!(
                            edge.role(),
                            HirExpressionOwnedBodyRole::DialogueLinePlanStatement { .. }
                        ) {
                            // A line plan runs its admitted source-order body.
                            // Only the exact Output receiver can resume a
                            // reached Out; Return/Goto still escape this body.
                            result.sequence(child);
                        } else {
                            result.evidence(child);
                        }
                    }
                }
                result
            }
        };
        if matches!(expression.kind(), HirExprKind::AttachedContentApplication(_))
            && self.receive_completion_transfers(module, &mut result, |target| matches!(target, HirControlTransferTarget::Output { application } if *application == owner))?
        {
            result.normal = result.normal.join(NormalContinuation::Unit);
        }
        let normal = if let Some(normal) = self
            .completion_expression_fact(owner, query)?
            .normal_continuation()
        {
            normal
        } else {
            let retained_diagnostic = match query.purpose {
                CompletionQueryPurpose::CheckedResults => false,
                CompletionQueryPurpose::DeclarationResultTyping(context) => self
                    .has_unselected_call_diagnostic(context, owner)
                    .map_err(AnalyzerExpressionError::fact)?,
            };
            if !retained_diagnostic {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner },
                ));
            }
            NormalContinuation::Unit
        };
        result.normal = result.normal.then(normal);
        Ok(result)
    }
    fn statement_body_completion(
        &self,
        module: &HirModule,
        owner: StmtId,
        query: CompletionQuery<'_>,
    ) -> Result<BodyCompletion, AnalyzerExpressionError> {
        self.control
            .check()
            .map_err(AnalyzerExpressionError::fatal)?;
        let statement = module.resolve_stmt(owner).map_err(|_| {
            AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
        })?;
        let result = match statement.kind().evaluation_plan() {
            HirStmtEvaluationPlan::Value {
                kind, expression, ..
            } => {
                if kind == HirStmtValuePlanKind::Defer {
                    return Ok(BodyCompletion::unit());
                }
                let mut result = match expression {
                    Some(expression) => {
                        self.expression_body_completion_in(module, expression, query)?
                    }
                    None if kind == HirStmtValuePlanKind::Return => {
                        return Err(AnalyzerExpressionError::fatal(
                            FinalSemanticAnalysisError::WrongPayloadFamily,
                        ));
                    }
                    None => BodyCompletion::unit(),
                };
                if kind == HirStmtValuePlanKind::Return
                    && let Some(callable) = query.callable
                {
                    let target = self.completion_transfer_target(owner)?;
                    let receives = match target {
                        HirControlTransferTarget::Return {
                            context:
                                HirReturnContext::FunctionSite(site) | HirReturnContext::Thread(site),
                        } => *site == callable,
                        HirControlTransferTarget::Return {
                            context: HirReturnContext::Item(_),
                        } => {
                            // An implicit callable retains the typed lexical
                            // Item return context until its sema boundary is
                            // selected. Nested callable bodies were excluded
                            // above; no source parent/name resolver is used.
                            !matches!(
                                module
                                    .resolve_expr(callable)
                                    .map_err(|_| AnalyzerExpressionError::fatal(
                                        FinalSemanticAnalysisError::InvalidOwner
                                    ))?
                                    .kind(),
                                HirExprKind::Closure(_)
                            )
                        }
                        _ => false,
                    };
                    if receives {
                        result.returns.insert(owner);
                    }
                }
                if matches!(
                    kind,
                    HirStmtValuePlanKind::Return
                        | HirStmtValuePlanKind::Out
                        | HirStmtValuePlanKind::Goto
                        | HirStmtValuePlanKind::Break
                ) {
                    if kind != HirStmtValuePlanKind::Goto {
                        self.completion_transfer_target(owner)?;
                    }
                    if result.continues() {
                        result.escaping.insert(owner);
                    }
                    result.normal = NormalContinuation::Never;
                }
                result
            }
            HirStmtEvaluationPlan::Binding { input, .. } => {
                self.expression_body_completion_in(module, input, query)?
            }
            HirStmtEvaluationPlan::OrderedPair {
                kind: arcweft_lang_hir::stmt::HirStmtOrderedPairPlanKind::LifetimeSet,
                second,
                ..
            } => self.expression_body_completion_in(module, second, query)?,
            HirStmtEvaluationPlan::OrderedPair { first, second, .. } => {
                let mut result = self.expression_body_completion_in(module, first, query)?;
                result.sequence(self.expression_body_completion_in(module, second, query)?);
                result
            }
            HirStmtEvaluationPlan::Scope { body, .. }
            | HirStmtEvaluationPlan::SourceLocale { body, .. } => {
                self.contextual_body_completion(module, body, query)?
            }
            HirStmtEvaluationPlan::UnsafeLifetime { body, .. } => {
                self.block_statements_completion_in(module, body.statements(), query)?
            }
            HirStmtEvaluationPlan::If {
                condition,
                then_body,
                else_branch,
            } => {
                let mut result = self.expression_body_completion_in(module, condition, query)?;
                let mut branches = self.contextual_body_completion(module, then_body, query)?;
                branches.branch(self.else_body_completion(
                    module,
                    condition,
                    else_branch,
                    query,
                )?);
                result.sequence(branches);
                result
            }
            HirStmtEvaluationPlan::IfLet {
                scrutinee,
                guard,
                then_body,
                else_branch,
                ..
            } => {
                let mut result = self.expression_body_completion_in(module, scrutinee, query)?;
                let mut branches = guard
                    .map(|guard| self.expression_body_completion_in(module, guard, query))
                    .transpose()?
                    .unwrap_or_else(BodyCompletion::unit);
                branches.sequence(self.contextual_body_completion(module, then_body, query)?);
                branches.branch(self.else_body_completion(
                    module,
                    scrutinee,
                    else_branch,
                    query,
                )?);
                result.sequence(branches);
                result
            }
            HirStmtEvaluationPlan::Match { scrutinee, arms } => {
                let mut result = self.expression_body_completion_in(module, scrutinee, query)?;
                // Join identity is Never: an empty exhaustive/uninhabited Match
                // cannot produce a normal continuation. Coverage owns whether
                // the source domain admits that empty arm inventory.
                let mut branches = BodyCompletion::never();
                for arm in arms {
                    let mut branch = arm
                        .guard()
                        .map(|guard| self.expression_body_completion_in(module, guard, query))
                        .transpose()?
                        .unwrap_or_else(BodyCompletion::unit);
                    branch.sequence(match arm.body() {
                        HirStmtMatchArmBody::Expression(expression) => {
                            self.expression_body_completion_in(module, *expression, query)?
                        }
                        HirStmtMatchArmBody::Body(body) => {
                            self.contextual_body_completion(module, body, query)?
                        }
                    });
                    branches.branch(branch);
                }
                result.sequence(branches);
                result
            }
            HirStmtEvaluationPlan::LetElse {
                initializer,
                else_body,
                ..
            } => {
                let mut result = self.expression_body_completion_in(module, initializer, query)?;
                // The existing local-use seal enforces the failed branch Never
                // rule; its invalid continuation is not an acceptance here.
                result.evidence(self.block_statements_completion_in(module, else_body, query)?);
                result
            }
            HirStmtEvaluationPlan::While { condition, body } => {
                let mut result = self.expression_body_completion_in(module, condition, query)?;
                // A loop can run zero times; body Return operands still constrain
                // its callable. Actual loop-exit availability remains CFG-owned.
                let mut child = self.contextual_body_completion(module, body, query)?;
                self.receive_loop_completion(
                    module,
                    &mut child,
                    HirLoopTargetFamily::WhileStatement,
                    HirSemanticBodyOwner::statement_body(owner, HirStatementBodyRole::While),
                )?;
                if result.continues() {
                    result.evidence(child);
                } else {
                    result.returns.extend(child.returns);
                }
                result
            }
            HirStmtEvaluationPlan::WhileLet {
                scrutinee,
                guard,
                body,
                ..
            } => {
                let mut result = self.expression_body_completion_in(module, scrutinee, query)?;
                let mut child = guard
                    .map(|guard| self.expression_body_completion_in(module, guard, query))
                    .transpose()?
                    .unwrap_or_else(BodyCompletion::unit);
                child.sequence(self.contextual_body_completion(module, body, query)?);
                self.receive_loop_completion(
                    module,
                    &mut child,
                    HirLoopTargetFamily::WhileLetStatement,
                    HirSemanticBodyOwner::statement_body(owner, HirStatementBodyRole::WhileLet),
                )?;
                if result.continues() {
                    result.evidence(child);
                } else {
                    result.returns.extend(child.returns);
                }
                result
            }
            HirStmtEvaluationPlan::For {
                source,
                iterator,
                next_value,
                body,
                key,
                ..
            } => {
                let mut result = self.expression_body_completion_in(module, source, query)?;
                result.sequence(self.expression_body_completion_in(module, iterator, query)?);
                let mut child = self.expression_body_completion_in(module, next_value, query)?;
                if let Some(key) = key {
                    child.sequence(self.expression_body_completion_in(module, key, query)?);
                }
                child.sequence(self.contextual_body_completion(module, body, query)?);
                self.receive_loop_completion(
                    module,
                    &mut child,
                    HirLoopTargetFamily::ForStatement,
                    HirSemanticBodyOwner::statement_body(owner, HirStatementBodyRole::For),
                )?;
                if result.continues() {
                    result.evidence(child);
                } else {
                    result.returns.extend(child.returns);
                }
                result
            }
            HirStmtEvaluationPlan::Select { plan, .. } => match plan {
                HirStmtSelectEvaluationPlan::Operand { expression } => {
                    self.expression_body_completion_in(module, expression, query)?
                }
                HirStmtSelectEvaluationPlan::Branches { branches } => {
                    let mut result = if branches.is_empty() {
                        BodyCompletion::unit()
                    } else {
                        BodyCompletion::never()
                    };
                    for branch in branches.entries() {
                        result.branch(self.contextual_body_completion(
                            module,
                            branch.body(),
                            query,
                        )?);
                    }
                    result
                }
            },
            HirStmtEvaluationPlan::Continue { .. } => {
                self.completion_transfer_target(owner)?;
                let mut result = BodyCompletion::never();
                result.escaping.insert(owner);
                result
            }
            HirStmtEvaluationPlan::Assertion { conditions, .. } => {
                let mut result = BodyCompletion::unit();
                for expression in conditions {
                    result.sequence(self.expression_body_completion_in(
                        module,
                        *expression,
                        query,
                    )?);
                }
                result
            }
            HirStmtEvaluationPlan::EventBody { .. }
            | HirStmtEvaluationPlan::CancelRule { .. }
            | HirStmtEvaluationPlan::Include { .. } => BodyCompletion::unit(),
            HirStmtEvaluationPlan::Recovered => {
                return Err(AnalyzerExpressionError::fatal(
                    FinalSemanticAnalysisError::RecoveredOwner,
                ));
            }
        };
        Ok(result)
    }
}
