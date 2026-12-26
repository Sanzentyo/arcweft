//! Generation-bound runtime reachability for one executable final-HIR project.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use thiserror::Error;

#[path = "runtime_semantic_owners/digest.rs"]
mod digest;
#[cfg(test)]
#[path = "runtime_semantic_owners/tests.rs"]
mod tests;
#[path = "runtime_semantic_owners/validation.rs"]
mod validation;

use self::digest::reachability_digest;
use self::validation::validate_roots_and_edges;

use super::{HirAnalysisProjectView, selected_expressions::HirSelectedRuntimeExpressionOwners};
use crate::expr::{HirExprKind, HirExpressionTypeRoot, HirTypeRootDisposition};
use crate::identity::{
    CaptureId, ExprId, HirModuleId, HirSnapshotId, ItemId, LocalId, PatternId, ScopeId, StmtId,
    SyntheticOwner, TypeId,
};
use crate::item::{HirEntryMember, HirItemKind};
use crate::module::HirModule;
use crate::pattern::HirPatternChild;
use crate::scope::HirScopeOwner;
use crate::stmt::HirStatementChild;
use crate::symbol::{
    CallableDeclarationKey, FlowDeclarationId, ImplMethodDeclarationId, ProjectSymbolRevision,
    ProjectSymbolWorldId,
};

