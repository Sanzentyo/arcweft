//! Bounded evaluation of checked proof bodies and their selected calls.

use std::collections::BTreeSet;

use arcweft_lang_hir::{
    identity::{ItemId, PatternId, ScopeId, StmtId},
    item::{HirProof, HirProofBody},
    pattern::HirPatternKind,
    project::HirProjectView,
    stmt::{HirBindingStorage, HirStmtKind},
    symbol::ProjectSymbolTable,
};
use arcweft_lang_sema::final_analysis::{CheckedAssertionDisposition, CheckedStatementPayload};

use super::{
    BTreeMap, ExprId, FinalSemanticAnalysis, HirModule, LocalId, MAX_DEPTH, MAX_NODES,
    ProjectedBinding, ProofExpr, ScalarProjection, SmtProblem, proof_expression_footprint,
};

mod contracts;
pub(crate) use contracts::ContractCalls;
mod call;
mod returns;

pub(super) struct ProofContext<'a> {
    pub(super) parameters: BTreeSet<LocalId>,
    project: HirProjectView<'a>,
    symbols: &'a ProjectSymbolTable,
    active: BTreeSet<ItemId>,
    requirements: Vec<ProofExpr>,
    root_has_claim: bool,
}

pub(crate) struct ProofBodyQuery {
    pub problem: SmtProblem,
    pub entailed_by_premises: bool,
    pub contradictory_premises: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct ProofSource<'a> {
    pub module: &'a HirModule,
    pub project: HirProjectView<'a>,
    pub symbols: &'a ProjectSymbolTable,
    pub semantics: &'a FinalSemanticAnalysis,
    pub owner: ItemId,
}

impl<'a> ProofSource<'a> {
    fn projection(self, scope: ScopeId) -> Option<ScalarProjection<'a>> {
        let Self {
            module,
            project,
            symbols,
            semantics,
            owner,
        } = self;
        let parameters = module.resolve_scope(scope).ok()?.locals();
        if parameters.len() > MAX_NODES {
            return None;
        }
        Some(ScalarProjection {
            module,
            semantics,
            bindings: BTreeMap::new(),
            symbols: Vec::new(),
            proof: Some(ProofContext {
                project,
                symbols,
                parameters: parameters.iter().copied().collect(),
                active: BTreeSet::from([owner]),
                requirements: Vec::new(),
                root_has_claim: false,
            }),
            domains: Vec::new(),
            remaining: MAX_NODES,
        })
    }
}

pub(crate) fn proof_body_counterexample(
    name: &str,
    module: &HirModule,
    project: HirProjectView<'_>,
    symbols: &ProjectSymbolTable,
    semantics: &FinalSemanticAnalysis,
    owner: ItemId,
    proof: &HirProof,
) -> Option<ProofBodyQuery> {
    let source = ProofSource {
        module,
        project,
        symbols,
        semantics,
        owner,
    };
    let mut projection = source.projection(proof.callable_scope())?;
    let premises = projection.conditions(proof.requires(), MAX_DEPTH)?;
    let header_requirements = std::mem::take(projection.requirements()?);
    let contradictory_premises = projection.contradicts(&premises, &header_requirements);
    let result = projection.proof_body(proof, MAX_DEPTH)?;
    if proof.ensures().is_empty() && !projection.proof.as_ref()?.root_has_claim {
        return None;
    }
    let mut claims =
        projection.postconditions(proof.ensures_scope(), proof.ensures(), result, MAX_DEPTH)?;
    claims.append(projection.requirements()?);
    let entailed_by_premises = header_requirements
        .iter()
        .all(|claim| follows_from(claim, &[], &projection.domains))
        && claims
            .iter()
            .all(|claim| follows_from(claim, &premises, &projection.domains));
    let contract = ProofExpr::implies(
        ProofExpr::conjunction(premises),
        ProofExpr::conjunction(claims),
    );
    let claim = ProofExpr::conjunction(header_requirements.into_iter().chain([contract]));
    let model = projection
        .symbols
        .iter()
        .map(|symbol| symbol.id.clone())
        .collect();
    let problem =
        SmtProblem::counterexample(name, projection.symbols, projection.domains, claim, model);
    problem.validate().ok()?;
    Some(ProofBodyQuery {
        problem,
        entailed_by_premises,
        contradictory_premises,
    })
}

fn follows_from(claim: &ProofExpr, premises: &[ProofExpr], domains: &[ProofExpr]) -> bool {
    premises.contains(claim)
        || domains.contains(claim)
        || matches!(claim, ProofExpr::Bool(true))
        || matches!(claim, ProofExpr::Eq { lhs, rhs } if lhs == rhs)
}

