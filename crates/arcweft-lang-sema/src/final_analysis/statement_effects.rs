//! Bottom-up final execution-effect authority for expressions and statements.
//!
//! The seal consumes the selected final-HIR graph after call sealing. It
//! replaces every prepared expression row with its complete effect fold and
//! constructs each checked statement exactly once from typed child/body
//! edges. Scope membership and source placement never participate.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use arcweft_lang_hir::{
    body_edges::{HirBodyChild, HirBodyProjection},
    expr::{
        HirComputationBlockKind, HirExprKind, HirExpressionChildOwnership, HirExpressionChildRole,
        HirExpressionOwnedBodyRole, HirExpressionOwnedChild,
    },
    identity::{ExprId, HirModuleId, StmtId, SyntheticOwner},
    module::HirModule,
    project::{
        HirDeclarationBodyTopology, HirDeclarationEvaluationPhase,
        HirDeclarationParameterRootChild, HirExpressionEvaluationEdge,
        HirProjectEvaluationTopology,
    },
    source_index::{HirExprSourceRole, HirSourcePresence, HirSourceQuery, HirSourceSite},
    stmt::{HirStatementBodyRole, HirStatementChild, HirStatementChildRole, HirStmtKind},
    symbol::CallableDeclarationKey,
};

use crate::{
    callable::{CallTargetFacts, CheckedCallableCatalog, CheckedCallableDeclaration},
    effect_row::{DecisionControl, DecisionWork, EffectRow},
    effects::{EffectId, EffectSet},
};

use super::execution_regions::{CheckedExecutionBodyOwner, CheckedExecutionOperation};
use super::{
    CheckedExpression, CheckedStatement, CheckedStatementPayload, FinalSemanticAnalysisControl,
    FinalSemanticAnalysisError, PreparedExpressionFact, PreparedStatementPayload,
    match_edges::CheckedSelectedExpressionGraph,
};

/// Selected call execution row used by the existing effect/eager fold. A
/// required place receiver is authenticated as addressable by the expression
/// fact before it becomes a Place edge; computed operands remain values.
#[derive(Clone, Debug)]
pub(crate) struct PreparedCallExecutionRow {
    pub(crate) effects: Option<EffectRow>,
    pub(crate) receiver: Option<PreparedCallReceiverEvaluation>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PreparedCallReceiverEvaluation {
    Value(ExprId),
    Place(ExprId),
}

/// One typed execution fold before final project-call rows are closed.
#[derive(Clone, Debug)]
struct PreparedExecutionEffectRow {
    effects: EffectRow,
    line_effect_expressions: BTreeSet<ExprId>,
    deferred_line_effects: Option<Box<PreparedLineEffects>>,
    source: Option<CheckedExecutionOperation>,
    children: BTreeSet<CheckedExecutionOperation>,
    expressions: BTreeSet<ExprId>,
    statements: BTreeSet<StmtId>,
    direct_suspension: bool,
    requires_flow: bool,
}

impl Default for PreparedExecutionEffectRow {
    fn default() -> Self {
        Self {
            effects: EffectRow::closed(EffectSet::new()),
            line_effect_expressions: BTreeSet::new(),
            deferred_line_effects: None,
            source: None,
            children: BTreeSet::new(),
            expressions: BTreeSet::new(),
            statements: BTreeSet::new(),
            direct_suspension: false,
            requires_flow: false,
        }
    }
}

/// Effects of a scheduled body are retained for a dialogue's permission
/// check without making its expressions eager inputs of the scheduling frame.
#[derive(Clone, Debug)]
struct PreparedLineEffects {
    effects: EffectRow,
    expressions: BTreeSet<ExprId>,
}

impl PreparedLineEffects {
    fn union_with(
        &mut self,
        other: &Self,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        self.effects = union_effect_rows(&self.effects, &other.effects, control)?;
        self.expressions.extend(other.expressions.iter().copied());
        Ok(())
    }
}

fn body_projection_has_selected_owner(
    projection: &HirBodyProjection,
    mut contains: impl FnMut(HirBodyChild) -> bool,
) -> bool {
    projection
        .children()
        .iter()
        .any(|edge| contains(edge.child()))
}

/// A closed execution node from the exact eager selected/body fold. Direct
/// edges retain shared subtrees without storing each transitive inventory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedExecutableSuspensionRow {
    children: Box<[CheckedExecutionOperation]>,
    suspension: super::CheckedSuspensionRole,
    control: super::CheckedExecutableControlRole,
}

impl PreparedExecutableSuspensionRow {
    pub(crate) fn new(
        children: Box<[CheckedExecutionOperation]>,
        suspension: super::CheckedSuspensionRole,
        control: super::CheckedExecutableControlRole,
    ) -> Self {
        Self {
            children,
            suspension,
            control,
        }
    }

    pub(crate) fn children(&self) -> &[CheckedExecutionOperation] {
        &self.children
    }

    pub(crate) const fn suspension(&self) -> super::CheckedSuspensionRole {
        self.suspension
    }

    pub(crate) const fn control(&self) -> super::CheckedExecutableControlRole {
        self.control
    }
}

impl PreparedExecutionEffectRow {
    fn effect_expressions(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.expressions
            .union(&self.line_effect_expressions)
            .copied()
    }

    fn defer_line_effects(
        &mut self,
        child: &Self,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let mut deferred = PreparedLineEffects {
            effects: child.effects.clone(),
            expressions: child.effect_expressions().collect(),
        };
        if let Some(nested) = &child.deferred_line_effects {
            deferred.union_with(nested, control)?;
        }
        match &mut self.deferred_line_effects {
            Some(owned) => owned.union_with(&deferred, control),
            empty @ None => {
                *empty = Some(Box::new(deferred));
                Ok(())
            }
        }
    }

    fn require_line_effects(
        &mut self,
        child: &Self,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        self.effects = union_effect_rows(&self.effects, &child.effects, control)?;
        self.line_effect_expressions
            .extend(child.effect_expressions());
        if let Some(deferred) = &child.deferred_line_effects {
            self.effects = union_effect_rows(&self.effects, &deferred.effects, control)?;
            self.line_effect_expressions
                .extend(deferred.expressions.iter().copied());
        }
        Ok(())
    }

    fn place(owner: ExprId) -> Self {
        Self {
            source: Some(CheckedExecutionOperation::Place(owner)),
            expressions: BTreeSet::from([owner]),
            ..Self::default()
        }
    }
    fn union_with(
        &mut self,
        other: &Self,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        self.union_dependency(other, control)?;
        if let Some(source) = &other.source {
            self.children.insert(source.clone());
        } else {
            self.children.extend(other.children.iter().cloned());
        }
        Ok(())
    }

    /// Cleanup still contributes effects and suspension obligations. Its
    /// body executes in the captured cleanup frame, so its local reads are
    /// not fresh eager inputs of the frame that creates the registration.
    fn union_dependency(
        &mut self,
        other: &Self,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        self.effects = union_effect_rows(&self.effects, &other.effects, control)?;
        self.line_effect_expressions
            .extend(other.line_effect_expressions.iter().copied());
        if let Some(deferred) = &other.deferred_line_effects {
            match &mut self.deferred_line_effects {
                Some(owned) => owned.union_with(deferred, control)?,
                empty @ None => *empty = Some(deferred.clone()),
            }
        }
        self.expressions.extend(other.expressions.iter().copied());
        self.statements.extend(other.statements.iter().copied());
        self.direct_suspension |= other.direct_suspension;
        self.requires_flow |= other.requires_flow;
        Ok(())
    }
}

struct EffectRowUnionControl<'a>(FinalSemanticAnalysisControl<'a>);

impl DecisionControl for EffectRowUnionControl<'_> {
    type Error = FinalSemanticAnalysisError;

    fn charge(&mut self, _: DecisionWork) -> Result<(), Self::Error> {
        self.0.check()
    }
}

pub(crate) fn union_effect_rows(
    left: &EffectRow,
    right: &EffectRow,
    control: FinalSemanticAnalysisControl<'_>,
) -> Result<EffectRow, FinalSemanticAnalysisError> {
    left.union(right, &mut EffectRowUnionControl(control))
}

/// One latent closure body and its exact selected expression inventory.
#[derive(Debug)]
pub(crate) struct PreparedClosureExecutionEffectRow {
    owner: ExprId,
    row: PreparedExecutionEffectRow,
}

impl PreparedClosureExecutionEffectRow {
    pub(crate) const fn requires_flow(&self) -> bool {
        self.row.requires_flow
    }

    pub(crate) fn effect_expressions(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.row.effect_expressions()
    }
    pub(crate) const fn owner(&self) -> ExprId {
        self.owner
    }

    pub(crate) const fn effects(&self) -> &EffectRow {
        &self.row.effects
    }

    pub(crate) const fn direct_suspension(&self) -> bool {
        self.row.direct_suspension
    }

