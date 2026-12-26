//! Atomic closure of contextual body results and selected execution roles.

use super::expression_error::{
    AnalyzerExpressionContext, AnalyzerExpressionError, AnalyzerExpressionRejection,
};
use super::items::function_body_roles;
use super::state::{
    CandidateFactOperationFailure, CandidateFactTransactionAction, CandidateSemanticProjection,
};
use super::{
    Analyzer, ExprId, FinalSemanticAnalysisError, HirFunctionBody, HirModule, HirStmtKind, ItemId,
    TypeId, TypeKind,
};
use crate::types::PreparedEffects;

/// The two existing function-body typing rules. A generator must declare a
/// Stream and contain a selected own-scope yield; a returned value must not.
#[derive(Clone, Copy)]
enum FunctionBodyInterpretation {
    ReturnValue,
    Generator,
}

impl FunctionBodyInterpretation {
    fn expected(self, result: &TypeKind) -> &TypeKind {
        match self {
            Self::ReturnValue => result,
            Self::Generator => &TypeKind::Unit,
        }
    }

    const fn accepts_yields(self, yields: u32) -> bool {
        match self {
            Self::ReturnValue => yields == 0,
            Self::Generator => yields != 0,
        }
    }
}

impl super::super::error::ExpressionTypeMismatch {
    /// Label only the expression whose expected type comes from this result.
    /// A nested mismatch can have a different contract even at the same span.
    pub(super) fn attach_result_declaration(
        &mut self,
        module: &HirModule,
        result: ExprId,
        declared: Option<TypeId>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        if self.expression == result
            && let Some(owner) = declared
        {
            self.declaration = Some(super::statements::source_span(
                module,
                super::HirSourceQuery::Type {
                    owner,
                    role: super::HirTypeSourceRole::Whole,
                },
            )?);
        }
        Ok(())
    }
}

