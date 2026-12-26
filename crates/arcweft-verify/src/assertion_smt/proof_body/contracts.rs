//! Exact checked declaration clauses and the selected argument lists that
//! can satisfy a proof-only precondition in a closed project.

use std::cell::OnceCell;

use arcweft_lang_hir::{
    expr::{HirCallCallee, HirExprKind},
    item::{HirFunctionBody, HirItemKind},
};
use arcweft_lang_sema::{
    callable::{
        CallAnalysisOutcome, CallableCandidateId, CheckedCallCalleeExecution,
        CheckedCallReceiverProjection, CheckedCallResult,
    },
    final_analysis::{
        CheckedCallableContracts, CheckedContractClause, CheckedExpressionResolution,
        CheckedValueResolution, ContractDisposition, ContractPhase,
    },
};

use super::{
    BTreeMap, BTreeSet, ExprId, FinalSemanticAnalysis, HirProjectView, ItemId, MAX_DEPTH,
    ProjectSymbolTable, ProofExpr, ProofSource, ScalarProjection, ScopeId, SmtProblem,
};

#[derive(Default)]
struct Uses {
    applications: Vec<ExprId>,
    escapes: bool,
}

#[derive(Default)]
pub(crate) struct ContractCalls(BTreeMap<ItemId, Uses>);

impl ContractCalls {
    fn collect(
        project: HirProjectView<'_>,
        symbols: &ProjectSymbolTable,
        semantics: &FinalSemanticAnalysis,
    ) -> Self {
        let mut uses = Self::default();
        let modules: BTreeMap<_, _> = project.modules().map(|(_, m)| (m.module_id(), m)).collect();
        let mut callees = BTreeSet::new();
        for (site, facts) in semantics.calls() {
            let CallAnalysisOutcome::Selected(call) = facts.outcome() else {
                continue;
            };
            let core = call.core();
            let CallableCandidateId::Project(key) = core.candidates().selected().id() else {
                continue;
            };
            let Some(symbol) = symbols.callable(key) else {
                continue;
            };
            let owner = symbol.source_item();
            let Some(contracts) = semantics.contracts().get(owner) else {
                continue;
            };
            if !contracts.clauses.iter().any(|c| {
                c.site.phase.on_entry() && c.disposition == ContractDisposition::ProofRequired
            }) {
                continue;
            }
            let row = uses.0.entry(owner).or_default();
            if !matches!(core.callee(), CheckedCallCalleeExecution::Direct)
                || !matches!(call.result(), CheckedCallResult::Value(_))
                || !matches!(
                    core.execution().receiver(),
                    CheckedCallReceiverProjection::None
                )
                || core.execution().attached_content().is_some()
            {
                row.escapes = true;
                continue;
            }
            row.applications.push(site);
            if let Some(module) = modules.get(&site.module())
                && let Ok(expr) = module.resolve_expr(site)
                && let HirExprKind::Call(call) = expr.kind()
                && let HirCallCallee::Value { value } = call.callee()
            {
                callees.insert(*value);
            }
        }
        for (site, expr) in semantics.expressions() {
            if let CheckedExpressionResolution::Value(CheckedValueResolution::ProjectCallable(
                callable,
            )) = expr.resolution()
                && let Some(row) = uses.0.get_mut(&callable.owner())
                && !callees.contains(&site)
            {
                row.escapes = true;
            }
        }
        uses
    }
}

