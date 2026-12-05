//! Selected expression-owner inventory for one executable final-HIR project.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use thiserror::Error;

use crate::dialogue_application::{
    HirAttachedContentApplication, HirAttachedContentApplicationFamily,
    HirContentCallSemanticEvidence, HirPostfixBracket, HirPostfixBracketCandidates,
};
use crate::expr::{
    HirCallInvocation, HirExprKind, HirExpressionChildOwnership, HirExpressionChildRole,
    HirSelectedMember,
};
use crate::identity::{ExprId, HirModuleId, ItemId, SyntheticOwner, TypeId};
use crate::module::HirModule;
use crate::scope::HirScopeOwner;
use crate::symbol::CallableDeclarationKey;

use super::{
    HirAnalysisProjectView, HirDeclarationItemRootRole, HirExpressionEvaluationEdge,
    HirProjectEvaluationTopology, HirRuntimeSemanticReachability, HirSemanticPathOwnerId,
    HirSemanticPathStep,
};

pub(super) struct HirSelectedRuntimeExpressionOwners {
    pub(super) reached: BTreeSet<ExprId>,
    pub(super) typed: BTreeSet<ExprId>,
    pub(super) edges: BTreeMap<ExprId, Box<[HirExpressionEvaluationEdge]>>,
}

/// Topology-bound semantic expression graph after bounded alternatives have
/// been selected by the higher-layer checked facts.
///
/// HIR owns traversal, ordered edges, ownership filtering, and candidate
/// membership. Consumers may project the graph but cannot reconstruct its
/// edges from owner membership.
#[derive(Debug, Eq, PartialEq)]
pub struct HirSelectedExpressionGraph {
    topology: Arc<HirProjectEvaluationTopology>,
    owners: BTreeSet<SyntheticOwner>,
    edges: BTreeMap<ExprId, Box<[HirExpressionEvaluationEdge]>>,
    type_roots: BTreeSet<TypeId>,
}

/// Selects whether a semantic expression graph includes tooling-owned script
/// bodies as well as ordinary language expressions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HirSelectedExpressionRootPartition {
    /// Include every accepted project root, including Test and Bench bodies.
    CompleteProject,
    /// Include ordinary language roots. Script plans and structural record
    /// constraints are checked by their own semantic owners.
    Language,
}

/// A selected semantic graph restricted to one declaration body. Its typed
/// identity prevents a partial preparation graph from being published as a
/// complete project graph.
#[derive(Debug, Eq, PartialEq)]
pub struct HirSelectedDeclarationExpressionGraph {
    declaration: CallableDeclarationKey,
    graph: HirSelectedExpressionGraph,
}

impl HirSelectedDeclarationExpressionGraph {
    pub const fn declaration(&self) -> &CallableDeclarationKey {
        &self.declaration
    }

    pub fn expression_owners(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.graph.expression_owners()
    }

    pub fn contains_expression(&self, owner: ExprId) -> bool {
        self.graph.contains_expression(owner)
    }

    pub fn contains_statement(&self, owner: crate::identity::StmtId) -> bool {
        self.graph.contains_owner(SyntheticOwner::Stmt(owner))
    }

    pub fn contains_local(&self, owner: crate::identity::LocalId) -> bool {
        self.graph.contains_owner(SyntheticOwner::Local(owner))
    }

    pub fn expression_edges(&self, owner: ExprId) -> &[HirExpressionEvaluationEdge] {
        self.graph.expression_edges(owner)
    }
}

/// Exact semantic child inventory selected for one accepted Call. Raw HIR
/// edges remain the sole evaluation-ownership authority; metadata rows also
/// name the enclosing semantic owner that must be selected in the same graph.
/// `None` is the closed representation for a static namespace/type spelling,
/// not permission to rediscover a callee from syntax.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirSelectedCallExpressionInventory {
    arguments: Box<[HirSelectedCallArgument]>,
    callee: Option<ExprId>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirSelectedCallArgument {
    expression: ExprId,
    semantic_owner: Option<ExprId>,
}

impl HirSelectedCallArgument {
    pub const fn new(expression: ExprId) -> Self {
        Self {
            expression,
            semantic_owner: None,
        }
    }

    pub const fn with_semantic_owner(expression: ExprId, semantic_owner: ExprId) -> Self {
        Self {
            expression,
            semantic_owner: Some(semantic_owner),
        }
    }

    pub const fn expression(self) -> ExprId {
        self.expression
    }

    pub const fn semantic_owner(self) -> Option<ExprId> {
        self.semantic_owner
    }
}

/// Higher-layer disposition of a raw final-HIR Call expression. A structural
/// Call-shaped expression (for example a scoped effect operand) follows its
/// ordinary HIR edges and is not required to own a callable graph node.
/// Callable applications must provide their closed mapper/callee inventory.
/// Non-callable targets retain operands checked independently of a candidate;
/// this source inventory does not admit the application for runtime execution.
/// Unselected applications retain their validated source inventory without
/// selecting operands that the failed contextual application did not admit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirSelectedCallExpressionDisposition {
    Structural,
    LifetimeReceiver { receiver: ExprId },
    Callable(HirSelectedCallExpressionInventory),
    NonCallable(HirSelectedCallExpressionInventory),
    Unselected(HirSelectedCallExpressionInventory),
}

/// Accepted HIR Select whose target is a static declaration qualifier.
///
/// The checked selected expression remains an evaluated value; only the
/// qualifier subtree is omitted from the selected expression graph.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirSelectedSelectTargetDisposition {
    StaticQualifier,
}

impl HirSelectedCallExpressionInventory {
    pub fn new(arguments: Box<[ExprId]>, callee: Option<ExprId>) -> Self {
        Self::with_argument_semantics(
            arguments
                .into_vec()
                .into_iter()
                .map(HirSelectedCallArgument::new)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            callee,
        )
    }

    pub fn with_argument_semantics(
        arguments: Box<[HirSelectedCallArgument]>,
        callee: Option<ExprId>,
    ) -> Self {
        Self { arguments, callee }
    }

    pub fn arguments(&self) -> &[HirSelectedCallArgument] {
        &self.arguments
    }

    pub const fn callee(&self) -> Option<ExprId> {
        self.callee
    }
}

impl HirSelectedExpressionGraph {
    fn selects_owner_path(
        &self,
        owner: HirSemanticPathOwnerId,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        let location = self
            .topology
            .semantic_path(owner)
            .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
        Ok(location.is_none_or(|location| {
            location.path().hops().iter().all(|hop| {
                self.expression_edges(hop.parent()).iter().any(|edge| {
                    matches!(
                        edge,
                        HirExpressionEvaluationEdge::Expression { role, child, .. }
                            if role == hop.role() && *child == hop.child()
                    )
                })
            })
        }))
    }

    fn selects_scope_owner(
        &self,
        module: &HirModule,
        scope: crate::identity::ScopeId,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        let mut current = Some(scope);
        let mut visited = BTreeSet::new();
        while let Some(owner) = current {
            if !visited.insert(owner) {
                return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
            }
            let value = module
                .resolve_scope(owner)
                .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
            match *value.owner() {
                HirScopeOwner::Expr(expression) if !self.contains_expression(expression) => {
                    return Ok(false);
                }
                HirScopeOwner::Stmt(statement) if !self.selects_owner_path(statement.into())? => {
                    return Ok(false);
                }
                HirScopeOwner::Expr(_)
                | HirScopeOwner::Stmt(_)
                | HirScopeOwner::Item(_)
                | HirScopeOwner::Module(_) => {}
            }
            current = value.parent();
        }
        Ok(true)
    }

    /// Non-expression owners follow the same admitted expression edges and
    /// lexical scope owners as their expression. A source-only rejected Call
    /// cannot republish its callback patterns, locals, or annotation types.
    fn selects_owner(
        &self,
        module: &HirModule,
        owner: SyntheticOwner,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        if !self.selects_owner_region(owner) {
            return Ok(false);
        }
        let scope = match owner {
            SyntheticOwner::Expr(expression) => return Ok(self.contains_expression(expression)),
            SyntheticOwner::Item(_) => return Ok(true),
            SyntheticOwner::Stmt(statement) => {
                if !self.selects_owner_path(statement.into())? {
                    return Ok(false);
                }
                module
                    .resolve_stmt(statement)
                    .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?
                    .scope()
            }
            SyntheticOwner::Pattern(pattern) => {
                if !self.selects_owner_path(pattern.into())? {
                    return Ok(false);
                }
                module
                    .resolve_pattern(pattern)
                    .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?
                    .scope()
            }
            SyntheticOwner::Local(local) => {
                if !self.selects_owner_path(local.into())? {
                    return Ok(false);
                }
                module
                    .resolve_local(local)
                    .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?
                    .scope()
            }
            SyntheticOwner::Scope(scope) => scope,
            SyntheticOwner::Type(ty) => {
                let mut expression_owned = false;
                for (expression, value) in module.expressions() {
                    for root in value.kind().direct_type_roots() {
                        if type_subtree_contains(module, root.type_id(), ty)? {
                            expression_owned = true;
                            if self.contains_expression(expression) {
                                return Ok(true);
                            }
                        }
                    }
                }
                if expression_owned {
                    return Ok(false);
                }
                module
                    .resolve_type(ty)
                    .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?
                    .scope()
            }
            SyntheticOwner::Capture(capture) => {
                let capture = module
                    .resolve_capture(capture)
                    .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
                return Ok(self.contains_expression(capture.closure()));
            }
        };
        self.selects_scope_owner(module, scope)
    }