    pub(crate) fn expressions(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.row.expressions.iter().copied()
    }
}

/// Typed, selected-graph execution rows used to close callable contracts.
/// This is private preparation; final publication independently recomputes
/// the same roots from sealed calls and compares their complete rows.
#[derive(Debug)]
pub(crate) struct PreparedExecutionEffectCatalog {
    bodies: BTreeMap<Arc<CheckedExecutionBodyOwner>, PreparedExecutionEffectRow>,
    expression_rows: BTreeMap<ExprId, PreparedExecutionEffectRow>,
    statement_rows: BTreeMap<StmtId, PreparedExecutionEffectRow>,
    iteration_rows: BTreeMap<StmtId, PreparedExecutionEffectRow>,
    declarations: BTreeMap<CallableDeclarationKey, PreparedExecutionEffectRow>,
    items: BTreeMap<arcweft_lang_hir::identity::ItemId, PreparedExecutionEffectRow>,
    closures: BTreeMap<CallableDeclarationKey, Box<[PreparedClosureExecutionEffectRow]>>,
}

impl PreparedExecutionEffectCatalog {
    pub(crate) fn declaration_requires_flow(&self, declaration: &CallableDeclarationKey) -> bool {
        self.declarations
            .get(declaration)
            .is_some_and(|row| row.requires_flow)
    }
    pub(crate) fn expression_execution_rows(
        &self,
    ) -> impl Iterator<
        Item = (
            ExprId,
            bool,
            &BTreeSet<ExprId>,
            &BTreeSet<CheckedExecutionOperation>,
            bool,
        ),
    > + '_ {
        self.expression_rows.iter().map(|(owner, row)| {
            (
                *owner,
                row.direct_suspension,
                &row.expressions,
                &row.children,
                row.requires_flow,
            )
        })
    }

    pub(crate) fn body_execution_rows(
        &self,
    ) -> impl Iterator<
        Item = (
            Arc<CheckedExecutionBodyOwner>,
            bool,
            &BTreeSet<ExprId>,
            &BTreeSet<CheckedExecutionOperation>,
            bool,
        ),
    > + '_ {
        self.bodies.iter().map(|(owner, row)| {
            (
                owner.clone(),
                row.direct_suspension,
                &row.expressions,
                &row.children,
                row.requires_flow,
            )
        })
    }

    pub(crate) fn statement_execution_rows(
        &self,
    ) -> impl Iterator<
        Item = (
            StmtId,
            bool,
            &BTreeSet<ExprId>,
            &BTreeSet<CheckedExecutionOperation>,
            bool,
        ),
    > + '_ {
        self.statement_rows.iter().map(|(&owner, row)| {
            (
                owner,
                row.direct_suspension,
                &row.expressions,
                &row.children,
                row.requires_flow,
            )
        })
    }
    pub(crate) fn iteration_execution_rows(
        &self,
    ) -> impl Iterator<
        Item = (
            StmtId,
            bool,
            &BTreeSet<ExprId>,
            &BTreeSet<CheckedExecutionOperation>,
            bool,
        ),
    > + '_ {
        self.iteration_rows.iter().map(|(&owner, row)| {
            (
                owner,
                row.direct_suspension,
                &row.expressions,
                &row.children,
                row.requires_flow,
            )
        })
    }
    pub(crate) fn declaration_effects(
        &self,
        declaration: &CallableDeclarationKey,
    ) -> Option<&EffectRow> {
        self.declarations.get(declaration).map(|row| &row.effects)
    }

    pub(crate) fn declaration_expressions(
        &self,
        declaration: &CallableDeclarationKey,
    ) -> Option<impl Iterator<Item = ExprId> + '_> {
        self.declarations
            .get(declaration)
            .map(|row| row.expressions.iter().copied())
    }

    pub(crate) fn declaration_effect_expressions(
        &self,
        declaration: &CallableDeclarationKey,
    ) -> Option<impl Iterator<Item = ExprId> + '_> {
        self.declarations
            .get(declaration)
            .map(PreparedExecutionEffectRow::effect_expressions)
    }

    pub(crate) fn declaration_direct_suspension(
        &self,
        declaration: &CallableDeclarationKey,
    ) -> Option<bool> {
        self.declarations
            .get(declaration)
            .map(|row| row.direct_suspension)
    }

    pub(crate) fn item_effects(
        &self,
        item: arcweft_lang_hir::identity::ItemId,
    ) -> Option<&EffectRow> {
        self.items.get(&item).map(|row| &row.effects)
    }

    pub(crate) fn item_owners(
        &self,
    ) -> impl Iterator<Item = arcweft_lang_hir::identity::ItemId> + '_ {
        self.items.keys().copied()
    }

    pub(crate) fn item_effect_expressions(
        &self,
        item: arcweft_lang_hir::identity::ItemId,
    ) -> Option<impl Iterator<Item = ExprId> + '_> {
        self.items
            .get(&item)
            .map(PreparedExecutionEffectRow::effect_expressions)
    }

    pub(crate) fn replace_item_effects(
        &mut self,
        item: arcweft_lang_hir::identity::ItemId,
        effects: EffectRow,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let row = self
            .items
            .get_mut(&item)
            .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
        row.effects = effects;
        Ok(())
    }

    pub(crate) fn closures(
        &self,
        declaration: &CallableDeclarationKey,
    ) -> &[PreparedClosureExecutionEffectRow] {
        self.closures.get(declaration).map_or(&[], Box::as_ref)
    }

    pub(crate) fn closure(&self, owner: ExprId) -> Option<&PreparedClosureExecutionEffectRow> {
        self.closures
            .values()
            .flat_map(|rows| rows.iter())
            .find(|row| row.owner == owner)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PreparedExecutionEffectInput<'a> {
    pub(crate) modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    pub(crate) topology: &'a HirProjectEvaluationTopology,
    pub(crate) selected: &'a CheckedSelectedExpressionGraph,
    pub(crate) call_effects: &'a BTreeMap<ExprId, PreparedCallExecutionRow>,
    pub(crate) expressions: &'a [(ExprId, PreparedExpressionFact)],
    pub(crate) statements: &'a [(StmtId, PreparedStatementPayload)],
    pub(crate) control: FinalSemanticAnalysisControl<'a>,
}

/// Folds the exact selected expression and typed statement/body edges before
/// call-row closure. No lexical-scope membership scan participates.
pub(crate) fn prepare_execution_effects(
    input: PreparedExecutionEffectInput<'_>,
) -> Result<PreparedExecutionEffectCatalog, FinalSemanticAnalysisError> {
    PreparedExecutionEffectSealer::new(input)?.seal()
}

#[derive(Clone, Copy)]
pub(crate) struct PreparedDeclarationExecutionEffectInput<'a> {
    pub(crate) modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    pub(crate) topology: &'a HirProjectEvaluationTopology,
    pub(crate) selected: &'a arcweft_lang_hir::project::HirSelectedDeclarationExpressionGraph,
    pub(crate) call_effects: &'a BTreeMap<ExprId, PreparedCallExecutionRow>,
    pub(crate) expressions: &'a [(ExprId, PreparedExpressionFact)],
    pub(crate) statements: &'a [(StmtId, PreparedStatementPayload)],
    pub(crate) control: FinalSemanticAnalysisControl<'a>,
}

/// Runs the same typed execution fold for a completed declaration prerequisite.
/// Its result remains private graph evidence until final project validation.
pub(crate) fn prepare_declaration_execution_effects(
    input: PreparedDeclarationExecutionEffectInput<'_>,
) -> Result<PreparedExecutionEffectCatalog, FinalSemanticAnalysisError> {
    let declaration = input.selected.declaration().clone();
    PreparedExecutionEffectSealer::from_facts(
        input.modules,
        input.topology,
        PreparedEffectSelection::Declaration(input.selected),
        input.call_effects,
        input.expressions,
        input.statements,
        input.control,
    )?
    .seal_declaration(&declaration)
}

/// A checked expression body may need its complete row while its enclosing
/// callable value is still being inferred. The source lends existing facts
/// and HIR-selected edges; the execution fold below remains the authority.
pub(crate) trait PreparedExpressionEffectSource {
    fn enter_effect_owner(&self) -> Result<(), FinalSemanticAnalysisError>;
    fn expression(&self, owner: ExprId) -> Option<&PreparedExpressionFact>;
    fn expression_edges(
        &self,
        owner: ExprId,
    ) -> Result<Box<[HirExpressionEvaluationEdge]>, FinalSemanticAnalysisError>;
    fn statement(
        &self,
        owner: StmtId,
    ) -> Result<PreparedStatementPayload, FinalSemanticAnalysisError>;
}

