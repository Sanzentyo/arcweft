//! One ordered guard namespace for statement and declaration checks.

use super::{
    Arc, AssertionConditionIndex, AssertionPresentation, ExprId, FinalFlowLowerer,
    HirAssertionMode, HirExprSourceRole, HirSourceQuery, HirStmtSourceRole,
    RuntimeAssertionAdmission, RuntimeAssertionMode, RuntimeAssertionOwner,
    RuntimeAssertionProfile, RuntimeAssertionSite, RuntimeAssertionSource,
    RuntimeEvaluatedEffectSeed, RuntimeExpressionOverrides, RuntimeFlowOpSeed,
    RuntimePlanLowerError, SourceSpan, StmtId,
};
use arcweft_core::effect::RuntimeAssertionGuardId;

pub(super) struct AssertionCondition {
    pub source: RuntimeAssertionSource,
    pub ordinal: u32,
    pub index: AssertionConditionIndex,
    pub mode: RuntimeAssertionMode,
    pub condition: ExprId,
    pub statement_span: SourceSpan,
    pub span: SourceSpan,
    pub message: String,
}

impl FinalFlowLowerer<'_> {
    pub(super) fn next_assertion_ordinal(&mut self) -> Result<u32, RuntimePlanLowerError> {
        let ordinal = self.assertion_ordinal;
        self.assertion_ordinal = self.assertion_ordinal.checked_add(1).ok_or_else(|| {
            RuntimePlanLowerError::new(format!(
                "runtime assertion ordinal overflow in declaration {}",
                self.assertion_owner.label()
            ))
        })?;

        Ok(ordinal)
    }

    pub(super) fn lower_assertion(
        &mut self,
        statement: StmtId,
        hir_mode: HirAssertionMode,
        conditions: &[ExprId],
    ) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
        let ordinal = self.next_assertion_ordinal()?;
        let source_mode = hir_mode.resolved().ok_or_else(|| {
            RuntimePlanLowerError::new(format!(
                "recovered assertion mode for statement {statement:?} cannot enter runtime lowering"
            ))
        })?;
        let admission = self.assertion(statement).ok_or_else(|| {
            RuntimePlanLowerError::new(format!(
                "checked assertion admission is missing for statement {statement:?}"
            ))
        })?;

        let runtime_mode = match admission {
            RuntimeAssertionAdmission::Discharged => {
                if source_mode != arcweft_lang_syntax::assertion::AssertionMode::Prove {
                    return Err(RuntimePlanLowerError::new(format!(
                        "runtime assertion {statement:?} is discharged despite source mode {source_mode:?}"
                    )));
                }
                return Ok(Vec::new());
            }
            RuntimeAssertionAdmission::OmittedDebug => {
                if source_mode != arcweft_lang_syntax::assertion::AssertionMode::Debug {
                    return Err(RuntimePlanLowerError::new(format!(
                        "runtime assertion {statement:?} is omitted despite source mode {source_mode:?}"
                    )));
                }
                return Ok(Vec::new());
            }
            RuntimeAssertionAdmission::Runtime(mode) => mode,
        };
        let source_runtime_mode = RuntimeAssertionMode::try_from_assertion_mode(source_mode)
            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        if source_runtime_mode != runtime_mode {
            return Err(RuntimePlanLowerError::new(format!(
                "checked runtime assertion mode {runtime_mode:?} does not match source mode {source_mode:?} for {statement:?}"
            )));
        }
        if !(1..=64).contains(&conditions.len()) {
            return Err(RuntimePlanLowerError::new(format!(
                "runtime assertion {statement:?} has invalid condition count {}",
                conditions.len()
            )));
        }

        let statement_span = self.source_span(
            &HirSourceQuery::Stmt {
                owner: statement,
                role: HirStmtSourceRole::Whole,
            },
            "assertion statement",
        )?;
        let mut ops = Vec::with_capacity(conditions.len());
        for (index, condition) in conditions.iter().copied().enumerate() {
            let condition_index = AssertionConditionIndex::try_new(index, conditions.len())
                .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
            let condition_span = self.source_span(
                &HirSourceQuery::Expr {
                    owner: condition,
                    role: HirExprSourceRole::Whole,
                },
                "assertion condition",
            )?;
            let condition = AssertionCondition {
                source: RuntimeAssertionSource::Statement(statement),
                ordinal,
                index: condition_index,
                mode: runtime_mode,
                condition,
                statement_span: statement_span.clone(),
                span: condition_span,
                message: format!("assert.{} condition {index} failed", runtime_mode.as_str()),
            };
            ops.push(self.checked_assertion(condition, RuntimeExpressionOverrides::new())?);
        }
        Ok(ops)
    }

    pub(super) fn checked_assertion(
        &mut self,
        site: AssertionCondition,
        overrides: RuntimeExpressionOverrides,
    ) -> Result<RuntimeFlowOpSeed, RuntimePlanLowerError> {
        let AssertionCondition {
            source,
            ordinal,
            index,
            mode,
            condition,
            statement_span,
            span: condition_span,
            message,
        } = site;
        let profile = source.profile(mode);
        let range = condition_span.range();
        let condition_label = self
            .module
            .provenance()
            .document()
            .text()
            .get(range.start()..range.end())
            .ok_or_else(|| {
                RuntimePlanLowerError::new(format!(
                    "assertion condition {condition:?} source span is outside its accepted document"
                ))
            })?;
        let guard = self.assertion_guard(ordinal, index, profile)?;
        let expr = self
            .expr_lowerer()
            .with_overrides(overrides)
            .lower(condition)
            .map_err(RuntimePlanLowerError::new)?;
        self.assertion_sites.push(RuntimeAssertionSite::new(
            guard,
            source,
            index,
            mode,
            condition_span,
            AssertionPresentation::new(statement_span, Arc::from(condition_label)),
        ));
        Ok(RuntimeFlowOpSeed::EvaluatedEffect(
            RuntimeEvaluatedEffectSeed::Assert {
                guard,
                condition: expr,
                message,
                profile,
            },
        ))
    }

    fn assertion_guard(
        &self,
        ordinal: u32,
        condition_index: AssertionConditionIndex,
        profile: RuntimeAssertionProfile,
    ) -> Result<RuntimeAssertionGuardId, RuntimePlanLowerError> {
        Ok(match &self.assertion_owner {
            RuntimeAssertionOwner::Const(definition) => {
                crate::assertion_lower::derive_runtime_const_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    *definition,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::Program(program) => {
                crate::assertion_lower::derive_runtime_program_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    *program,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::ImplicitCallable(identity) => {
                crate::assertion_lower::derive_runtime_implicit_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    *identity,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::Callable(declaration) => {
                crate::assertion_lower::derive_runtime_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    declaration,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::Method(method) => {
                crate::assertion_lower::derive_runtime_method_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    method,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::Closure(closure) => {
                crate::assertion_lower::derive_runtime_closure_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    closure,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::DialogueEffect(program) => {
                crate::assertion_lower::derive_runtime_dialogue_effect_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    *program,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::Flow(flow) => {
                crate::assertion_lower::derive_runtime_flow_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    flow,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::Line(line) => {
                crate::assertion_lower::derive_runtime_line_assertion_guard(
                    self.package,
                    self.module.key().path(),
                    line,
                    ordinal,
                    condition_index,
                    profile,
                )
            }
            RuntimeAssertionOwner::Defer(statement) => {
                return Err(RuntimePlanLowerError::new(format!(
                    "defer {statement:?} assertion has no stable executable guard owner"
                )));
            }
        })
    }
}