    /// Whether an arena owner belongs to the selected interpretations in this
    /// graph. Expression membership also observes the accepted call inventory.
    pub fn contains_owner(&self, owner: SyntheticOwner) -> bool {
        self.owners.contains(&owner)
    }

    /// Tests interpretation containment independently of expression disposition.
    /// A reference-only callee is still subject to its required syntax region.
    pub fn selects_owner_region(&self, owner: SyntheticOwner) -> bool {
        let Some(module) = self.topology.module(owner.module()) else {
            return false;
        };
        let provenance = module.candidate_provenance();
        let mut region = provenance.owner_region(owner);
        while let Some(current) = region {
            if !self
                .expression_edges(current.selector())
                .iter()
                .any(|edge| {
                    matches!(edge, HirExpressionEvaluationEdge::Expression { role, child, .. }
                    if role == &current.interpretation().edge_role() && *child == current.root())
                })
            {
                return false;
            }
            region = current
                .parent()
                .and_then(|parent| provenance.region(parent));
        }
        true
    }

    pub fn topology(&self) -> &Arc<HirProjectEvaluationTopology> {
        &self.topology
    }

    pub fn expression_owners(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.owners.iter().filter_map(|owner| match owner {
            SyntheticOwner::Expr(owner) => Some(*owner),
            _ => None,
        })
    }

    /// Returns whether this exact checked graph selected one expression owner.
    ///
    /// Selection is intentionally queried through the sealed graph rather
    /// than reconstructed from HIR child edges. This lets downstream HIR
    /// acceptance distinguish an outer postfix source site from its selected
    /// synthetic dialogue candidate.
    pub fn contains_expression(&self, owner: ExprId) -> bool {
        self.owners.contains(&SyntheticOwner::Expr(owner))
    }

    pub fn expression_edges(&self, owner: ExprId) -> &[HirExpressionEvaluationEdge] {
        self.edges.get(&owner).map_or(&[], Box::as_ref)
    }

    /// Returns every type root reached by the complete semantic expression
    /// graph, including roots that are intentionally semantic-only at the
    /// runtime boundary.
    pub fn type_roots(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.type_roots.iter().copied()
    }
}

impl<'project> HirAnalysisProjectView<'project> {
    /// Returns whether one HIR owner belongs to a selected semantic root
    /// partition. All owner families use the same typed TestBody/BenchBody
    /// ownership boundary as expression-graph construction.
    pub fn selected_expression_owner_in_partition(
        self,
        topology: &HirProjectEvaluationTopology,
        owner: SyntheticOwner,
        partition: HirSelectedExpressionRootPartition,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        if partition == HirSelectedExpressionRootPartition::CompleteProject {
            return Ok(true);
        }
        let is_outside_language = match owner {
            SyntheticOwner::Item(_) => false,
            SyntheticOwner::Expr(owner) => {
                self.expression_owner_is_outside_language(topology, owner)?
            }
            SyntheticOwner::Stmt(owner) => {
                self.path_owner_is_outside_language(topology, owner.into())?
            }
            SyntheticOwner::Pattern(owner) => {
                self.path_owner_is_outside_language(topology, owner.into())?
            }
            SyntheticOwner::Local(owner) => {
                self.path_owner_is_outside_language(topology, owner.into())?
            }
            SyntheticOwner::Type(owner) => {
                let module = self.module_by_id(owner.module())?;
                let ty = module
                    .resolve_type(owner)
                    .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
                self.type_owner_is_outside_language(module, topology, owner, ty.scope())?
            }
            SyntheticOwner::Scope(owner) => {
                let module = self.module_by_id(owner.module())?;
                self.scope_is_outside_language(module, topology, owner)?
            }
            SyntheticOwner::Capture(owner) => {
                let row = topology
                    .module(owner.module())
                    .and_then(|module| module.captures().capture(owner))
                    .ok_or(HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
                self.expression_owner_is_outside_language(topology, row.closure())?
            }
        };
        Ok(!is_outside_language)
    }

    fn module_by_id(
        self,
        module: HirModuleId,
    ) -> Result<&'project HirModule, HirSelectedExpressionInventoryError> {
        self.modules()
            .find_map(|(_, value)| (value.module_id() == module).then_some(value.as_ref()))
            .ok_or(HirSelectedExpressionInventoryError::UnknownModule { module })
    }

    fn path_owner_is_outside_language(
        self,
        topology: &HirProjectEvaluationTopology,
        owner: HirSemanticPathOwnerId,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        let location = topology
            .semantic_path(owner)
            .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
        Ok(location.is_some_and(|location| {
            matches!(
                location.path().steps().first(),
                Some(HirSemanticPathStep::DeclarationItem(
                    HirDeclarationItemRootRole::TestBody
                        | HirDeclarationItemRootRole::BenchBody
                        | HirDeclarationItemRootRole::StructInvariant
                ))
            )
        }))
    }

    fn expression_owner_is_outside_language(
        self,
        topology: &HirProjectEvaluationTopology,
        owner: ExprId,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        self.path_owner_is_outside_language(topology, owner.into())
    }

    fn type_owner_is_outside_language(
        self,
        module: &HirModule,
        topology: &HirProjectEvaluationTopology,
        owner: TypeId,
        scope: crate::identity::ScopeId,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        let mut expression_owned = false;
        for (expression, value) in module.expressions() {
            let mut owns_type = false;
            for root in value
                .kind()
                .direct_type_roots()
                .into_iter()
                .map(crate::expr::HirExpressionTypeRoot::type_id)
            {
                if type_subtree_contains(module, root, owner)? {
                    owns_type = true;
                    break;
                }
            }
            if owns_type {
                expression_owned = true;
                if self.expression_owner_is_outside_language(topology, expression)? {
                    return Ok(true);
                }
            }
        }
        if expression_owned {
            return Ok(false);
        }
        if let Some(local) = module
            .locals()
            .find_map(|(local, value)| (value.annotation() == Some(owner)).then_some(local))
        {
            return self.path_owner_is_outside_language(topology, local.into());
        }
        if let Some(pattern) = module.patterns().find_map(|(pattern, value)| {
            (value.kind().authored_type() == Some(owner)).then_some(pattern)
        }) {
            return self.path_owner_is_outside_language(topology, pattern.into());
        }
        self.scope_is_outside_language(module, topology, scope)
    }

    fn scope_is_outside_language(
        self,
        module: &HirModule,
        topology: &HirProjectEvaluationTopology,
        scope: crate::identity::ScopeId,
    ) -> Result<bool, HirSelectedExpressionInventoryError> {
        let mut current = Some(scope);
        let mut visited = BTreeSet::new();
        while let Some(owner) = current {
            if !visited.insert(owner) {
                return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
            }
            let value = module
                .resolve_scope(owner)
                .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
            match *value.owner() {
                HirScopeOwner::Item(item) => {
                    if item_has_script_body(module, item)? {
                        return Ok(true);
                    }
                }
                HirScopeOwner::Expr(expression) => {
                    if self.expression_owner_is_outside_language(topology, expression)? {
                        return Ok(true);
                    }
                }
                HirScopeOwner::Stmt(statement) => {
                    if self.path_owner_is_outside_language(topology, statement.into())? {
                        return Ok(true);
                    }
                }
                HirScopeOwner::Module(_) => {}
            }
            current = value.parent();
        }
        Ok(false)
    }
}

struct HirSelectedExpressionTraversal {
    reached: BTreeSet<ExprId>,
    typed: BTreeSet<ExprId>,
    edges: BTreeMap<ExprId, Box<[HirExpressionEvaluationEdge]>>,
    type_roots: BTreeSet<TypeId>,
}