pub(crate) fn prepare_expression_body_effects<'a>(
    modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    topology: &'a HirProjectEvaluationTopology,
    source: &'a dyn PreparedExpressionEffectSource,
    call_effects: &'a BTreeMap<ExprId, PreparedCallExecutionRow>,
    owner: ExprId,
    control: FinalSemanticAnalysisControl<'a>,
) -> Result<EffectRow, FinalSemanticAnalysisError> {
    PreparedExecutionEffectSealer::from_facts(
        modules,
        topology,
        PreparedEffectSelection::ExpressionBody(source),
        call_effects,
        &[],
        &[],
        control,
    )?
    .seal_expression(owner)
    .map(|row| row.effects)
}

/// Definite contributions of already checked declaration members. Each comes
/// from a complete execution fold of that member. An unavailable member
/// supplies no evidence, so this value can disprove a bound but cannot close
/// a declaration or authorize a callable application.
pub(crate) struct KnownDeclarationEffects(EffectSet);

impl KnownDeclarationEffects {
    pub(crate) fn exceeds<C: crate::effect_row::DecisionControl>(
        self,
        permitted: &EffectRow,
        work: &mut C,
    ) -> Result<bool, C::Error> {
        Ok(!EffectRow::closed(self.0).is_covered_by(permitted, work)?)
    }
}

pub(crate) fn known_declaration_effects<'a>(
    modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    topology: &'a HirProjectEvaluationTopology,
    source: &'a dyn PreparedExpressionEffectSource,
    call_effects: &'a BTreeMap<ExprId, PreparedCallExecutionRow>,
    declaration: &CallableDeclarationKey,
    control: FinalSemanticAnalysisControl<'a>,
) -> Result<KnownDeclarationEffects, FinalSemanticAnalysisError> {
    let topology_body = topology
        .declaration(declaration)
        .map_err(|_| FinalSemanticAnalysisError::InvalidCallableOwner)?;
    let mut known = EffectSet::new();
    let mut collect = |child| {
        control.check()?;
        // A failed fold may have entered several execution owners. Isolate
        // each member so its unfinished traversal cannot affect the others.
        let mut sealer = PreparedExecutionEffectSealer::from_facts(
            modules,
            topology,
            PreparedEffectSelection::ExpressionBody(source),
            call_effects,
            &[],
            &[],
            control,
        )?;
        sealer.active_declaration = Some(declaration.clone());
        match sealer.fold_body_child(child) {
            Ok(row) => {
                known.union_with(&row.effects.constant_effects()?);
            }
            Err(FinalSemanticAnalysisError::ExpressionTypeUnavailable { .. }) => {}
            Err(error) => return Err(error),
        }
        Ok::<_, FinalSemanticAnalysisError>(())
    };
    for phase in topology_body.body().phases() {
        match phase {
            HirDeclarationEvaluationPhase::Parameter(root) => {
                if let HirDeclarationParameterRootChild::Expression(owner) = root.child() {
                    collect(HirBodyChild::Expression(owner))?;
                }
            }
            HirDeclarationEvaluationPhase::AttachedContent(root) => {
                if let Some(owner) = root.default_value() {
                    collect(HirBodyChild::Expression(owner))?;
                }
            }
            HirDeclarationEvaluationPhase::Contract(_) => {}
            HirDeclarationEvaluationPhase::Body(root) => {
                for edge in root.projection().children() {
                    collect(edge.child())?;
                }
            }
        }
    }
    Ok(KnownDeclarationEffects(known))
}

#[derive(Clone, Copy)]
enum PreparedEffectSelection<'a> {
    Project(&'a CheckedSelectedExpressionGraph),
    Declaration(&'a arcweft_lang_hir::project::HirSelectedDeclarationExpressionGraph),
    // A body query owns no declaration/catalog publication. Its reached facts
    // and selected edges are borrowed lazily from the active checker.
    ExpressionBody(&'a dyn PreparedExpressionEffectSource),
}

impl<'a> PreparedEffectSelection<'a> {
    fn owners(&self) -> Box<dyn Iterator<Item = ExprId> + '_> {
        match self {
            Self::Project(graph) => Box::new(graph.owners()),
            Self::Declaration(graph) => Box::new(graph.expression_owners()),
            Self::ExpressionBody(_) => Box::new(std::iter::empty()),
        }
    }

    fn expression_edges(
        &self,
        owner: ExprId,
    ) -> Result<Box<[HirExpressionEvaluationEdge]>, FinalSemanticAnalysisError> {
        match self {
            Self::Project(graph) => Ok(graph.expression_edges(owner).into()),
            Self::Declaration(graph) => Ok(graph.expression_edges(owner).into()),
            Self::ExpressionBody(source) => source.expression_edges(owner),
        }
    }

    fn expression_source(&self) -> Option<&'a dyn PreparedExpressionEffectSource> {
        match self {
            Self::ExpressionBody(source) => Some(*source),
            Self::Project(_) | Self::Declaration(_) => None,
        }
    }

    fn owns_fx_definition(&self, declaration: &CallableDeclarationKey) -> bool {
        matches!(self, Self::Project(graph) if graph.owns_fx_definition(declaration))
    }

    fn contains_body_owner(&self, owner: HirBodyChild) -> bool {
        match (self, owner) {
            (Self::Project(graph), HirBodyChild::Expression(owner)) => {
                graph.contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Expr(owner))
            }
            (Self::Project(graph), HirBodyChild::Statement(owner)) => {
                graph.contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Stmt(owner))
            }
            (Self::Declaration(graph), HirBodyChild::Expression(owner)) => {
                graph.contains_expression(owner)
            }
            (Self::Declaration(graph), HirBodyChild::Statement(owner)) => {
                graph.contains_statement(owner)
            }
            (Self::ExpressionBody(_), _) => false,
        }
    }
}

struct PreparedExecutionEffectSealer<'a> {
    bodies: BTreeMap<Arc<CheckedExecutionBodyOwner>, PreparedExecutionEffectRow>,
    modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    topology: &'a HirProjectEvaluationTopology,
    selected: PreparedEffectSelection<'a>,
    call_effects: &'a BTreeMap<ExprId, PreparedCallExecutionRow>,
    expression_facts: BTreeMap<ExprId, &'a PreparedExpressionFact>,
    statement_facts: BTreeMap<StmtId, &'a PreparedStatementPayload>,
    expression_rows: BTreeMap<ExprId, PreparedExecutionEffectRow>,
    statement_rows: BTreeMap<StmtId, PreparedExecutionEffectRow>,
    iteration_rows: BTreeMap<StmtId, PreparedExecutionEffectRow>,
    active_expressions: BTreeSet<ExprId>,
    active_statements: BTreeSet<StmtId>,
    declarations: BTreeMap<CallableDeclarationKey, PreparedExecutionEffectRow>,
    items: BTreeMap<arcweft_lang_hir::identity::ItemId, PreparedExecutionEffectRow>,
    closures: BTreeMap<(CallableDeclarationKey, ExprId), PreparedClosureExecutionEffectRow>,
    active_declaration: Option<CallableDeclarationKey>,
    control: FinalSemanticAnalysisControl<'a>,
}

// One in-progress row of the existing effect sealer. Phase calls borrow the same
// state so recursive child sealing does not retain unrelated phase temporaries.
struct PreparedExpressionEffectFold<'a> {
    owner: ExprId,
    kind: &'a HirExprKind,
    row: PreparedExecutionEffectRow,
    implicit_body: Option<PreparedExecutionEffectRow>,
    latent_callable: bool,
    independent_computation: bool,
    direct_field_place: bool,
    accepted_closure: bool,
}

impl<'a> PreparedExecutionEffectSealer<'a> {
    fn new(input: PreparedExecutionEffectInput<'a>) -> Result<Self, FinalSemanticAnalysisError> {
        Self::from_facts(
            input.modules,
            input.topology,
            PreparedEffectSelection::Project(input.selected),
            input.call_effects,
            input.expressions,
            input.statements,
            input.control,
        )
    }

    fn from_facts(
        modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
        topology: &'a HirProjectEvaluationTopology,
        selection: PreparedEffectSelection<'a>,
        call_effects: &'a BTreeMap<ExprId, PreparedCallExecutionRow>,
        expressions: &'a [(ExprId, PreparedExpressionFact)],
        statements: &'a [(StmtId, PreparedStatementPayload)],
        control: FinalSemanticAnalysisControl<'a>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut expression_facts = BTreeMap::new();
        for (owner, fact) in expressions {
            if expression_facts.insert(*owner, fact).is_some() {
                return Err(FinalSemanticAnalysisError::DuplicateFact {
                    family: super::SemanticFactFamily::Expression,
                });
            }
        }
        let mut statement_facts = BTreeMap::new();
        for (owner, fact) in statements {
            if statement_facts.insert(*owner, fact).is_some() {
                return Err(FinalSemanticAnalysisError::DuplicateFact {
                    family: super::SemanticFactFamily::Statement,
                });
            }
        }
        let selected = selection.owners().collect::<BTreeSet<_>>();
        if selected
            .iter()
            .any(|owner| !expression_facts.contains_key(owner))
        {
            return Err(FinalSemanticAnalysisError::MissingFact {
                family: super::SemanticFactFamily::Expression,
            });
        }
        if let Some(owner) = expression_facts
            .keys()
            .copied()
            .find(|owner| !selected.contains(owner))
        {
            return Err(FinalSemanticAnalysisError::UnexpectedExpressionFact { owner });
        }
        Ok(Self {
            modules,
            topology,
            selected: selection,
            call_effects,
            expression_facts,
            statement_facts,
            expression_rows: BTreeMap::new(),
            bodies: BTreeMap::new(),
            statement_rows: BTreeMap::new(),
            iteration_rows: BTreeMap::new(),
            active_expressions: BTreeSet::new(),
            active_statements: BTreeSet::new(),
            declarations: BTreeMap::new(),
            items: BTreeMap::new(),
            closures: BTreeMap::new(),
            active_declaration: None,
            control,
        })
    }

