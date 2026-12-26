//! Prepared expressions and their correlation with the affine call graph.

use super::{
    BTreeMap, CandidateFactTransactionViolation, ExprId, PreparedCallGraph, PreparedCallGraphDelta,
    PreparedExpressionFact, SemanticFactState,
};

pub(super) type ExpressionUpdates = BTreeMap<ExprId, Option<PreparedExpressionFact>>;

/// One expression can name at most one call, always under its own owner.
/// Normal writes check that site against the live graph. Projection writes
/// check it against the live graph and the corresponding original delta.
/// Rollback restores both sides of the same checkpoint.
#[derive(Default)]
pub(super) struct ExpressionFacts {
    rows: BTreeMap<ExprId, PreparedExpressionFact>,
    calls: usize,
}

impl ExpressionFacts {
    pub(super) const fn rows(&self) -> &BTreeMap<ExprId, PreparedExpressionFact> {
        &self.rows
    }

    /// All writes, including extraction, rollback and late sealing, update
    /// cardinality here. No second index of expression identities is needed.
    pub(super) fn replace(
        &mut self,
        owner: ExprId,
        value: Option<PreparedExpressionFact>,
    ) -> Option<PreparedExpressionFact> {
        let previous = if let Some(value) = value {
            self.calls += usize::from(value.checked_call_site(owner).is_some());
            self.rows.insert(owner, value)
        } else {
            self.rows.remove(&owner)
        };
        if previous
            .as_ref()
            .is_some_and(|fact| fact.checked_call_site(owner).is_some())
        {
            self.calls -= 1;
        }
        previous
    }

    /// The transaction owner has already rejected overlapping expression writes.
    /// Unchanged expressions are a subset of the live graph. Match each changed
    /// owner to exactly one old or new site, then require full coverage of both.
    /// The consuming seal separately walks the complete graph in both directions.
    pub(super) fn check_projection<'a, P: 'a, U: 'a>(
        &self,
        graph: &PreparedCallGraph<P, U>,
        changes: impl IntoIterator<Item = (&'a PreparedCallGraphDelta<P, U>, &'a ExpressionUpdates)>,
    ) -> Result<(), CandidateFactTransactionViolation> {
        let mut live = self.calls;
        for (delta, updates) in changes {
            let added = delta.site_states().map_err(|error| {
                CandidateFactTransactionViolation::PreparedCallGraph(error.into())
            })?;
            let mut matched = 0;
            for (&owner, update) in updates {
                if self
                    .rows
                    .get(&owner)
                    .is_some_and(|fact| fact.checked_call_site(owner).is_some())
                {
                    live -= 1;
                }
                let Some(site) = update
                    .as_ref()
                    .and_then(|fact| fact.checked_call_site(owner))
                else {
                    continue;
                };
                if site.expression() != owner {
                    return Err(SemanticFactState::call_graph_mismatch());
                }
                match (graph.site_state(site), added.contains_key(&site)) {
                    (Some(_), false) => live += 1,
                    (None, true) => matched += 1,
                    _ => return Err(SemanticFactState::call_graph_mismatch()),
                }
            }
            if matched != added.len() {
                return Err(SemanticFactState::call_graph_mismatch());
            }
        }
        if live != graph.sites().len() {
            return Err(SemanticFactState::call_graph_mismatch());
        }
        Ok(())
    }
}