struct SelectedExpressionTraversalInput<'a, Postfix, Calls, SelectTarget, Disposition> {
    domain: SelectedExpressionDomain,
    topology: &'a HirProjectEvaluationTopology,
    root_partition: HirSelectedExpressionRootPartition,
    outer_owners: Option<&'a BTreeSet<ExprId>>,
    execution_roots: &'a [ExprId],
    selected_postfix: Postfix,
    selected_call_edges: Calls,
    selected_select_target: SelectTarget,
    expression_disposition: Disposition,
}

/// Failure to resolve the expression owners selected by a higher-layer
/// postfix decision.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum HirSelectedExpressionInventoryError {
    #[error("selected expression topology does not belong to this exact executable project")]
    TopologyMismatch,
    #[error("selected expression owner references unknown HIR module {module:?}")]
    UnknownModule { module: HirModuleId },
    #[error("selected expression owner references unresolved expression {expression:?}")]
    UnresolvedExpression { expression: ExprId },
    #[error("postfix expression {expression:?} has no selected candidate")]
    MissingPostfixSelection { expression: ExprId },
    #[error(
        "expression {candidate:?} is not one of postfix expression {expression:?}'s candidates"
    )]
    InvalidPostfixSelection {
        expression: ExprId,
        candidate: ExprId,
    },
    #[error("expression {expression:?} has a runtime call disposition but is not a Call")]
    InvalidRuntimeCallDisposition { expression: ExprId },
    #[error("Call expression {expression:?} has a structural runtime projection")]
    InvalidRuntimeStructuralDisposition { expression: ExprId },
    #[error("expression {expression:?} has no runtime projection")]
    MissingRuntimeExpressionProjection { expression: ExprId },
    #[error("non-value runtime expression {expression:?} has a retained value projection")]
    InvalidRuntimeValueRetention { expression: ExprId },
    #[error("selected runtime call {expression:?} requires a runtime receiver but has none")]
    MissingRuntimeCallReceiver { expression: ExprId },
    #[error("selected semantic call {expression:?} has no accepted call-edge inventory")]
    MissingSelectedCallEdges { expression: ExprId },
    #[error("selected semantic call {expression:?} names illegal callee expression {callee:?}")]
    InvalidSelectedCallCallee { expression: ExprId, callee: ExprId },
    #[error("selected semantic call {expression:?} has an invalid authored argument inventory")]
    InvalidSelectedCallArguments { expression: ExprId },
    #[error("selected expression traversal did not close over its ordered owning edges")]
    InvalidSelectedGraph,
    #[error("selected syntax region contains recovered HIR owner {owner:?}")]
    RecoveredOwner { owner: SyntheticOwner },
}

/// Accepted use of a final-HIR call callee in runtime lowering.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeCallCalleeDisposition {
    /// The accepted target is selected statically, so the callee subtree is
    /// not a runtime value operand.
    Static,
    /// The callee's eager prefix executes; its semantic callable itself has
    /// no runtime data representation.
    SemanticValue { expression: ExprId },
    /// The accepted call arguments include the call's value receiver.
    RuntimeReceiver,
    /// The whole checked callee is an evaluated value. A selected field is
    /// retained together with its receiver rather than treated as a method.
    RuntimeValue { expression: ExprId },
}

/// Whether one reached HIR expression publishes a runtime value/type fact.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeValueRetention {
    Retain,
    Omit,
}

/// Exact checked projection of one HIR expression at the runtime boundary.
/// The shape axis prevents structural traversal from standing in for an
/// accepted Call application, while retention controls only owner publication.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeExpressionProjection {
    Structural {
        value: HirRuntimeValueRetention,
    },
    Call {
        result: HirRuntimeValueRetention,
        callee: HirRuntimeCallCalleeDisposition,
    },
    LifetimePromotion {
        receiver: ExprId,
    },
    /// A checked source Call has already been reduced to a runtime constant.
    /// Retain its owner without traversing compile-time-only call operands.
    ResidualValue,
}