    fn seal(mut self) -> Result<PreparedExecutionEffectCatalog, FinalSemanticAnalysisError> {
        for module in self.topology.modules() {
            for entry in module.entries() {
                self.control.check()?;
                if let Some(body) = entry.body() {
                    if self.selected.owns_fx_definition(body.declaration()) {
                        continue;
                    }
                    if self
                        .active_declaration
                        .replace(body.declaration().clone())
                        .is_some()
                    {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    }
                    let row = self.fold_declaration_phases(body, true)?;
                    if self
                        .declarations
                        .insert(body.declaration().clone(), row.clone())
                        .is_some()
                        || self.active_declaration.take().as_ref() != Some(body.declaration())
                    {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    }
                    if matches!(body.declaration(), CallableDeclarationKey::Flow(_)) {
                        self.items
                            .entry(body.source_item())
                            .or_default()
                            .union_with(&row, self.control)?;
                    }
                }
                let mut item_row = self.items.remove(&entry.item()).unwrap_or_default();
                for root in entry.roots() {
                    if body_projection_has_selected_owner(root.projection(), |owner| {
                        self.selected.contains_body_owner(owner)
                    }) {
                        item_row.union_with(&self.fold_body(root.projection())?, self.control)?;
                    }
                }
                self.items.insert(entry.item(), item_row);
            }
        }
        self.finish()
    }

    fn seal_declaration(
        mut self,
        declaration: &CallableDeclarationKey,
    ) -> Result<PreparedExecutionEffectCatalog, FinalSemanticAnalysisError> {
        let topology = self
            .topology
            .declaration(declaration)
            .map_err(|_| FinalSemanticAnalysisError::InvalidCallableOwner)?;
        self.active_declaration = Some(declaration.clone());
        let row = self.fold_declaration_phases(topology.body(), false)?;
        self.active_declaration = None;
        self.declarations.insert(declaration.clone(), row);
        self.finish()
    }

    fn fold_declaration_phases(
        &mut self,
        body: &HirDeclarationBodyTopology,
        selected_body_only: bool,
    ) -> Result<PreparedExecutionEffectRow, FinalSemanticAnalysisError> {
        let mut row = PreparedExecutionEffectRow::default();
        for phase in body.phases() {
            match phase {
                HirDeclarationEvaluationPhase::Parameter(root) => {
                    if let HirDeclarationParameterRootChild::Expression(owner) = root.child()
                        && self
                            .selected
                            .contains_body_owner(HirBodyChild::Expression(owner))
                    {
                        row.union_with(&self.seal_expression(owner)?, self.control)?;
                    }
                }
                HirDeclarationEvaluationPhase::AttachedContent(root) => {
                    if let Some(owner) = root.default_value()
                        && self
                            .selected
                            .contains_body_owner(HirBodyChild::Expression(owner))
                    {
                        row.union_with(&self.seal_expression(owner)?, self.control)?;
                    }
                }
                HirDeclarationEvaluationPhase::Contract(root) => {
                    let owner = root.child();
                    if self
                        .selected
                        .contains_body_owner(HirBodyChild::Expression(owner))
                    {
                        let clause = self.seal_expression(owner)?;
                        if root.runtime_condition().is_some() {
                            row.union_with(&clause, self.control)?;
                            row.requires_flow = true;
                        }
                    }
                }
                HirDeclarationEvaluationPhase::Body(root) => {
                    if !selected_body_only
                        || root.projection().children().is_empty()
                        || body_projection_has_selected_owner(root.projection(), |owner| {
                            self.selected.contains_body_owner(owner)
                        })
                    {
                        let owner = Arc::new(CheckedExecutionBodyOwner::Declaration {
                            declaration: body.declaration().clone(),
                            role: root.role(),
                        });
                        let mut invocation = self.fold_body(root.projection())?;
                        invocation.source = Some(CheckedExecutionOperation::Body(owner.clone()));
                        row.union_with(&invocation, self.control)?;
                        if self.bodies.insert(owner, invocation).is_some() {
                            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                        }
                    }
                }
            }
        }
        Ok(row)
    }

    fn finish(mut self) -> Result<PreparedExecutionEffectCatalog, FinalSemanticAnalysisError> {
        for owner in self.selected.owners().collect::<Vec<_>>() {
            self.seal_expression(owner)?;
        }
        if self.expression_rows.len() != self.expression_facts.len()
            || self.statement_rows.len() != self.statement_facts.len()
            || !self.active_expressions.is_empty()
            || !self.active_statements.is_empty()
            || self.active_declaration.is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let mut closures =
            BTreeMap::<CallableDeclarationKey, Vec<PreparedClosureExecutionEffectRow>>::new();
        for ((declaration, _), row) in self.closures {
            closures.entry(declaration).or_default().push(row);
        }
        for rows in closures.values_mut() {
            rows.sort_by_key(PreparedClosureExecutionEffectRow::owner);
        }
        Ok(PreparedExecutionEffectCatalog {
            bodies: self.bodies,
            expression_rows: self.expression_rows,
            statement_rows: self.statement_rows,
            iteration_rows: self.iteration_rows,
            declarations: self.declarations,
            items: self.items,
            closures: closures
                .into_iter()
                .map(|(owner, rows)| (owner, rows.into_boxed_slice()))
                .collect(),
        })
    }

