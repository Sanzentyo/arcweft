//! Lower the checked entry, snapshot and normal-return phases once per callable.

use super::assertions::AssertionCondition;
use super::{
    AssertionConditionIndex, FinalFlowLowerer, HirItemKind, HirThreadBody, ItemId,
    RuntimeAssertionMode, RuntimeAssertionSource, RuntimeExprSeed, RuntimeExprSeedKind,
    RuntimeExpressionOverrides, RuntimeFlowOpSeed, RuntimeFlowTail, RuntimeFlowValueContinuation,
    RuntimeLocalReadMode, RuntimeLocalReadSeed, RuntimeLocalSeedId, RuntimeNormalizedType,
    RuntimePatternSeed, RuntimePatternSeedKind, RuntimePlanLowerError, RuntimeTypeShape,
    RuntimeValue, bind_seed, local_seed,
};
use crate::semantic_facts::RuntimeProjectFunctionBody;
use arcweft_lang_hir::item::HirItem;
use arcweft_lang_sema::{
    assertion::AssertionRuntimePolicy,
    final_analysis::{ContractDisposition, ContractPhase},
};

#[derive(Default)]
pub(super) struct Postconditions {
    result: Option<RuntimeLocalSeedId>,
    checks: Vec<RuntimeFlowOpSeed>,
}

impl Postconditions {
    fn check(&self, ops: &mut Vec<RuntimeFlowOpSeed>, value: RuntimeExprSeed) -> RuntimeExprSeed {
        // Bind before checking even when the condition never reads result.
        // Evaluation may trap or change state, and must happen exactly once.
        let value = if let Some(result) = &self.result {
            let ty = value.ty();
            ops.push(RuntimeFlowOpSeed::Let {
                pattern: RuntimePatternSeed::new(
                    ty,
                    RuntimePatternSeedKind::Bind {
                        local: result.clone(),
                        mutable: false,
                    },
                ),
                expr: value,
            });
            RuntimeExprSeed::new(
                ty,
                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                    result.clone(),
                    RuntimeLocalReadMode::Move,
                )),
            )
        } else {
            value
        };
        ops.extend_from_slice(&self.checks);
        value
    }
}

impl FinalFlowLowerer<'_> {
    pub(super) fn lower_project_body(
        &mut self,
        owner: ItemId,
        body: &RuntimeProjectFunctionBody,
        function: &RuntimeNormalizedType,
    ) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
        match body {
            RuntimeProjectFunctionBody::Flow { .. } => {
                let Ok(HirItemKind::Flow(item)) =
                    self.module.resolve_item(owner).map(HirItem::kind)
                else {
                    return Err(RuntimePlanLowerError::new(
                        "closed Flow body owner is absent",
                    ));
                };
                self.lower_flow_body(owner, item.body(), function)
            }
            RuntimeProjectFunctionBody::Function {
                statements, tail, ..
            } => {
                let mut ops = self.enter_contracts(owner)?;
                ops.extend(self.lower_statement_ids_with_tail(
                    statements,
                    RuntimeFlowTail::Value {
                        expression: *tail,
                        continuation: Box::new(RuntimeFlowValueContinuation::Return),
                        overrides: RuntimeExpressionOverrides::new(),
                    },
                )?);
                Ok(ops)
            }
        }
    }

    pub(super) fn lower_flow_body(
        &mut self,
        owner: ItemId,
        body: &HirThreadBody,
        function: &RuntimeNormalizedType,
    ) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
        let mut ops = self.enter_contracts(owner)?;
        ops.extend(self.lower_thread_items(body.items())?);
        // A Unit flow may also finish by reaching the end of its body.
        if !self.postconditions.checks.is_empty()
            && let RuntimeTypeShape::Function { result, .. } = function.shape()
            && matches!(result.shape(), RuntimeTypeShape::Unit)
        {
            let unit = RuntimeExprSeed::new(
                result.identity(),
                RuntimeExprSeedKind::Value(RuntimeValue::Unit),
            );
            let _ = self.postconditions.check(&mut ops, unit);
        }
        Ok(ops)
    }

    pub(super) fn return_ops(&self, value: RuntimeExprSeed) -> Vec<RuntimeFlowOpSeed> {
        let mut ops = Vec::new();
        let value = self.postconditions.check(&mut ops, value);
        ops.push(RuntimeFlowOpSeed::ReturnExpr(match &self.mutation_return {
            Some(publication) => publication.publish(value),
            None => value,
        }));
        ops
    }

    fn enter_contracts(
        &mut self,
        owner: ItemId,
    ) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
        let Some(contracts) = self.facts.contract(owner) else {
            return Ok(Vec::new());
        };
        if contracts.snapshot != self.module.snapshot_id() {
            return Err(RuntimePlanLowerError::new(
                "contract and body belong to different HIR snapshots",
            ));
        }
        let mut entry = Vec::new();
        let mut snapshots = Vec::new();
        for clause in &contracts.clauses {
            // Keep following guard identities stable when debug checks are elided.
            let ordinal = self.next_assertion_ordinal()?;
            let ContractDisposition::Runtime(policy) = clause.disposition else {
                continue;
            };
            let mode = match policy {
                AssertionRuntimePolicy::AlwaysGuard => RuntimeAssertionMode::Check,
                AssertionRuntimePolicy::DebugGuard => RuntimeAssertionMode::Debug,
            };
            if clause.site.phase == ContractPhase::Ensures && self.postconditions.result.is_none() {
                let local = contracts
                    .result
                    .and_then(|id| self.locals.get(&id))
                    .ok_or_else(|| {
                        RuntimePlanLowerError::new("postcondition has no checked result local")
                    })?;
                self.postconditions.result = Some(local.clone());
            }
            let mut overrides = RuntimeExpressionOverrides::new();
            for snapshot in &clause.snapshots {
                let local = self
                    .control
                    .expression_values
                    .get(&snapshot.owner)
                    .cloned()
                    .ok_or_else(|| {
                        RuntimePlanLowerError::new("entry snapshot has no checked local")
                    })?;
                let ty = self.expression_type(snapshot.owner)?;
                snapshots.push(RuntimeFlowOpSeed::Let {
                    pattern: bind_seed(ty, local.clone()),
                    expr: self
                        .expr_lowerer()
                        .lower(snapshot.operand)
                        .map_err(RuntimePlanLowerError::new)?,
                });
                overrides.insert(
                    snapshot.owner,
                    local_seed(ty, local, RuntimeLocalReadMode::Move),
                );
            }
            let condition = AssertionCondition {
                source: RuntimeAssertionSource::Contract {
                    owner,
                    condition: clause.condition,
                },
                ordinal,
                index: AssertionConditionIndex::try_new(0, 1)
                    .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?,
                mode,
                condition: clause.condition,
                statement_span: clause.source.clone(),
                span: clause.source.clone(),
                message: format!(
                    "{} {} condition {} failed",
                    clause.site.phase.as_str(),
                    mode.as_str(),
                    clause.site.ordinal
                ),
            };
            let check = self.checked_assertion(condition, overrides)?;
            if clause.site.phase.on_entry() {
                entry.push(check.clone());
            }
            if clause.site.phase.on_return() {
                self.postconditions.checks.push(check);
            }
        }
        entry.extend(snapshots);
        Ok(entry)
    }
}