impl ProofSource<'_> {
    fn scope(self) -> Option<ScopeId> {
        match self.module.resolve_item(self.owner).ok()?.kind() {
            HirItemKind::Function(f) => Some(f.callable_scope()),
            HirItemKind::Flow(f) => Some(f.callable_scope()),
            _ => None,
        }
    }

    pub(crate) fn contradictory_requirements(self, contracts: &CheckedCallableContracts) -> bool {
        let Some((projection, premises, safety)) = self.premises(contracts) else {
            return false;
        };
        projection.contradicts(&premises, &safety)
    }

    pub(crate) fn contract_problem(
        self,
        name: &str,
        contracts: &CheckedCallableContracts,
        clause: &CheckedContractClause,
        calls: &OnceCell<ContractCalls>,
    ) -> Option<SmtProblem> {
        match clause.site.phase {
            ContractPhase::Requires => self.precondition(name, clause.condition, calls),
            ContractPhase::Ensures => self.postcondition(name, contracts, clause.condition),
            // Proving an invariant requires both entry and preservation evidence.
            ContractPhase::Invariant => None,
        }
    }

    fn precondition(
        self,
        name: &str,
        condition: ExprId,
        calls: &OnceCell<ContractCalls>,
    ) -> Option<SmtProblem> {
        let mut universal = self.projection(self.scope()?)?;
        let claim = universal.expression(condition, MAX_DEPTH)?;
        let problem = universal.problem(name, Vec::new(), Vec::new(), claim)?;
        if problem.proves_contradiction() {
            return Some(problem);
        }
        let calls = calls
            .get_or_init(|| ContractCalls::collect(self.project, self.symbols, self.semantics));
        let Some(uses) = calls.0.get(&self.owner) else {
            return Some(problem);
        };
        // A value escape or an externally started Flow needs a universal proof.
        let HirItemKind::Function(function) = self.module.resolve_item(self.owner).ok()?.kind()
        else {
            return Some(problem);
        };
        let [group] = function.parameter_groups() else {
            return None;
        };
        if uses.escapes || uses.applications.is_empty() {
            return Some(problem);
        }
        let mut projection = self.projection(self.scope()?)?;
        let mut claims = Vec::new();
        for &site in &uses.applications {
            let CallAnalysisOutcome::Selected(call) = self.semantics.call(site)?.outcome() else {
                return None;
            };
            let (_, caller) = self
                .project
                .modules()
                .find(|(_, m)| m.module_id() == site.module())?;
            projection.module = caller;
            // Restrict site-specific discharge to closed argument expressions.
            // A caller local cannot be treated as a parameter of the callee.
            projection.proof.as_mut()?.parameters.clear();
            let arguments = projection.arguments(call.core().execution(), MAX_DEPTH)?;
            projection.module = self.module;
            let bound = projection.bind_arguments(group.parameters(), arguments, MAX_DEPTH)?;
            claims.push(projection.expression(condition, MAX_DEPTH)?);
            for local in bound {
                projection.bindings.remove(&local);
            }
        }
        projection.problem(name, Vec::new(), Vec::new(), ProofExpr::conjunction(claims))
    }

    fn postcondition(
        self,
        name: &str,
        contracts: &CheckedCallableContracts,
        condition: ExprId,
    ) -> Option<SmtProblem> {
        let (mut projection, premises, safety) = self.premises(contracts)?;
        let result = match self.module.resolve_item(self.owner).ok()?.kind() {
            HirItemKind::Function(f) => {
                let HirFunctionBody::Block {
                    statements, tail, ..
                } = f.body()
                else {
                    return None;
                };
                projection.returning_block(statements, *tail, MAX_DEPTH)?
            }
            HirItemKind::Flow(flow) => projection.returning_flow(flow.body(), MAX_DEPTH)?,
            _ => return None,
        };
        projection.bind(contracts.result?, result)?;
        let claim = projection.expression(condition, MAX_DEPTH)?;
        projection.problem(name, premises, safety, claim)
    }
}

impl<'a> ProofSource<'a> {
    fn premises(
        self,
        contracts: &CheckedCallableContracts,
    ) -> Option<(ScalarProjection<'a>, Vec<ProofExpr>, Vec<ProofExpr>)> {
        let mut projection = self.projection(self.scope()?)?;
        let mut premises = Vec::new();
        for clause in &contracts.clauses {
            if clause.site.phase == ContractPhase::Requires
                && matches!(
                    clause.disposition,
                    ContractDisposition::Runtime(_) | ContractDisposition::ProofRequired
                )
            {
                premises.push(projection.expression(clause.condition, MAX_DEPTH)?);
            }
        }
        let safety = std::mem::take(projection.requirements()?);
        Some((projection, premises, safety))
    }
}

impl ScalarProjection<'_> {
    fn problem(
        mut self,
        name: &str,
        premises: Vec<ProofExpr>,
        safety: Vec<ProofExpr>,
        claim: ProofExpr,
    ) -> Option<SmtProblem> {
        let obligations = std::mem::take(self.requirements()?);
        let conclusion = ProofExpr::conjunction(obligations.into_iter().chain([claim]));
        let checked = ProofExpr::implies(ProofExpr::conjunction(premises), conclusion);
        let claim = ProofExpr::conjunction(safety.into_iter().chain([checked]));
        let model = self.symbols.iter().map(|s| s.id.clone()).collect();
        let problem = SmtProblem::counterexample(name, self.symbols, self.domains, claim, model);
        problem.validate().ok()?;
        Some(problem)
    }

    pub(super) fn contradicts(&self, premises: &[ProofExpr], safety: &[ProofExpr]) -> bool {
        if premises.is_empty() {
            return false;
        }
        let proves = |claim| {
            SmtProblem::counterexample(
                "premises",
                self.symbols.clone(),
                self.domains.clone(),
                claim,
                Vec::new(),
            )
            .proves_contradiction()
        };
        (safety.is_empty() || proves(ProofExpr::conjunction(safety.iter().cloned())))
            && proves(ProofExpr::negated(ProofExpr::conjunction(
                premises.iter().cloned(),
            )))
    }
}
