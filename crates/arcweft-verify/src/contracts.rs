//! Per-clause verification and reporting, using the same admission as execution.
use std::cell::OnceCell;

use super::{
    HirModule, ItemId, PendingReason, ProjectVerifier, ProofDischarge, ProofObligation,
    ProofObligationKind, Severity, VerificationDiagnostic, VerificationInputError,
    assertion_smt::{ContractCalls, ProofSource},
};
use arcweft_lang_hir::source_index::HirCallableSourceOwner;
use arcweft_lang_sema::final_analysis::{
    CheckedCallableContracts, ContractDisposition, ContractPhase,
};
use arcweft_source::SourceCoordinate;

pub use arcweft_lang_hir::item::ContractSite;

impl ProjectVerifier<'_, '_> {
    pub(super) fn collect_contracts(
        &mut self,
        module: &HirModule,
        owner: ItemId,
        contracts: &CheckedCallableContracts,
        calls: &OnceCell<ContractCalls>,
    ) -> Result<(), VerificationInputError> {
        let symbol = self
            .symbols
            .callable_at_source(module.snapshot_id(), owner, HirCallableSourceOwner::Item)
            .ok_or(VerificationInputError::ItemRoleMismatch { owner })?;
        let label = symbol.declaration().qualified_name();
        let source = ProofSource {
            module,
            project: self.project.project_view(),
            symbols: self.symbols,
            semantics: self.semantics,
            owner,
        };
        if let Some(first) = contracts.clauses.iter().find(|clause| {
            clause.site.phase == ContractPhase::Requires
                && matches!(
                    clause.disposition,
                    ContractDisposition::Runtime(_) | ContractDisposition::ProofRequired
                )
        }) && source.contradictory_requirements(contracts)
        {
            self.warn_contradictory_premises(&label, SourceCoordinate::from_span(&first.source));
        }
        for clause in &contracts.clauses {
            let site = clause.site;
            let phase = clause.site.phase.as_str();
            let id = format!("contract.{label}.{phase}.{}", clause.site.ordinal);
            let (discharge, smt, status) = match clause.disposition {
                ContractDisposition::Runtime(_) => {
                    (ProofDischarge::RuntimeCheck, None, "checked at runtime")
                }
                ContractDisposition::OmittedDebug => (
                    ProofDischarge::DebugOmitted,
                    None,
                    "omitted by the build profile",
                ),
                ContractDisposition::Documentation => {
                    (ProofDischarge::Documentation, None, "documentation only")
                }
                ContractDisposition::ProofRequired => {
                    match source.contract_problem(&id, contracts, clause, calls) {
                        Some(problem) if problem.proves_contradiction() => {
                            (ProofDischarge::Automatic, Some(problem), "proved")
                        }
                        Some(problem) => (
                            ProofDischarge::Missing,
                            Some(problem),
                            "compile-time proof required",
                        ),
                        None => (
                            ProofDischarge::Unsupported,
                            None,
                            "mandatory proof outside the supported fragment or work budget",
                        ),
                    }
                }
            };
            let obligation = ProofObligation {
                id,
                kind: ProofObligationKind::FunctionContract,
                contract: Some(site),
                message: format!(
                    "{label} {phase} condition {} ({status})",
                    clause.site.ordinal
                ),
                subject: Some(label.clone()),
                source: Some(SourceCoordinate::from_span(&clause.source)),
                insertion_target: None,
                discharge,
                smt,
                proof_artifact: None,
                statement: None,
            };
            self.report
                .push_obligation(obligation, PendingReason::UnresolvedProof(None));
        }
        Ok(())
    }

    pub(super) fn warn_contradictory_premises(&mut self, subject: &str, source: SourceCoordinate) {
        self.report.diagnostics.push(VerificationDiagnostic {
            id: "verify.contract.contradictory_requirements".to_owned(),
            severity: Severity::Warning,
            message: format!("no input satisfies all requirements of {subject}"),
            source: Some(source),
            obligation: None,
            pending_owner: None,
            related_ids: vec![subject.to_owned()],
            actions: Vec::new(),
        });
    }
}
