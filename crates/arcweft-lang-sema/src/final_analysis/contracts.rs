//! Contract admission belongs to the selected semantic generation. Runtime
//! translation and verification consume the same clauses and result owner.

use arcweft_lang_hir::item::HirFlowResultLocal;
use std::collections::BTreeMap;

use arcweft_lang_hir::{
    expr::{HirExprKind, HirUnaryOp},
    identity::{ExprId, HirSnapshotId, ItemId, LocalId},
    item::{HirContractMode, HirItemKind},
    project::HirAnalysisProjectView,
    source_index::{HirExprSourceRole, HirSourceQuery},
};
use arcweft_source::SourceSpan;

use super::{
    CheckedLocalReadMode, CheckedSuspensionRole, FinalSemanticAnalysis,
    FinalSemanticAnalysisControl, FinalSemanticAnalysisError as Error, TypeKind,
};
use crate::assertion::AssertionRuntimePolicy;

pub use arcweft_lang_hir::item::ContractPhase;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContractDisposition {
    Runtime(AssertionRuntimePolicy),
    ProofRequired,
    OmittedDebug,
    Documentation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntrySnapshot {
    pub owner: ExprId,
    pub operand: ExprId,
}

#[derive(Clone, Debug)]
pub struct CheckedContractClause {
    pub condition: ExprId,
    pub site: arcweft_lang_hir::item::ContractSite,
    pub disposition: ContractDisposition,
    pub source: SourceSpan,
    pub snapshots: Box<[EntrySnapshot]>,
}

#[derive(Clone, Debug)]
pub struct CheckedCallableContracts {
    pub snapshot: HirSnapshotId,
    pub result: Option<LocalId>,
    pub clauses: Box<[CheckedContractClause]>,
}

#[derive(Clone, Debug, Default)]
pub struct CheckedContractCatalog {
    items: BTreeMap<ItemId, CheckedCallableContracts>,
}

impl CheckedContractCatalog {
    pub fn get(&self, owner: ItemId) -> Option<&CheckedCallableContracts> {
        self.items.get(&owner)
    }

    pub(super) fn seal(
        project: HirAnalysisProjectView<'_>,
        analysis: &FinalSemanticAnalysis,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<Self, Error> {
        let mut items = BTreeMap::new();
        for topology in analysis.hir_topology().modules() {
            let module = project
                .module(topology.generation().canonical_path())
                .filter(|module| module.snapshot_id() == topology.snapshot())
                .ok_or(Error::InvalidOwner)?;
            for entry in topology.entries() {
                control.check()?;
                let Some(body) = entry.body() else { continue };
                if !body
                    .contract_roots()
                    .iter()
                    .any(|root| root.condition_site().is_some())
                {
                    continue;
                }
                let owner = body.source_item();
                let item = module
                    .resolve_item(owner)
                    .map_err(|_| Error::InvalidOwner)?;
                let result = match item.kind() {
                    HirItemKind::Function(function) => module
                        .postcondition_result_local(function.ensures_scope())
                        .map_err(|_| Error::InvalidOwner)?,
                    HirItemKind::Flow(flow) => flow.result_local().map(HirFlowResultLocal::local),
                    _ => continue,
                };
                let mut clauses = Vec::new();
                for root in body.contract_roots() {
                    let Some(site) = root.condition_site() else {
                        continue;
                    };
                    let disposition = match site.mode {
                        HirContractMode::Default | HirContractMode::CheckRuntime => {
                            ContractDisposition::Runtime(AssertionRuntimePolicy::AlwaysGuard)
                        }
                        HirContractMode::Prove => ContractDisposition::ProofRequired,
                        HirContractMode::DebugCheck
                            if control.assertion_build_profile().retains_debug_assertions() =>
                        {
                            ContractDisposition::Runtime(AssertionRuntimePolicy::DebugGuard)
                        }
                        HirContractMode::DebugCheck => ContractDisposition::OmittedDebug,
                        HirContractMode::DocumentOnly => ContractDisposition::Documentation,
                    };
                    let condition = root.child();
                    let source = module
                        .source_anchor(HirSourceQuery::Expr {
                            owner: condition,
                            role: HirExprSourceRole::Whole,
                        })
                        .map_err(|_| Error::InvalidOwner)?
                        .ok_or(Error::RecoveredOwner)?;
                    let invalid = |reason| Error::InvalidContract {
                        source_span: source.clone(),
                        reason,
                    };
                    let fact = analysis.expression(condition).ok_or(Error::InvalidOwner)?;
                    if fact.value_type() != Some(&TypeKind::Bool) {
                        return Err(invalid("a contract condition must have type bool"));
                    }
                    let region = analysis
                        .expression_execution_region(condition)
                        .ok_or(Error::InvalidOwner)?;
                    if !fact.effects().is_empty()
                        || region.suspension() != CheckedSuspensionRole::NonSuspending
                    {
                        return Err(invalid(
                            "a contract condition must be pure and cannot suspend",
                        ));
                    }
                    let mut snapshots = Vec::new();
                    for &expression in region.expressions() {
                        control.check()?;
                        if let Some(transfer) = analysis.checked_local_uses().read_at(expression)
                            && transfer.mode() == CheckedLocalReadMode::Move
                        {
                            return Err(invalid(
                                "checking a condition cannot consume an owned input or result",
                            ));
                        }
                        let expr = module
                            .resolve_expr(expression)
                            .map_err(|_| Error::InvalidOwner)?;
                        let HirExprKind::Unary(unary) = expr.kind() else {
                            continue;
                        };
                        if unary.operator() != HirUnaryOp::Old {
                            continue;
                        }
                        if site.phase != ContractPhase::Ensures {
                            return Err(invalid("old is available only in ensures"));
                        }
                        let operand = unary.operand();
                        let operands = analysis
                            .expression_execution_region(operand)
                            .ok_or(Error::InvalidOwner)?;
                        for &node in operands.expressions() {
                            control.check()?;
                            if result.is_some_and(|result| {
                                analysis
                                    .expression(node)
                                    .and_then(super::CheckedExpression::execution_local_use)
                                    == Some(result)
                            }) {
                                return Err(invalid(
                                    "result is unavailable at entry and cannot occur inside old",
                                ));
                            }
                            if matches!(module.resolve_expr(node).map_err(|_| Error::InvalidOwner)?.kind(), HirExprKind::Unary(nested) if nested.operator() == HirUnaryOp::Old)
                            {
                                return Err(invalid(
                                    "the operand of old cannot contain another snapshot",
                                ));
                            }
                        }
                        snapshots.push(EntrySnapshot {
                            owner: expression,
                            operand,
                        });
                    }
                    clauses.push(CheckedContractClause {
                        condition,
                        site,
                        disposition,
                        source,
                        snapshots: snapshots.into_boxed_slice(),
                    });
                }
                if items
                    .insert(
                        owner,
                        CheckedCallableContracts {
                            snapshot: module.snapshot_id(),
                            result,
                            clauses: clauses.into_boxed_slice(),
                        },
                    )
                    .is_some()
                {
                    return Err(Error::InvalidOwner);
                }
            }
        }
        Ok(Self { items })
    }
}