impl HirAnalysisProjectView<'_> {
    /// Selects one body's expression edges with the same callable/postfix
    /// traversal used for final project acceptance. No owner outside the
    /// sealed declaration topology is admitted to this preparation graph.
    pub fn selected_declaration_expression_graph(
        self,
        topology: &Arc<HirProjectEvaluationTopology>,
        declaration: &CallableDeclarationKey,
        selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: impl FnMut(ExprId) -> Option<HirSelectedCallExpressionDisposition>,
    ) -> Result<HirSelectedDeclarationExpressionGraph, HirSelectedExpressionInventoryError> {
        self.selected_declaration_expression_graph_with_select_target_disposition(
            topology,
            declaration,
            selected_postfix,
            selected_call_edges,
            |_| None,
        )
    }

    /// Selects one invocation's expression edges, including its attached
    /// default prologue, and applies the checked static qualifier decisions.
    pub fn selected_declaration_expression_graph_with_select_target_disposition(
        self,
        topology: &Arc<HirProjectEvaluationTopology>,
        declaration: &CallableDeclarationKey,
        selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: impl FnMut(ExprId) -> Option<HirSelectedCallExpressionDisposition>,
        selected_select_target: impl FnMut(ExprId) -> Option<HirSelectedSelectTargetDisposition>,
    ) -> Result<HirSelectedDeclarationExpressionGraph, HirSelectedExpressionInventoryError> {
        let body = topology
            .declaration(declaration)
            .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
        let paths = body.paths();
        let outer = topology
            .expression_owners()
            .filter(|owner| {
                paths
                    .expression(*owner)
                    .is_some_and(super::HirSemanticOwnerPath::is_declaration_invocation)
            })
            .collect::<BTreeSet<_>>();
        let traversal =
            self.selected_expression_owners_in_domain(SelectedExpressionTraversalInput {
                domain: SelectedExpressionDomain::SemanticAnalysis,
                topology,
                root_partition: HirSelectedExpressionRootPartition::CompleteProject,
                outer_owners: Some(&outer),
                execution_roots: &[],
                selected_postfix,
                selected_call_edges,
                selected_select_target,
                expression_disposition: |_| {
                    Some(HirRuntimeExpressionProjection::Structural {
                        value: HirRuntimeValueRetention::Retain,
                    })
                },
            })?;
        if traversal.reached != traversal.typed
            || traversal.edges.len() != traversal.typed.len()
            || traversal.edges.values().any(|edges| {
                edges
                    .iter()
                    .any(|edge| !traversal.typed.contains(&edge.child()))
            })
        {
            return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
        }
        let mut graph = HirSelectedExpressionGraph {
            topology: Arc::clone(topology),
            owners: traversal
                .typed
                .into_iter()
                .map(SyntheticOwner::Expr)
                .collect(),
            edges: traversal.edges,
            type_roots: traversal.type_roots,
        };
        for (_, module) in self.modules() {
            let statements = module
                .statements()
                .filter_map(|(owner, _)| {
                    paths
                        .statement(owner)
                        .is_some()
                        .then_some(SyntheticOwner::Stmt(owner))
                })
                .map(|owner| {
                    graph
                        .selects_owner(module, owner)
                        .map(|selected| selected.then_some(owner))
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            graph.owners.extend(statements);
            let locals = module
                .locals()
                .filter_map(|(owner, _)| {
                    paths
                        .local(owner)
                        .is_some()
                        .then_some(SyntheticOwner::Local(owner))
                })
                .map(|owner| {
                    graph
                        .selects_owner(module, owner)
                        .map(|selected| selected.then_some(owner))
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            graph.owners.extend(locals);
            if let Some(owner) = module
                .slots()
                .poisoned_live_owners()
                .find(|owner| graph.contains_owner(*owner))
            {
                return Err(HirSelectedExpressionInventoryError::RecoveredOwner { owner });
            }
        }
        Ok(HirSelectedDeclarationExpressionGraph {
            declaration: declaration.clone(),
            graph,
        })
    }

    /// Returns the exact expression graph reachable after bounded postfix
    /// ambiguity has been resolved by the supplied accepted decisions.
    ///
    /// HIR owns graph traversal and candidate membership. The callback remains
    /// the sole higher-layer authority for which candidate semantic analysis
    /// accepted; this method neither infers nor stores that decision.
    pub fn selected_expression_graph(
        self,
        topology: &Arc<HirProjectEvaluationTopology>,
        selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: impl FnMut(ExprId) -> Option<HirSelectedCallExpressionDisposition>,
    ) -> Result<HirSelectedExpressionGraph, HirSelectedExpressionInventoryError> {
        self.selected_expression_graph_in_partition(
            topology,
            HirSelectedExpressionRootPartition::CompleteProject,
            selected_postfix,
            selected_call_edges,
        )
    }

    /// Selects one semantic expression graph under an explicit typed root
    /// partition. Owner-family publication follows the same partition.
    pub fn selected_expression_graph_in_partition(
        self,
        topology: &Arc<HirProjectEvaluationTopology>,
        root_partition: HirSelectedExpressionRootPartition,
        selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: impl FnMut(ExprId) -> Option<HirSelectedCallExpressionDisposition>,
    ) -> Result<HirSelectedExpressionGraph, HirSelectedExpressionInventoryError> {
        self.selected_expression_graph_in_partition_with_select_target_disposition(
            topology,
            root_partition,
            selected_postfix,
            selected_call_edges,
            |_| None,
        )
    }

    /// Selects one semantic expression graph under an explicit typed root
    /// partition, including accepted static variant-qualifier decisions.
    pub fn selected_expression_graph_in_partition_with_select_target_disposition(
        self,
        topology: &Arc<HirProjectEvaluationTopology>,
        root_partition: HirSelectedExpressionRootPartition,
        selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: impl FnMut(ExprId) -> Option<HirSelectedCallExpressionDisposition>,
        selected_select_target: impl FnMut(ExprId) -> Option<HirSelectedSelectTargetDisposition>,
    ) -> Result<HirSelectedExpressionGraph, HirSelectedExpressionInventoryError> {
        let traversal =
            self.selected_expression_owners_in_domain(SelectedExpressionTraversalInput {
                domain: SelectedExpressionDomain::SemanticAnalysis,
                topology,
                root_partition,
                outer_owners: None,
                execution_roots: &[],
                selected_postfix,
                selected_call_edges,
                selected_select_target,
                expression_disposition: |_| {
                    Some(HirRuntimeExpressionProjection::Structural {
                        value: HirRuntimeValueRetention::Retain,
                    })
                },
            })?;
        if traversal.reached != traversal.typed
            || traversal.edges.len() != traversal.typed.len()
            || traversal.edges.iter().any(|(owner, edges)| {
                !traversal.typed.contains(owner)
                    || edges
                        .iter()
                        .any(|edge| !traversal.typed.contains(&edge.child()))
            })
        {
            return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
        }
        let mut graph = HirSelectedExpressionGraph {
            topology: Arc::clone(topology),
            owners: traversal
                .typed
                .into_iter()
                .map(SyntheticOwner::Expr)
                .collect(),
            edges: traversal.edges,
            type_roots: traversal.type_roots,
        };
        for (_, module) in self.modules() {
            for owner in module.slots().poisoned_live_owners() {
                if graph.selects_owner(module, owner)?
                    && self.selected_expression_owner_in_partition(
                        topology,
                        owner,
                        root_partition,
                    )?
                {
                    return Err(HirSelectedExpressionInventoryError::RecoveredOwner { owner });
                }
            }
            for (owner, statement) in module.statements() {
                if super::HirControlTransferKind::from_statement(statement.kind()).is_some()
                    && graph.selects_owner(module, SyntheticOwner::Stmt(owner))?
                    && self.selected_expression_owner_in_partition(
                        topology,
                        SyntheticOwner::Stmt(owner),
                        root_partition,
                    )?
                    && !topology
                        .control_transfer_row(owner)
                        .is_ok_and(|row| row.target().is_ok())
                {
                    return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
                }
            }
            let selected = module
                .items()
                .map(|(owner, _)| SyntheticOwner::Item(owner))
                .chain(
                    module
                        .statements()
                        .map(|(owner, _)| SyntheticOwner::Stmt(owner)),
                )
                .chain(
                    module
                        .patterns()
                        .map(|(owner, _)| SyntheticOwner::Pattern(owner)),
                )
                .chain(module.types().map(|(owner, _)| SyntheticOwner::Type(owner)))
                .chain(
                    module
                        .locals()
                        .map(|(owner, _)| SyntheticOwner::Local(owner)),
                )
                .chain(
                    module
                        .scopes()
                        .map(|(owner, _)| SyntheticOwner::Scope(owner)),
                )
                .map(|owner| {
                    if !graph.selects_owner(module, owner)? {
                        return Ok(None);
                    }
                    self.selected_expression_owner_in_partition(topology, owner, root_partition)
                        .map(|selected| selected.then_some(owner))
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            graph.owners.extend(selected);
            let captures = module
                .captures()
                .filter(|(_, capture)| {
                    graph.contains_expression(capture.closure())
                        && capture
                            .uses()
                            .iter()
                            .any(|use_site| graph.contains_expression(use_site.site().owner()))
                })
                .map(|(owner, _)| SyntheticOwner::Capture(owner))
                .map(|owner| {
                    self.selected_expression_owner_in_partition(topology, owner, root_partition)
                        .map(|selected| selected.then_some(owner))
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            graph.owners.extend(captures);
        }
        Ok(graph)
    }

    pub(super) fn selected_runtime_expression_owners(
        self,
        topology: &HirProjectEvaluationTopology,
        outer_owners: &BTreeSet<ExprId>,
        execution_roots: &[ExprId],
        selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: impl FnMut(ExprId) -> Option<HirSelectedCallExpressionDisposition>,
        selected_select_target: impl FnMut(ExprId) -> Option<HirSelectedSelectTargetDisposition>,
        expression_disposition: impl FnMut(ExprId) -> Option<HirRuntimeExpressionProjection>,
    ) -> Result<HirSelectedRuntimeExpressionOwners, HirSelectedExpressionInventoryError> {
        let traversal =
            self.selected_expression_owners_in_domain(SelectedExpressionTraversalInput {
                domain: SelectedExpressionDomain::RuntimeType,
                topology,
                root_partition: HirSelectedExpressionRootPartition::CompleteProject,
                outer_owners: Some(outer_owners),
                execution_roots,
                selected_postfix,
                selected_call_edges,
                selected_select_target,
                expression_disposition,
            })?;
        Ok(HirSelectedRuntimeExpressionOwners {
            reached: traversal.reached,
            typed: traversal.typed,
            edges: traversal.edges,
        })
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one traversal keeps selected-call projection, ownership, and fail-closed completeness atomic"
    )]
    fn selected_expression_owners_in_domain<Postfix, Calls, SelectTarget, Disposition>(
        self,
        input: SelectedExpressionTraversalInput<'_, Postfix, Calls, SelectTarget, Disposition>,
    ) -> Result<HirSelectedExpressionTraversal, HirSelectedExpressionInventoryError>
    where
        Postfix: FnMut(ExprId) -> Option<ExprId>,
        Calls: FnMut(ExprId) -> Option<HirSelectedCallExpressionDisposition>,
        SelectTarget: FnMut(ExprId) -> Option<HirSelectedSelectTargetDisposition>,
        Disposition: FnMut(ExprId) -> Option<HirRuntimeExpressionProjection>,
    {
        let SelectedExpressionTraversalInput {
            domain,
            topology,
            root_partition,
            outer_owners,
            execution_roots,
            mut selected_postfix,
            mut selected_call_edges,
            mut selected_select_target,
            mut expression_disposition,
        } = input;
        validate_selection_topology(self, topology)?;
        let modules = selected_expression_modules(self);
        let mut pending = selected_expression_pending(
            self,
            topology,
            root_partition,
            outer_owners,
            execution_roots,
        )?;
        let excluded_roots = selected_expression_excluded_roots(self, domain);
        let mut visited = BTreeSet::new();
        let mut selected = BTreeSet::new();
        let mut selected_edges = BTreeMap::new();
        let mut type_roots = BTreeSet::new();
        let mut required_semantic_owners = BTreeSet::new();

        while let Some(owner) = pending.pop_front() {
            if excluded_roots.contains(&owner)
                || outer_owners.is_some_and(|outer| !outer.contains(&owner))
                || !visited.insert(owner)
            {
                continue;
            }
            let kind = resolve_expression(&modules, owner)?;
            type_roots.extend(
                kind.direct_type_roots()
                    .into_iter()
                    .map(crate::expr::HirExpressionTypeRoot::type_id),
            );
            if domain == SelectedExpressionDomain::SemanticAnalysis {
                let followed_edges = selected_semantic_expression_edges(
                    topology,
                    owner,
                    kind,
                    if matches!(kind, HirExprKind::PostfixBracket(_)) {
                        selected_postfix(owner)
                    } else {
                        None
                    },
                    if matches!(kind, HirExprKind::Call(_)) {
                        selected_call_edges(owner)
                    } else {
                        None
                    },
                    if matches!(kind, HirExprKind::Select(_)) {
                        selected_select_target(owner)
                    } else {
                        None
                    },
                    &mut required_semantic_owners,
                )?;
                selected.insert(owner);
                pending.extend(
                    followed_edges
                        .iter()
                        .filter(|edge| {
                            !matches!(
                                edge,
                                HirExpressionEvaluationEdge::Expression {
                                    ownership: HirExpressionChildOwnership::ReferenceOnly,
                                    ..
                                }
                            )
                        })
                        .map(HirExpressionEvaluationEdge::child),
                );
                selected_edges.insert(owner, followed_edges);
                continue;
            }
            let select_target_disposition = if matches!(kind, HirExprKind::Select(_)) {
                selected_select_target(owner)
            } else {
                None
            };
            let projection = if domain == SelectedExpressionDomain::RuntimeType {
                expression_disposition(owner).ok_or(
                    HirSelectedExpressionInventoryError::MissingRuntimeExpressionProjection {
                        expression: owner,
                    },
                )?
            } else {
                HirRuntimeExpressionProjection::Structural {
                    value: HirRuntimeValueRetention::Retain,
                }
            };
            let mut followed_edges = Vec::new();
            let value = match (kind, projection) {
                (
                    HirExprKind::Call(call),
                    HirRuntimeExpressionProjection::Call { result, callee },
                ) => {
                    if result == HirRuntimeValueRetention::Retain {
                        selected.insert(owner);
                    }
                    let selected_call = selected_call_edges(owner).ok_or(
                        HirSelectedExpressionInventoryError::MissingSelectedCallEdges {
                            expression: owner,
                        },
                    )?;
                    let HirSelectedCallExpressionDisposition::Callable(selected_call) =
                        selected_call
                    else {
                        return Err(
                            HirSelectedExpressionInventoryError::InvalidRuntimeCallDisposition {
                                expression: owner,
                            },
                        );
                    };
                    append_selected_call_invocation_operands(
                        topology,
                        &modules,
                        owner,
                        call,
                        &selected_call,
                        callee,
                        &mut pending,
                        &mut followed_edges,
                        &mut required_semantic_owners,
                    )?;
                    selected_edges.insert(owner, followed_edges.into_boxed_slice());
                    continue;
                }
                (HirExprKind::Call(_), HirRuntimeExpressionProjection::ResidualValue)
                    if domain == SelectedExpressionDomain::RuntimeType =>
                {
                    selected.insert(owner);
                    selected_edges.insert(owner, Box::new([]));
                    continue;
                }
                (
                    HirExprKind::Call(_),
                    HirRuntimeExpressionProjection::LifetimePromotion { receiver },
                ) => {
                    if !matches!(selected_call_edges(owner), Some(HirSelectedCallExpressionDisposition::LifetimeReceiver { receiver: selected }) if selected == receiver)
                    {
                        return Err(
                            HirSelectedExpressionInventoryError::InvalidRuntimeCallDisposition {
                                expression: owner,
                            },
                        );
                    }
                    let followed = selected_semantic_expression_edges(
                        topology,
                        owner,
                        kind,
                        None,
                        Some(HirSelectedCallExpressionDisposition::LifetimeReceiver { receiver }),
                        None,
                        &mut required_semantic_owners,
                    )?;
                    selected.insert(owner);
                    pending.push_back(receiver);
                    selected_edges.insert(owner, followed);
                    continue;
                }
                (HirExprKind::Call(_), HirRuntimeExpressionProjection::Structural { .. }) => {
                    return Err(
                        HirSelectedExpressionInventoryError::InvalidRuntimeStructuralDisposition {
                            expression: owner,
                        },
                    );
                }
                (HirExprKind::AttachedContentApplication(application), projection)
                    if domain == SelectedExpressionDomain::RuntimeType =>
                {
                    let value = append_selected_attached_content_operands(
                        topology,
                        &modules,
                        owner,
                        application,
                        projection,
                        &mut pending,
                        &mut followed_edges,
                    )?;
                    selected_edges.insert(owner, followed_edges.into_boxed_slice());
                    if value == HirRuntimeValueRetention::Retain {
                        selected.insert(owner);
                    }
                    continue;
                }
                (
                    _,
                    HirRuntimeExpressionProjection::Call { .. }
                    | HirRuntimeExpressionProjection::LifetimePromotion { .. },
                ) => {
                    return Err(
                        HirSelectedExpressionInventoryError::InvalidRuntimeCallDisposition {
                            expression: owner,
                        },
                    );
                }
                (_, HirRuntimeExpressionProjection::ResidualValue) => {
                    return Err(
                        HirSelectedExpressionInventoryError::InvalidRuntimeCallDisposition {
                            expression: owner,
                        },
                    );
                }
                (_, HirRuntimeExpressionProjection::Structural { value }) => value,
            };
            if let (
                HirExprKind::Select(select),
                Some(HirSelectedSelectTargetDisposition::StaticQualifier),
            ) = (kind, select_target_disposition)
            {
                if !matches!(select.member(), HirSelectedMember::Name(_)) {
                    return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
                }
                if value == HirRuntimeValueRetention::Retain {
                    selected.insert(owner);
                }
                // A checked nominal variant uses its Select target only as a
                // static type qualifier. Do not fabricate a value fact or
                // runtime child edge for that qualifier path.
                selected_edges.insert(owner, Vec::new().into_boxed_slice());
                continue;
            }
            match kind {
                HirExprKind::PostfixBracket(postfix) => {
                    let candidate = selected_postfix(owner).ok_or(
                        HirSelectedExpressionInventoryError::MissingPostfixSelection {
                            expression: owner,
                        },
                    )?;
                    SelectedPostfixContext {
                        topology,
                        owner,
                        postfix,
                        domain,
                        value,
                        pending: &mut pending,
                        selected: &mut selected,
                        followed: &mut followed_edges,
                    }
                    .apply(candidate)?;
                }
                _ => {
                    if value == HirRuntimeValueRetention::Retain {
                        selected.insert(owner);
                    }
                    enqueue_expression_edges(topology, owner, &mut pending, &mut followed_edges);
                }
            }
            selected_edges.insert(owner, followed_edges.into_boxed_slice());
        }
        let selected_semantic_owners = match domain {
            SelectedExpressionDomain::SemanticAnalysis => &selected,
            SelectedExpressionDomain::RuntimeType => &visited,
        };
        if !required_semantic_owners.is_subset(selected_semantic_owners) {
            return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
        }
        Ok(HirSelectedExpressionTraversal {
            reached: visited,
            typed: selected,
            edges: selected_edges,
            type_roots,
        })
    }
}

fn selected_expression_modules(
    view: HirAnalysisProjectView<'_>,
) -> BTreeMap<HirModuleId, &HirModule> {
    view.modules()
        .map(|(_, module)| (module.module_id(), module.as_ref()))
        .collect()
}

fn item_has_script_body(
    module: &HirModule,
    owner: ItemId,
) -> Result<bool, HirSelectedExpressionInventoryError> {
    let item = module
        .resolve_item(owner)
        .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
    Ok(matches!(
        item.kind(),
        crate::item::HirItemKind::Test(_) | crate::item::HirItemKind::Bench(_)
    ))
}

fn type_subtree_contains(
    module: &HirModule,
    root: TypeId,
    target: TypeId,
) -> Result<bool, HirSelectedExpressionInventoryError> {
    let mut pending = vec![root];
    let mut visited = BTreeSet::new();
    while let Some(owner) = pending.pop() {
        if !visited.insert(owner) {
            continue;
        }
        if owner == target {
            return Ok(true);
        }
        let value = module
            .resolve_type(owner)
            .map_err(|_| HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
        pending.extend(value.kind().direct_type_children());
    }
    Ok(false)
}

fn selected_expression_pending(
    view: HirAnalysisProjectView<'_>,
    topology: &HirProjectEvaluationTopology,
    root_partition: HirSelectedExpressionRootPartition,
    outer_owners: Option<&BTreeSet<ExprId>>,
    execution_roots: &[ExprId],
) -> Result<VecDeque<ExprId>, HirSelectedExpressionInventoryError> {
    let mut pending = VecDeque::new();
    for owner in topology
        .selection_roots()
        .filter(|owner| outer_owners.is_none_or(|outer| outer.contains(owner)))
    {
        if view.selected_expression_owner_in_partition(
            topology,
            SyntheticOwner::Expr(owner),
            root_partition,
        )? {
            pending.push_back(owner);
        }
    }
    pending.extend(execution_roots.iter().copied());
    Ok(pending)
}

fn selected_expression_excluded_roots(
    view: HirAnalysisProjectView<'_>,
    domain: SelectedExpressionDomain,
) -> BTreeSet<ExprId> {
    if domain == SelectedExpressionDomain::RuntimeType {
        view.items()
            .flat_map(|item| item.item().kind().effect_expression_roots())
            .collect()
    } else {
        BTreeSet::new()
    }
}

impl HirProjectEvaluationTopology {
    /// Projects one owner's accepted semantic child edges during preparation.
    /// This bounded query uses the final graph's exact selection primitive; it
    /// does not publish descendant admission or a complete project graph.
    pub fn selected_expression_child_edges(
        &self,
        module: &HirModule,
        owner: ExprId,
        selected_postfix: Option<ExprId>,
        selected_call: Option<HirSelectedCallExpressionDisposition>,
        selected_select_target: Option<HirSelectedSelectTargetDisposition>,
    ) -> Result<Box<[HirExpressionEvaluationEdge]>, HirSelectedExpressionInventoryError> {
        if owner.module() != module.module_id()
            || self
                .module(owner.module())
                .is_none_or(|entry| entry.snapshot() != module.snapshot_id())
        {
            return Err(HirSelectedExpressionInventoryError::TopologyMismatch);
        }
        let kind = module
            .resolve_expr(owner)
            .map(crate::expr::HirExpr::kind)
            .map_err(
                |_| HirSelectedExpressionInventoryError::UnresolvedExpression { expression: owner },
            )?;
        selected_semantic_expression_edges(
            self,
            owner,
            kind,
            selected_postfix,
            selected_call,
            selected_select_target,
            &mut BTreeSet::new(),
        )
    }
}

fn selected_semantic_expression_edges(
    topology: &HirProjectEvaluationTopology,
    owner: ExprId,
    kind: &HirExprKind,
    selected_postfix: Option<ExprId>,
    selected_call: Option<HirSelectedCallExpressionDisposition>,
    selected_select_target: Option<HirSelectedSelectTargetDisposition>,
    required_semantic_owners: &mut BTreeSet<ExprId>,
) -> Result<Box<[HirExpressionEvaluationEdge]>, HirSelectedExpressionInventoryError> {
    let mut pending = VecDeque::new();
    let mut followed_edges = Vec::new();
    if let HirExprKind::Call(invocation) = kind {
        let disposition = selected_call.ok_or(
            HirSelectedExpressionInventoryError::MissingSelectedCallEdges { expression: owner },
        )?;
        let (call, admitted) = match disposition {
            HirSelectedCallExpressionDisposition::Structural => (None, true),
            HirSelectedCallExpressionDisposition::LifetimeReceiver { receiver } => {
                let callee = invocation.callee().value_expression().ok_or(
                    HirSelectedExpressionInventoryError::InvalidSelectedCallCallee {
                        expression: owner,
                        callee: receiver,
                    },
                )?;
                let owns_receiver = callee == receiver
                    || topology.expression_edges(callee).iter().any(|edge| {
                        matches!(edge, HirExpressionEvaluationEdge::Expression {
                        role: HirExpressionChildRole::Target,
                        child,
                        ownership: HirExpressionChildOwnership::Owning,
                    } if *child == receiver)
                    });
                if !owns_receiver {
                    return Err(
                        HirSelectedExpressionInventoryError::InvalidSelectedCallCallee {
                            expression: owner,
                            callee: receiver,
                        },
                    );
                }
                return Ok(Box::new([HirExpressionEvaluationEdge::Expression {
                    role: HirExpressionChildRole::Callee,
                    ownership: HirExpressionChildOwnership::Owning,
                    child: receiver,
                }]));
            }
            HirSelectedCallExpressionDisposition::Callable(call)
            | HirSelectedCallExpressionDisposition::NonCallable(call) => (Some(call), true),
            HirSelectedCallExpressionDisposition::Unselected(call) => (Some(call), false),
        };
        if let Some(call) = call {
            let mut semantic_owners = BTreeSet::new();
            append_selected_call_expression_edges(
                topology,
                owner,
                invocation,
                call.arguments(),
                call.callee(),
                &mut pending,
                &mut followed_edges,
                &mut semantic_owners,
            )?;
            if admitted {
                required_semantic_owners.extend(semantic_owners);
            } else {
                // Rejection validates source ownership without admitting its
                // operands or callback bodies for active evaluation.
                followed_edges.clear();
            }
            return Ok(followed_edges.into_boxed_slice());
        }
    }
    if let HirExprKind::AttachedContentApplication(application) = kind
        && let HirAttachedContentApplicationFamily::ContentCall { invocation, .. } =
            application.family()
        && invocation.form() == crate::expr::HirCallInvocationForm::Parenthesized
    {
        // The attached callable fact owns this static language callee.
        // Authored arguments and attached body retain their owning edges.
        append_selected_language_content_operands(
            topology,
            owner,
            invocation,
            &mut pending,
            &mut followed_edges,
        )?;
        return Ok(followed_edges.into_boxed_slice());
    }
    if let (
        HirExprKind::Select(select),
        Some(HirSelectedSelectTargetDisposition::StaticQualifier),
    ) = (kind, selected_select_target)
    {
        if !matches!(select.member(), HirSelectedMember::Name(_)) {
            return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph);
        }
        return Ok(Box::new([]));
    }
    if let HirExprKind::PostfixBracket(postfix) = kind {
        let candidate = selected_postfix.ok_or(
            HirSelectedExpressionInventoryError::MissingPostfixSelection { expression: owner },
        )?;
        SelectedPostfixContext {
            topology,
            owner,
            postfix,
            domain: SelectedExpressionDomain::SemanticAnalysis,
            value: HirRuntimeValueRetention::Retain,
            pending: &mut pending,
            selected: &mut BTreeSet::new(),
            followed: &mut followed_edges,
        }
        .apply(candidate)?;
    } else {
        enqueue_expression_edges(topology, owner, &mut pending, &mut followed_edges);
    }
    Ok(followed_edges.into_boxed_slice())
}
impl HirRuntimeSemanticReachability<'_> {
    /// Returns the exact retained expression owners whose accepted types enter
    /// runtime lowering after bounded postfix ambiguity has been resolved.
    ///
    /// Effect metadata and non-value dialogue carrier nodes remain in the
    /// semantic inventory but do not publish runtime type facts. Their runtime
    /// operands are still traversed from the same HIR-owned graph authority.
    /// The second callback supplies the accepted use of selected call carriers;
    /// HIR validates that a call-only disposition cannot hide another family.
    pub fn selected_expression_type_owners(
        &self,
    ) -> Result<BTreeSet<ExprId>, HirSelectedExpressionInventoryError> {
        Ok(self.expression_type_owners().clone())
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SelectedExpressionDomain {
    SemanticAnalysis,
    RuntimeType,
}

struct SelectedPostfixContext<'a> {
    topology: &'a HirProjectEvaluationTopology,
    owner: ExprId,
    postfix: &'a HirPostfixBracket,
    domain: SelectedExpressionDomain,
    value: HirRuntimeValueRetention,
    pending: &'a mut VecDeque<ExprId>,
    selected: &'a mut BTreeSet<ExprId>,
    followed: &'a mut Vec<HirExpressionEvaluationEdge>,
}

impl SelectedPostfixContext<'_> {
    fn apply(&mut self, candidate: ExprId) -> Result<(), HirSelectedExpressionInventoryError> {
        let selected_index = match self.postfix.candidates() {
            HirPostfixBracketCandidates::Ambiguous { index, dialogue }
                if candidate == *index || candidate == *dialogue =>
            {
                candidate == *index
            }
            HirPostfixBracketCandidates::Ambiguous { .. }
            | HirPostfixBracketCandidates::Invalid { .. } => {
                return Err(
                    HirSelectedExpressionInventoryError::InvalidPostfixSelection {
                        expression: self.owner,
                        candidate,
                    },
                );
            }
        };
        let edges = self.topology.expression_edges(self.owner);
        let target = edges.iter().find(|edge| {
            matches!(
                edge,
                HirExpressionEvaluationEdge::Expression {
                    role: HirExpressionChildRole::Target,
                    ownership: HirExpressionChildOwnership::Owning,
                    ..
                }
            )
        });
        let candidate_edge = edges.iter().find(|edge| match edge {
            HirExpressionEvaluationEdge::Expression {
                role: HirExpressionChildRole::PostfixIndexCandidate,
                ownership: HirExpressionChildOwnership::Owning,
                child,
            } if selected_index && *child == candidate => true,
            HirExpressionEvaluationEdge::Expression {
                role: HirExpressionChildRole::PostfixDialogueCandidate,
                ownership: HirExpressionChildOwnership::Owning,
                child,
            } if !selected_index && *child == candidate => true,
            _ => false,
        });
        let target = target.ok_or(HirSelectedExpressionInventoryError::UnresolvedExpression {
            expression: self.owner,
        })?;
        let candidate_edge = candidate_edge.ok_or(
            HirSelectedExpressionInventoryError::InvalidPostfixSelection {
                expression: self.owner,
                candidate,
            },
        )?;
        if self.domain == SelectedExpressionDomain::SemanticAnalysis
            || (selected_index && self.value == HirRuntimeValueRetention::Retain)
        {
            self.selected.insert(self.owner);
        }
        self.pending
            .extend([target.child(), candidate_edge.child()]);
        self.followed
            .extend([target.clone(), candidate_edge.clone()]);
        Ok(())
    }
}

fn append_selected_call_expression_edges(
    topology: &HirProjectEvaluationTopology,
    owner: ExprId,
    invocation: &HirCallInvocation,
    arguments: &[HirSelectedCallArgument],
    callee: Option<ExprId>,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
    required_semantic_owners: &mut BTreeSet<ExprId>,
) -> Result<(), HirSelectedExpressionInventoryError> {
    let argument_edges = topology
        .expression_edges(owner)
        .iter()
        .filter(|edge| {
            matches!(
                edge,
                HirExpressionEvaluationEdge::Expression {
                    role: HirExpressionChildRole::Argument { .. },
                    ..
                }
            )
        })
        .collect::<Vec<_>>();
    if invocation.arguments().len() != arguments.len() {
        return Err(
            HirSelectedExpressionInventoryError::InvalidSelectedCallArguments { expression: owner },
        );
    }
    let mut consumed_edges = BTreeSet::new();
    for (ordinal, (authored, selected)) in invocation.arguments().iter().zip(arguments).enumerate()
    {
        if authored.value() != selected.expression() {
            return Err(
                HirSelectedExpressionInventoryError::InvalidSelectedCallArguments {
                    expression: owner,
                },
            );
        }
        let matching = argument_edges
            .iter()
            .enumerate()
            .filter(|(_, edge)| {
                edge.child() == selected.expression()
                    && matches!(
                        edge,
                        HirExpressionEvaluationEdge::Expression {
                            role: HirExpressionChildRole::Argument { ordinal: actual },
                            ..
                        } if usize::try_from(*actual).ok() == Some(ordinal)
                    )
            })
            .collect::<Vec<_>>();
        if matching.len() != 1 {
            return Err(
                HirSelectedExpressionInventoryError::InvalidSelectedCallArguments {
                    expression: owner,
                },
            );
        }
        let (edge_index, edge) = matching.first().copied().ok_or(
            HirSelectedExpressionInventoryError::InvalidSelectedCallArguments { expression: owner },
        )?;
        consumed_edges.insert(edge_index);
        if selected.semantic_owner().is_none()
            && !matches!(
                edge,
                HirExpressionEvaluationEdge::Expression {
                    ownership: HirExpressionChildOwnership::Owning,
                    ..
                }
            )
        {
            return Err(
                HirSelectedExpressionInventoryError::InvalidSelectedCallArguments {
                    expression: owner,
                },
            );
        }
        if let Some(semantic_owner) = selected.semantic_owner() {
            let semantic_edges = topology.expression_edges(semantic_owner);
            let target_count = semantic_edges
                .iter()
                .filter(|edge| {
                    matches!(
                        edge,
                        HirExpressionEvaluationEdge::Expression {
                            role: HirExpressionChildRole::DialogueTarget,
                            child,
                            ..
                        } if *child == owner
                    )
                })
                .count();
            let coordinate_count = semantic_edges
                .iter()
                .filter(|edge| {
                    matches!(
                        edge,
                        HirExpressionEvaluationEdge::Expression {
                            role: HirExpressionChildRole::DialogueCoordinate {
                                ordinal: coordinate_ordinal,
                            },
                            child,
                            ..
                        } if *child == selected.expression()
                            && usize::try_from(*coordinate_ordinal).ok() == Some(ordinal)
                    )
                })
                .count();
            if target_count != 1 || coordinate_count != 1 {
                return Err(
                    HirSelectedExpressionInventoryError::InvalidSelectedCallArguments {
                        expression: owner,
                    },
                );
            }
            required_semantic_owners.insert(semantic_owner);
        }
        match edge {
            HirExpressionEvaluationEdge::Expression {
                ownership: HirExpressionChildOwnership::Owning,
                ..
            } => {
                let edge = *edge;
                pending.push_back(edge.child());
                followed.push(edge.clone());
            }
            HirExpressionEvaluationEdge::Expression {
                ownership: HirExpressionChildOwnership::ReferenceOnly,
                ..
            } => followed.push((*edge).clone()),
            _ => {
                return Err(
                    HirSelectedExpressionInventoryError::InvalidSelectedCallArguments {
                        expression: owner,
                    },
                );
            }
        }
    }
    if consumed_edges.len() != argument_edges.len() {
        return Err(
            HirSelectedExpressionInventoryError::InvalidSelectedCallArguments { expression: owner },
        );
    }
    let Some(callee) = callee else {
        return Ok(());
    };
    let callee_edge = topology
        .expression_edges(owner)
        .iter()
        .find(|edge| {
            matches!(
                edge,
                HirExpressionEvaluationEdge::Expression {
                    role: HirExpressionChildRole::Callee,
                    ownership: HirExpressionChildOwnership::Owning,
                    child,
                } if *child == callee
            )
        })
        .cloned()
        .ok_or(
            HirSelectedExpressionInventoryError::InvalidSelectedCallCallee {
                expression: owner,
                callee,
            },
        )?;
    pending.push_back(callee);
    followed.push(callee_edge);
    Ok(())
}

fn append_selected_invocation_operands(
    topology: &HirProjectEvaluationTopology,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    owner: ExprId,
    invocation: &HirCallInvocation,
    callee: HirRuntimeCallCalleeDisposition,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
) -> Result<(), HirSelectedExpressionInventoryError> {
    let argument_edges = topology
        .expression_edges(owner)
        .iter()
        .filter(|edge| {
            matches!(
                edge,
                HirExpressionEvaluationEdge::Expression {
                    role: HirExpressionChildRole::Argument { .. },
                    ownership: HirExpressionChildOwnership::Owning,
                    ..
                }
            )
        })
        .collect::<Vec<_>>();
    if argument_edges.len() != invocation.arguments().len()
        || argument_edges
            .iter()
            .zip(invocation.arguments())
            .enumerate()
            .any(|(ordinal, (edge, expected))| {
                edge.child() != expected.value()
                    || !matches!(
                        edge,
                        HirExpressionEvaluationEdge::Expression {
                            role: HirExpressionChildRole::Argument { ordinal: actual },
                            ..
                        } if usize::try_from(*actual).ok() == Some(ordinal)
                    )
            })
    {
        return Err(
            HirSelectedExpressionInventoryError::InvalidSelectedCallArguments { expression: owner },
        );
    }
    for edge in argument_edges {
        pending.push_back(edge.child());
        followed.push(edge.clone());
    }
    append_runtime_call_callee_operand(
        topology, modules, owner, invocation, callee, pending, followed,
    )
}

fn append_selected_call_invocation_operands(
    topology: &HirProjectEvaluationTopology,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    owner: ExprId,
    invocation: &HirCallInvocation,
    selected_call: &HirSelectedCallExpressionInventory,
    callee: HirRuntimeCallCalleeDisposition,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
    required_semantic_owners: &mut BTreeSet<ExprId>,
) -> Result<(), HirSelectedExpressionInventoryError> {
    append_selected_call_expression_edges(
        topology,
        owner,
        invocation,
        selected_call.arguments(),
        None,
        pending,
        followed,
        required_semantic_owners,
    )?;
    append_runtime_call_callee_operand(
        topology, modules, owner, invocation, callee, pending, followed,
    )
}

fn append_runtime_call_callee_operand(
    topology: &HirProjectEvaluationTopology,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    owner: ExprId,
    invocation: &HirCallInvocation,
    callee: HirRuntimeCallCalleeDisposition,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
) -> Result<(), HirSelectedExpressionInventoryError> {
    if callee == HirRuntimeCallCalleeDisposition::Static {
        return Ok(());
    }
    let callee_owner = invocation.callee().value_expression().ok_or(
        HirSelectedExpressionInventoryError::MissingRuntimeCallReceiver { expression: owner },
    )?;
    let receiver = match callee {
        HirRuntimeCallCalleeDisposition::Static => unreachable!("static callee returned above"),
        HirRuntimeCallCalleeDisposition::RuntimeValue { expression }
        | HirRuntimeCallCalleeDisposition::SemanticValue { expression } => {
            if expression != callee_owner {
                return Err(
                    HirSelectedExpressionInventoryError::InvalidRuntimeCallDisposition {
                        expression: owner,
                    },
                );
            }
            expression
        }
        HirRuntimeCallCalleeDisposition::RuntimeReceiver => {
            let module = modules.get(&callee_owner.module()).copied().ok_or(
                HirSelectedExpressionInventoryError::UnknownModule {
                    module: callee_owner.module(),
                },
            )?;
            module
                .resolve_call_value_receiver(invocation)
                .map_err(
                    |_| HirSelectedExpressionInventoryError::UnresolvedExpression {
                        expression: callee_owner,
                    },
                )?
                .ok_or(
                    HirSelectedExpressionInventoryError::MissingRuntimeCallReceiver {
                        expression: owner,
                    },
                )?
        }
    };
    if let Some(edge) = topology.expression_edges(owner).iter().find(|edge| {
        matches!(
            edge,
            HirExpressionEvaluationEdge::Expression {
                role: HirExpressionChildRole::Callee,
                ownership: HirExpressionChildOwnership::Owning,
                child,
            } if *child == receiver
        )
    }) {
        pending.push_back(edge.child());
        followed.push(edge.clone());
    } else {
        pending.push_back(receiver);
    }
    Ok(())
}

fn append_selected_attached_content_operands(
    topology: &HirProjectEvaluationTopology,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    owner: ExprId,
    application: &HirAttachedContentApplication,
    projection: HirRuntimeExpressionProjection,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
) -> Result<HirRuntimeValueRetention, HirSelectedExpressionInventoryError> {
    let HirAttachedContentApplicationFamily::ContentCall {
        invocation,
        evidence,
    } = application.family()
    else {
        let HirRuntimeExpressionProjection::Structural { value } = projection else {
            return Err(
                HirSelectedExpressionInventoryError::InvalidRuntimeCallDisposition {
                    expression: owner,
                },
            );
        };
        if value != HirRuntimeValueRetention::Omit {
            return Err(
                HirSelectedExpressionInventoryError::InvalidRuntimeValueRetention {
                    expression: owner,
                },
            );
        }
        enqueue_expression_edges(topology, owner, pending, followed);
        return Ok(value);
    };

    match (evidence, invocation.form()) {
        (HirContentCallSemanticEvidence::TextProxyObject { .. }, _)
        | (
            HirContentCallSemanticEvidence::None,
            crate::expr::HirCallInvocationForm::Parenthesized,
        ) if projection
            == (HirRuntimeExpressionProjection::Structural {
                value: HirRuntimeValueRetention::Omit,
            }) =>
        {
            if invocation.form() != crate::expr::HirCallInvocationForm::Parenthesized
                || projection
                    != (HirRuntimeExpressionProjection::Structural {
                        value: HirRuntimeValueRetention::Omit,
                    })
            {
                return Err(
                    HirSelectedExpressionInventoryError::InvalidRuntimeValueRetention {
                        expression: owner,
                    },
                );
            }
            enqueue_attached_content_body_edges(topology, owner, pending, followed);
            Ok(HirRuntimeValueRetention::Omit)
        }
        (HirContentCallSemanticEvidence::TextProxyObject { .. }, _) => Err(
            HirSelectedExpressionInventoryError::InvalidRuntimeValueRetention { expression: owner },
        ),
        (HirContentCallSemanticEvidence::None, _) => match (invocation.form(), projection) {
            (
                crate::expr::HirCallInvocationForm::Value,
                HirRuntimeExpressionProjection::Structural { value },
            ) if value == HirRuntimeValueRetention::Retain => {
                append_selected_invocation_operands(
                    topology,
                    modules,
                    owner,
                    invocation,
                    HirRuntimeCallCalleeDisposition::RuntimeReceiver,
                    pending,
                    followed,
                )?;
                enqueue_attached_content_body_edges(topology, owner, pending, followed);
                Ok(value)
            }
            (
                crate::expr::HirCallInvocationForm::Parenthesized,
                HirRuntimeExpressionProjection::Call { result, callee },
            ) if result == HirRuntimeValueRetention::Retain => {
                append_selected_invocation_operands(
                    topology, modules, owner, invocation, callee, pending, followed,
                )?;
                enqueue_attached_content_body_edges(topology, owner, pending, followed);
                Ok(result)
            }
            _ => Err(
                HirSelectedExpressionInventoryError::InvalidRuntimeCallDisposition {
                    expression: owner,
                },
            ),
        },
    }
}

fn enqueue_attached_content_body_edges(
    topology: &HirProjectEvaluationTopology,
    owner: ExprId,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
) {
    for edge in topology.expression_edges(owner).iter().filter(|edge| {
        matches!(
            edge,
            HirExpressionEvaluationEdge::Expression {
                role: HirExpressionChildRole::DialogueInterpolation { .. }
                    | HirExpressionChildRole::AttachedContentApplication { .. }
                    | HirExpressionChildRole::DialoguePointActionPayload { .. },
                ownership: HirExpressionChildOwnership::Owning,
                ..
            }
        )
    }) {
        pending.push_back(edge.child());
        followed.push(edge.clone());
    }
}

fn append_selected_language_content_operands(
    topology: &HirProjectEvaluationTopology,
    owner: ExprId,
    invocation: &HirCallInvocation,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
) -> Result<(), HirSelectedExpressionInventoryError> {
    let argument_edges = topology
        .expression_edges(owner)
        .iter()
        .filter(|edge| {
            matches!(
                edge,
                HirExpressionEvaluationEdge::Expression {
                    role: HirExpressionChildRole::Argument { .. },
                    ownership: HirExpressionChildOwnership::Owning,
                    ..
                }
            )
        })
        .collect::<Vec<_>>();
    if argument_edges.len() != invocation.arguments().len()
        || argument_edges
            .iter()
            .zip(invocation.arguments())
            .enumerate()
            .any(|(ordinal, (edge, expected))| {
                edge.child() != expected.value()
                    || !matches!(
                        edge,
                        HirExpressionEvaluationEdge::Expression {
                            role: HirExpressionChildRole::Argument { ordinal: actual },
                            ..
                        } if usize::try_from(*actual).ok() == Some(ordinal)
                    )
            })
    {
        return Err(
            HirSelectedExpressionInventoryError::InvalidSelectedCallArguments { expression: owner },
        );
    }
    for edge in argument_edges {
        pending.push_back(edge.child());
        followed.push(edge.clone());
    }
    enqueue_attached_content_body_edges(topology, owner, pending, followed);
    Ok(())
}

fn enqueue_expression_edges(
    topology: &HirProjectEvaluationTopology,
    owner: ExprId,
    pending: &mut VecDeque<ExprId>,
    followed: &mut Vec<HirExpressionEvaluationEdge>,
) {
    for edge in topology.expression_edges(owner).iter().filter(|edge| {
        !matches!(
            edge,
            HirExpressionEvaluationEdge::Expression {
                ownership: HirExpressionChildOwnership::ReferenceOnly,
                ..
            }
        )
    }) {
        pending.push_back(edge.child());
        followed.push(edge.clone());
    }
}

fn validate_selection_topology(
    view: HirAnalysisProjectView<'_>,
    topology: &HirProjectEvaluationTopology,
) -> Result<(), HirSelectedExpressionInventoryError> {
    if topology.package() != view.package() {
        return Err(HirSelectedExpressionInventoryError::TopologyMismatch);
    }
    let modules = view.modules().collect::<Vec<_>>();
    if modules.len() != topology.modules().len()
        || modules.iter().any(|(_, module)| {
            topology
                .module(module.module_id())
                .is_none_or(|entry| entry.snapshot() != module.snapshot_id())
        })
        || topology.modules().iter().any(|entry| {
            !modules
                .iter()
                .any(|(_, module)| module.module_id() == entry.module())
        })
    {
        return Err(HirSelectedExpressionInventoryError::TopologyMismatch);
    }
    Ok(())
}

fn resolve_expression<'project>(
    modules: &BTreeMap<HirModuleId, &'project HirModule>,
    expression: ExprId,
) -> Result<&'project HirExprKind, HirSelectedExpressionInventoryError> {
    modules
        .get(&expression.module())
        .copied()
        .ok_or(HirSelectedExpressionInventoryError::UnknownModule {
            module: expression.module(),
        })?
        .resolve_expr(expression)
        .map(crate::expr::HirExpr::kind)
        .map_err(|_| HirSelectedExpressionInventoryError::UnresolvedExpression { expression })
}