impl Analyzer<'_, '_, '_> {
    #[allow(
        clippy::result_large_err,
        reason = "body closure preserves the shared typed semantic error and its complete ownership evidence"
    )]
    pub(super) fn validate_function_body_interpretation(
        &mut self,
        module: &HirModule,
        owner: ItemId,
        body: &HirFunctionBody,
        declared: Option<TypeId>,
        result: TypeKind,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let context = self.published_expression_context();
        let HirFunctionBody::Block { tail, .. } = body else {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        };
        if !matches!(result, TypeKind::Stream { .. }) {
            let yields = self
                .check_function_body_type(&context, module, body, declared, &result)
                .map_err(|error| error.into_public(*tail))?;
            return (yields == 0)
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::InvalidFunctionExecution { owner });
        }
        let interpretations = [
            FunctionBodyInterpretation::ReturnValue,
            FunctionBodyInterpretation::Generator,
        ];
        let outcome = self
            .run_candidate_fact_transaction(
                context.work(),
                |this, _, transaction| -> Result<_, CandidateFactOperationFailure> {
                    let mut selected = None;
                    let mut rejection = None;
                    for interpretation in interpretations {
                        match this.probe_function_body(
                            &context,
                            module,
                            body,
                            &result,
                            interpretation,
                        ) {
                            Ok(Some(projection)) => {
                                if selected.replace(projection).is_some() {
                                    return Err(AnalyzerExpressionError::fatal(
                                        FinalSemanticAnalysisError::AmbiguousFunctionExecution {
                                            owner,
                                        },
                                    )
                                    .into());
                                }
                            }
                            Ok(None) => {}
                            Err(error @ AnalyzerExpressionError::Rejected(_)) => {
                                rejection = Some(error);
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    let projection = selected.ok_or_else(|| {
                        rejection.unwrap_or_else(|| {
                            AnalyzerExpressionError::fatal(
                                FinalSemanticAnalysisError::InvalidFunctionExecution { owner },
                            )
                        })
                    })?;
                    this.facts
                        .apply_candidate_projection(&transaction, projection, &mut context.work())
                        .map_err(|failure| {
                            CandidateFactOperationFailure::Projection(Box::new(failure))
                        })?;
                    Ok(CandidateFactTransactionAction::Commit(()))
                },
            )
            .map_err(|error| error.into_public(*tail))?;
        outcome
            .into_committed()
            .map_err(|error| AnalyzerExpressionError::fact(error).into_public(*tail))
    }

    fn probe_function_body(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        body: &HirFunctionBody,
        result: &TypeKind,
        interpretation: FunctionBodyInterpretation,
    ) -> Result<Option<CandidateSemanticProjection>, AnalyzerExpressionError> {
        let outcome = self.run_candidate_fact_transaction(
            context.work(),
            |this, authority, _| -> Result<_, AnalyzerExpressionError> {
                let context = context.child_candidate(authority);
                let yields = this.check_function_body_type(
                    &context,
                    module,
                    body,
                    // A candidate has no selected return contract yet.
                    None,
                    interpretation.expected(result),
                )?;
                Ok(CandidateFactTransactionAction::Extract(
                    interpretation.accepts_yields(yields),
                ))
            },
        )?;
        let (accepted, projection) = outcome
            .into_extracted()
            .map_err(AnalyzerExpressionError::fact)?;
        Ok(accepted.then_some(projection))
    }

    pub(super) fn check_function_body_type(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        module: &HirModule,
        body: &HirFunctionBody,
        declared: Option<TypeId>,
        expected: &TypeKind,
    ) -> Result<u32, AnalyzerExpressionError> {
        let HirFunctionBody::Block {
            statements, tail, ..
        } = body
        else {
            return Err(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::RecoveredOwner,
            ));
        };
        let expected = self
            .retain_source_value_type(context, *tail, expected)
            .map_err(AnalyzerExpressionError::fatal)?;
        let annotate = |owner, mut error| {
            if let AnalyzerExpressionError::Rejected(AnalyzerExpressionRejection::TypeMismatch(
                mismatch,
            )) = &mut error
                && let Err(failure) = mismatch.attach_result_declaration(module, owner, declared)
            {
                return AnalyzerExpressionError::fatal(failure);
            }
            error
        };
        for owner in statements {
            let statement = module.resolve_stmt(*owner).map_err(|_| {
                AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::InvalidOwner)
            })?;
            if let HirStmtKind::Return { value } = statement.kind() {
                self.check_function_result_expression(context, *value, Some(&expected))
                    .map_err(|error| annotate(*value, error))?;
            }
        }
        self.evaluate_block_statement_uses(context, module, statements)?;
        let completion = self.function_statements_result_context(context, module, statements)?;
        self.check_function_result_expression(
            context,
            *tail,
            completion.continues().then_some(&expected),
        )
        .map_err(|error| annotate(*tail, error))?;
        function_body_roles(module, body, self.facts.expressions())
            .map(|roles| roles.yields)
            .map_err(AnalyzerExpressionError::fatal)
    }

    fn check_function_result_expression(
        &mut self,
        context: &AnalyzerExpressionContext<'_>,
        owner: ExprId,
        expected: Option<&TypeKind<PreparedEffects>>,
    ) -> Result<(), AnalyzerExpressionError> {
        let value = match self.evaluate_expression(context, owner, expected) {
            Ok(value) => value,
            Err(error) => {
                if matches!(
                    error,
                    AnalyzerExpressionError::Rejected(
                        AnalyzerExpressionRejection::Unavailable { owner: rejected }
                    ) if rejected == owner
                ) && self
                    .has_unselected_call_diagnostic(context, owner)
                    .map_err(AnalyzerExpressionError::fact)?
                {
                    return Ok(());
                }
                return Err(error);
            }
        };
        if value.value_type().is_none()
            && self
                .has_unselected_call_diagnostic(context, owner)
                .map_err(AnalyzerExpressionError::fact)?
        {
            return Ok(());
        }
        let actual = value
            .value_type()
            .ok_or_else(|| AnalyzerExpressionError::rejected(owner))?;
        if let Some(expected) = expected {
            self.require_source_type(context, owner, expected, actual)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::final_analysis::{CheckedFunctionExecution, CheckedItemRole};

    #[test]
    fn body_result_and_execution_role_close_with_tail_choices_and_existing_calls() {
        for (source, generators) in [
            ("fn value() -> i64 { [1i64, 2i64][0] }", 0),
            (
                "fn sink() {}\nfn pass(stream: Stream<i64, String>) -> Stream<i64, String> { sink(); stream }",
                0,
            ),
            (
                "fn generate() -> Stream<i64, String> { yield 1i64; [()][0] }",
                1,
            ),
            (
                "fn identity<T>(value: T) -> T { value }\nfn pass(stream: Stream<i64, String>) -> Stream<i64, String> { identity(stream) }",
                0,
            ),
        ] {
            let fixture = crate::final_analysis::tests::fixture(source, None);
            let report = crate::final_analysis::tests::analyze(&fixture)
                .unwrap_or_else(|error| panic!("{source}: {error:?}"));
            let actual = report
                .items()
                .filter(|(_, item)| {
                    matches!(
                        item.role(),
                        CheckedItemRole::Function {
                            execution: CheckedFunctionExecution::StreamFactory {
                                own_scope_yields: 1,
                                ..
                            },
                            ..
                        }
                    )
                })
                .count();
            assert_eq!(actual, generators);
        }
    }

    #[test]
    fn body_result_rejects_index_copy_of_affine_stream() {
        let fixture = crate::final_analysis::tests::fixture(
            "fn pass(stream: Stream<i64, String>) -> Stream<i64, String> { [stream][0] }",
            None,
        );
        assert!(matches!(
            crate::final_analysis::tests::analyze(&fixture),
            Err(crate::final_analysis::FinalSemanticAnalysisError::LocalUse(
                crate::final_analysis::CheckedLocalUseError::IndexRequiresCopy { .. }
            ))
        ));
    }
}