    fn module(&self, owner: HirModuleId) -> Result<&'a HirModule, FinalSemanticAnalysisError> {
        self.modules
            .get(&owner)
            .copied()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)
    }

    fn fold_body(
        &mut self,
        body: &HirBodyProjection,
    ) -> Result<PreparedExecutionEffectRow, FinalSemanticAnalysisError> {
        let mut row = PreparedExecutionEffectRow::default();
        for edge in body.children() {
            let child = self.fold_body_child(edge.child())?;
            row.union_with(&child, self.control)?;
        }
        Ok(row)
    }

    fn fold_body_child(
        &mut self,
        child: HirBodyChild,
    ) -> Result<PreparedExecutionEffectRow, FinalSemanticAnalysisError> {
        match child {
            HirBodyChild::Expression(owner) => self.seal_expression(owner),
            HirBodyChild::Statement(owner) => self.seal_statement(owner),
        }
    }

    fn expression_fact(&self, owner: ExprId) -> Option<&'a PreparedExpressionFact> {
        match self.selected.expression_source() {
            Some(source) => source.expression(owner),
            None => self.expression_facts.get(&owner).copied(),
        }
    }

    fn seal_expression(
        &mut self,
        owner: ExprId,
    ) -> Result<PreparedExecutionEffectRow, FinalSemanticAnalysisError> {
        if let Some(row) = self.expression_rows.get(&owner) {
            return Ok(row.clone());
        }
        if let Some(source) = self.selected.expression_source() {
            source.enter_effect_owner()?;
        }
        if !self.active_expressions.insert(owner) {
            return Err(FinalSemanticAnalysisError::ExpressionCycle { owner });
        }
        let mut fold = self.prepare_expression_effect_fold(owner)?;
        if fold.latent_callable && self.selected.expression_source().is_some() {
            // A creation query does not execute the independently sealed body.
            self.active_expressions.remove(&owner);
            self.expression_rows.insert(owner, fold.row.clone());
            return Ok(fold.row);
        }
        self.fold_expression_receiver(&mut fold)?;
        self.fold_expression_operands(&mut fold)?;
        self.fold_expression_body(&mut fold)?;
        self.fold_expression_owned_children(&mut fold)?;
        self.finish_expression_effect_fold(fold)
    }

    fn prepare_expression_effect_fold(
        &self,
        owner: ExprId,
    ) -> Result<Box<PreparedExpressionEffectFold<'a>>, FinalSemanticAnalysisError> {
        let fact = self
            .expression_fact(owner)
            .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
        let module = self.module(owner.module())?;
        let kind = module
            .resolve_expr(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?
            .kind();
        let mut row = PreparedExecutionEffectRow {
            effects: EffectRow::closed(fact.effects().clone()),
            line_effect_expressions: BTreeSet::new(),
            deferred_line_effects: None,
            source: Some(CheckedExecutionOperation::Value(owner)),
            children: BTreeSet::new(),
            expressions: BTreeSet::from([owner]),
            statements: BTreeSet::new(),
            direct_suspension: matches!(kind, HirExprKind::Await(_)),
            requires_flow: matches!(kind, HirExprKind::Loop(_)),
        };
        if let Some(call_effects) = self
            .call_effects
            .get(&owner)
            .and_then(|row| row.effects.as_ref())
        {
            row.effects = union_effect_rows(&row.effects, call_effects, self.control)?;
        }
        let latent_callable =
            fact.creates_implicit_callable() || matches!(kind, HirExprKind::Closure(_));
        let implicit_body = fact.creates_implicit_callable().then(|| {
            let mut body = row.clone();
            body.source = Some(CheckedExecutionOperation::Body(Arc::new(
                CheckedExecutionBodyOwner::CallableValue(owner),
            )));
            body
        });
        if latent_callable {
            row.effects = EffectRow::closed(EffectSet::new());
            row.direct_suspension = false;
            row.requires_flow = false;
        }
        let direct_field_place = fact
            .field_root(|child| {
                self.expression_fact(child)
                    .and_then(PreparedExpressionFact::local_place_source)
            })
            .is_some()
            || fact
                .inspection_root(|child| self.expression_fact(child))
                .is_some();
        let accepted_closure = matches!(fact, PreparedExpressionFact::Resolved(expression)
            if matches!(expression.resolution(), super::CheckedExpressionResolution::Closure(_)));
        let independent_computation = matches!(
            kind,
            HirExprKind::ComputationBlock(expression)
                if matches!(
                    expression.kind(),
                    HirComputationBlockKind::Seq | HirComputationBlockKind::Stream
                )
        );
        Ok(Box::new(PreparedExpressionEffectFold {
            owner,
            kind,
            row,
            implicit_body,
            latent_callable,
            direct_field_place,
            accepted_closure,
            independent_computation,
        }))
    }

    fn fold_expression_receiver(
        &mut self,
        fold: &mut PreparedExpressionEffectFold<'a>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let owner = fold.owner;
        let latent_callable = fold.latent_callable;
        let independent_computation = fold.independent_computation;
        let row = &mut fold.row;
        let implicit_body = &mut fold.implicit_body;
        if !independent_computation
            && let Some(receiver) = self.call_effects.get(&owner).and_then(|row| row.receiver)
        {
            let receiver_row = match receiver {
                PreparedCallReceiverEvaluation::Place(receiver)
                    if self
                        .expression_fact(receiver)
                        .is_some_and(PreparedExpressionFact::supports_place_access) =>
                {
                    PreparedExecutionEffectRow::place(receiver)
                }
                PreparedCallReceiverEvaluation::Value(receiver)
                | PreparedCallReceiverEvaluation::Place(receiver) => {
                    self.seal_expression(receiver)?
                }
            };
            if let Some(body) = implicit_body.as_mut() {
                body.union_with(&receiver_row, self.control)?;
            } else if !latent_callable {
                row.union_with(&receiver_row, self.control)?;
            }
        }
        Ok(())
    }

    fn fold_expression_operands(
        &mut self,
        fold: &mut PreparedExpressionEffectFold<'a>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let owner = fold.owner;
        let kind = fold.kind;
        let latent_callable = fold.latent_callable;
        let independent_computation = fold.independent_computation;
        let direct_field_place = fold.direct_field_place;
        let accepted_closure = fold.accepted_closure;
        let row = &mut fold.row;
        let implicit_body = &mut fold.implicit_body;
        for edge in self.selected.expression_edges(owner)? {
            let HirExpressionEvaluationEdge::Expression {
                role,
                ownership: HirExpressionChildOwnership::Owning,
                child,
            } = edge
            else {
                continue;
            };
            let child_row = if matches!(self.call_effects.get(&owner).and_then(|row| row.receiver), Some(PreparedCallReceiverEvaluation::Place(receiver)) if receiver == child)
                && self
                    .expression_fact(child)
                    .is_some_and(PreparedExpressionFact::supports_place_access)
            {
                PreparedExecutionEffectRow::place(child)
            } else {
                self.seal_expression(child)?
            };
            if matches!(kind, HirExprKind::Closure(_))
                && matches!(role, HirExpressionChildRole::ClosureBody)
            {
                self.record_closure_effect_body(owner, accepted_closure, &child_row)?;
            }
            if let Some(body) = implicit_body.as_mut() {
                body.union_with(&child_row, self.control)?;
            }
            if !latent_callable
                && !direct_field_place
                && !independent_computation
                && !matches!(role, HirExpressionChildRole::ClosureBody)
            {
                row.union_with(&child_row, self.control)?;
            }
        }
        Ok(())
    }

    fn record_closure_effect_body(
        &mut self,
        owner: ExprId,
        accepted_closure: bool,
        child_row: &PreparedExecutionEffectRow,
    ) -> Result<(), FinalSemanticAnalysisError> {
        if accepted_closure {
            let mut body = PreparedExecutionEffectRow::default();
            body.source = Some(CheckedExecutionOperation::Body(Arc::new(
                CheckedExecutionBodyOwner::CallableValue(owner),
            )));
            body.union_with(child_row, self.control)?;
            if self
                .bodies
                .insert(
                    Arc::new(CheckedExecutionBodyOwner::CallableValue(owner)),
                    body,
                )
                .is_some()
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
        }
        let declaration = self
            .active_declaration
            .clone()
            .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
        if self
            .closures
            .insert(
                (declaration, owner),
                PreparedClosureExecutionEffectRow {
                    owner,
                    row: child_row.clone(),
                },
            )
            .is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        Ok(())
    }

    fn fold_expression_body(
        &mut self,
        fold: &mut PreparedExpressionEffectFold<'a>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let kind = fold.kind;
        let latent_callable = fold.latent_callable;
        let independent_computation = fold.independent_computation;
        let row = &mut fold.row;
        let implicit_body = &mut fold.implicit_body;
        if let Some(body) = kind
            .try_body_projection()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
        {
            let body_row = self.fold_body(&body)?;
            if let Some(body) = implicit_body.as_mut() {
                body.union_with(&body_row, self.control)?;
            }
            if matches!(kind, HirExprKind::Thread(_)) {
                row.defer_line_effects(&body_row, self.control)?;
            } else if !latent_callable && !independent_computation {
                row.union_with(&body_row, self.control)?;
            }
        }
        Ok(())
    }

    fn fold_expression_owned_children(
        &mut self,
        fold: &mut PreparedExpressionEffectFold<'a>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let kind = fold.kind;
        let row = &mut fold.row;
        let implicit_body = &mut fold.implicit_body;
        let eager_owned_children = matches!(kind, HirExprKind::Await(_));
        for edge in kind
            .expression_owned_child_edges()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
        {
            let child = match edge.child() {
                HirExpressionOwnedChild::Pattern(_) => continue,
                HirExpressionOwnedChild::Statement(owner) => self.seal_statement(owner)?,
                HirExpressionOwnedChild::Body(edge) => match edge.child() {
                    HirBodyChild::Expression(owner) => self.seal_expression(owner)?,
                    HirBodyChild::Statement(owner) => self.seal_statement(owner)?,
                },
            };
            if eager_owned_children {
                if let Some(body) = implicit_body.as_mut() {
                    body.union_with(&child, self.control)?;
                } else {
                    row.union_with(&child, self.control)?;
                }
            } else if matches!(
                edge.role(),
                HirExpressionOwnedBodyRole::DialogueLinePlanStatement { .. }
            ) {
                // The line executes these effects under the enclosing contract.
                // Its suspension and capture edges belong to its own frames.
                let target = implicit_body.as_mut().unwrap_or(&mut *row);
                target.require_line_effects(&child, self.control)?;
            }
        }
        Ok(())
    }

    fn finish_expression_effect_fold(
        &mut self,
        fold: Box<PreparedExpressionEffectFold<'a>>,
    ) -> Result<PreparedExecutionEffectRow, FinalSemanticAnalysisError> {
        let PreparedExpressionEffectFold {
            owner,
            row,
            implicit_body,
            ..
        } = *fold;
        if let Some(body) = implicit_body
            && self
                .bodies
                .insert(
                    Arc::new(CheckedExecutionBodyOwner::CallableValue(owner)),
                    body,
                )
                .is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if !self.active_expressions.remove(&owner)
            || self.expression_rows.insert(owner, row.clone()).is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        Ok(row)
    }

    fn seal_statement(
        &mut self,
        owner: StmtId,
    ) -> Result<PreparedExecutionEffectRow, FinalSemanticAnalysisError> {
        if let Some(row) = self.statement_rows.get(&owner) {
            return Ok(row.clone());
        }
        if let Some(source) = self.selected.expression_source() {
            source.enter_effect_owner()?;
        }
        if !self.active_statements.insert(owner) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let module = self.module(owner.module())?;
        let statement = module
            .resolve_stmt(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if statement.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        let kind = statement.kind();
        let cleanup = match kind.evaluation_plan() {
            arcweft_lang_hir::stmt::HirStmtEvaluationPlan::Value {
                kind: arcweft_lang_hir::stmt::HirStmtValuePlanKind::Defer,
                expression,
                ..
            } => expression,
            _ => None,
        };
        let mut row = PreparedExecutionEffectRow::default();
        row.requires_flow = !matches!(
            kind,
            HirStmtKind::Let { .. } | HirStmtKind::Assign { .. } | HirStmtKind::Expression { .. }
        );
        row.source = Some(CheckedExecutionOperation::Statement(owner));
        row.statements.insert(owner);
        let mut iteration =
            matches!(kind, HirStmtKind::For(_)).then(|| PreparedExecutionEffectRow {
                source: Some(CheckedExecutionOperation::Iteration(owner)),
                requires_flow: true,
                statements: BTreeSet::from([owner]),
                ..PreparedExecutionEffectRow::default()
            });
        for edge in kind
            .try_child_edges()
            .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?
        {
            let child = match edge.child() {
                HirStatementChild::Expression(child) if matches!(kind, HirStmtKind::LifetimeSet { target, .. } if *target == child) =>
                {
                    // The statement owns this address; no value is evaluated.
                    PreparedExecutionEffectRow {
                        expressions: BTreeSet::from([child]),
                        ..PreparedExecutionEffectRow::default()
                    }
                }
                HirStatementChild::Expression(child)
                    if matches!(kind.evaluation_plan(),
                    arcweft_lang_hir::stmt::HirStmtEvaluationPlan::OrderedPair {
                        kind: arcweft_lang_hir::stmt::HirStmtOrderedPairPlanKind::Assign, first, ..
                    } if first == child) =>
                {
                    PreparedExecutionEffectRow::place(child)
                }
                HirStatementChild::Expression(owner) => self.seal_expression(owner)?,
                HirStatementChild::Statement(owner)
                    if !matches!(edge.role(), HirStatementChildRole::BodyItem { .. }) =>
                {
                    self.seal_statement(owner)?
                }
                HirStatementChild::Statement(_)
                | HirStatementChild::Pattern(_)
                | HirStatementChild::Type(_)
                | HirStatementChild::Local(_) => continue,
            };
            if let Some(iteration) = &mut iteration
                && matches!(
                    edge.role(),
                    HirStatementChildRole::ForSource
                        | HirStatementChildRole::ForIterator
                        | HirStatementChildRole::ForNextValue
                )
            {
                iteration.union_with(&child, self.control)?;
            }
            if child.source == cleanup.map(CheckedExecutionOperation::Value) {
                row.union_dependency(&child, self.control)?;
            } else {
                row.union_with(&child, self.control)?;
            }
        }
        for body in kind
            .body_projections()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
        {
            let body_row = self.fold_body(body.projection())?;
            if body.role() == &HirStatementBodyRole::On {
                row.defer_line_effects(&body_row, self.control)?;
            } else {
                row.union_with(&body_row, self.control)?;
            }
        }
        let source_payload = self
            .selected
            .expression_source()
            .map(|source| source.statement(owner))
            .transpose()?;
        let payload = match &source_payload {
            Some(payload) => payload,
            None => self.statement_facts.get(&owner).copied().ok_or(
                FinalSemanticAnalysisError::MissingFact {
                    family: super::SemanticFactFamily::Statement,
                },
            )?,
        };
        match payload {
            PreparedStatementPayload::RegistryWrite(write) => {
                let mut effects = EffectSet::new();
                effects.insert(write.address.effect().clone());
                row.effects =
                    union_effect_rows(&row.effects, &EffectRow::closed(effects), self.control)?;
            }
            PreparedStatementPayload::Suspension(_) | PreparedStatementPayload::Yield => {
                let mut suspend_effect = EffectSet::new();
                suspend_effect.insert(EffectId::control_suspend());
                row.effects = union_effect_rows(
                    &row.effects,
                    &EffectRow::closed(suspend_effect),
                    self.control,
                )?;
                row.direct_suspension = true;
            }
            PreparedStatementPayload::HirOwned
            | PreparedStatementPayload::Return(_)
            | PreparedStatementPayload::Assignment(_)
            | PreparedStatementPayload::Assertion(_)
            | PreparedStatementPayload::Iteration(_)
            | PreparedStatementPayload::EvaluatedEffect(_)
            | PreparedStatementPayload::SealedEvaluatedEffectReference(_) => {}
        }
        if let Some(iteration) = iteration
            && self.iteration_rows.insert(owner, iteration).is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if !self.active_statements.remove(&owner)
            || self.statement_rows.insert(owner, row.clone()).is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        Ok(row)
    }
}