use super::{
    HirExpressionTypeRootProjection, HirRuntimeExpressionProjection,
    HirSelectedExpressionInventoryError,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeEmissionMode {
    CheckAll,
    SelectedEntry,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeExecutableOwner {
    Item(ItemId),
    ImplMethod(ImplMethodDeclarationId),
    DeclarationBody {
        declaration: CallableDeclarationKey,
        role: super::HirDeclarationBodyRootRole,
    },
    /// Evaluates an expression value; a callable's latent body is a separate owner.
    Value(ExprId),
    /// Match selector expressions, patterns and arm bindings, excluding arm results.
    MatchSelection(super::HirMatchOwner),
    /// For header, iterator witness and item bindings; the retained body is separate.
    IterationBindings(StmtId),
    /// Executes a checked statement within its accepted lexical owner.
    Statement(StmtId),
    /// Invokes an explicit or implicit callable expression's body.
    CallableBody(ExprId),
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeReachabilitySite {
    Item(ItemId),
    Expression(ExprId),
    Statement(StmtId),
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeReachabilityRootKind {
    CheckedFlow,
    CheckedEntry,
    SelectedEntry,
    CheckedProgram,
    ConstEval,
}

/// Exact standard-trait operation selected by one checked `for` witness.
///
/// This role is owned by final HIR because it is part of runtime dependency
/// reachability, not an authored call expression. Consumers must not infer it
/// from a method name or from the position of a row in a side table.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeIteratorWitnessMethodRole {
    IntoIterator,
    IteratorNext,
}

impl HirRuntimeIteratorWitnessMethodRole {
    pub(crate) const fn digest_tag(self) -> u8 {
        match self {
            Self::IntoIterator => 0,
            Self::IteratorNext => 1,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirRuntimeReachabilityRoot {
    kind: HirRuntimeReachabilityRootKind,
    owner: HirRuntimeExecutableOwner,
}

impl HirRuntimeReachabilityRoot {
    pub const fn new(
        kind: HirRuntimeReachabilityRootKind,
        owner: HirRuntimeExecutableOwner,
    ) -> Self {
        Self { kind, owner }
    }

    pub const fn kind(&self) -> HirRuntimeReachabilityRootKind {
        self.kind
    }

    pub const fn owner(&self) -> &HirRuntimeExecutableOwner {
        &self.owner
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeReachabilityEdgeKind {
    CheckedProjectCall {
        call: ExprId,
        declaration: CallableDeclarationKey,
    },
    /// Retains the latent body of an ordinary named function used as a value.
    /// This edge does not imply that any argument group has been invoked.
    CheckedProjectCallableValue {
        value: ExprId,
        declaration: CallableDeclarationKey,
    },
    /// Retains a checked Flow reference's exact declaration for later transfer.
    CheckedFlowValue {
        value: ExprId,
        declaration: FlowDeclarationId,
    },
    CheckedTraitMethodCall {
        call: ExprId,
        implementation: ItemId,
        method: ImplMethodDeclarationId,
    },
    /// Reaches a selected trait method invoked implicitly by a checked
    /// expression, such as display formatting. The exact member coordinate
    /// comes from semantic selection; the HIR expression need not be a Call.
    CheckedSelectedTraitMethod {
        expression: ExprId,
        implementation: ItemId,
        member: u16,
        method: ImplMethodDeclarationId,
    },
    CheckedIteratorWitnessMethod {
        role: HirRuntimeIteratorWitnessMethodRole,
        implementation: ItemId,
        member: u16,
        method: ImplMethodDeclarationId,
    },
    /// Executes the body and capture scope owned by one checked closure value.
    ///
    /// Closure bodies are executable boundaries: their locals must not enter
    /// the enclosing frame's structural closure. The owning closure expression
    /// therefore reaches its body through this exact checked edge instead of
    /// being reopened by a parent-scope traversal exception.
    CheckedClosureExecution { closure: ExprId },
    CheckedFlowTransfer {
        source: HirRuntimeReachabilitySite,
        declaration: CallableDeclarationKey,
    },
    CheckedEntryBinding {
        entry: ItemId,
        declaration: CallableDeclarationKey,
    },
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum HirRuntimeReachabilityEdgeAuthority {
    ProjectCall(CallableDeclarationKey),
    ProjectCallableValue(CallableDeclarationKey),
    FlowValue(FlowDeclarationId),
    TraitMethodCall(ImplMethodDeclarationId),
    SelectedTraitMethod(ImplMethodDeclarationId),
    IteratorWitnessMethod(HirRuntimeIteratorWitnessMethodRole),
    ClosureExecution,
    FlowTransfer(CallableDeclarationKey),
    EntryBinding(CallableDeclarationKey),
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirRuntimeReachabilityEdge {
    source: HirRuntimeReachabilitySite,
    target: HirRuntimeExecutableOwner,
    kind: HirRuntimeReachabilityEdgeKind,
}

impl HirRuntimeReachabilityEdge {
    pub const fn new(
        source: HirRuntimeReachabilitySite,
        target: HirRuntimeExecutableOwner,
        kind: HirRuntimeReachabilityEdgeKind,
    ) -> Self {
        Self {
            source,
            target,
            kind,
        }
    }

    pub const fn source(&self) -> HirRuntimeReachabilitySite {
        self.source
    }

    pub const fn target(&self) -> &HirRuntimeExecutableOwner {
        &self.target
    }

    pub const fn kind(&self) -> &HirRuntimeReachabilityEdgeKind {
        &self.kind
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirRuntimeReachabilityPath {
    root: HirRuntimeReachabilityRoot,
    steps: Box<[HirRuntimeReachabilityEdge]>,
}

impl HirRuntimeReachabilityPath {
    pub const fn root(&self) -> &HirRuntimeReachabilityRoot {
        &self.root
    }

    pub const fn steps(&self) -> &[HirRuntimeReachabilityEdge] {
        &self.steps
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirRuntimeReachabilityDigest([u8; 32]);

impl HirRuntimeReachabilityDigest {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HirRuntimeReachabilityIdentity {
    module_snapshots: Box<[(HirModuleId, HirSnapshotId)]>,
    symbol_world: ProjectSymbolWorldId,
    symbol_revision: ProjectSymbolRevision,
    mode: HirRuntimeEmissionMode,
    digest: HirRuntimeReachabilityDigest,
}

impl HirRuntimeReachabilityIdentity {
    pub const fn module_snapshots(&self) -> &[(HirModuleId, HirSnapshotId)] {
        &self.module_snapshots
    }

    pub const fn symbol_world(&self) -> &ProjectSymbolWorldId {
        &self.symbol_world
    }

    pub const fn symbol_revision(&self) -> ProjectSymbolRevision {
        self.symbol_revision
    }

    pub const fn mode(&self) -> HirRuntimeEmissionMode {
        self.mode
    }

    pub const fn digest(&self) -> HirRuntimeReachabilityDigest {
        self.digest
    }
}

pub struct HirRuntimeSemanticReachabilityInput {
    mode: HirRuntimeEmissionMode,
    symbol_world: ProjectSymbolWorldId,
    symbol_revision: ProjectSymbolRevision,
    roots: Vec<HirRuntimeReachabilityRoot>,
    edges: Vec<HirRuntimeReachabilityEdge>,
}

impl HirRuntimeSemanticReachabilityInput {
    pub fn try_new(
        mode: HirRuntimeEmissionMode,
        symbol_world: ProjectSymbolWorldId,
        symbol_revision: ProjectSymbolRevision,
        mut roots: Vec<HirRuntimeReachabilityRoot>,
        mut edges: Vec<HirRuntimeReachabilityEdge>,
    ) -> Result<Self, HirRuntimeReachabilityError> {
        roots.sort();
        if let Some(root) = roots
            .windows(2)
            .find_map(|pair| (pair[0] == pair[1]).then(|| pair[0].clone()))
        {
            return Err(HirRuntimeReachabilityError::DuplicateRoot {
                root: Box::new(root),
            });
        }
        edges.sort();
        if let Some(edge) = edges
            .windows(2)
            .find_map(|pair| (pair[0] == pair[1]).then(|| pair[0].clone()))
        {
            return Err(HirRuntimeReachabilityError::DuplicateEdge {
                edge: Box::new(edge),
            });
        }
        let mut iterator_witness_roles = BTreeSet::new();
        for edge in &edges {
            let HirRuntimeReachabilityEdgeKind::CheckedIteratorWitnessMethod { role, .. } =
                &edge.kind
            else {
                continue;
            };
            if !iterator_witness_roles.insert((edge.source, *role)) {
                return Err(
                    HirRuntimeReachabilityError::DuplicateIteratorWitnessMethodRole {
                        site: edge.source,
                        role: *role,
                    },
                );
            }
        }
        let mut authority_targets = BTreeMap::new();
        for edge in &edges {
            let key = (edge.source, edge_authority(&edge.kind));
            if let Some(first) = authority_targets.insert(key, edge.target.clone())
                && first != edge.target
            {
                return Err(HirRuntimeReachabilityError::ConflictingEdge {
                    site: edge.source,
                    first: Box::new(first),
                    second: Box::new(edge.target.clone()),
                });
            }
        }
        for edge in &edges {
            if !edge_kind_matches_source(edge) {
                return Err(HirRuntimeReachabilityError::InvalidEdgeKind {
                    site: edge.source,
                    kind: Box::new(edge.kind.clone()),
                });
            }
        }
        if roots.len() > u32::MAX as usize {
            return Err(HirRuntimeReachabilityError::LimitExceeded {
                family: HirRuntimeReachabilityLimitFamily::Roots,
                actual: roots.len(),
                limit: u32::MAX as usize,
            });
        }
        if edges.len() > u32::MAX as usize {
            return Err(HirRuntimeReachabilityError::LimitExceeded {
                family: HirRuntimeReachabilityLimitFamily::Edges,
                actual: edges.len(),
                limit: u32::MAX as usize,
            });
        }
        Ok(Self {
            mode,
            symbol_world,
            symbol_revision,
            roots,
            edges,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HirRuntimeReachabilityLimitFamily {
    Roots,
    Edges,
    Executables,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum HirRuntimeReachabilityError {
    #[error(transparent)]
    CandidateSelection(#[from] crate::source_index::HirCandidateSelectionError),
    #[error(transparent)]
    CaptureSelection(#[from] super::HirCaptureSelectionError),
    #[error("runtime reachability symbol world does not match the executable project")]
    SymbolWorldMismatch,
    #[error("runtime reachability topology does not lease the exact input and HIR generation")]
    TopologyGenerationMismatch,
    #[error("runtime reachability root references an unknown executable owner")]
    UnknownRoot { owner: HirRuntimeExecutableOwner },
    #[error("runtime reachability root kind does not match its executable owner")]
    InvalidRootKind {
        root: Box<HirRuntimeReachabilityRoot>,
    },
    #[error("runtime reachability edge source is unresolved")]
    UnknownEdgeSource { site: HirRuntimeReachabilitySite },
    #[error("runtime reachability edge target {target:?} is unresolved")]
    UnknownEdgeTarget { target: HirRuntimeExecutableOwner },
    #[error("runtime reachability edge targets a presentation product")]
    PresentationTarget { target: HirRuntimeExecutableOwner },
    #[error("runtime reachability contains a duplicate root")]
    DuplicateRoot {
        root: Box<HirRuntimeReachabilityRoot>,
    },
    #[error("runtime reachability contains a duplicate edge")]
    DuplicateEdge {
        edge: Box<HirRuntimeReachabilityEdge>,
    },
    #[error("runtime reachability repeats one checked iterator-witness method role")]
    DuplicateIteratorWitnessMethodRole {
        site: HirRuntimeReachabilitySite,
        role: HirRuntimeIteratorWitnessMethodRole,
    },
    #[error("runtime reachability contains conflicting edges for one checked source")]
    ConflictingEdge {
        site: HirRuntimeReachabilitySite,
        first: Box<HirRuntimeExecutableOwner>,
        second: Box<HirRuntimeExecutableOwner>,
    },
    #[error("runtime reachability source does not match its edge kind")]
    InvalidEdgeKind {
        site: HirRuntimeReachabilitySite,
        kind: Box<HirRuntimeReachabilityEdgeKind>,
    },
    #[error("runtime reachability edge kind does not match its executable target")]
    InvalidEdgeTarget {
        edge: Box<HirRuntimeReachabilityEdge>,
    },
    #[error("runtime reachability references an unresolved scope")]
    UnresolvedScope { scope: ScopeId },
    #[error("runtime reachability references an unresolved local")]
    UnresolvedLocal { local: LocalId },
    #[error("runtime reachability references an unresolved expression")]
    UnresolvedExpression { expression: ExprId },
    #[error("runtime reachability references an unresolved statement")]
    UnresolvedStatement { statement: StmtId },
    #[error("runtime reachability references an unresolved type")]
    UnresolvedType { ty: TypeId },
    #[error("runtime reachability references an unresolved pattern")]
    UnresolvedPattern { pattern: PatternId },
    #[error("runtime reachability exceeds the accepted graph limit")]
    LimitExceeded {
        family: HirRuntimeReachabilityLimitFamily,
        actual: usize,
        limit: usize,
    },
    #[error("runtime reachability transcript length {actual} exceeds the canonical u64 count")]
    TranscriptLengthOverflow { actual: usize },
    #[error(transparent)]
    SelectedExpressions(#[from] HirSelectedExpressionInventoryError),
    #[error(transparent)]
    TypeRootProjection(#[from] super::HirExpressionTypeRootProjectionError),
}

/// Exact structural/selected semantic owner partition of one reachable
/// executable. Nested closure bodies belong to their own executable row and
/// are therefore absent from the enclosing function row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HirRuntimeExecutableSemanticOwners {
    locals: Box<[LocalId]>,
    expressions: BTreeSet<ExprId>,
    expression_type_owners: BTreeSet<ExprId>,
    expression_children: BTreeMap<ExprId, Box<[ExprId]>>,
    statements: BTreeSet<StmtId>,
    types: BTreeSet<TypeId>,
    patterns: BTreeSet<PatternId>,
    captures: Box<[super::HirSelectedCapture]>,
}

impl HirRuntimeExecutableSemanticOwners {
    pub fn locals(&self) -> impl ExactSizeIterator<Item = LocalId> + '_ {
        self.locals.iter().copied()
    }

    pub fn expressions(&self) -> impl ExactSizeIterator<Item = ExprId> + '_ {
        self.expressions.iter().copied()
    }

    pub fn expression_type_owners(&self) -> impl ExactSizeIterator<Item = ExprId> + '_ {
        self.expression_type_owners.iter().copied()
    }

    pub fn expression_children(&self, owner: ExprId) -> &[ExprId] {
        self.expression_children
            .get(&owner)
            .map_or(&[], Box::as_ref)
    }

    pub fn statements(&self) -> impl ExactSizeIterator<Item = StmtId> + '_ {
        self.statements.iter().copied()
    }

    pub fn types(&self) -> impl ExactSizeIterator<Item = TypeId> + '_ {
        self.types.iter().copied()
    }

    pub fn patterns(&self) -> impl ExactSizeIterator<Item = PatternId> + '_ {
        self.patterns.iter().copied()
    }

    pub fn captures(&self) -> impl ExactSizeIterator<Item = CaptureId> + '_ {
        let mut owners = self
            .captures
            .iter()
            .map(super::HirSelectedCapture::capture)
            .collect::<Vec<_>>();
        owners.sort_unstable();
        owners.into_iter()
    }

    pub const fn capture_plan(&self) -> &[super::HirSelectedCapture] {
        &self.captures
    }
}

pub struct HirRuntimeSemanticReachability<'project> {
    pub(super) project: HirAnalysisProjectView<'project>,
    mode: HirRuntimeEmissionMode,
    roots: Box<[HirRuntimeReachabilityRoot]>,
    edges: Box<[HirRuntimeReachabilityEdge]>,
    reachable_executables: BTreeSet<HirRuntimeExecutableOwner>,
    first_paths: BTreeMap<HirRuntimeExecutableOwner, HirRuntimeReachabilityPath>,
    executable_owners: BTreeMap<HirRuntimeExecutableOwner, HirRuntimeExecutableSemanticOwners>,
    locals: Box<[LocalId]>,
    expressions: BTreeSet<ExprId>,
    expression_type_owners: BTreeSet<ExprId>,
    expression_children: BTreeMap<ExprId, Box<[ExprId]>>,
    statements: BTreeSet<StmtId>,
    types: BTreeSet<TypeId>,
    patterns: BTreeSet<PatternId>,
    captures: BTreeSet<CaptureId>,
    identity: HirRuntimeReachabilityIdentity,
}

/// Exact executable owner partition selected for one closed trait-method use.
/// It retains the original runtime reachability generation while leaving the
/// global root and reachable-executable sets unchanged.
pub struct HirRuntimeSelectedMethodOwners<'project> {
    project: HirAnalysisProjectView<'project>,
    reachability: HirRuntimeReachabilityIdentity,
    executable: HirRuntimeExecutableOwner,
    owners: HirRuntimeExecutableSemanticOwners,
    closures: BTreeMap<ExprId, HirRuntimeExecutableSemanticOwners>,
}

impl HirRuntimeSelectedMethodOwners<'_> {
    pub const fn project(&self) -> HirAnalysisProjectView<'_> {
        self.project
    }

    pub const fn reachability(&self) -> &HirRuntimeReachabilityIdentity {
        &self.reachability
    }

    pub const fn executable(&self) -> &HirRuntimeExecutableOwner {
        &self.executable
    }

    pub const fn owners(&self) -> &HirRuntimeExecutableSemanticOwners {
        &self.owners
    }

    pub fn closure_owners(&self, owner: ExprId) -> Option<&HirRuntimeExecutableSemanticOwners> {
        self.closures.get(&owner)
    }

    pub fn closures(&self) -> impl Iterator<Item = (ExprId, &HirRuntimeExecutableSemanticOwners)> {
        self.closures.iter().map(|(owner, owners)| (*owner, owners))
    }
}

impl HirRuntimeSemanticReachability<'_> {
    pub const fn project(&self) -> HirAnalysisProjectView<'_> {
        self.project
    }

    pub const fn mode(&self) -> HirRuntimeEmissionMode {
        self.mode
    }

    pub const fn identity(&self) -> &HirRuntimeReachabilityIdentity {
        &self.identity
    }

    /// Closes one selected impl-method body without publishing it as a global
    /// runtime root. The caller supplies the same checked expression decisions
    /// used to seal the original generation; sema then classifies this sealed
    /// owner partition under that generation's identity.
    pub fn selected_method_owners(
        &self,
        method: &ImplMethodDeclarationId,
        topology: &super::HirProjectEvaluationTopology,
        mut selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        mut selected_call_edges: impl FnMut(
            ExprId,
        )
            -> Option<super::HirSelectedCallExpressionDisposition>,
        mut selected_select_target: impl FnMut(
            ExprId,
        )
            -> Option<super::HirSelectedSelectTargetDisposition>,
        mut expression_projection: impl FnMut(ExprId) -> Option<HirRuntimeExpressionProjection>,
    ) -> Result<HirRuntimeSelectedMethodOwners<'_>, HirRuntimeReachabilityError> {
        let generation = topology.generation();
        if generation.symbol_world() != self.identity.symbol_world()
            || generation.symbol_revision() != self.identity.symbol_revision()
            || generation.validate_analysis_lease(self.project).is_err()
        {
            return Err(HirRuntimeReachabilityError::TopologyGenerationMismatch);
        }
        let executable = HirRuntimeExecutableOwner::ImplMethod(method.clone());
        let type_roots = self.project.type_root_projection()?;
        let index = StructuralIndex::new(self.project, &type_roots, topology);
        let owners = self.selected_executable_owners(
            &executable,
            &index,
            topology,
            &mut selected_postfix,
            &mut selected_call_edges,
            &mut selected_select_target,
            &mut expression_projection,
        )?;
        let mut closures = BTreeMap::new();
        let mut pending = owners
            .expressions()
            .filter(|owner| {
                index
                    .expression_edges
                    .get(owner)
                    .is_some_and(ExpressionEdges::is_closure)
            })
            .collect::<Vec<_>>();
        while let Some(closure) = pending.pop() {
            if closures.contains_key(&closure) {
                continue;
            }
            let selected = self.selected_executable_owners(
                &HirRuntimeExecutableOwner::CallableBody(closure),
                &index,
                topology,
                &mut selected_postfix,
                &mut selected_call_edges,
                &mut selected_select_target,
                &mut expression_projection,
            )?;
            pending.extend(selected.expressions().filter(|owner| {
                index
                    .expression_edges
                    .get(owner)
                    .is_some_and(ExpressionEdges::is_closure)
            }));
            closures.insert(closure, selected);
        }
        Ok(HirRuntimeSelectedMethodOwners {
            project: self.project,
            reachability: self.identity.clone(),
            executable,
            owners,
            closures,
        })
    }

    fn selected_executable_owners(
        &self,
        executable: &HirRuntimeExecutableOwner,
        index: &StructuralIndex<'_>,
        topology: &super::HirProjectEvaluationTopology,
        selected_postfix: &mut impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: &mut impl FnMut(
            ExprId,
        )
            -> Option<super::HirSelectedCallExpressionDisposition>,
        selected_select_target: &mut impl FnMut(
            ExprId,
        )
            -> Option<super::HirSelectedSelectTargetDisposition>,
        expression_projection: &mut impl FnMut(ExprId) -> Option<HirRuntimeExpressionProjection>,
    ) -> Result<HirRuntimeExecutableSemanticOwners, HirRuntimeReachabilityError> {
        let (mut structural, execution_roots) =
            self.project.close_executable(index, executable, false)?;
        structural.select_regions(topology, selected_postfix)?;
        let captures = if let HirRuntimeExecutableOwner::CallableBody(closure) = executable
            && index
                .expression_edges
                .get(closure)
                .is_some_and(ExpressionEdges::is_closure)
        {
            topology
                .module(closure.module())
                .ok_or(HirRuntimeReachabilityError::UnresolvedExpression {
                    expression: *closure,
                })?
                .select_closure_captures(*closure, &mut *selected_postfix)?
        } else {
            Box::new([])
        };
        let HirSelectedRuntimeExpressionOwners {
            reached,
            typed,
            edges,
        } = self.project.selected_runtime_expression_owners(
            topology,
            &structural.expressions,
            &execution_roots,
            selected_postfix,
            selected_call_edges,
            selected_select_target,
            expression_projection,
        )?;
        let expression_children = reached
            .iter()
            .filter(|owner| {
                execution_roots.contains(owner)
                    || !index
                        .expression_edges
                        .get(owner)
                        .is_some_and(ExpressionEdges::is_closure)
            })
            .map(|owner| {
                let children = edges
                    .get(owner)
                    .into_iter()
                    .flat_map(|edges| edges.iter())
                    .filter_map(|edge| match edge {
                        super::HirExpressionEvaluationEdge::Expression {
                            ownership: crate::expr::HirExpressionChildOwnership::Owning,
                            child,
                            ..
                        } if reached.contains(child) => Some(*child),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                (*owner, children)
            })
            .collect();
        Ok(HirRuntimeExecutableSemanticOwners {
            locals: structural.locals.into_iter().collect(),
            expressions: reached,
            expression_type_owners: typed,
            expression_children,
            statements: structural.statements,
            types: structural.types,
            patterns: structural.patterns,
            captures,
        })
    }

    pub fn roots(&self) -> impl ExactSizeIterator<Item = &HirRuntimeReachabilityRoot> {
        self.roots.iter()
    }

    pub fn edges(&self) -> impl ExactSizeIterator<Item = &HirRuntimeReachabilityEdge> {
        self.edges.iter()
    }

    pub fn reachable_executables(
        &self,
    ) -> impl ExactSizeIterator<Item = &HirRuntimeExecutableOwner> {
        self.reachable_executables.iter()
    }

    pub fn first_path(
        &self,
        owner: &HirRuntimeExecutableOwner,
    ) -> Option<&HirRuntimeReachabilityPath> {
        self.first_paths.get(owner)
    }

    pub fn executable_owners(
        &self,
        owner: &HirRuntimeExecutableOwner,
    ) -> Option<&HirRuntimeExecutableSemanticOwners> {
        self.executable_owners.get(owner)
    }

    pub fn edge_from(
        &self,
        source: HirRuntimeReachabilitySite,
    ) -> impl Iterator<Item = &HirRuntimeReachabilityEdge> {
        self.edges.iter().filter(move |edge| edge.source == source)
    }

    pub fn locals(&self) -> impl ExactSizeIterator<Item = LocalId> + '_ {
        self.locals.iter().copied()
    }

    pub fn patterns(&self) -> impl ExactSizeIterator<Item = PatternId> + '_ {
        self.patterns.iter().copied()
    }

    pub fn expressions(&self) -> impl ExactSizeIterator<Item = ExprId> + '_ {
        self.expressions.iter().copied()
    }

    pub fn statements(&self) -> impl ExactSizeIterator<Item = StmtId> + '_ {
        self.statements.iter().copied()
    }

    pub fn types(&self) -> impl ExactSizeIterator<Item = TypeId> + '_ {
        self.types.iter().copied()
    }

    pub fn captures(&self) -> impl ExactSizeIterator<Item = CaptureId> + '_ {
        self.captures.iter().copied()
    }

    pub fn contains_runtime_owner(&self, owner: &HirRuntimeExecutableOwner) -> bool {
        self.reachable_executables.contains(owner)
    }

    pub fn contains_local(&self, owner: LocalId) -> bool {
        self.locals.binary_search(&owner).is_ok()
    }

    pub fn contains_expression(&self, owner: ExprId) -> bool {
        self.expressions.contains(&owner)
    }

    pub fn contains_statement(&self, owner: StmtId) -> bool {
        self.statements.contains(&owner)
    }

    pub fn contains_type(&self, owner: TypeId) -> bool {
        self.types.contains(&owner)
    }

    pub fn contains_pattern(&self, owner: PatternId) -> bool {
        self.patterns.contains(&owner)
    }

    pub fn contains_capture(&self, owner: CaptureId) -> bool {
        self.captures.contains(&owner)
    }

    pub(super) const fn expression_type_owners(&self) -> &BTreeSet<ExprId> {
        &self.expression_type_owners
    }

    /// Returns the selected owning expression children sealed into this exact
    /// runtime reachability generation.
    pub fn expression_children(&self, owner: ExprId) -> &[ExprId] {
        self.expression_children
            .get(&owner)
            .map_or(&[], Box::as_ref)
    }

    pub fn expression_child_rows(&self) -> impl ExactSizeIterator<Item = (ExprId, &[ExprId])> + '_ {
        self.expression_children
            .iter()
            .map(|(owner, children)| (*owner, children.as_ref()))
    }
}

#[derive(Clone)]
struct ScopeEdges {
    owner: HirScopeOwner,
    children: Box<[ScopeId]>,
    locals: Box<[LocalId]>,
}

#[derive(Default)]
struct ScopedOwners {
    expressions: Vec<ExprId>,
    statements: Vec<StmtId>,
    types: Vec<TypeId>,
    patterns: Vec<PatternId>,
}

/// Structural edges stop at separately executed bodies. Their source
/// expression still belongs to the outer partition as a value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExpressionBoundary {
    Inline,
    Closure,
    Const,
}

struct ExpressionEdges {
    children: Vec<ExprId>,
    types: Vec<HirExpressionTypeRoot>,
    boundary: ExpressionBoundary,
}

impl ExpressionEdges {
    fn is_closure(&self) -> bool {
        self.boundary == ExpressionBoundary::Closure
    }

    fn enters_body(&self, owner: ExprId, active: Option<ExprId>) -> bool {
        self.boundary == ExpressionBoundary::Inline || active == Some(owner)
    }
}

struct StructuralIndex<'projection> {
    topology: &'projection super::HirProjectEvaluationTopology,
    scopes: BTreeMap<ScopeId, ScopeEdges>,
    scope_members: BTreeMap<ScopeId, ScopedOwners>,
    local_types: BTreeMap<LocalId, Option<TypeId>>,
    expression_edges: BTreeMap<ExprId, ExpressionEdges>,
    type_root_projection: &'projection HirExpressionTypeRootProjection,
    statement_edges: BTreeMap<StmtId, Vec<HirStatementChild>>,
    type_edges: BTreeMap<TypeId, Vec<TypeId>>,
    pattern_edges: BTreeMap<PatternId, Vec<HirPatternChild>>,
    owned_scopes: BTreeMap<HirScopeOwner, Vec<ScopeId>>,
}

#[derive(Default)]
struct StructuralOwners {
    locals: BTreeSet<LocalId>,
    expressions: BTreeSet<ExprId>,
    statements: BTreeSet<StmtId>,
    types: BTreeSet<TypeId>,
    patterns: BTreeSet<PatternId>,
    captures: BTreeSet<CaptureId>,
}

impl StructuralOwners {
    fn select_regions(
        &mut self,
        topology: &super::HirProjectEvaluationTopology,
        selected: &mut impl FnMut(ExprId) -> Option<ExprId>,
    ) -> Result<(), HirRuntimeReachabilityError> {
        retain_selected_regions(
            &mut self.expressions,
            SyntheticOwner::Expr,
            topology,
            selected,
        )?;
        retain_selected_regions(
            &mut self.statements,
            SyntheticOwner::Stmt,
            topology,
            selected,
        )?;
        retain_selected_regions(&mut self.types, SyntheticOwner::Type, topology, selected)?;
        retain_selected_regions(
            &mut self.patterns,
            SyntheticOwner::Pattern,
            topology,
            selected,
        )?;
        retain_selected_regions(&mut self.locals, SyntheticOwner::Local, topology, selected)
    }
}

fn retain_selected_regions<T: Copy + Ord>(
    ids: &mut BTreeSet<T>,
    owner: impl Fn(T) -> SyntheticOwner,
    topology: &super::HirProjectEvaluationTopology,
    selected: &mut impl FnMut(ExprId) -> Option<ExprId>,
) -> Result<(), HirRuntimeReachabilityError> {
    let mut retained = BTreeSet::new();
    for id in ids.iter().copied() {
        let owner = owner(id);
        let module = topology
            .module(owner.module())
            .ok_or(HirSelectedExpressionInventoryError::InvalidSelectedGraph)?;
        if module
            .candidate_provenance()
            .selects_region(owner, &mut *selected)?
        {
            retained.insert(id);
        }
    }
    *ids = retained;
    Ok(())
}

#[derive(Clone, Copy)]
enum PendingOwner {
    Scope(ScopeId),
    Local(LocalId),
    Expression(ExprId),
    Statement(StmtId),
    Type(TypeId),
    Pattern(PatternId),
}

impl From<HirStatementChild> for PendingOwner {
    fn from(child: HirStatementChild) -> Self {
        match child {
            HirStatementChild::Expression(owner) => Self::Expression(owner),
            HirStatementChild::Statement(owner) => Self::Statement(owner),
            HirStatementChild::Pattern(owner) => Self::Pattern(owner),
            HirStatementChild::Type(owner) => Self::Type(owner),
            HirStatementChild::Local(owner) => Self::Local(owner),
        }
    }
}

impl From<HirPatternChild> for PendingOwner {
    fn from(child: HirPatternChild) -> Self {
        match child {
            HirPatternChild::Pattern(owner) => Self::Pattern(owner),
            HirPatternChild::Type(owner) => Self::Type(owner),
            HirPatternChild::Local(owner) => Self::Local(owner),
        }
    }
}

#[derive(Default)]
struct HirRuntimeExecutionRoots {
    scopes: Vec<ScopeId>,
    expressions: Vec<ExprId>,
    types: Vec<TypeId>,
    statements: Vec<StmtId>,
    patterns: Vec<PatternId>,
    locals: Vec<LocalId>,
}

impl HirItemKind {
    fn runtime_execution_roots(&self) -> Option<HirRuntimeExecutionRoots> {
        match self {
            Self::Flow(flow) => Some(HirRuntimeExecutionRoots {
                scopes: vec![flow.callable_scope()],
                types: flow.result().authored_type().into_iter().collect(),
                ..HirRuntimeExecutionRoots::default()
            }),
            Self::Function(function) => Some(HirRuntimeExecutionRoots {
                scopes: vec![function.callable_scope()],
                types: function.return_type().into_iter().collect(),
                ..HirRuntimeExecutionRoots::default()
            }),
            Self::Entry(entry) => {
                let mut roots = HirRuntimeExecutionRoots::default();
                for member in entry.members() {
                    match member {
                        HirEntryMember::StateType(binding) | HirEntryMember::EventType(binding) => {
                            roots.types.push(binding.ty());
                        }
                        HirEntryMember::Option(option) => {
                            roots.expressions.extend(option.value().expression());
                        }
                        HirEntryMember::Initializer(_)
                        | HirEntryMember::Reducer(_)
                        | HirEntryMember::Controller(_)
                        | HirEntryMember::Goto(_)
                        | HirEntryMember::Route(_)
                        | HirEntryMember::Error => {}
                    }
                }
                Some(roots)
            }
            Self::Module(_)
            | Self::Use(_)
            | Self::Predicate(_)
            | Self::Proof(_)
            | Self::Trait(_)
            | Self::Impl(_)
            | Self::Enum(_)
            | Self::Struct(_)
            | Self::TypeAlias(_)
            | Self::Resource(_)
            | Self::Character(_)
            | Self::View(_)
            | Self::Action(_)
            | Self::Activity(_)
            | Self::Signal(_)
            | Self::Metric(_)
            | Self::Layer(_)
            | Self::ExternCapability(_)
            | Self::Test(_)
            | Self::Bench(_)
            | Self::Style(_)
            | Self::Error(_) => None,
        }
    }
}

impl<'project> HirAnalysisProjectView<'project> {
    pub fn runtime_semantic_reachability(
        self,
        input: HirRuntimeSemanticReachabilityInput,
        topology: &super::HirProjectEvaluationTopology,
        selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        selected_call_edges: impl FnMut(ExprId) -> Option<super::HirSelectedCallExpressionDisposition>,
        expression_projection: impl FnMut(ExprId) -> Option<HirRuntimeExpressionProjection>,
    ) -> Result<HirRuntimeSemanticReachability<'project>, HirRuntimeReachabilityError> {
        self.runtime_semantic_reachability_with_select_target_disposition(
            input,
            topology,
            selected_postfix,
            selected_call_edges,
            |_| None,
            expression_projection,
        )
    }

    /// Builds runtime reachability using checked static-qualifier decisions
    /// for nominal variant Select expressions.
    #[expect(
        clippy::too_many_lines,
        reason = "one atomic transaction validates the generation, closes structural owners, and records deterministic paths"
    )]
    pub fn runtime_semantic_reachability_with_select_target_disposition(
        self,
        input: HirRuntimeSemanticReachabilityInput,
        topology: &super::HirProjectEvaluationTopology,
        mut selected_postfix: impl FnMut(ExprId) -> Option<ExprId>,
        mut selected_call_edges: impl FnMut(
            ExprId,
        )
            -> Option<super::HirSelectedCallExpressionDisposition>,
        mut selected_select_target: impl FnMut(
            ExprId,
        )
            -> Option<super::HirSelectedSelectTargetDisposition>,
        mut expression_projection: impl FnMut(ExprId) -> Option<HirRuntimeExpressionProjection>,
    ) -> Result<HirRuntimeSemanticReachability<'project>, HirRuntimeReachabilityError> {
        self.validate_reachability_generation(&input, topology)?;
        validate_roots_and_edges(self, &input, topology)?;
        let type_root_projection = self.type_root_projection()?;
        let index = StructuralIndex::new(self, &type_root_projection, topology);
        let mut reachable_executables = BTreeSet::new();
        let mut first_paths = BTreeMap::new();
        let mut executable_owners = BTreeMap::new();
        let mut accepted = StructuralOwners::default();
        let mut expression_type_owners = BTreeSet::new();
        let mut expression_children = BTreeMap::new();
        let mut pending = input
            .roots
            .iter()
            .cloned()
            .map(|root| {
                let owner = root.owner.clone();
                let path = HirRuntimeReachabilityPath {
                    root,
                    steps: Box::new([]),
                };
                (owner, path)
            })
            .collect::<VecDeque<_>>();

        while let Some((owner, path)) = pending.pop_front() {
            if !reachable_executables.insert(owner.clone()) {
                continue;
            }
            first_paths.insert(owner.clone(), path.clone());
            let (mut structural, execution_expression_roots) = self.close_executable(
                &index,
                &owner,
                path.root.kind == HirRuntimeReachabilityRootKind::ConstEval
                    && path.steps.is_empty(),
            )?;
            structural.select_regions(topology, &mut selected_postfix)?;
            let captures = if let HirRuntimeExecutableOwner::CallableBody(closure) = owner
                && index
                    .expression_edges
                    .get(&closure)
                    .is_some_and(ExpressionEdges::is_closure)
            {
                topology
                    .module(closure.module())
                    .ok_or(HirRuntimeReachabilityError::UnresolvedExpression {
                        expression: closure,
                    })?
                    .select_closure_captures(closure, &mut selected_postfix)?
            } else {
                Box::new([])
            };
            structural
                .captures
                .extend(captures.iter().map(super::HirSelectedCapture::capture));
            let HirSelectedRuntimeExpressionOwners {
                reached,
                typed,
                edges,
            } = self.selected_runtime_expression_owners(
                topology,
                &structural.expressions,
                &execution_expression_roots,
                &mut selected_postfix,
                &mut selected_call_edges,
                &mut selected_select_target,
                &mut expression_projection,
            )?;
            let mut selected_children = BTreeMap::new();
            for owner in &reached {
                // A closure expression is a value in its enclosing frame, but
                // its body is a separate executable boundary.  Its enclosing
                // traversal therefore cannot publish a partial child row;
                // the closure execution traversal owns the complete row.
                if !execution_expression_roots.contains(owner)
                    && index
                        .expression_edges
                        .get(owner)
                        .is_some_and(ExpressionEdges::is_closure)
                {
                    continue;
                }
                let children = edges
                    .get(owner)
                    .into_iter()
                    .flat_map(|edges| edges.iter())
                    .filter_map(|edge| match edge {
                        super::HirExpressionEvaluationEdge::Expression {
                            ownership: crate::expr::HirExpressionChildOwnership::Owning,
                            child,
                            ..
                        } if reached.contains(child) => Some(*child),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                selected_children.insert(*owner, children.clone());
                if let Some(previous) = expression_children.insert(*owner, children.clone())
                    && previous != children
                {
                    return Err(HirSelectedExpressionInventoryError::InvalidSelectedGraph.into());
                }
            }
            let executable_row = HirRuntimeExecutableSemanticOwners {
                locals: structural.locals.iter().copied().collect(),
                expressions: reached.clone(),
                expression_type_owners: typed.clone(),
                expression_children: selected_children,
                statements: structural.statements.clone(),
                types: structural.types.clone(),
                patterns: structural.patterns.clone(),
                captures,
            };
            if executable_owners
                .insert(owner.clone(), executable_row)
                .is_some()
            {
                return Err(HirRuntimeReachabilityError::DuplicateRoot {
                    root: Box::new(path.root.clone()),
                });
            }
            expression_type_owners.extend(typed);
            accepted.locals.extend(structural.locals);
            accepted.expressions.extend(reached.iter().copied());
            accepted
                .statements
                .extend(structural.statements.iter().copied());
            accepted.types.extend(structural.types);
            accepted.patterns.extend(structural.patterns);
            accepted.captures.extend(structural.captures);

            for edge in input.edges.iter().filter(|edge| {
                edge_reached_by(&owner, edge.source, &reached, &structural.statements)
            }) {
                let mut steps = path.steps.to_vec();
                steps.push(edge.clone());
                pending.push_back((
                    edge.target.clone(),
                    HirRuntimeReachabilityPath {
                        root: path.root.clone(),
                        steps: steps.into_boxed_slice(),
                    },
                ));
            }
        }

        if reachable_executables.len() > u32::MAX as usize {
            return Err(HirRuntimeReachabilityError::LimitExceeded {
                family: HirRuntimeReachabilityLimitFamily::Executables,
                actual: reachable_executables.len(),
                limit: u32::MAX as usize,
            });
        }

        let module_snapshots = self
            .modules()
            .map(|(_, module)| (module.module_id(), module.snapshot_id()))
            .collect::<Box<[_]>>();
        let locals = accepted.locals.iter().copied().collect::<Box<[_]>>();
        let digest = reachability_digest(
            input.mode,
            &module_snapshots,
            &input.symbol_world,
            input.symbol_revision,
            &input.roots,
            &input.edges,
            &reachable_executables,
            &executable_owners,
            &locals,
            &accepted,
            &expression_type_owners,
            &expression_children,
        )?;
        let identity = HirRuntimeReachabilityIdentity {
            module_snapshots,
            symbol_world: input.symbol_world,
            symbol_revision: input.symbol_revision,
            mode: input.mode,
            digest,
        };
        Ok(HirRuntimeSemanticReachability {
            project: self,
            mode: input.mode,
            roots: input.roots.into_boxed_slice(),
            edges: input.edges.into_boxed_slice(),
            reachable_executables,
            first_paths,
            executable_owners,
            locals,
            expressions: accepted.expressions,
            expression_type_owners,
            expression_children,
            statements: accepted.statements,
            types: accepted.types,
            patterns: accepted.patterns,
            captures: accepted.captures,
            identity,
        })
    }

    fn validate_reachability_generation(
        self,
        input: &HirRuntimeSemanticReachabilityInput,
        topology: &super::HirProjectEvaluationTopology,
    ) -> Result<(), HirRuntimeReachabilityError> {
        if input.symbol_world.package() != self.package() {
            return Err(HirRuntimeReachabilityError::SymbolWorldMismatch);
        }
        let generation = topology.generation();
        if generation.symbol_world() != &input.symbol_world
            || generation.symbol_revision() != input.symbol_revision
            || generation.validate_analysis_lease(self).is_err()
        {
            return Err(HirRuntimeReachabilityError::TopologyGenerationMismatch);
        }
        Ok(())
    }

    fn close_executable(
        self,
        index: &StructuralIndex,
        owner: &HirRuntimeExecutableOwner,
        evaluating_const: bool,
    ) -> Result<(StructuralOwners, Vec<ExprId>), HirRuntimeReachabilityError> {
        let roots = execution_roots(self, index.topology, owner)?;
        let iteration_owner = if let HirRuntimeExecutableOwner::IterationBindings(owner) = owner {
            Some(*owner)
        } else {
            None
        };
        let mut expression_roots = roots.expressions.clone();
        // Statement roots enter the same selected expression traversal as
        // declaration/value roots. Follow statement containers only here;
        // expression child selection remains owned by that traversal.
        let mut statements = roots.statements.clone();
        let mut visited = BTreeSet::new();
        while let Some(statement) = statements.pop() {
            if iteration_owner == Some(statement) {
                continue;
            }
            if !visited.insert(statement) {
                continue;
            }
            let children = index
                .statement_edges
                .get(&statement)
                .ok_or(HirRuntimeReachabilityError::UnresolvedStatement { statement })?;
            for child in children {
                match child {
                    HirStatementChild::Expression(expression) => expression_roots.push(*expression),
                    HirStatementChild::Statement(statement) => statements.push(*statement),
                    HirStatementChild::Pattern(_)
                    | HirStatementChild::Type(_)
                    | HirStatementChild::Local(_) => {}
                }
            }
        }
        expression_roots.sort_unstable();
        expression_roots.dedup();
        let active_body = match owner {
            HirRuntimeExecutableOwner::Value(expression) if evaluating_const => Some(*expression),
            HirRuntimeExecutableOwner::CallableBody(expression) => Some(*expression),
            HirRuntimeExecutableOwner::Value(_)
            | HirRuntimeExecutableOwner::MatchSelection(_)
            | HirRuntimeExecutableOwner::IterationBindings(_)
            | HirRuntimeExecutableOwner::Statement(_)
            | HirRuntimeExecutableOwner::DeclarationBody { .. }
            | HirRuntimeExecutableOwner::Item(_)
            | HirRuntimeExecutableOwner::ImplMethod(_) => None,
        };
        index
            .close(roots, active_body, iteration_owner)
            .map(|owners| (owners, expression_roots))
    }
}