impl ScalarProjection<'_> {
    fn conditions(&mut self, owners: &[ExprId], depth: usize) -> Option<Vec<ProofExpr>> {
        owners
            .iter()
            .map(|owner| self.expression(*owner, depth))
            .collect()
    }

    fn proof_body(&mut self, proof: &HirProof, depth: usize) -> Option<ProofExpr> {
        match proof.body() {
            HirProofBody::Expression { expression, .. } => self.expression(*expression, depth),
            HirProofBody::Block {
                statements, tail, ..
            } => self.block(statements, *tail, depth),
            HirProofBody::Error { .. } => None,
        }
    }

    fn postconditions(
        &mut self,
        scope: ScopeId,
        conditions: &[ExprId],
        result: ProofExpr,
        depth: usize,
    ) -> Option<Vec<ProofExpr>> {
        if conditions.is_empty() {
            return Some(Vec::new());
        }
        let owner = self.module.postcondition_result_local(scope).ok()??;
        self.bind(owner, result)?;
        let claims = self.conditions(conditions, depth);
        self.bindings.remove(&owner);
        claims
    }

    pub(super) fn block(
        &mut self,
        statements: &[StmtId],
        tail: ExprId,
        depth: usize,
    ) -> Option<ProofExpr> {
        let mut bound = Vec::new();
        for &statement in statements {
            self.remaining = self.remaining.checked_sub(1)?;
            let checked = self.semantics.statement(statement)?;
            if !checked.effects().is_empty() {
                return None;
            }
            match (
                self.module.resolve_stmt(statement).ok()?.kind(),
                checked.payload(),
            ) {
                (
                    HirStmtKind::Let {
                        storage: HirBindingStorage::Derived,
                        pattern,
                        initializer,
                        locals,
                        ..
                    },
                    CheckedStatementPayload::Structural,
                ) => {
                    let value = self.expression(*initializer, depth)?;
                    if let Some(local) = self.bind_pattern(*pattern, locals, value)? {
                        bound.push(local);
                    }
                }
                (HirStmtKind::ProofCall { call }, CheckedStatementPayload::Structural) => {
                    self.expression(*call, depth)?;
                }
                (
                    HirStmtKind::Assertion { conditions, .. },
                    CheckedStatementPayload::Assertion(CheckedAssertionDisposition::ProofBodyClaim),
                ) => {
                    let claims = self.conditions(conditions, depth)?;
                    let proof = self.proof.as_mut()?;
                    proof.root_has_claim |= proof.active.len() == 1 && !claims.is_empty();
                    proof.requirements.extend(claims);
                }
                _ => return None,
            }
        }
        let result = self.expression(tail, depth);
        for local in bound {
            self.bindings.remove(&local);
        }
        result
    }

    fn bind_pattern(
        &mut self,
        pattern: PatternId,
        locals: &[LocalId],
        value: ProofExpr,
    ) -> Option<Option<LocalId>> {
        match (self.module.resolve_pattern(pattern).ok()?.kind(), locals) {
            (HirPatternKind::Binding(_) | HirPatternKind::TypedBinding { .. }, [local]) => {
                self.bind(*local, value)?;
                Some(Some(*local))
            }
            (HirPatternKind::Discard, []) => Some(None),
            _ => None,
        }
    }

    fn bind(&mut self, owner: LocalId, value: ProofExpr) -> Option<()> {
        let std::collections::btree_map::Entry::Vacant(entry) = self.bindings.entry(owner) else {
            return None;
        };
        entry.insert(ProjectedBinding::new(value));
        Some(())
    }

    pub(super) fn requirements(&mut self) -> Option<&mut Vec<ProofExpr>> {
        Some(&mut self.proof.as_mut()?.requirements)
    }

    pub(super) fn copy_proof_expression(&mut self, expression: &ProofExpr) -> Option<ProofExpr> {
        self.remaining = self
            .remaining
            .checked_sub(proof_expression_footprint(expression).0)?;
        Some(expression.clone())
    }

    pub(super) fn guarded_expression(
        &mut self,
        guard: &ProofExpr,
        expression: ExprId,
        depth: usize,
        inverted: bool,
    ) -> Option<ProofExpr> {
        self.guarded(guard, inverted, |projection| {
            projection.expression(expression, depth)
        })
    }

    fn guarded(
        &mut self,
        guard: &ProofExpr,
        inverted: bool,
        evaluate: impl FnOnce(&mut Self) -> Option<ProofExpr>,
    ) -> Option<ProofExpr> {
        let start = self.requirements()?.len();
        let value = evaluate(self)?;
        if self.requirements()?.len() != start {
            let requirements = self.requirements()?.split_off(start);
            let guard = self.copy_proof_expression(guard)?;
            let guard = if inverted {
                ProofExpr::negated(guard)
            } else {
                guard
            };
            self.requirements()?.push(ProofExpr::implies(
                guard,
                ProofExpr::conjunction(requirements),
            ));
        }
        Some(value)
    }
}
