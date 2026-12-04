//! Structural proofs over accepted Arcweft definitions.

use std::collections::BTreeMap;

use arcweft_lang_hir::{
    identity::ItemId, item::HirItemKind, project::HirAnalysisProjectView,
    symbol::ProjectSymbolTable,
};
use arcweft_lang_sema::final_analysis::FinalSemanticAnalysis;

use crate::smt::SMT_PROOF_WORK_LIMIT;

mod derive;
mod evaluate;
mod project;
mod rewrite;
mod term;
mod termination;

#[derive(Clone, Copy)]
pub(super) enum Method {
    Reduction,
    Induction,
}

pub(super) fn prove_project(
    source: HirAnalysisProjectView<'_>,
    symbols: &ProjectSymbolTable,
    semantics: &FinalSemanticAnalysis,
) -> BTreeMap<ItemId, Method> {
    let mut proved = BTreeMap::new();
    let mut remaining = 4 * SMT_PROOF_WORK_LIMIT;
    let mut candidates = source
        .items()
        .filter_map(|item| match item.item().kind() {
            HirItemKind::Proof(proof) if project::Project::is_candidate(semantics, proof) => {
                Some((item.id(), proof))
            }
            _ => None,
        })
        .take(remaining)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return proved;
    }
    let mut project = project::Project::new(source, symbols, semantics);
    let mut arena = term::Arena::default();
    let mut rules = BTreeMap::new();
    // Progress is monotone. Only results of completed derivations can be used
    // by another declaration, independent of authored declaration order.
    loop {
        let mut progress = false;
        candidates.retain(|&(owner, proof)| {
            let budget = remaining.min(SMT_PROOF_WORK_LIMIT);
            let mut work = term::Work(budget);
            if work.spend(1).is_err() {
                return false;
            }
            let mut method = None;
            let checkpoint = arena.checkpoint();
            if let Some(theorem) = project.theorem(proof, &mut work) {
                let rules = rules.entry(owner.module()).or_insert_with(Vec::new);
                method = derive::discharge(&theorem, &project, &mut arena, &mut work, rules)
                    .ok()
                    .flatten();
            }
            remaining -= budget - work.0;
            if let Some(method) = method {
                proved.insert(owner, method);
                progress = true;
                false
            } else {
                arena.discard_since(&checkpoint);
                true
            }
        });
        if !progress || remaining == 0 || candidates.is_empty() {
            return proved;
        }
    }
}