impl<'projection> StructuralIndex<'projection> {
    fn new(
        project: HirAnalysisProjectView<'_>,
        type_root_projection: &'projection HirExpressionTypeRootProjection,
        topology: &'projection super::HirProjectEvaluationTopology,
    ) -> Self {
        let mut index = Self {
            topology,
            scopes: BTreeMap::new(),
            scope_members: BTreeMap::new(),
            local_types: BTreeMap::new(),
            expression_edges: BTreeMap::new(),
            type_root_projection,
            statement_edges: BTreeMap::new(),
            type_edges: BTreeMap::new(),
            pattern_edges: BTreeMap::new(),
            owned_scopes: BTreeMap::new(),
        };
        for (_, module) in project.modules() {
            Self::index_module(&mut index, module);
        }
        index
    }

    fn index_module(index: &mut Self, module: &HirModule) {
        for (owner, scope) in module.scopes() {
            index.scopes.insert(
                owner,
                ScopeEdges {
                    owner: *scope.owner(),
                    children: scope.children().into(),
                    locals: scope.locals().into(),
                },
            );
            index
                .owned_scopes
                .entry(*scope.owner())
                .or_default()
                .push(owner);
        }
        for (owner, local) in module.locals() {
            index.local_types.insert(owner, local.annotation());
        }
        for (owner, expression) in module.expressions() {
            let type_roots = expression.kind().direct_type_roots();
            index
                .scope_members
                .entry(expression.scope())
                .or_default()
                .expressions
                .push(owner);
            index.expression_edges.insert(
                owner,
                ExpressionEdges {
                    children: expression.kind().direct_expression_children(),
                    types: type_roots,
                    boundary: match expression.kind() {
                        HirExprKind::Closure(_) => ExpressionBoundary::Closure,
                        HirExprKind::ComputationBlock(block)
                            if block.kind() == crate::expr::HirComputationBlockKind::Const =>
                        {
                            ExpressionBoundary::Const
                        }
                        _ => ExpressionBoundary::Inline,
                    },
                },
            );
        }
        for (owner, statement) in module.statements() {
            index
                .scope_members
                .entry(statement.scope())
                .or_default()
                .statements
                .push(owner);
            index.statement_edges.insert(
                owner,
                statement
                    .kind()
                    .child_edges()
                    .into_iter()
                    .map(|edge| edge.child())
                    .collect(),
            );
        }
        for (owner, ty) in module.types() {
            if !index.type_root_projection.is_non_runtime(owner) {
                index
                    .scope_members
                    .entry(ty.scope())
                    .or_default()
                    .types
                    .push(owner);
            }
            index
                .type_edges
                .insert(owner, ty.kind().direct_type_children());
        }
        for (owner, pattern) in module.patterns() {
            index
                .scope_members
                .entry(pattern.scope())
                .or_default()
                .patterns
                .push(owner);
            index.pattern_edges.insert(
                owner,
                pattern
                    .kind()
                    .child_edges()
                    .into_iter()
                    .map(|edge| edge.child())
                    .collect(),
            );
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the structural closure exhaustively walks every typed final-HIR owner family"
    )]
    fn close(
        &self,
        roots: HirRuntimeExecutionRoots,
        active_body: Option<ExprId>,
        iteration_owner: Option<StmtId>,
    ) -> Result<StructuralOwners, HirRuntimeReachabilityError> {
        let mut pending = VecDeque::new();
        pending.extend(roots.scopes.into_iter().map(PendingOwner::Scope));
        pending.extend(roots.expressions.into_iter().map(PendingOwner::Expression));
        pending.extend(roots.types.into_iter().map(PendingOwner::Type));
        pending.extend(roots.statements.into_iter().map(PendingOwner::Statement));
        pending.extend(roots.patterns.into_iter().map(PendingOwner::Pattern));
        pending.extend(roots.locals.into_iter().map(PendingOwner::Local));
        let mut owners = StructuralOwners::default();
        let mut scopes = BTreeSet::new();

        while let Some(owner) = pending.pop_front() {
            match owner {
                PendingOwner::Scope(owner) => {
                    if !scopes.insert(owner) {
                        continue;
                    }
                    let edges = self
                        .scopes
                        .get(&owner)
                        .ok_or(HirRuntimeReachabilityError::UnresolvedScope { scope: owner })?;
                    for child in edges.children.iter().copied() {
                        if self.scope_is_inactive_body(child, active_body) {
                            continue;
                        }
                        pending.push_back(PendingOwner::Scope(child));
                    }
                    pending.extend(edges.locals.iter().copied().map(PendingOwner::Local));
                    if let Some(members) = self.scope_members.get(&owner) {
                        pending.extend(
                            members
                                .expressions
                                .iter()
                                .copied()
                                .map(PendingOwner::Expression),
                        );
                        pending.extend(
                            members
                                .statements
                                .iter()
                                .copied()
                                .map(PendingOwner::Statement),
                        );
                        pending.extend(members.types.iter().copied().map(PendingOwner::Type));
                        pending.extend(members.patterns.iter().copied().map(PendingOwner::Pattern));
                    }
                }
                PendingOwner::Local(owner) => {
                    if !owners.locals.insert(owner) {
                        continue;
                    }
                    let ty = self
                        .local_types
                        .get(&owner)
                        .ok_or(HirRuntimeReachabilityError::UnresolvedLocal { local: owner })?;
                    pending.extend(ty.iter().copied().map(PendingOwner::Type));
                }
                PendingOwner::Expression(owner) => {
                    if !owners.expressions.insert(owner) {
                        continue;
                    }
                    let edges = self.expression_edges.get(&owner).ok_or(
                        HirRuntimeReachabilityError::UnresolvedExpression { expression: owner },
                    )?;
                    if edges.enters_body(owner, active_body) {
                        pending
                            .extend(edges.children.iter().copied().map(PendingOwner::Expression));
                        pending.extend(
                            self.owned_scopes
                                .get(&HirScopeOwner::Expr(owner))
                                .into_iter()
                                .flatten()
                                .copied()
                                .map(PendingOwner::Scope),
                        );
                    }
                    pending.extend(
                        edges
                            .types
                            .iter()
                            .filter(|root| {
                                root.disposition() == HirTypeRootDisposition::RuntimeBearing
                            })
                            .map(|root| PendingOwner::Type(root.type_id())),
                    );
                }
                PendingOwner::Statement(owner) => {
                    if !owners.statements.insert(owner) {
                        continue;
                    }
                    if iteration_owner == Some(owner) {
                        continue;
                    }
                    let children = self.statement_edges.get(&owner).ok_or(
                        HirRuntimeReachabilityError::UnresolvedStatement { statement: owner },
                    )?;
                    pending.extend(children.iter().copied().map(PendingOwner::from));
                    pending.extend(
                        self.owned_scopes
                            .get(&HirScopeOwner::Stmt(owner))
                            .into_iter()
                            .flatten()
                            .copied()
                            .map(PendingOwner::Scope),
                    );
                }
                PendingOwner::Type(owner) => {
                    if !owners.types.insert(owner) {
                        continue;
                    }
                    let children = self
                        .type_edges
                        .get(&owner)
                        .ok_or(HirRuntimeReachabilityError::UnresolvedType { ty: owner })?;
                    pending.extend(children.iter().copied().map(PendingOwner::Type));
                }
                PendingOwner::Pattern(owner) => {
                    if !owners.patterns.insert(owner) {
                        continue;
                    }
                    let children = self
                        .pattern_edges
                        .get(&owner)
                        .ok_or(HirRuntimeReachabilityError::UnresolvedPattern { pattern: owner })?;
                    pending.extend(children.iter().copied().map(PendingOwner::from));
                }
            }
        }
        Ok(owners)
    }