/// Move-only proof that the final typed child fold and the payload intrinsic
/// were completed together.
#[derive(Debug)]
pub(crate) struct CompletedStatementEffectFold {
    child_effects: EffectSet,
    intrinsic: CompletedStatementIntrinsicEffect,
}

#[derive(Debug)]
enum CompletedStatementIntrinsicEffect {
    None,
    ControlSuspend,
    RegistryWrite(EffectId),
    EvaluatedEffect {
        application: crate::callable::CheckedCallApplicationDigest,
        effects: EffectSet,
    },
}

impl CompletedStatementEffectFold {
    fn none(child_effects: EffectSet) -> Self {
        Self {
            child_effects,
            intrinsic: CompletedStatementIntrinsicEffect::None,
        }
    }

    fn control_suspend(child_effects: EffectSet) -> Self {
        Self {
            child_effects,
            intrinsic: CompletedStatementIntrinsicEffect::ControlSuspend,
        }
    }

    fn evaluated_effect(
        child_effects: EffectSet,
        application: crate::callable::CheckedCallApplicationDigest,
        effects: EffectSet,
    ) -> Self {
        Self {
            child_effects,
            intrinsic: CompletedStatementIntrinsicEffect::EvaluatedEffect {
                application,
                effects,
            },
        }
    }

    pub(super) fn into_effects(self, payload: &CheckedStatementPayload) -> Option<EffectSet> {
        let mut effects = self.child_effects;
        match (self.intrinsic, payload) {
            (CompletedStatementIntrinsicEffect::None, payload)
                if !matches!(
                    payload,
                    CheckedStatementPayload::EvaluatedEffect(_)
                        | CheckedStatementPayload::RegistryWrite(_)
                        | CheckedStatementPayload::Suspension(_)
                        | CheckedStatementPayload::Yield
                ) => {}
            (
                CompletedStatementIntrinsicEffect::RegistryWrite(effect),
                CheckedStatementPayload::RegistryWrite(write),
            ) if &effect == write.address().effect() => {
                effects.insert(effect);
            }
            (
                CompletedStatementIntrinsicEffect::ControlSuspend,
                CheckedStatementPayload::Suspension(_) | CheckedStatementPayload::Yield,
            ) => {
                effects.insert(EffectId::control_suspend());
            }
            (
                CompletedStatementIntrinsicEffect::EvaluatedEffect {
                    application,
                    effects: application_effects,
                },
                CheckedStatementPayload::EvaluatedEffect(effect),
            ) if effect.application_digest() == application => {
                effects.union_with(&application_effects);
            }
            _ => return None,
        }
        Some(effects)
    }
}

/// Payload construction boundary invoked only after every effectful child has
/// its completed row.
pub(crate) trait CheckedStatementPayloadSealer {
    fn seal_payload(
        &mut self,
        module: &HirModule,
        owner: StmtId,
        statement: &HirStmtKind,
        expressions: &BTreeMap<ExprId, CheckedExpression>,
        statements: &BTreeMap<StmtId, CheckedStatement>,
    ) -> Result<CheckedStatementPayload, FinalSemanticAnalysisError>;

    fn finish(self) -> Result<(), FinalSemanticAnalysisError>;
}

/// Atomic output of the final expression/statement effect transaction.
pub(crate) struct CompletedStatementEffectCatalog {
    expressions: BTreeMap<ExprId, CheckedExpression>,
    statements: BTreeMap<StmtId, CheckedStatement>,
}

impl CompletedStatementEffectCatalog {
    pub(crate) fn into_parts(
        self,
    ) -> (
        BTreeMap<ExprId, CheckedExpression>,
        BTreeMap<StmtId, CheckedStatement>,
    ) {
        (self.expressions, self.statements)
    }
}

