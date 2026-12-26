//! Source-identified, bounded inlining through the checked call application.

use arcweft_lang_hir::{
    identity::ScopeId,
    item::{HirFunctionBody, HirItemKind, HirParameter, HirProof},
    source_index::HirCallableSourceOwner,
    symbol::{CallableDeclarationKey, CallableDeclarationOwner},
};
use arcweft_lang_sema::callable::{
    CallAnalysisOutcome, CallableCandidateId, CheckedCallArgumentSlotSource,
    CheckedCallCalleeExecution, CheckedCallOperandDestination, CheckedCallReceiverProjection,
    CheckedCallResult,
};

use super::{BTreeMap, ExprId, ProofExpr, ScalarProjection};

enum CallBody<'a> {
    Proof(&'a HirProof),
    Function(&'a HirFunctionBody),
}

struct CallDefinition<'a> {
    parameters: &'a [HirParameter],
    requires: std::borrow::Cow<'a, [ExprId]>,
    ensures: std::borrow::Cow<'a, [ExprId]>,
    ensures_scope: ScopeId,
    body: CallBody<'a>,
}

impl ScalarProjection<'_> {
    pub(in crate::assertion_smt) fn call(
        &mut self,
        expression: ExprId,
        depth: usize,
    ) -> Option<ProofExpr> {
        let context = self.proof.as_ref()?;
        let CallAnalysisOutcome::Selected(application) = self.semantics.call(expression)?.outcome()
        else {
            return None;
        };
        let core = application.core();
        let execution = core.execution();
        let CallableCandidateId::Project(key @ CallableDeclarationKey::Existing(declaration)) =
            core.candidates().selected().id()
        else {
            return None;
        };
        if !matches!(application.result(), CheckedCallResult::Value(_))
            || !matches!(core.callee(), CheckedCallCalleeExecution::Direct)
            || !matches!(execution.receiver(), CheckedCallReceiverProjection::None)
            || execution.attached_content().is_some()
        {
            return None;
        }
        let symbol = context.symbols.callable(key)?;
        let item = symbol.source_item();
        let module = context
            .project
            .module(declaration.module())
            .filter(|module| module.snapshot_id() == symbol.source_snapshot())?
            .as_ref();
        if context.active.contains(&item) || symbol.source_owner() != HirCallableSourceOwner::Item {
            return None;
        }
        let definition = match (symbol.owner(), module.resolve_item(item).ok()?.kind()) {
            (CallableDeclarationOwner::Proof, HirItemKind::Proof(proof))
                if proof.generic_parameters().is_empty() =>
            {
                context
                    .symbols
                    .proof_artifact(context.project, declaration)
                    .ok()?;
                CallDefinition {
                    parameters: proof.parameters(),
                    requires: proof.requires().into(),
                    ensures: proof.ensures().into(),
                    ensures_scope: proof.ensures_scope(),
                    body: CallBody::Proof(proof),
                }
            }
            (CallableDeclarationOwner::Function, HirItemKind::Function(function))
                if core.effects().is_empty()
                    && function.generic_parameters().is_empty()
                    && function.attached_content().is_none() =>
            {
                let [group] = function.parameter_groups() else {
                    return None;
                };
                CallDefinition {
                    parameters: group.parameters(),
                    requires: function
                        .requires()
                        .iter()
                        .filter(|condition| {
                            condition.mode()
                                != arcweft_lang_hir::item::HirContractMode::DocumentOnly
                        })
                        .map(arcweft_lang_hir::item::HirContractCondition::expression)
                        .collect::<Vec<_>>()
                        .into(),
                    ensures: function
                        .ensures()
                        .iter()
                        .filter(|condition| {
                            condition.mode()
                                != arcweft_lang_hir::item::HirContractMode::DocumentOnly
                        })
                        .map(arcweft_lang_hir::item::HirContractCondition::expression)
                        .collect::<Vec<_>>()
                        .into(),
                    ensures_scope: function.ensures_scope(),
                    body: CallBody::Function(function.body()),
                }
            }
            _ => return None,
        };
        self.remaining = self.remaining.checked_sub(definition.parameters.len())?;
        let arguments = self.arguments(execution, depth)?;
        self.proof.as_mut()?.active.insert(item);
        let caller = std::mem::replace(&mut self.module, module);
        let result = self.call_body(definition, arguments, depth);
        self.module = caller;
        self.proof.as_mut()?.active.remove(&item);
        result
    }

    pub(super) fn arguments(
        &mut self,
        execution: &arcweft_lang_sema::callable::CheckedCallExecutionProjection,
        depth: usize,
    ) -> Option<BTreeMap<usize, ProofExpr>> {
        let mut arguments = BTreeMap::new();
        for argument in execution.arguments() {
            let [slot] = argument.slots() else {
                return None;
            };
            let CheckedCallOperandDestination::Parameter(coordinate) = slot.destination() else {
                return None;
            };
            let CheckedCallArgumentSlotSource::Expression(operand) = slot.source().raw() else {
                return None;
            };
            if coordinate.group().get() != 0 {
                return None;
            }
            let value = self.expression(operand, depth)?;
            if arguments
                .insert(coordinate.parameter().get(), value)
                .is_some()
            {
                return None;
            }
        }
        Some(arguments)
    }

    pub(super) fn bind_arguments(
        &mut self,
        parameters: &[HirParameter],
        mut arguments: BTreeMap<usize, ProofExpr>,
        depth: usize,
    ) -> Option<Vec<arcweft_lang_hir::identity::LocalId>> {
        let mut bound = Vec::new();
        for (ordinal, parameter) in parameters.iter().enumerate() {
            let value = match arguments.remove(&ordinal) {
                Some(value) => value,
                None => self.expression(parameter.default()?, depth)?,
            };
            if let Some(local) =
                self.bind_pattern(parameter.pattern(), parameter.locals(), value)?
            {
                bound.push(local);
            }
        }
        if !arguments.is_empty() {
            return None;
        }
        Some(bound)
    }

    fn call_body(
        &mut self,
        definition: CallDefinition<'_>,
        arguments: BTreeMap<usize, ProofExpr>,
        depth: usize,
    ) -> Option<ProofExpr> {
        let bound = self.bind_arguments(definition.parameters, arguments, depth)?;
        let premises = self.conditions(&definition.requires, depth)?;
        self.requirements()?.extend(premises);
        let result = match definition.body {
            CallBody::Proof(proof) => self.proof_body(proof, depth),
            CallBody::Function(HirFunctionBody::Block {
                statements, tail, ..
            }) => self.returning_block(statements, *tail, depth),
            CallBody::Function(HirFunctionBody::Error(_)) => None,
        }?;
        if !definition.ensures.is_empty() {
            let result_for_contract = self.copy_proof_expression(&result)?;
            let claims = self.postconditions(
                definition.ensures_scope,
                &definition.ensures,
                result_for_contract,
                depth,
            )?;
            self.requirements()?.extend(claims);
        }
        for local in bound {
            self.bindings.remove(&local);
        }
        Some(result)
    }
}