    fn scope_is_inactive_body(&self, scope: ScopeId, active_body: Option<ExprId>) -> bool {
        let Some(edges) = self.scopes.get(&scope) else {
            return false;
        };
        let HirScopeOwner::Expr(owner) = edges.owner else {
            return false;
        };
        self.expression_edges
            .get(&owner)
            .is_some_and(|edges| !edges.enters_body(owner, active_body))
    }
}

fn execution_roots(
    project: HirAnalysisProjectView<'_>,
    topology: &super::HirProjectEvaluationTopology,
    owner: &HirRuntimeExecutableOwner,
) -> Result<HirRuntimeExecutionRoots, HirRuntimeReachabilityError> {
    match owner {
        HirRuntimeExecutableOwner::DeclarationBody { declaration, role } => {
            let view = topology.declaration(declaration).map_err(|_| {
                HirRuntimeReachabilityError::UnknownRoot {
                    owner: owner.clone(),
                }
            })?;
            let root = view
                .body()
                .roots()
                .iter()
                .find(|root| root.role() == *role)
                .ok_or_else(|| HirRuntimeReachabilityError::UnknownRoot {
                    owner: owner.clone(),
                })?;
            let mut roots = HirRuntimeExecutionRoots::default();
            roots.expressions.extend(
                view.body()
                    .contract_roots()
                    .iter()
                    .filter_map(super::HirDeclarationContractRoot::runtime_condition),
            );
            if view.body().contract_roots().iter().any(|clause| {
                clause.runtime_condition().is_some()
                    && matches!(
                        clause.role(),
                        super::HirDeclarationContractRootRole::Ensures { .. }
                    )
            }) {
                roots
                    .locals
                    .extend(view.body().paths().locals().filter_map(|(local, _)| {
                        (view.local_origin(local)?.kind()
                            == crate::scope::HirLocalKind::PostconditionResult)
                            .then_some(local)
                    }));
            }
            for edge in root.projection().children() {
                match edge.child() {
                    crate::body_edges::HirBodyChild::Expression(expression) => {
                        roots.expressions.push(expression);
                    }
                    crate::body_edges::HirBodyChild::Statement(statement) => {
                        roots.statements.push(statement);
                    }
                }
            }
            roots
                .patterns
                .extend(view.body().parameter_roots().iter().filter_map(
                    |root| match root.child() {
                        super::HirDeclarationParameterRootChild::Pattern(pattern) => Some(pattern),
                        super::HirDeclarationParameterRootChild::Expression(_) => None,
                    },
                ));
            roots.locals.extend(
                view.body()
                    .attached_content_roots()
                    .iter()
                    .filter_map(|root| match root.child() {
                        super::HirDeclarationAttachedContentRootChild::Binding(local) => {
                            Some(local)
                        }
                        super::HirDeclarationAttachedContentRootChild::Default(_) => None,
                    }),
            );
            Ok(roots)
        }
        HirRuntimeExecutableOwner::Statement(statement) => {
            let module = project
                .modules()
                .find_map(|(_, module)| {
                    (module.module_id() == statement.module()).then_some(module.as_ref())
                })
                .ok_or_else(|| HirRuntimeReachabilityError::UnknownRoot {
                    owner: owner.clone(),
                })?;
            module.resolve_stmt(*statement).map_err(|_| {
                HirRuntimeReachabilityError::UnknownRoot {
                    owner: owner.clone(),
                }
            })?;
            Ok(HirRuntimeExecutionRoots {
                statements: vec![*statement],
                ..HirRuntimeExecutionRoots::default()
            })
        }
        HirRuntimeExecutableOwner::IterationBindings(owner) => {
            let module = project
                .modules()
                .find(|(_, module)| module.module_id() == owner.module())
                .map(|(_, module)| module)
                .ok_or_else(|| HirRuntimeReachabilityError::UnknownRoot {
                    owner: HirRuntimeExecutableOwner::IterationBindings(*owner),
                })?;
            let statement = module.resolve_stmt(*owner).map_err(|_| {
                HirRuntimeReachabilityError::UnresolvedStatement { statement: *owner }
            })?;
            let crate::stmt::HirStmtKind::For(iteration) = statement.kind() else {
                return Err(HirRuntimeReachabilityError::UnknownRoot {
                    owner: HirRuntimeExecutableOwner::IterationBindings(*owner),
                });
            };
            Ok(HirRuntimeExecutionRoots {
                statements: vec![*owner],
                expressions: vec![
                    iteration.source(),
                    iteration.iterator(),
                    iteration.next_value(),
                ],
                patterns: vec![iteration.pattern()],
                locals: iteration.locals().to_vec(),
                ..HirRuntimeExecutionRoots::default()
            })
        }
        HirRuntimeExecutableOwner::MatchSelection(owner) => {
            let module = project
                .modules()
                .find_map(|(_, module)| {
                    (module.module_id() == owner.module()).then_some(module.as_ref())
                })
                .ok_or_else(|| HirRuntimeReachabilityError::UnknownRoot {
                    owner: HirRuntimeExecutableOwner::MatchSelection(*owner),
                })?;
            let matched =
                owner
                    .resolve(module)
                    .map_err(|_| HirRuntimeReachabilityError::UnknownRoot {
                        owner: HirRuntimeExecutableOwner::MatchSelection(*owner),
                    })?;
            Ok(HirRuntimeExecutionRoots {
                expressions: std::iter::once(matched.scrutinee())
                    .chain(matched.arms().filter_map(|arm| arm.guard()))
                    .collect(),
                patterns: matched.arms().map(|arm| arm.pattern()).collect(),
                locals: matched
                    .arms()
                    .flat_map(|arm| arm.locals().iter().copied())
                    .collect(),
                ..HirRuntimeExecutionRoots::default()
            })
        }
        HirRuntimeExecutableOwner::Value(owner) => {
            let module = project
                .modules()
                .find_map(|(_, module)| {
                    (module.module_id() == owner.module()).then_some(module.as_ref())
                })
                .ok_or(HirRuntimeReachabilityError::UnresolvedExpression { expression: *owner })?;
            module.resolve_expr(*owner).map_err(|_| {
                HirRuntimeReachabilityError::UnresolvedExpression { expression: *owner }
            })?;
            Ok(HirRuntimeExecutionRoots {
                expressions: vec![*owner],
                ..HirRuntimeExecutionRoots::default()
            })
        }
        HirRuntimeExecutableOwner::Item(owner) => {
            let kind = resolve_item_kind(project, *owner).ok_or({
                HirRuntimeReachabilityError::UnknownRoot {
                    owner: HirRuntimeExecutableOwner::Item(*owner),
                }
            })?;
            if matches!(kind, HirItemKind::View(_) | HirItemKind::Style(_)) {
                return Err(HirRuntimeReachabilityError::PresentationTarget {
                    target: HirRuntimeExecutableOwner::Item(*owner),
                });
            }
            kind.runtime_execution_roots()
                .ok_or(HirRuntimeReachabilityError::UnknownRoot {
                    owner: HirRuntimeExecutableOwner::Item(*owner),
                })
        }
        HirRuntimeExecutableOwner::CallableBody(owner) => {
            let module = project
                .modules()
                .find_map(|(_, module)| {
                    (module.module_id() == owner.module()).then_some(module.as_ref())
                })
                .ok_or(HirRuntimeReachabilityError::UnresolvedExpression { expression: *owner })?;
            let expression = module.resolve_expr(*owner).map_err(|_| {
                HirRuntimeReachabilityError::UnresolvedExpression { expression: *owner }
            })?;
            Ok(match expression.kind() {
                HirExprKind::Closure(closure) => HirRuntimeExecutionRoots {
                    scopes: vec![closure.scope()],
                    expressions: vec![closure.body()],
                    ..HirRuntimeExecutionRoots::default()
                },
                _ => HirRuntimeExecutionRoots {
                    expressions: vec![*owner],
                    ..HirRuntimeExecutionRoots::default()
                },
            })
        }
        HirRuntimeExecutableOwner::ImplMethod(method) => impl_method_roots(project, method),
    }
}