pub(crate) struct StatementEffectSealInput<'a, P> {
    pub(crate) modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    pub(crate) topology: &'a HirProjectEvaluationTopology,
    pub(crate) selected: &'a CheckedSelectedExpressionGraph,
    pub(crate) calls: &'a BTreeMap<ExprId, CallTargetFacts>,
    pub(crate) callables: &'a CheckedCallableCatalog,
    pub(crate) expressions: BTreeMap<ExprId, CheckedExpression>,
    pub(crate) payloads: P,
    pub(crate) control: FinalSemanticAnalysisControl<'a>,
}

/// Completes every selected expression and statement row, compares final
/// callable-body rows, and publishes neither map on any failure.
pub(crate) fn seal_statement_effects<P: CheckedStatementPayloadSealer>(
    input: StatementEffectSealInput<'_, P>,
) -> Result<CompletedStatementEffectCatalog, FinalSemanticAnalysisError> {
    StatementEffectSealer::new(input)?.seal()
}

struct StatementEffectSealer<'a, P> {
    modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    topology: &'a HirProjectEvaluationTopology,
    selected: &'a CheckedSelectedExpressionGraph,
    selected_owners: BTreeSet<ExprId>,
    calls: &'a BTreeMap<ExprId, CallTargetFacts>,
    callables: &'a CheckedCallableCatalog,
    pending_expressions: BTreeMap<ExprId, CheckedExpression>,
    expressions: BTreeMap<ExprId, CheckedExpression>,
    statements: BTreeMap<StmtId, CheckedStatement>,
    active_expressions: BTreeSet<ExprId>,
    active_statements: BTreeSet<StmtId>,
    // Transient fold data. Final effect facts retain only their checked row.
    deferred_line_effects: BTreeMap<SyntheticOwner, EffectSet>,
    declaration_effects: BTreeMap<arcweft_lang_hir::symbol::CallableDeclarationKey, EffectSet>,
    closure_effects: BTreeMap<ExprId, EffectSet>,
    payloads: P,
    control: FinalSemanticAnalysisControl<'a>,
}

impl<'a, P: CheckedStatementPayloadSealer> StatementEffectSealer<'a, P> {
    fn new(input: StatementEffectSealInput<'a, P>) -> Result<Self, FinalSemanticAnalysisError> {
        let selected_owners = input.selected.owners().collect::<BTreeSet<_>>();
        if selected_owners
            .iter()
            .any(|owner| !input.expressions.contains_key(owner))
        {
            return Err(FinalSemanticAnalysisError::MissingFact {
                family: super::SemanticFactFamily::Expression,
            });
        }
        if let Some(owner) = input
            .expressions
            .keys()
            .copied()
            .find(|owner| !selected_owners.contains(owner))
        {
            return Err(FinalSemanticAnalysisError::UnexpectedExpressionFact { owner });
        }
        Ok(Self {
            modules: input.modules,
            topology: input.topology,
            selected: input.selected,
            selected_owners,
            calls: input.calls,
            callables: input.callables,
            pending_expressions: input.expressions,
            expressions: BTreeMap::new(),
            statements: BTreeMap::new(),
            active_expressions: BTreeSet::new(),
            active_statements: BTreeSet::new(),
            deferred_line_effects: BTreeMap::new(),
            declaration_effects: BTreeMap::new(),
            closure_effects: BTreeMap::new(),
            payloads: input.payloads,
            control: input.control,
        })
    }