fn impl_method_roots(
    project: HirAnalysisProjectView<'_>,
    method: &ImplMethodDeclarationId,
) -> Result<HirRuntimeExecutionRoots, HirRuntimeReachabilityError> {
    let (_, function) = project
        .module(method.implementation().module())
        .and_then(|module| method.resolve_in(module))
        .ok_or_else(|| HirRuntimeReachabilityError::UnknownRoot {
            owner: HirRuntimeExecutableOwner::ImplMethod(method.clone()),
        })?;
    Ok(HirRuntimeExecutionRoots {
        scopes: vec![function.callable_scope()],
        types: function.return_type().into_iter().collect(),
        ..HirRuntimeExecutionRoots::default()
    })
}

fn resolve_item_kind(project: HirAnalysisProjectView<'_>, owner: ItemId) -> Option<&HirItemKind> {
    project
        .modules()
        .find_map(|(_, module)| (module.module_id() == owner.module()).then_some(module.as_ref()))?
        .resolve_item(owner)
        .ok()
        .map(crate::item::HirItem::kind)
}

fn edge_kind_matches_source(edge: &HirRuntimeReachabilityEdge) -> bool {
    match (&edge.source, &edge.kind) {
        (
            HirRuntimeReachabilitySite::Expression(source),
            HirRuntimeReachabilityEdgeKind::CheckedProjectCall { call, .. }
            | HirRuntimeReachabilityEdgeKind::CheckedTraitMethodCall { call, .. },
        ) => source == call,
        (
            HirRuntimeReachabilitySite::Expression(source),
            HirRuntimeReachabilityEdgeKind::CheckedSelectedTraitMethod { expression, .. },
        ) => source == expression,
        (
            HirRuntimeReachabilitySite::Expression(source),
            HirRuntimeReachabilityEdgeKind::CheckedProjectCallableValue { value, .. }
            | HirRuntimeReachabilityEdgeKind::CheckedFlowValue { value, .. },
        ) => source == value,
        (
            HirRuntimeReachabilitySite::Statement(_),
            HirRuntimeReachabilityEdgeKind::CheckedIteratorWitnessMethod { .. },
        ) => true,
        (
            HirRuntimeReachabilitySite::Expression(source),
            HirRuntimeReachabilityEdgeKind::CheckedClosureExecution { closure },
        ) => source == closure,
        (
            source,
            HirRuntimeReachabilityEdgeKind::CheckedFlowTransfer {
                source: transfer, ..
            },
        ) => source == transfer,
        (
            HirRuntimeReachabilitySite::Item(owner),
            HirRuntimeReachabilityEdgeKind::CheckedEntryBinding { entry, .. },
        ) => owner == entry,
        _ => false,
    }
}

fn edge_authority(kind: &HirRuntimeReachabilityEdgeKind) -> HirRuntimeReachabilityEdgeAuthority {
    match kind {
        HirRuntimeReachabilityEdgeKind::CheckedProjectCall { declaration, .. } => {
            HirRuntimeReachabilityEdgeAuthority::ProjectCall(declaration.clone())
        }
        HirRuntimeReachabilityEdgeKind::CheckedProjectCallableValue { declaration, .. } => {
            HirRuntimeReachabilityEdgeAuthority::ProjectCallableValue(declaration.clone())
        }
        HirRuntimeReachabilityEdgeKind::CheckedFlowValue { declaration, .. } => {
            HirRuntimeReachabilityEdgeAuthority::FlowValue(declaration.clone())
        }
        HirRuntimeReachabilityEdgeKind::CheckedTraitMethodCall { method, .. } => {
            HirRuntimeReachabilityEdgeAuthority::TraitMethodCall(method.clone())
        }
        HirRuntimeReachabilityEdgeKind::CheckedSelectedTraitMethod { method, .. } => {
            HirRuntimeReachabilityEdgeAuthority::SelectedTraitMethod(method.clone())
        }
        HirRuntimeReachabilityEdgeKind::CheckedIteratorWitnessMethod { role, .. } => {
            HirRuntimeReachabilityEdgeAuthority::IteratorWitnessMethod(*role)
        }
        HirRuntimeReachabilityEdgeKind::CheckedClosureExecution { .. } => {
            HirRuntimeReachabilityEdgeAuthority::ClosureExecution
        }
        HirRuntimeReachabilityEdgeKind::CheckedFlowTransfer { declaration, .. } => {
            HirRuntimeReachabilityEdgeAuthority::FlowTransfer(declaration.clone())
        }
        HirRuntimeReachabilityEdgeKind::CheckedEntryBinding { declaration, .. } => {
            HirRuntimeReachabilityEdgeAuthority::EntryBinding(declaration.clone())
        }
    }
}

fn edge_reached_by(
    owner: &HirRuntimeExecutableOwner,
    source: HirRuntimeReachabilitySite,
    expressions: &BTreeSet<ExprId>,
    statements: &BTreeSet<StmtId>,
) -> bool {
    match source {
        HirRuntimeReachabilitySite::Item(item) => {
            matches!(owner, HirRuntimeExecutableOwner::Item(owner) if *owner == item)
        }
        HirRuntimeReachabilitySite::Expression(expression) => expressions.contains(&expression),
        HirRuntimeReachabilitySite::Statement(statement) => statements.contains(&statement),
    }
}