    fn seal(mut self) -> Result<CompletedStatementEffectCatalog, FinalSemanticAnalysisError> {
        for module in self.topology.modules() {
            for entry in module.entries() {
                self.control.check()?;
                for root in entry.roots() {
                    if body_projection_has_selected_owner(root.projection(), |owner| match owner {
                        HirBodyChild::Expression(owner) => self.selected.contains_owner(
                            arcweft_lang_hir::identity::SyntheticOwner::Expr(owner),
                        ),
                        HirBodyChild::Statement(owner) => self.selected.contains_owner(
                            arcweft_lang_hir::identity::SyntheticOwner::Stmt(owner),
                        ),
                    }) {
                        self.fold_body(root.projection())?;
                    }
                }
                if let Some(declaration) = entry.body() {
                    if self.selected.owns_fx_definition(declaration.declaration()) {
                        continue;
                    }
                    let mut effects = EffectSet::new();
                    for phase in declaration.phases() {
                        match phase {
                            HirDeclarationEvaluationPhase::Parameter(root) => {
                                if let HirDeclarationParameterRootChild::Expression(owner) =
                                    root.child()
                                {
                                    effects.union_with(&self.seal_expression(owner)?);
                                }
                            }
                            HirDeclarationEvaluationPhase::AttachedContent(root) => {
                                if let Some(owner) = root.default_value() {
                                    effects.union_with(&self.seal_expression(owner)?);
                                }
                            }
                            HirDeclarationEvaluationPhase::Body(root) => {
                                effects.union_with(&self.fold_body(root.projection())?.0);
                            }
                            HirDeclarationEvaluationPhase::Contract(_) => {}
                        }
                    }
                    if self
                        .declaration_effects
                        .insert(declaration.declaration().clone(), effects)
                        .is_some()
                    {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    }
                }
            }
        }

        for owner in self.selected_owners.iter().copied().collect::<Vec<_>>() {
            self.seal_expression(owner)?;
        }
        if !self.pending_expressions.is_empty() || !self.active_expressions.is_empty() {
            return Err(FinalSemanticAnalysisError::MissingFact {
                family: super::SemanticFactFamily::Expression,
            });
        }
        self.validate_callable_rows()?;
        self.payloads.finish()?;
        if !self.active_statements.is_empty() {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        Ok(CompletedStatementEffectCatalog {
            expressions: self.expressions,
            statements: self.statements,
        })
    }

    fn module(&self, owner: HirModuleId) -> Result<&'a HirModule, FinalSemanticAnalysisError> {
        self.modules
            .get(&owner)
            .copied()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)
    }

    fn fold_body(
        &mut self,
        body: &HirBodyProjection,
    ) -> Result<(EffectSet, EffectSet), FinalSemanticAnalysisError> {
        let mut effects = EffectSet::new();
        let mut deferred_line_effects = EffectSet::new();
        for edge in body.children() {
            self.control.check()?;
            let child = match edge.child() {
                HirBodyChild::Expression(owner) => {
                    effects.union_with(&self.seal_expression(owner)?);
                    SyntheticOwner::Expr(owner)
                }
                HirBodyChild::Statement(owner) => {
                    effects.union_with(&self.seal_statement(owner)?);
                    SyntheticOwner::Stmt(owner)
                }
            };
            self.inherit_deferred_line_effects(child, &mut deferred_line_effects);
        }
        Ok((effects, deferred_line_effects))
    }

    fn inherit_deferred_line_effects(&self, child: SyntheticOwner, into: &mut EffectSet) {
        if let Some(effects) = self.deferred_line_effects.get(&child) {
            into.union_with(effects);
        }
    }

    fn seal_expression(&mut self, owner: ExprId) -> Result<EffectSet, FinalSemanticAnalysisError> {
        if let Some(checked) = self.expressions.get(&owner) {
            return Ok(checked.effects().clone());
        }
        if !self.selected_owners.contains(&owner) || !self.active_expressions.insert(owner) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let mut checked = self
            .pending_expressions
            .remove(&owner)
            .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
        let module = self.module(owner.module())?;
        let expression = module
            .resolve_expr(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        let kind = expression.kind();
        let mut effects = checked.effects().clone();
        let mut deferred_line_effects = EffectSet::new();
        self.include_final_call_effect(owner, &mut effects)?;
        if let Some(effect) = checked.evaluated_effect()
            && let super::CheckedEvaluatedEffectOperation::RegistryDrop { target, .. } =
                effect.operation()
        {
            effects.insert(target.effect());
        }

        let latent_callable = matches!(
            checked.resolution(),
            super::CheckedExpressionResolution::ImplicitCallable(_)
        ) || matches!(kind, HirExprKind::Closure(_));
        let direct_field_place = checked
            .field_root(|child| {
                self.expressions
                    .get(&child)
                    .or_else(|| self.pending_expressions.get(&child))
                    .and_then(CheckedExpression::local_place_source)
            })
            .is_some()
            || checked
                .inspection_root(|child| {
                    self.expressions
                        .get(&child)
                        .or_else(|| self.pending_expressions.get(&child))
                })
                .is_some();
        let independent_computation = matches!(
            kind,
            HirExprKind::ComputationBlock(expression)
                if matches!(
                    expression.kind(),
                    HirComputationBlockKind::Seq | HirComputationBlockKind::Stream
                )
        );
        let selected_edges = self.selected.expression_edges(owner).to_vec();
        for edge in selected_edges {
            let HirExpressionEvaluationEdge::Expression {
                role,
                ownership: HirExpressionChildOwnership::Owning,
                child,
            } = edge
            else {
                continue;
            };
            let child_effects = self.seal_expression(child)?;
            if matches!(kind, HirExprKind::Closure(_))
                && matches!(role, HirExpressionChildRole::ClosureBody)
                && self
                    .closure_effects
                    .insert(owner, child_effects.clone())
                    .is_some()
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            if !latent_callable
                && !direct_field_place
                && !independent_computation
                && !matches!(role, HirExpressionChildRole::ClosureBody)
            {
                effects.union_with(&child_effects);
                self.inherit_deferred_line_effects(
                    SyntheticOwner::Expr(child),
                    &mut deferred_line_effects,
                );
            }
        }

        if let Some(body) = kind
            .try_body_projection()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
        {
            let (body_effects, deferred_body_effects) = self.fold_body(&body)?;
            if matches!(kind, HirExprKind::Thread(_)) {
                deferred_line_effects.union_with(&body_effects);
                deferred_line_effects.union_with(&deferred_body_effects);
                checked = checked.with_completed_thread_body_effects(body_effects)?;
            } else if !latent_callable && !independent_computation {
                effects.union_with(&body_effects);
                deferred_line_effects.union_with(&deferred_body_effects);
            }
        }

        let owned_children = kind
            .expression_owned_child_edges()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?;
        let owned_children_are_eager = matches!(kind, HirExprKind::Await(_));
        for edge in owned_children {
            let (child, child_effects) = match edge.child() {
                HirExpressionOwnedChild::Pattern(_) => continue,
                HirExpressionOwnedChild::Statement(owner) => {
                    (SyntheticOwner::Stmt(owner), self.seal_statement(owner)?)
                }
                HirExpressionOwnedChild::Body(edge) => match edge.child() {
                    HirBodyChild::Expression(owner) => {
                        (SyntheticOwner::Expr(owner), self.seal_expression(owner)?)
                    }
                    HirBodyChild::Statement(owner) => {
                        (SyntheticOwner::Stmt(owner), self.seal_statement(owner)?)
                    }
                },
            };
            if owned_children_are_eager {
                effects.union_with(&child_effects);
                self.inherit_deferred_line_effects(child, &mut deferred_line_effects);
            } else if !latent_callable
                && matches!(
                    edge.role(),
                    HirExpressionOwnedBodyRole::DialogueLinePlanStatement { .. }
                )
            {
                effects.union_with(&child_effects);
                self.inherit_deferred_line_effects(child, &mut effects);
            }
        }

        if !self.active_expressions.remove(&owner) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if !deferred_line_effects.is_empty() {
            self.deferred_line_effects
                .insert(SyntheticOwner::Expr(owner), deferred_line_effects);
        }
        self.expressions
            .insert(owner, checked.with_completed_effects(effects.clone()));
        Ok(effects)
    }

    fn seal_statement(&mut self, owner: StmtId) -> Result<EffectSet, FinalSemanticAnalysisError> {
        if let Some(checked) = self.statements.get(&owner) {
            return Ok(checked.effects().clone());
        }
        if !self.active_statements.insert(owner) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let module = self.module(owner.module())?;
        let statement = module
            .resolve_stmt(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if statement.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        let kind = statement.kind();
        let mut child_effects = EffectSet::new();
        let mut deferred_line_effects = EffectSet::new();
        for edge in kind
            .try_child_edges()
            .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?
        {
            match edge.child() {
                HirStatementChild::Expression(expression) => {
                    child_effects.union_with(&self.seal_expression(expression)?);
                    self.inherit_deferred_line_effects(
                        SyntheticOwner::Expr(expression),
                        &mut deferred_line_effects,
                    );
                }
                HirStatementChild::Statement(statement)
                    if !matches!(edge.role(), HirStatementChildRole::BodyItem { .. }) =>
                {
                    child_effects.union_with(&self.seal_statement(statement)?);
                    self.inherit_deferred_line_effects(
                        SyntheticOwner::Stmt(statement),
                        &mut deferred_line_effects,
                    );
                }
                HirStatementChild::Statement(_)
                | HirStatementChild::Pattern(_)
                | HirStatementChild::Type(_)
                | HirStatementChild::Local(_) => {}
            }
        }
        for body in kind
            .body_projections()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
        {
            let (body_effects, deferred_body_effects) = self.fold_body(body.projection())?;
            deferred_line_effects.union_with(&deferred_body_effects);
            if body.role() == &HirStatementBodyRole::On {
                deferred_line_effects.union_with(&body_effects);
            } else {
                child_effects.union_with(&body_effects);
            }
        }

        let payload =
            self.payloads
                .seal_payload(module, owner, kind, &self.expressions, &self.statements)?;
        if !deferred_line_effects.is_empty() {
            self.deferred_line_effects
                .insert(SyntheticOwner::Stmt(owner), deferred_line_effects);
        }
        let fold = self.complete_statement_fold(child_effects, &payload)?;
        let checked = CheckedStatement::new(payload, fold)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        let effects = checked.effects().clone();
        if !self.active_statements.remove(&owner)
            || self.statements.insert(owner, checked).is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        Ok(effects)
    }

    fn complete_statement_fold(
        &self,
        child_effects: EffectSet,
        payload: &CheckedStatementPayload,
    ) -> Result<CompletedStatementEffectFold, FinalSemanticAnalysisError> {
        match payload {
            CheckedStatementPayload::RegistryWrite(write) => Ok(CompletedStatementEffectFold {
                child_effects,
                intrinsic: CompletedStatementIntrinsicEffect::RegistryWrite(
                    write.address().effect().clone(),
                ),
            }),
            CheckedStatementPayload::Suspension(_) | CheckedStatementPayload::Yield => {
                Ok(CompletedStatementEffectFold::control_suspend(child_effects))
            }
            CheckedStatementPayload::EvaluatedEffect(effect) => {
                let checked_effect = self
                    .expressions
                    .get(&effect.site_root())
                    .and_then(CheckedExpression::evaluated_effect)
                    .filter(|checked| checked.reference() == *effect)
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                let site = checked_effect.application().raw();
                let application = self
                    .calls
                    .get(&site.expression())
                    .and_then(CallTargetFacts::selected_application)
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                if application.core().site() != site
                    || application.core().application_site() != checked_effect.application()
                    || application.digest() != effect.application_digest()
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                let direct = application.core().effects().constant_effects()?;
                Ok(CompletedStatementEffectFold::evaluated_effect(
                    child_effects,
                    effect.application_digest(),
                    direct,
                ))
            }
            CheckedStatementPayload::Structural
            | CheckedStatementPayload::Assertion(_)
            | CheckedStatementPayload::Assignment(_)
            | CheckedStatementPayload::Iteration(_)
            | CheckedStatementPayload::Defer(_)
            | CheckedStatementPayload::ControlTransfer(_)
            | CheckedStatementPayload::Trigger(_)
            | CheckedStatementPayload::UnsafeAudit(_)
            | CheckedStatementPayload::Select(_)
            | CheckedStatementPayload::SourceLocale(_)
            | CheckedStatementPayload::Scope(_)
            | CheckedStatementPayload::Include(_) => {
                Ok(CompletedStatementEffectFold::none(child_effects))
            }
        }
    }

    fn include_final_call_effect(
        &self,
        owner: ExprId,
        effects: &mut EffectSet,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let Some(call) = self.calls.get(&owner) else {
            return Ok(());
        };
        let Some(application) = call.selected_application() else {
            // Rejected, ambiguous, missing, and non-callable evidence has no
            // executable call row. Its selected child expressions still fold
            // normally, while the call site contributes no intrinsic effect.
            return Ok(());
        };
        if application.core().site().expression() != owner {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        effects.union_with(&application.core().effects().constant_effects()?);
        Ok(())
    }

    fn validate_callable_rows(&self) -> Result<(), FinalSemanticAnalysisError> {
        for facts in self.callables.records() {
            let Some(actual) = facts.actual_row() else {
                continue;
            };
            let CheckedCallableDeclaration::Project(declaration) = facts.id().declaration() else {
                continue;
            };
            let completed = self
                .declaration_effects
                .get(declaration)
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            if &actual.constant_effects()? != completed {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
        }
        if self.callables.closure_rows().len() != self.closure_effects.len() {
            return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
        }
        for (owner, effects) in &self.closure_effects {
            let checked = self
                .expressions
                .get(owner)
                .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner: *owner })?;
            if !matches!(
                checked.resolution(),
                super::CheckedExpressionResolution::Closure(closure) if closure.owner() == *owner
            ) {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
            let module = self.module(owner.module())?;
            let source = module
                .source_site(
                    module.provenance().source_identity(),
                    HirSourceQuery::Expr {
                        owner: *owner,
                        role: HirExprSourceRole::Whole,
                    },
                )
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let HirSourcePresence::Present(HirSourceSite::Span(source)) = source.presence() else {
                return Err(FinalSemanticAnalysisError::RecoveredOwner);
            };
            let row = self
                .callables
                .closure_at_source(source)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            if &row.constant_effects()? != effects {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
        }
        Ok(())
    }
}
