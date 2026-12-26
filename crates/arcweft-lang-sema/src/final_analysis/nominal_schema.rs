use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use thiserror::Error;

mod accepted_rust;
mod graph;
pub use accepted_rust::{RuntimeAcceptedRustNominalKind, RuntimeAcceptedRustNominalProjection};
pub use graph::{
    RuntimeNominalGraphProjectionError, RuntimeNominalGraphProjectionLimitKind,
    RuntimeNominalGraphProjectionLimits,
};

impl crate::final_analysis::FinalSemanticAnalysis {
    /// Projects a complete nominal document from this generation's accepted
    /// source types. The returned proof must still be correlated at plan admission.
    pub fn project_runtime_nominal_graph(
        &self,
        world: &crate::registration::RegisteredSemanticWorld,
        ty: &crate::types::TypeKind,
        limits: RuntimeNominalGraphProjectionLimits,
    ) -> Result<Arc<RuntimeNominalSchemaGraph>, RuntimeNominalGraphProjectionError> {
        if !self.matches_registered_world(world) {
            return Err(RuntimeNominalGraphProjectionError::StaleGeneration);
        }
        let budget = graph::limits::ProjectionBudget::new(limits)?;
        graph::NominalGraphProjection::new(
            Some(world.environment()),
            world.symbols(),
            self.accepted_types(),
            Some(self.semantic_shapes()),
            self.project_nominals(),
            budget,
        )
        .project_type(ty)
        .map(Arc::new)
    }
}

use arcweft_core::{
    entry::{RuntimeNominalSchemaGraph, RuntimeNominalTypeId, TypeLayoutHash},
    pattern::RuntimeSemanticTypeId,
    value::RuntimeRecordFieldId,
};
use arcweft_lang_hir::{
    identity::TypeId,
    project::HirExpressionTypeRootProjection,
    symbol::{
        ProjectSymbolTable,
        nominal::{ProjectNominalBody, ProjectNominalDeclaration, ProjectNominalDeclarationId},
    },
};
use arcweft_lang_syntax::ast::module_path::ModuleSegment;

use super::report::{FinalSemanticAnalysisDraft, FinalSemanticAnalysisPostEntryDraft};
use super::type_seal::{PublicationSourceTypes, PublicationTypeEffects, PublicationTypes};
use crate::{
    final_analysis::{
        CheckedExpression, CheckedExpressionRecordField, CheckedExpressionResolution,
        CheckedFieldSelection, CheckedPattern, CheckedPatternResolution, CheckedProjectNominal,
        CheckedRecordBindingSource, CheckedRecordExpressionSource, CheckedRecordPattern,
        CheckedRecordPatternField, CheckedRecordPatternOwner, CheckedRecordPatternRest,
        CheckedRecordPatternSource, CheckedRecordValueSource, CheckedTypeSelection,
        CheckedVariantOwner, CheckedVariantResolution, FinalSemanticAnalysis,
        FinalSemanticAnalysisControl, FinalSemanticAnalysisError, FinalSemanticProjectError,
        PreparedExpressionFact, PreparedPatternFact, PreparedRecordPatternOwner,
        PreparedRecordPatternRest, PreparedRecordPatternSource, PreparedRecordValueSource,
    },
    nominal::{
        NominalAggregationLimitKind, NominalAggregationLimits, NominalResolutionLimitKind,
        NominalResolutionLimits, ResolvedTypeRefOutcome, TypeResolutionReport,
    },
    record_field::{AcceptedRecordFieldSemanticId, CheckedRecordFieldSemanticId},
    semantic_coordinate::{
        SemanticCoordinateIndex, StablePatternCoordinate, StablePatternCoordinateStep,
    },
    types::{SemanticTypeDigest, TypeKind},
};

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NominalSchemaPathStep {
    Field {
        ordinal: u32,
        name: ModuleSegment,
    },
    VariantPayload {
        ordinal: u32,
        name: ModuleSegment,
    },
    OptionItem,
    SequenceItem,
    MapKey,
    MapValue,
    ResultOk,
    ResultError,
    TupleItem {
        ordinal: u32,
    },
    GenericArgument {
        ordinal: u32,
    },
    NestedNominal {
        declaration: ProjectNominalDeclarationId,
    },
}

#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NominalSchemaPath(Box<[NominalSchemaPathStep]>);

impl NominalSchemaPath {
    pub const fn steps(&self) -> &[NominalSchemaPathStep] {
        &self.0
    }

    fn prepended(&self, step: NominalSchemaPathStep) -> Self {
        let mut steps = Vec::with_capacity(self.0.len() + 1);
        steps.push(step);
        steps.extend_from_slice(&self.0);
        Self(steps.into_boxed_slice())
    }
}

/// Mutable construction authority for project-nominal runtime projections.
///
/// This context exists only while one semantic generation is being prepared.
/// C2.4 consumes its accepted cache into the final immutable catalog; it is
/// never retained beside a published [`FinalSemanticAnalysis`].
pub(crate) struct RuntimeNominalProjectionContext<'a> {
    environment: Option<&'a crate::registration::RegisteredTypeCheckEnv>,
    semantic_shapes: Option<&'a super::AcceptedSemanticShapeCatalog>,
    project_nominals: &'a super::nominal_semantic::ProjectNominalSemanticCatalog,
    symbols: &'a ProjectSymbolTable,
    types: &'a BTreeMap<TypeId, TypeKind>,
    root_limits: NominalResolutionLimits,
    aggregate_limits: NominalAggregationLimits,
    aggregate_work: u64,
    visiting: BTreeSet<SemanticTypeDigest>,
    accepted: BTreeMap<SemanticTypeDigest, RuntimeProjectNominalProjection>,
    control: FinalSemanticAnalysisControl<'a>,
}

/// Fresh work budget for one requested nominal projection root.
pub(crate) struct ProjectionBudget {
    limits: NominalResolutionLimits,
    nodes: u64,
    depth: u16,
    work: u64,
}

/// Limit namespace for one projection operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NominalProjectionLimitKind {
    Root(NominalResolutionLimitKind),
    Project(NominalAggregationLimitKind),
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum NominalSchemaProjectionError {
    #[error(transparent)]
    SemanticPath(#[from] arcweft_lang_hir::project::HirSemanticPathLookupError),
    #[error(transparent)]
    DeclarationProjection(#[from] crate::types::TypeInstantiationError),
    #[error(transparent)]
    NominalInstantiation(#[from] super::CheckedProjectNominalInstantiationError),
    #[error(transparent)]
    ParameterContract(#[from] crate::callable::CheckedCallableParameterContractError),
    #[error(transparent)]
    SourceGraph(Box<RuntimeNominalGraphProjectionError>),
    #[error(transparent)]
    GenericUse(#[from] crate::types::TypeGenericUseError),
    #[error(transparent)]
    TypeRootProjection(arcweft_lang_hir::project::HirExpressionTypeRootProjectionError),
    #[error("project-nominal schema projection was cancelled")]
    Cancelled,
    #[error("project-nominal projection exceeded {kind:?}: observed {observed}, maximum {maximum}")]
    LimitExceeded {
        kind: NominalProjectionLimitKind,
        observed: u64,
        maximum: u64,
    },
    #[error("project-nominal projection accounting overflowed")]
    ArithmeticOverflow,
    #[error("checked nominal semantic identity differs from its canonical type identity")]
    IdentityMismatch {
        requested: SemanticTypeDigest,
        projected: SemanticTypeDigest,
    },
    #[error("checked nominal belongs to a different project-symbol generation")]
    GenerationMismatch,
    #[error("checked project nominal `{nominal}` is absent from its symbol world")]
    MissingDeclaration { nominal: String },
    #[error("checked project nominal `{nominal}` has owner {actual:?}, expected {expected:?}")]
    OwnerMismatch {
        nominal: String,
        expected: arcweft_lang_hir::identity::ItemId,
        actual: arcweft_lang_hir::identity::ItemId,
    },
    #[error("checked project nominal `{nominal}` expected {expected} argument(s), found {actual}")]
    WrongArity {
        nominal: String,
        expected: usize,
        actual: usize,
    },
    #[error("prepared nominal requests disagree for semantic type {semantic_type:?}")]
    ConflictingRequest { semantic_type: SemanticTypeDigest },
    #[error("final semantic inventory dropped nominal request {semantic_type:?}")]
    MissingFinalRequest { semantic_type: SemanticTypeDigest },
    #[error(
        "final semantic inventory introduced nominal request {semantic_type:?} after projection"
    )]
    UnexpectedFinalRequest { semantic_type: SemanticTypeDigest },
    #[error("sealed nominal catalog is missing semantic type {semantic_type:?}")]
    MissingCachedProjection { semantic_type: SemanticTypeDigest },
    #[error("accepted final semantic analysis has no type fact for {ty:?}")]
    MissingTypeFact { ty: TypeId },
    #[error("projected semantic type has no type fact for {ty:?}")]
    MissingProjectedSemanticType { ty: TypeId },
    #[error("projected semantic type has no resolution report for {ty:?}")]
    MissingProjectedSemanticResolution { ty: TypeId },
    #[error("projected semantic type resolution disagrees with its type fact for {ty:?}")]
    MismatchedProjectedSemanticResolution { ty: TypeId },
    #[error("checked Entry nominal relation is inconsistent for semantic type {semantic_type:?}")]
    InvalidEntryNominalRelation { semantic_type: SemanticTypeDigest },
    #[error(
        "checked project field relation is inconsistent for semantic type {owner:?}, field {ordinal}"
    )]
    InvalidProjectFieldRelation {
        owner: SemanticTypeDigest,
        ordinal: u32,
    },
    #[error("checked type is not a supported closed project-nominal schema leaf")]
    UnsupportedLeaf {
        path: NominalSchemaPath,
        ty: Box<TypeKind>,
    },
    #[error("project nominal `{nominal}` is not a runtime struct or enum")]
    UnsupportedDeclaration { nominal: String },
    #[error("project nominal `{nominal}` has an invalid canonical runtime schema: {reason}")]
    InvalidRuntimeSchema { nominal: String, reason: String },
    #[error("{path}: {reason}")]
    InvalidShape { path: String, reason: String },
}

/// Closed declaration family retained with one checked runtime nominal schema.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeProjectNominalKind {
    Record,
    Variant,
}

/// Sole semantic projection of one checked project nominal into its stable
/// runtime identity and canonical layout schema.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectNominalProjection {
    checked: CheckedProjectNominal,
    nominal: RuntimeNominalTypeId,
    layout: TypeLayoutHash,
    graph: Arc<RuntimeNominalSchemaGraph>,
    kind: RuntimeProjectNominalKind,
    record_fields: Box<[RuntimeProjectRecordFieldProjection]>,
    variant_cases: Box<[RuntimeProjectVariantCaseProjection]>,
}

/// Canonical typed join between one project declaration field and its runtime
/// layout coordinate. This relation is emitted by the sole schema expander;
/// record sealing never rewalks the declaration or reconstructs it by name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectRecordFieldProjection {
    runtime_field: RuntimeRecordFieldId,
    declaration_ordinal: u32,
    name: ModuleSegment,
    ty: TypeKind,
    field_type: SemanticTypeDigest,
}

/// Canonical typed join between one project enum case and its instantiated
/// payload. Runtime consumers never rewalk HIR declarations after C2.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectVariantCaseProjection {
    ordinal: u32,
    diagnostic_name: ModuleSegment,
    payload: Option<TypeKind>,
}

impl RuntimeProjectVariantCaseProjection {
    pub const fn ordinal(&self) -> u32 {
        self.ordinal
    }

    pub const fn diagnostic_name(&self) -> &ModuleSegment {
        &self.diagnostic_name
    }

    pub const fn payload(&self) -> Option<&TypeKind> {
        self.payload.as_ref()
    }
}

/// Borrowed exact join between one checked project-field selection and the
/// sole sealed runtime nominal catalog.
#[derive(Clone, Copy, Debug)]
pub struct RuntimeProjectFieldProjection<'a> {
    owner: &'a RuntimeProjectNominalProjection,
    field: &'a RuntimeProjectRecordFieldProjection,
}

impl RuntimeProjectFieldProjection<'_> {
    pub const fn owner(&self) -> &RuntimeProjectNominalProjection {
        self.owner
    }

    pub const fn field(&self) -> &RuntimeProjectRecordFieldProjection {
        self.field
    }
}

impl RuntimeProjectRecordFieldProjection {
    pub const fn name(&self) -> &ModuleSegment {
        &self.name
    }

    pub const fn runtime_field(&self) -> RuntimeRecordFieldId {
        self.runtime_field
    }

    pub const fn declaration_ordinal(&self) -> u32 {
        self.declaration_ordinal
    }

    pub const fn ty(&self) -> &TypeKind {
        &self.ty
    }

    pub const fn field_type(&self) -> SemanticTypeDigest {
        self.field_type
    }
}

/// One generation-bound request collected before deterministic projection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NominalProjectionRequest {
    semantic_type: SemanticTypeDigest,
    nominal: CheckedProjectNominal,
}

impl NominalProjectionRequest {
    pub(crate) fn new(nominal: CheckedProjectNominal) -> Self {
        Self {
            semantic_type: nominal.identity(),
            nominal,
        }
    }
}

/// Complete projection roots ordered by canonical semantic identity.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RuntimeNominalProjectionRequestInventory {
    requests: NominalProjectionRequestSet,
}

/// Shared canonical set; semantic and runtime inventories own their admission rules.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct NominalProjectionRequestSet {
    by_semantic_type: BTreeMap<SemanticTypeDigest, CheckedProjectNominal>,
}

/// Cache-only C2 state reached by consuming the complete prepared request
/// inventory. This type exposes no projection operation, so seed and Entry
/// sealing cannot discover or project a post-inventory nominal.
pub(crate) struct RuntimeNominalProjectionSeal {
    requested: BTreeMap<SemanticTypeDigest, CheckedProjectNominal>,
    accepted: BTreeMap<SemanticTypeDigest, RuntimeProjectNominalProjection>,
}

/// Final replay evidence required before the immutable catalog can publish.
pub(crate) struct ValidatedRuntimeNominalProjectionSeal {
    accepted: BTreeMap<SemanticTypeDigest, RuntimeProjectNominalProjection>,
}

impl NominalProjectionRequestSet {
    fn nominals(&self) -> impl ExactSizeIterator<Item = &CheckedProjectNominal> {
        self.by_semantic_type.values()
    }

    pub(crate) fn insert(
        &mut self,
        request: NominalProjectionRequest,
    ) -> Result<(), NominalSchemaProjectionError> {
        if request.semantic_type != request.nominal.identity() {
            return Err(NominalSchemaProjectionError::IdentityMismatch {
                requested: request.semantic_type,
                projected: request.nominal.identity(),
            });
        }
        match self.by_semantic_type.entry(request.semantic_type) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(request.nominal);
                Ok(())
            }
            std::collections::btree_map::Entry::Occupied(entry)
                if entry.get() == &request.nominal =>
            {
                Ok(())
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                Err(NominalSchemaProjectionError::ConflictingRequest {
                    semantic_type: *entry.key(),
                })
            }
        }
    }

    fn insert_checked(
        &mut self,
        nominal: &CheckedProjectNominal,
    ) -> Result<(), NominalSchemaProjectionError> {
        self.insert(NominalProjectionRequest::new(nominal.clone()))
    }

    /// Includes expression terms projected into the same declaration binder
    /// used by executable View inputs, before either catalog is sealed.
    fn include_declaration_expressions<'a>(
        &mut self,
        symbols: &ProjectSymbolTable,
        callables: &crate::callable::CheckedCallableCatalog,
        topology: &arcweft_lang_hir::project::HirProjectEvaluationTopology,
        expressions: impl IntoIterator<Item = (arcweft_lang_hir::identity::ExprId, &'a TypeKind)>,
    ) -> Result<(), NominalSchemaProjectionError> {
        for (owner, ty) in expressions {
            let Some(location) = topology.semantic_path(owner.into())? else {
                continue;
            };
            let arcweft_lang_hir::project::HirSemanticPathRoot::Declaration(declaration) =
                location.root()
            else {
                continue;
            };
            if declaration.owner() != arcweft_lang_hir::symbol::CallableDeclarationOwner::View {
                continue;
            }
            let facts = callables
                .project_callable(declaration)
                .map_err(|_| NominalSchemaProjectionError::GenerationMismatch)?;
            let binder = facts
                .signature()
                .function_value_binder()
                .map_err(crate::types::TypeInstantiationError::from)?;
            let projected = binder
                .project_with_control(ty, &mut crate::types::UnmeteredTypeProjection)
                .map_err(crate::types::TypeProjectionError::into_instantiation)?;
            crate::types::visit_project_nominals(projected.view(), &mut |view, nominal| {
                let generics = crate::types::StableGenericReferenceUseCollector::collect_in_scope(
                    view.value(),
                    view.scope(),
                )?;
                if !generics.types().is_empty() || !generics.consts().is_empty() {
                    return Ok(());
                }
                self.insert_type(symbols, view, nominal)
            })?;
        }
        Ok(())
    }

    fn insert_type(
        &mut self,
        symbols: &ProjectSymbolTable,
        view: crate::types::ScopedTypeView<'_>,
        nominal: &crate::types::ProjectNominalType,
    ) -> Result<(), NominalSchemaProjectionError> {
        self.insert_checked(&checked_project_nominal(symbols, view, nominal)?)
    }
}

fn checked_project_nominal(
    symbols: &ProjectSymbolTable,
    view: crate::types::ScopedTypeView<'_>,
    nominal: &crate::types::ProjectNominalType,
) -> Result<CheckedProjectNominal, NominalSchemaProjectionError> {
    let declaration = symbols.nominal(nominal.declaration()).ok_or_else(|| {
        NominalSchemaProjectionError::MissingDeclaration {
            nominal: nominal.declaration().qualified_name(),
        }
    })?;
    if declaration.type_parameters().len() != nominal.arguments().len() {
        return Err(NominalSchemaProjectionError::WrongArity {
            nominal: nominal.declaration().qualified_name(),
            expected: declaration.type_parameters().len(),
            actual: nominal.arguments().len(),
        });
    }
    let (identity, scope) = match view.value().semantic_identity_digest() {
        Ok(identity) => (identity, crate::types::GenericScope::default()),
        Err(_) => (view.semantic_identity_digest()?, view.scope().clone()),
    };
    Ok(CheckedProjectNominal::new(
        nominal.declaration().clone(),
        declaration.owner(),
        identity,
        nominal.arguments().to_vec(),
    )
    .with_scope(scope))
}

fn seal_project_nominal(
    prepared: &super::prepared::PreparedProjectNominal,
    symbols: &ProjectSymbolTable,
    source: &mut PublicationSourceTypes<'_, '_>,
) -> Result<CheckedProjectNominal, FinalSemanticAnalysisError> {
    let ty = source.canonical(prepared.ty())?;
    let TypeKind::ProjectNominal(nominal) = &ty else {
        return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
    };
    Ok(checked_project_nominal(
        symbols,
        source.scope().type_view(&ty),
        nominal,
    )?)
}

impl RuntimeNominalProjectionRequestInventory {
    #[cfg(test)]
    pub(crate) fn insert(
        &mut self,
        request: NominalProjectionRequest,
    ) -> Result<(), NominalSchemaProjectionError> {
        self.requests.insert(request)
    }

    fn visit_type(
        &mut self,
        symbols: &ProjectSymbolTable,
        ty: &TypeKind,
    ) -> Result<(), NominalSchemaProjectionError> {
        self.visit_scoped_type(symbols, crate::types::ScopedTypeView::at_root(ty))
    }

    fn visit_scoped_type(
        &mut self,
        symbols: &ProjectSymbolTable,
        ty: crate::types::ScopedTypeView<'_>,
    ) -> Result<(), NominalSchemaProjectionError> {
        crate::types::visit_project_nominals(ty, &mut |view, nominal| {
            let generics = crate::types::StableGenericReferenceUseCollector::collect_in_scope(
                view.value(),
                view.scope(),
            )?;
            if !generics.types().is_empty() || !generics.consts().is_empty() {
                return Ok(());
            }
            self.requests.insert_type(symbols, view, nominal)
        })
    }

    /// Collects every request reachable from the complete unpublished draft.
    /// Each prepared algebra is matched directly; nested types delegate to the
    /// exhaustive `TypeKind` owner visitor.
    fn from_prepared(
        draft: &FinalSemanticAnalysisDraft,
        symbols: &ProjectSymbolTable,
        type_roots: &HirExpressionTypeRootProjection,
        types: &mut PublicationTypes<'_, '_>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut inventory = Self::default();
        for (owner, ty) in &draft.types {
            if !type_roots.is_non_runtime(*owner) {
                inventory.visit_type(symbols, ty)?;
            }
        }
        for (owner, report) in &draft.type_resolutions {
            if !type_roots.is_non_runtime(*owner) {
                report.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
            }
        }
        for binding in draft.locals.values().chain(draft.captures.values()) {
            binding.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
        }
        for (owner, fact) in &draft.expressions {
            if let Some(ty) = fact.runtime_value_type() {
                let mut source = types.source(*owner)?;
                let ty = source.canonical(ty)?;
                let ty = &ty;
                inventory.visit_scoped_type(symbols, source.scope().type_view(ty))?;
                inventory.requests.include_declaration_expressions(
                    symbols,
                    &draft.checked_callables,
                    draft.selected_expressions.topology(),
                    [(*owner, ty)],
                )?;
            }
            if let Some(carrier) = fact.carrier_block() {
                let mut source = types.source(*owner)?;
                let ty = source.canonical(carrier.carrier_type())?;
                inventory.visit_scoped_type(symbols, source.scope().type_view(&ty))?;
            }
        }
        for (owner, fact) in &draft.patterns {
            let mut source = types.source(*owner)?;
            fact.visit_types(&mut |ty| {
                let ty = source.canonical(ty)?;
                inventory.visit_scoped_type(symbols, source.scope().type_view(&ty))?;
                Ok::<_, FinalSemanticAnalysisError>(())
            })?;
        }
        for (owner, statement) in &draft.statements {
            statement.visit_types(&mut |ty| {
                let mut source = types.source(*owner)?;
                let ty = source.canonical(ty)?;
                inventory.visit_scoped_type(symbols, source.scope().type_view(&ty))?;
                Ok::<_, FinalSemanticAnalysisError>(())
            })?;
            if let Some(owner) = statement.storage_type_source() {
                let ty = draft
                    .expressions
                    .get(&owner)
                    .and_then(PreparedExpressionFact::value_type)
                    .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
                let mut source = types.source(owner)?;
                let ty = source.canonical(ty)?;
                inventory.visit_scoped_type(symbols, source.scope().type_view(&ty))?;
            }
        }
        for item in draft.items.values() {
            item.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
        }
        draft
            .checked_callables
            .visit_parameter_contracts(&mut |ty| inventory.visit_type(symbols, ty))?;
        Ok(inventory)
    }

    /// Recomputes the exact nominal request inventory after Entry sealing and
    /// before the affine statement/effect seal. The post-Entry draft retains
    /// no executable-ingress fallback authority.
    fn from_post_entry(
        draft: &FinalSemanticAnalysisPostEntryDraft,
        symbols: &ProjectSymbolTable,
        type_roots: &HirExpressionTypeRootProjection,
        types: &mut PublicationTypes<'_, '_>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut inventory = Self::default();
        for (owner, ty) in &draft.types {
            if !type_roots.is_non_runtime(*owner) {
                inventory.visit_type(symbols, ty)?;
            }
        }
        for (owner, report) in &draft.type_resolutions {
            if !type_roots.is_non_runtime(*owner) {
                report.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
            }
        }
        for binding in draft.locals.values().chain(draft.captures.values()) {
            binding.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
        }
        for (owner, fact) in &draft.expressions {
            if let Some(ty) = fact.runtime_value_type() {
                let source = types.source(*owner)?;
                inventory.visit_scoped_type(symbols, source.scope().type_view(ty))?;
                inventory.requests.include_declaration_expressions(
                    symbols,
                    &draft.checked_callables,
                    draft.selected_expressions.topology(),
                    [(*owner, ty)],
                )?;
            }
            if let Some(carrier) = fact.carrier_block() {
                let source = types.source(*owner)?;
                inventory
                    .visit_scoped_type(symbols, source.scope().type_view(carrier.carrier_type()))?;
            }
        }
        for (owner, fact) in &draft.patterns {
            let source = types.source(*owner)?;
            fact.visit_types(&mut |ty| {
                inventory.visit_scoped_type(symbols, source.scope().type_view(ty))?;
                Ok::<_, FinalSemanticAnalysisError>(())
            })?;
        }
        for statement in draft.statements.values() {
            statement.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
            if let Some(owner) = statement.storage_type_source() {
                let ty = draft
                    .expressions
                    .get(&owner)
                    .and_then(CheckedExpression::value_type)
                    .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
                let source = types.source(owner)?;
                inventory.visit_scoped_type(symbols, source.scope().type_view(ty))?;
            }
        }
        for item in draft.items.values() {
            item.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
        }
        draft
            .checked_callables
            .visit_parameter_contracts(&mut |ty| inventory.visit_type(symbols, ty))?;
        Ok(inventory)
    }
}

/// Complete semantic nominal roots for the unpublished analysis generation.
///
/// This inventory deliberately includes schemas, diagnostics, callable joins,
/// and semantic-only operands. It is a distinct authority from runtime layout
/// projection even though both reuse the same canonical request-set algebra.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct SemanticNominalRequestInventory {
    requests: NominalProjectionRequestSet,
}

impl SemanticNominalRequestInventory {
    fn nominals(&self) -> impl ExactSizeIterator<Item = &CheckedProjectNominal> {
        self.requests.nominals()
    }

    fn visit_type(
        &mut self,
        symbols: &ProjectSymbolTable,
        ty: &TypeKind,
    ) -> Result<(), NominalSchemaProjectionError> {
        self.visit_scoped_type(symbols, crate::types::ScopedTypeView::at_root(ty))
    }

    fn visit_scoped_type(
        &mut self,
        symbols: &ProjectSymbolTable,
        ty: crate::types::ScopedTypeView<'_>,
    ) -> Result<(), NominalSchemaProjectionError> {
        crate::types::visit_project_nominals(ty, &mut |view, nominal| {
            let generics = crate::types::StableGenericReferenceUseCollector::collect_in_scope(
                view.value(),
                view.scope(),
            )?;
            // References to an enclosing quantifier retain that enclosing
            // template's authority until application. Declaration-owned free
            // parameters already have stable semantic identities of their own.
            if generics
                .types()
                .iter()
                .any(|reference| matches!(reference, crate::types::GenericTypeReference::Bound(_)))
                || generics.consts().iter().any(|reference| {
                    matches!(reference, crate::types::GenericConstReference::Bound(_))
                })
            {
                return Ok(());
            }
            self.requests.insert_type(symbols, view, nominal)
        })
    }

    /// Includes the exact semantic-only HIR roots and their resolution products.
    fn include_projected_semantic_types(
        &mut self,
        type_roots: &HirExpressionTypeRootProjection,
        types: &BTreeMap<TypeId, TypeKind>,
        type_resolutions: &BTreeMap<TypeId, TypeResolutionReport>,
        symbols: &ProjectSymbolTable,
    ) -> Result<(), NominalSchemaProjectionError> {
        for ty in type_roots.semantic_types() {
            let type_fact = types
                .get(&ty)
                .ok_or(NominalSchemaProjectionError::MissingProjectedSemanticType { ty })?;
            let report = type_resolutions
                .get(&ty)
                .ok_or(NominalSchemaProjectionError::MissingProjectedSemanticResolution { ty })?;
            let ResolvedTypeRefOutcome::Complete(product) = report.outcome() else {
                return Err(
                    NominalSchemaProjectionError::MismatchedProjectedSemanticResolution { ty },
                );
            };
            if product.root() != ty || product.recovered() != type_fact {
                return Err(
                    NominalSchemaProjectionError::MismatchedProjectedSemanticResolution { ty },
                );
            }
            self.visit_type(symbols, type_fact)?;
            report.visit_types(&mut |resolved| self.visit_type(symbols, resolved))?;
        }
        Ok(())
    }

    fn include_text_proxy_semantics(
        &mut self,
        catalog: &crate::checked_text_proxy::PreparedCheckedTextProxyCatalog,
        symbols: &ProjectSymbolTable,
    ) -> Result<(), NominalSchemaProjectionError> {
        catalog.visit_project_nominal_types(&mut |ty| self.visit_type(symbols, ty))
    }

    fn from_prepared(
        draft: &FinalSemanticAnalysisDraft,
        symbols: &ProjectSymbolTable,
        types: &mut PublicationTypes<'_, '_>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut inventory = Self::default();
        collect_prepared_semantic_nominals(draft, symbols, &mut inventory, types)?;
        Ok(inventory)
    }

    fn from_post_entry(
        draft: &FinalSemanticAnalysisPostEntryDraft,
        symbols: &ProjectSymbolTable,
        types: &mut PublicationTypes<'_, '_>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut inventory = Self::default();
        collect_post_entry_semantic_nominals(draft, symbols, &mut inventory, types)?;
        Ok(inventory)
    }
}

fn collect_prepared_semantic_nominals(
    draft: &FinalSemanticAnalysisDraft,
    symbols: &ProjectSymbolTable,
    inventory: &mut SemanticNominalRequestInventory,
    types: &mut PublicationTypes<'_, '_>,
) -> Result<(), FinalSemanticAnalysisError> {
    for ty in draft.types.values() {
        inventory.visit_type(symbols, ty)?;
    }
    for report in draft.type_resolutions.values() {
        report.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    }
    for binding in draft.locals.values().chain(draft.captures.values()) {
        binding.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    }
    for (owner, fact) in &draft.expressions {
        let mut source = types.source(*owner)?;
        fact.visit_types(&mut |ty| {
            let ty = source.canonical(ty)?;
            inventory.visit_scoped_type(symbols, source.scope().type_view(&ty))?;
            Ok::<_, FinalSemanticAnalysisError>(())
        })?;
        fact.visit_canonical_types(&mut |ty| {
            inventory.visit_scoped_type(symbols, source.scope().type_view(ty))
        })?;
        if let Some(ty) = fact.runtime_value_type() {
            let ty = source.canonical(ty)?;
            inventory.requests.include_declaration_expressions(
                symbols,
                &draft.checked_callables,
                draft.selected_expressions.topology(),
                [(*owner, &ty)],
            )?;
        }
    }
    for (owner, fact) in &draft.patterns {
        let mut source = types.source(*owner)?;
        match fact {
            PreparedPatternFact::Resolved(value) => value.resolution().visit_types(&mut |ty| {
                inventory.visit_scoped_type(symbols, source.scope().type_view(ty))
            })?,
            PreparedPatternFact::TypedBinding(value) => {
                let checked = value.seal(&draft.types, &mut source)?;
                checked.visit_types(&mut |ty| {
                    inventory.visit_scoped_type(symbols, source.scope().type_view(ty))
                })?;
                continue;
            }
            PreparedPatternFact::Record(_) | PreparedPatternFact::Variant(_) => {}
        }
        fact.visit_types(&mut |ty| {
            let ty = source.canonical(ty)?;
            inventory.visit_scoped_type(symbols, source.scope().type_view(&ty))?;
            Ok::<_, FinalSemanticAnalysisError>(())
        })?;
    }
    for (owner, statement) in &draft.statements {
        statement.visit_types(&mut |ty| {
            let mut source = types.source(*owner)?;
            let ty = source.canonical(ty)?;
            inventory.visit_scoped_type(symbols, source.scope().type_view(&ty))?;
            Ok::<_, FinalSemanticAnalysisError>(())
        })?;
    }
    for item in draft.items.values() {
        item.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    }
    for call in draft.calls.values() {
        call.visit_types(&mut |ty| inventory.visit_scoped_type(symbols, ty))?;
    }
    for joined in draft.callable_joins.values() {
        match joined {
            Ok(join) => join.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?,
            Err(error) => error.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?,
        }
    }
    draft
        .checked_callables
        .visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    draft
        .checked_callables
        .visit_parameter_contracts(&mut |ty| inventory.visit_type(symbols, ty))?;
    Ok(())
}

fn collect_post_entry_semantic_nominals(
    draft: &FinalSemanticAnalysisPostEntryDraft,
    symbols: &ProjectSymbolTable,
    inventory: &mut SemanticNominalRequestInventory,
    types: &mut PublicationTypes<'_, '_>,
) -> Result<(), FinalSemanticAnalysisError> {
    for ty in draft.types.values() {
        inventory.visit_type(symbols, ty)?;
    }
    for report in draft.type_resolutions.values() {
        report.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    }
    for binding in draft.locals.values().chain(draft.captures.values()) {
        binding.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    }
    for (owner, fact) in &draft.expressions {
        let source = types.source(*owner)?;
        fact.visit_types(&mut |ty| {
            inventory.visit_scoped_type(symbols, source.scope().type_view(ty))?;
            Ok::<_, FinalSemanticAnalysisError>(())
        })?;
        if let Some(ty) = fact.runtime_value_type() {
            inventory.requests.include_declaration_expressions(
                symbols,
                &draft.checked_callables,
                draft.selected_expressions.topology(),
                [(*owner, ty)],
            )?;
        }
    }
    for (owner, fact) in &draft.patterns {
        let source = types.source(*owner)?;
        fact.visit_types(&mut |ty| {
            inventory.visit_scoped_type(symbols, source.scope().type_view(ty))?;
            Ok::<_, FinalSemanticAnalysisError>(())
        })?;
    }
    for statement in draft.statements.values() {
        statement.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    }
    for item in draft.items.values() {
        item.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    }
    for call in draft.calls.values() {
        call.visit_types(&mut |ty| inventory.visit_scoped_type(symbols, ty))?;
    }
    for joined in draft.callable_joins.values() {
        match joined {
            Ok(join) => join.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?,
            Err(error) => error.visit_types(&mut |ty| inventory.visit_type(symbols, ty))?,
        }
    }
    draft
        .checked_callables
        .visit_types(&mut |ty| inventory.visit_type(symbols, ty))?;
    draft
        .checked_callables
        .visit_parameter_contracts(&mut |ty| inventory.visit_type(symbols, ty))?;
    Ok(())
}

/// Immutable complete runtime-nominal catalog published by final analysis.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RuntimeNominalProjectionCatalog {
    by_semantic_type: BTreeMap<SemanticTypeDigest, RuntimeProjectNominalProjection>,
}

impl RuntimeNominalProjectionCatalog {
    fn get_semantic(
        &self,
        semantic_type: SemanticTypeDigest,
    ) -> Option<&RuntimeProjectNominalProjection> {
        self.by_semantic_type
            .get(&semantic_type)
            .filter(|projection| projection_semantic_digest(projection) == semantic_type)
    }
}

fn projection_semantic_digest(projection: &RuntimeProjectNominalProjection) -> SemanticTypeDigest {
    SemanticTypeDigest::from_bytes(*projection.semantic_identity().as_bytes())
}

impl RuntimeProjectNominalProjection {
    /// Exact checked source request, including instantiated type arguments.
    pub const fn checked(&self) -> &CheckedProjectNominal {
        &self.checked
    }

    pub const fn declaration(&self) -> &ProjectNominalDeclarationId {
        self.checked.declaration()
    }

    pub const fn owner(&self) -> arcweft_lang_hir::identity::ItemId {
        self.checked.owner()
    }

    pub const fn nominal(&self) -> &RuntimeNominalTypeId {
        &self.nominal
    }

    pub const fn semantic_identity(&self) -> RuntimeSemanticTypeId {
        RuntimeSemanticTypeId::from_bytes(*self.checked.identity().as_bytes())
    }

    pub const fn layout(&self) -> TypeLayoutHash {
        self.layout
    }

    /// Source-issued reachable definitions, including exact recursive edges.
    pub const fn graph(&self) -> &Arc<RuntimeNominalSchemaGraph> {
        &self.graph
    }

    pub const fn kind(&self) -> RuntimeProjectNominalKind {
        self.kind
    }

    pub const fn record_fields(&self) -> &[RuntimeProjectRecordFieldProjection] {
        &self.record_fields
    }

    pub const fn variant_cases(&self) -> &[RuntimeProjectVariantCaseProjection] {
        &self.variant_cases
    }

    pub fn record_field(
        &self,
        declaration_ordinal: u32,
    ) -> Option<&RuntimeProjectRecordFieldProjection> {
        self.record_fields
            .get(usize::try_from(declaration_ordinal).ok()?)
            .filter(|field| field.declaration_ordinal == declaration_ordinal)
    }
}

impl From<crate::types::GenericScopeError> for NominalSchemaProjectionError {
    fn from(error: crate::types::GenericScopeError) -> Self {
        Self::GenericUse(crate::types::TypeGenericUseError::Scope(error))
    }
}

impl NominalSchemaProjectionError {
    fn new(reason: impl Into<String>) -> Self {
        Self::InvalidShape {
            path: "nominal".to_owned(),
            reason: reason.into(),
        }
    }

    fn within_step(self, step: NominalSchemaPathStep) -> Self {
        match self {
            Self::UnsupportedLeaf { path, ty } => Self::UnsupportedLeaf {
                path: path.prepended(step),
                ty,
            },
            other => other,
        }
    }
}

impl ProjectionBudget {
    const fn new(limits: NominalResolutionLimits) -> Self {
        Self {
            limits,
            nodes: 0,
            depth: 0,
            work: 0,
        }
    }

    fn enter_node(
        &mut self,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<(), NominalSchemaProjectionError> {
        check_control(control)?;
        let nodes = self
            .nodes
            .checked_add(1)
            .ok_or(NominalSchemaProjectionError::ArithmeticOverflow)?;
        let depth = self
            .depth
            .checked_add(1)
            .ok_or(NominalSchemaProjectionError::ArithmeticOverflow)?;
        let work = self
            .work
            .checked_add(1)
            .ok_or(NominalSchemaProjectionError::ArithmeticOverflow)?;
        check_root_limit(
            NominalResolutionLimitKind::TypeNodesPerReference,
            nodes,
            self.limits.type_nodes_per_reference(),
        )?;
        check_root_limit(
            NominalResolutionLimitKind::RecursiveTypeDepth,
            u64::from(depth),
            u64::from(self.limits.recursive_type_depth()),
        )?;
        check_root_limit(
            NominalResolutionLimitKind::WorkPerReference,
            work,
            self.limits.work_per_reference(),
        )?;
        self.nodes = nodes;
        self.depth = depth;
        self.work = work;
        Ok(())
    }

    fn leave_node(&mut self) {
        debug_assert!(self.depth > 0, "projection depth is balanced");
        self.depth -= 1;
    }

    fn charge_generic_arguments(
        &mut self,
        count: usize,
        control: FinalSemanticAnalysisControl<'_>,
    ) -> Result<(), NominalSchemaProjectionError> {
        check_control(control)?;
        let count =
            u64::try_from(count).map_err(|_| NominalSchemaProjectionError::ArithmeticOverflow)?;
        let work = self
            .work
            .checked_add(count)
            .ok_or(NominalSchemaProjectionError::ArithmeticOverflow)?;
        check_root_limit(
            NominalResolutionLimitKind::GenericArgumentsPerApplication,
            count,
            u64::from(self.limits.generic_arguments_per_application()),
        )?;
        check_root_limit(
            NominalResolutionLimitKind::WorkPerReference,
            work,
            self.limits.work_per_reference(),
        )?;
        self.work = work;
        Ok(())
    }
}

fn check_control(
    control: FinalSemanticAnalysisControl<'_>,
) -> Result<(), NominalSchemaProjectionError> {
    control
        .check()
        .map_err(|_| NominalSchemaProjectionError::Cancelled)
}

fn check_root_limit(
    kind: NominalResolutionLimitKind,
    observed: u64,
    maximum: u64,
) -> Result<(), NominalSchemaProjectionError> {
    if observed > maximum {
        Err(NominalSchemaProjectionError::LimitExceeded {
            kind: NominalProjectionLimitKind::Root(kind),
            observed,
            maximum,
        })
    } else {
        Ok(())
    }
}

impl<'a> RuntimeNominalProjectionContext<'a> {
    pub(crate) const fn new(
        environment: Option<&'a crate::registration::RegisteredTypeCheckEnv>,
        semantic_shapes: Option<&'a super::AcceptedSemanticShapeCatalog>,
        project_nominals: &'a super::nominal_semantic::ProjectNominalSemanticCatalog,
        symbols: &'a ProjectSymbolTable,
        types: &'a BTreeMap<TypeId, TypeKind>,
        root_limits: NominalResolutionLimits,
        aggregate_limits: NominalAggregationLimits,
        control: FinalSemanticAnalysisControl<'a>,
    ) -> Self {
        Self {
            environment,
            semantic_shapes,
            project_nominals,
            symbols,
            types,
            root_limits,
            aggregate_limits,
            aggregate_work: 0,
            visiting: BTreeSet::new(),
            accepted: BTreeMap::new(),
            control,
        }
    }

    pub(crate) fn project_checked(
        &mut self,
        checked: &CheckedProjectNominal,
    ) -> Result<&RuntimeProjectNominalProjection, NominalSchemaProjectionError> {
        self.validate_checked(checked)?;
        self.charge_aggregate_request()?;
        let key = checked.identity();
        if self.accepted.contains_key(&key) {
            return self.accepted.get(&key).ok_or_else(|| {
                NominalSchemaProjectionError::new(
                    "observed projection cache key has no retained projection",
                )
            });
        }
        let budget = ProjectionBudget::new(self.root_limits);
        if !self.visiting.insert(key) {
            return Err(NominalSchemaProjectionError::new(format!(
                "cyclic projection request for semantic type {key:?}"
            )));
        }

        let Some(declaration) = self.symbols.nominal(checked.declaration()) else {
            self.visiting.remove(&key);
            return Err(NominalSchemaProjectionError::MissingDeclaration {
                nominal: checked.declaration().qualified_name(),
            });
        };
        let projection = self.expand(declaration, checked, budget);
        self.visiting.remove(&key);
        let projection = projection?;
        self.accepted.insert(key, projection);
        self.accepted.get(&key).ok_or_else(|| {
            NominalSchemaProjectionError::new(
                "completed projection cache insertion retained no projection",
            )
        })
    }

    pub(crate) fn project_inventory(
        mut self,
        inventory: RuntimeNominalProjectionRequestInventory,
    ) -> Result<RuntimeNominalProjectionSeal, NominalSchemaProjectionError> {
        for (semantic_type, nominal) in &inventory.requests.by_semantic_type {
            if *semantic_type != nominal.identity() {
                return Err(NominalSchemaProjectionError::IdentityMismatch {
                    requested: *semantic_type,
                    projected: nominal.identity(),
                });
            }
            self.project_checked(nominal)?;
        }
        Ok(RuntimeNominalProjectionSeal {
            requested: inventory.requests.by_semantic_type,
            accepted: self.accepted,
        })
    }

    fn validate_checked(
        &self,
        checked: &CheckedProjectNominal,
    ) -> Result<(), NominalSchemaProjectionError> {
        validate_checked_nominal(self.symbols, checked)
    }

    fn charge_aggregate_request(&mut self) -> Result<(), NominalSchemaProjectionError> {
        check_control(self.control)?;
        let observed = self
            .aggregate_work
            .checked_add(1)
            .ok_or(NominalSchemaProjectionError::ArithmeticOverflow)?;
        let maximum = self.aggregate_limits.work_per_project();
        if observed > maximum {
            return Err(NominalSchemaProjectionError::LimitExceeded {
                kind: NominalProjectionLimitKind::Project(
                    NominalAggregationLimitKind::WorkPerProject,
                ),
                observed,
                maximum,
            });
        }
        self.aggregate_work = observed;
        Ok(())
    }

    fn expand(
        &self,
        declaration: &ProjectNominalDeclaration,
        checked: &CheckedProjectNominal,
        budget: ProjectionBudget,
    ) -> Result<RuntimeProjectNominalProjection, NominalSchemaProjectionError> {
        let (kind, record_fields, variant_cases) = match declaration.body() {
            ProjectNominalBody::Struct { fields } => {
                let fields = fields
                    .iter()
                    .enumerate()
                    .map(|(ordinal, field)| {
                        let declaration_ordinal = u32::try_from(ordinal)
                            .map_err(|_| NominalSchemaProjectionError::ArithmeticOverflow)?;
                        let runtime_field =
                            RuntimeRecordFieldId::try_from_zero_based_ordinal(ordinal)
                                .map_err(|_| NominalSchemaProjectionError::ArithmeticOverflow)?;
                        let declared = self.types.get(&field.ty()).ok_or(
                            NominalSchemaProjectionError::MissingTypeFact { ty: field.ty() },
                        )?;
                        let ty = checked.instantiate_declaration_type(declaration, declared)?;
                        let field_type = ty.semantic_identity_digest_in_scope(checked.scope())?;
                        Ok::<_, NominalSchemaProjectionError>(RuntimeProjectRecordFieldProjection {
                            runtime_field,
                            declaration_ordinal,
                            name: field.name().clone(),
                            ty,
                            field_type,
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice();
                (
                    RuntimeProjectNominalKind::Record,
                    fields,
                    Vec::new().into_boxed_slice(),
                )
            }
            ProjectNominalBody::Enum { variants } => {
                let accepted = self
                    .project_nominals
                    .get(checked.identity())
                    .and_then(|definition| definition.cases())
                    .filter(|cases| cases.len() == variants.len())
                    .ok_or_else(|| {
                        NominalSchemaProjectionError::new(
                            "enum cases have no complete accepted semantic definition",
                        )
                    })?;
                let cases = variants
                    .iter()
                    .zip(accepted)
                    .enumerate()
                    .map(|(ordinal, (variant, accepted))| {
                        let ordinal = u32::try_from(ordinal)
                            .map_err(|_| NominalSchemaProjectionError::ArithmeticOverflow)?;
                        if accepted.ordinal() != ordinal
                            || accepted.diagnostic_name() != variant.name().as_str()
                        {
                            return Err(NominalSchemaProjectionError::new(
                                "enum case differs from its accepted semantic definition",
                            ));
                        }
                        let payload = accepted.payload_type(checked).map_err(|_| {
                            NominalSchemaProjectionError::new(
                                "enum payload cannot be projected from its accepted semantic case",
                            )
                        })?;
                        Ok::<_, NominalSchemaProjectionError>(RuntimeProjectVariantCaseProjection {
                            ordinal,
                            diagnostic_name: variant.name().clone(),
                            payload,
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice();
                (
                    RuntimeProjectNominalKind::Variant,
                    Vec::new().into_boxed_slice(),
                    cases,
                )
            }
            ProjectNominalBody::TypeAlias { .. } => {
                return Err(NominalSchemaProjectionError::UnsupportedDeclaration {
                    nominal: checked.declaration().qualified_name(),
                });
            }
        };
        let semantic_identity = RuntimeSemanticTypeId::from_bytes(*checked.identity().as_bytes());
        let graph = graph::project_checked_nominal(
            self.environment,
            self.symbols,
            self.types,
            self.semantic_shapes,
            self.project_nominals,
            checked,
            budget,
            self.control,
        )?;
        let nominal = RuntimeNominalTypeId::from_checked_digest(*semantic_identity.as_bytes());
        let layout = graph.try_layout_hash(semantic_identity).map_err(|error| {
            NominalSchemaProjectionError::InvalidRuntimeSchema {
                nominal: checked.declaration().qualified_name(),
                reason: error.to_string(),
            }
        })?;
        Ok(RuntimeProjectNominalProjection {
            checked: checked.clone(),
            nominal,
            layout,
            graph: Arc::new(graph),
            kind,
            record_fields,
            variant_cases,
        })
    }

    #[cfg(test)]
    const fn aggregate_work(&self) -> u64 {
        self.aggregate_work
    }

    #[cfg(test)]
    fn accepted_len(&self) -> usize {
        self.accepted.len()
    }
}

impl RuntimeNominalProjectionSeal {
    pub(crate) fn get_cached(
        &self,
        checked: &CheckedProjectNominal,
    ) -> Result<&RuntimeProjectNominalProjection, NominalSchemaProjectionError> {
        let requested = self.requested.get(&checked.identity()).ok_or(
            NominalSchemaProjectionError::UnexpectedFinalRequest {
                semantic_type: checked.identity(),
            },
        )?;
        if requested != checked {
            return Err(NominalSchemaProjectionError::ConflictingRequest {
                semantic_type: checked.identity(),
            });
        }
        let projection = self.accepted.get(&checked.identity()).ok_or(
            NominalSchemaProjectionError::MissingCachedProjection {
                semantic_type: checked.identity(),
            },
        )?;
        let projected = projection_semantic_digest(projection);
        if projected != checked.identity() {
            return Err(NominalSchemaProjectionError::IdentityMismatch {
                requested: checked.identity(),
                projected,
            });
        }
        Ok(projection)
    }

    pub(crate) fn validate_final_inventory(
        self,
        final_inventory: RuntimeNominalProjectionRequestInventory,
    ) -> Result<ValidatedRuntimeNominalProjectionSeal, NominalSchemaProjectionError> {
        for (semantic_type, requested) in &self.requested {
            let Some(final_request) = final_inventory.requests.by_semantic_type.get(semantic_type)
            else {
                return Err(NominalSchemaProjectionError::MissingFinalRequest {
                    semantic_type: *semantic_type,
                });
            };
            if final_request != requested {
                return Err(NominalSchemaProjectionError::ConflictingRequest {
                    semantic_type: *semantic_type,
                });
            }
            if !self.accepted.contains_key(semantic_type) {
                return Err(NominalSchemaProjectionError::MissingCachedProjection {
                    semantic_type: *semantic_type,
                });
            }
        }
        if let Some(semantic_type) = final_inventory
            .requests
            .by_semantic_type
            .keys()
            .find(|semantic_type| !self.requested.contains_key(semantic_type))
        {
            return Err(NominalSchemaProjectionError::UnexpectedFinalRequest {
                semantic_type: *semantic_type,
            });
        }
        Ok(ValidatedRuntimeNominalProjectionSeal {
            accepted: self.accepted,
        })
    }
}

impl ValidatedRuntimeNominalProjectionSeal {
    pub(crate) fn finish(self) -> RuntimeNominalProjectionCatalog {
        RuntimeNominalProjectionCatalog {
            by_semantic_type: self.accepted,
        }
    }
}

pub(super) fn validate_checked_nominal(
    symbols: &ProjectSymbolTable,
    checked: &CheckedProjectNominal,
) -> Result<(), NominalSchemaProjectionError> {
    if checked.declaration().world() != symbols.world()
        || checked.declaration().revision() != *symbols.revision()
    {
        return Err(NominalSchemaProjectionError::GenerationMismatch);
    }
    let declaration = symbols.nominal(checked.declaration()).ok_or_else(|| {
        NominalSchemaProjectionError::MissingDeclaration {
            nominal: checked.declaration().qualified_name(),
        }
    })?;
    if declaration.owner() != checked.owner() {
        return Err(NominalSchemaProjectionError::OwnerMismatch {
            nominal: checked.declaration().qualified_name(),
            expected: declaration.owner(),
            actual: checked.owner(),
        });
    }
    if declaration.type_parameters().len() != checked.arguments().len() {
        return Err(NominalSchemaProjectionError::WrongArity {
            nominal: checked.declaration().qualified_name(),
            expected: declaration.type_parameters().len(),
            actual: checked.arguments().len(),
        });
    }
    let projected = checked
        .ty()
        .semantic_identity_digest_in_scope(checked.scope())?;
    if checked.identity() != projected {
        return Err(NominalSchemaProjectionError::IdentityMismatch {
            requested: checked.identity(),
            projected,
        });
    }
    Ok(())
}

pub(super) fn seal_nominal_draft(
    draft: FinalSemanticAnalysisDraft,
    entry_ingress: super::PreparedEntryIngressSeal,
    project: crate::final_analysis::HirAnalysisProjectView<'_>,
    symbols: &ProjectSymbolTable,
    record_invariants: super::record_invariants::CheckedRecordInvariants,
    semantic_shapes: super::AcceptedSemanticShapeCatalog,
    authority: super::report::FinalSemanticAnalysisAuthority,
    control: FinalSemanticAnalysisControl<'_>,
    type_effects: PublicationTypeEffects<'_, '_>,
) -> Result<FinalSemanticAnalysis, FinalSemanticProjectError> {
    let callables = Arc::clone(&draft.checked_callables);
    let entry_ingress = entry_ingress.admit_initial_flows(&callables, control)?;
    let topology = Arc::clone(draft.selected_expressions.topology());
    let mut types = PublicationTypes::new(&callables, &topology, type_effects);
    let type_roots = project
        .type_root_projection()
        .map_err(NominalSchemaProjectionError::TypeRootProjection)?;
    let mut semantic_inventory =
        SemanticNominalRequestInventory::from_prepared(&draft, symbols, &mut types)?;
    semantic_inventory.include_projected_semantic_types(
        &type_roots,
        &draft.types,
        &draft.type_resolutions,
        symbols,
    )?;
    semantic_inventory.include_text_proxy_semantics(&draft.text_proxies, symbols)?;
    let project_nominals = super::nominal_semantic::ProjectNominalSemanticCatalog::build(
        semantic_inventory.nominals(),
        symbols,
        &draft.types,
        &record_invariants,
        control,
    )?;
    let runtime_inventory = RuntimeNominalProjectionRequestInventory::from_prepared(
        &draft,
        symbols,
        &type_roots,
        &mut types,
    )?;
    let mut parts = draft.into_parts();
    let context = RuntimeNominalProjectionContext::new(
        match &authority {
            super::report::FinalSemanticAnalysisAuthority::Registered(world) => {
                Some(world.environment())
            }
            #[cfg(test)]
            super::report::FinalSemanticAnalysisAuthority::Fixture => None,
        },
        Some(&semantic_shapes),
        &project_nominals,
        symbols,
        &parts.types,
        NominalResolutionLimits::PRODUCTION,
        NominalAggregationLimits::PRODUCTION,
        control,
    );
    let seal = context.project_inventory(runtime_inventory)?;
    let prepared_expressions = std::mem::take(&mut parts.expressions);
    let mut sealed_record_expressions = {
        let coordinates =
            SemanticCoordinateIndex::new(parts.accepted_roots.as_ref(), &parts.structural_edges);
        preseal_project_record_expressions(
            &prepared_expressions,
            &parts.locals,
            &seal,
            &coordinates,
            &parts.structural_edges,
            symbols,
            &mut types,
        )?
    };
    let mut record_fields = BTreeMap::new();
    let mut entries = BTreeMap::new();
    let mut expressions = BTreeMap::new();
    for (owner, fact) in prepared_expressions {
        if let PreparedExpressionFact::Entry(entry) = fact {
            entries.insert(owner, entry);
            continue;
        }
        let sealed_record = sealed_record_expressions.remove(&owner);
        let (fact, fields) = seal_prepared_expression(
            owner,
            fact,
            &seal,
            &project_nominals,
            sealed_record,
            symbols,
            &mut types.source(owner)?,
        )?;
        if let Some(fields) = fields {
            record_fields.insert(owner, fields);
        }
        expressions.insert(owner, fact);
    }
    if !sealed_record_expressions.is_empty() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily.into());
    }
    parts
        .structural_edges
        .attach_record_fields(record_fields)
        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
    let prepared_patterns = std::mem::take(&mut parts.patterns);
    let mut sealed_record_patterns = {
        let coordinates =
            SemanticCoordinateIndex::new(parts.accepted_roots.as_ref(), &parts.structural_edges);
        preseal_record_patterns(
            &prepared_patterns,
            &parts.locals,
            &seal,
            &coordinates,
            symbols,
            &mut types,
        )?
    };
    let patterns = prepared_patterns
        .into_iter()
        .map(|(owner, fact)| {
            seal_prepared_pattern(
                owner,
                fact,
                &project_nominals,
                sealed_record_patterns.remove(&owner),
                &parts.types,
                &mut types.source(owner)?,
            )
            .map(|fact| (owner, fact))
        })
        .collect::<Result<_, _>>()?;
    if !sealed_record_patterns.is_empty() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily.into());
    }
    let statements = std::mem::take(&mut parts.statements)
        .into_iter()
        .map(|(owner, fact)| {
            fact.seal_types(|ty| types.source(owner)?.canonical(&ty))
                .map(|fact| (owner, fact))
        })
        .collect::<Result<_, _>>()?;
    let mut draft = parts.into_post_entry(expressions, patterns, statements)?;
    let checked_entries = {
        let authority = crate::entry::PreparedEntrySemanticAuthority::new(
            &draft.types,
            &draft.items,
            &draft.calls,
            &callables,
            &seal,
        );
        crate::entry::check_prepared_project_entries(project, symbols, &authority, entry_ingress)
            .map_err(|diagnostics| FinalSemanticProjectError::Entry(diagnostics.into()))?
    };
    for (owner, entry) in entries {
        let checked = seal_prepared_entry_expression(
            owner,
            *entry,
            &checked_entries,
            &mut types.source(owner)?,
        )?;
        if draft.expressions.insert(owner, checked).is_some() {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily.into());
        }
    }
    let prepared_expressions = std::mem::take(&mut draft.expressions);
    draft.expressions = super::execution_plan::seal(
        project,
        control,
        prepared_expressions,
        &draft.calls,
        &draft.statements,
        draft.selected_expressions.dialogue_lines(),
    )?;
    let final_runtime_inventory = RuntimeNominalProjectionRequestInventory::from_post_entry(
        &draft,
        symbols,
        &type_roots,
        &mut types,
    )?;
    let mut final_semantic_inventory =
        SemanticNominalRequestInventory::from_post_entry(&draft, symbols, &mut types)?;
    final_semantic_inventory.include_projected_semantic_types(
        &type_roots,
        &draft.types,
        &draft.type_resolutions,
        symbols,
    )?;
    final_semantic_inventory.include_text_proxy_semantics(&draft.text_proxies, symbols)?;
    project_nominals.validate_inventory(final_semantic_inventory.nominals())?;
    let runtime_nominals = seal
        .validate_final_inventory(final_runtime_inventory)?
        .finish();
    // Nominal type projection is complete. The report seals declaration
    // interfaces with exclusive access to the original callable catalog.
    drop(callables);
    Ok(draft.seal(
        project,
        symbols,
        checked_entries,
        project_nominals,
        semantic_shapes,
        runtime_nominals,
        authority,
        control,
    )?)
}

fn seal_prepared_entry_expression(
    owner: arcweft_lang_hir::identity::ExprId,
    prepared: super::prepared::PreparedEntryExpression,
    checked_entries: &crate::entry::CheckedEntryCatalog,
    types: &mut PublicationSourceTypes<'_, '_>,
) -> Result<CheckedExpression, FinalSemanticAnalysisError> {
    let (reference, shell) = prepared.into_parts();
    let (value, effects) = shell.seal_value(owner, types)?;
    let value_type = types.digest(value.source_type())?;
    let binding = checked_entries
        .get_public(reference.diagnostic_public_id())
        .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
    let reference =
        crate::final_analysis::CheckedEntryReference::seal(reference, value_type, binding)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    Ok(CheckedExpression::typed_value(
        value,
        effects,
        CheckedExpressionResolution::Value(crate::final_analysis::CheckedValueResolution::Entry(
            reference,
        )),
    ))
}

struct SealedProjectRecordExpression {
    nominal: CheckedProjectNominal,
    fields: Box<[CheckedExpressionRecordField]>,
}

fn preseal_project_record_expressions(
    expressions: &BTreeMap<arcweft_lang_hir::identity::ExprId, PreparedExpressionFact>,
    locals: &BTreeMap<arcweft_lang_hir::identity::LocalId, super::CheckedBinding>,
    context: &RuntimeNominalProjectionSeal,
    coordinates: &SemanticCoordinateIndex<'_, '_>,
    structural_edges: &super::match_edges::CheckedStructuralEdgeDraft,
    symbols: &ProjectSymbolTable,
    types: &mut PublicationTypes<'_, '_>,
) -> Result<
    BTreeMap<arcweft_lang_hir::identity::ExprId, SealedProjectRecordExpression>,
    FinalSemanticAnalysisError,
> {
    expressions
        .iter()
        .filter_map(|(owner, fact)| {
            let prepared = fact.project_record_body()?;
            Some((|| {
                let nominal =
                    seal_project_nominal(prepared.nominal(), symbols, &mut types.source(*owner)?)?;
                let generics = crate::types::StableGenericReferenceUseCollector::collect_in_scope(
                    &nominal.ty(),
                    nominal.scope(),
                )
                .map_err(NominalSchemaProjectionError::from)?;
                let projection = if generics.types().is_empty() && generics.consts().is_empty() {
                    Some(context.get_cached(&nominal)?)
                } else {
                    None
                };
                if projection.is_some_and(|projection| {
                    projection.kind() != RuntimeProjectNominalKind::Record
                        || projection.record_fields().len() != prepared.fields().len()
                }) {
                    return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
                }
                let mut fields = Vec::with_capacity(prepared.fields().len());
                for (expected_source_ordinal, field) in prepared.fields().iter().enumerate() {
                    let expected_source_ordinal = u32::try_from(expected_source_ordinal)
                        .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?;
                    if field.source_ordinal() != expected_source_ordinal {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    }
                    let mut source_types = types.source(*owner)?;
                    let field_type = source_types.canonical(field.field_type())?;
                    let field_type_digest = source_types.digest(&field_type)?;
                    let runtime_field = RuntimeRecordFieldId::try_from_zero_based_ordinal(
                        usize::try_from(field.declaration_ordinal())
                            .map_err(|_| FinalSemanticAnalysisError::InvalidNominalOwner)?,
                    )
                    .map_err(|_| FinalSemanticAnalysisError::InvalidNominalOwner)?;
                    if let Some(projection) = projection {
                        projection
                            .record_field(field.declaration_ordinal())
                            .filter(|projected| {
                                projected.field_type() == field_type_digest
                                    && projected.runtime_field() == runtime_field
                            })
                            .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                    }
                    let source = match field.source() {
                        PreparedRecordValueSource::Expression(source) => {
                            let source_type = expressions
                                .get(&source)
                                .and_then(PreparedExpressionFact::value_type)
                                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                            if types.source(source)?.canonical(source_type)? != field_type {
                                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                            }
                            CheckedRecordValueSource::Expression(
                                CheckedRecordExpressionSource::from_evidence(
                                    coordinates
                                        .expression_evidence(source)
                                        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?,
                                ),
                            )
                        }
                        PreparedRecordValueSource::Local(source) => {
                            let checked = locals
                                .get(&source)
                                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                            if checked.ty() != &field_type {
                                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                            }
                            CheckedRecordValueSource::Binding(
                                CheckedRecordBindingSource::from_evidence(
                                    coordinates
                                        .binding_evidence(source)
                                        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?,
                                ),
                            )
                        }
                    };
                    let slot = structural_edges
                        .record_slot(*owner, field.source_ordinal())
                        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
                    if slot.declaration_ordinal() != field.declaration_ordinal()
                        || slot.field_type() != field_type_digest
                        || slot.source() != field.source()
                        || slot.semantic_id()
                            != CheckedRecordFieldSemanticId::Project(
                                AcceptedRecordFieldSemanticId::issue(
                                    nominal.identity(),
                                    field.declaration_ordinal(),
                                    field_type_digest,
                                ),
                            )
                    {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    }
                    fields.push(
                        CheckedExpressionRecordField::try_new(slot.clone(), runtime_field, source)
                            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
                    );
                }
                Ok((
                    *owner,
                    SealedProjectRecordExpression {
                        nominal,
                        fields: fields.into_boxed_slice(),
                    },
                ))
            })())
        })
        .collect()
}

fn seal_prepared_expression(
    owner: arcweft_lang_hir::identity::ExprId,
    fact: PreparedExpressionFact,
    context: &RuntimeNominalProjectionSeal,
    project_nominals: &super::nominal_semantic::ProjectNominalSemanticCatalog,
    sealed_record: Option<SealedProjectRecordExpression>,
    symbols: &ProjectSymbolTable,
    types: &mut PublicationSourceTypes<'_, '_>,
) -> Result<
    (
        CheckedExpression,
        Option<Box<[CheckedExpressionRecordField]>>,
    ),
    FinalSemanticAnalysisError,
> {
    match fact {
        PreparedExpressionFact::OwnerBound(prepared)
            if matches!(
                prepared.resolution(),
                super::PreparedOwnerBoundResolution::ImplicitNominalBody { .. }
            ) =>
        {
            let (
                shell,
                super::PreparedOwnerBoundResolution::ImplicitNominalBody { identity, body },
            ) = prepared.into_parts()
            else {
                unreachable!("matched nominal body")
            };
            let (body, fields) = seal_prepared_expression(
                owner,
                Arc::unwrap_or_clone(body),
                context,
                project_nominals,
                sealed_record,
                symbols,
                types,
            )?;
            let callable = Arc::unwrap_or_clone(identity)
                .finalize(super::CheckedImplicitCallableBody::Plain(body))?;
            let (value, effects) = shell.seal_value(owner, types)?;
            if types.digest(value.source_type())? != callable.function_type() {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            Ok((
                CheckedExpression::typed_value(
                    value,
                    effects,
                    CheckedExpressionResolution::ImplicitCallable(Box::new(callable)),
                ),
                fields,
            ))
        }
        PreparedExpressionFact::CompileTimeScalar(prepared) => {
            let (shell, scalar, original) = prepared.into_parts();
            let (original, record_fields) = seal_prepared_expression(
                owner,
                original,
                context,
                project_nominals,
                sealed_record,
                symbols,
                types,
            )?;
            if record_fields.is_some() {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let (value, effects) = shell.seal_value(owner, types)?;
            let resolution = CheckedExpressionResolution::CompileTimeScalar(
                super::model::CheckedCompileTimeScalarExpression::new(
                    scalar,
                    original.into_resolution(),
                ),
            );
            Ok((
                CheckedExpression::typed_value(value, effects, resolution),
                None,
            ))
        }
        PreparedExpressionFact::Variant(prepared) => {
            let (shell, variant, selected_ordinal) = prepared.into_parts();
            let variant = variant.try_map_types(&mut |ty| types.canonical(ty))?;
            let (value, effects) = shell.seal_value(owner, types)?;
            if value.source_type() != &variant.ty() {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let variant = seal_variant_owner(variant, project_nominals)?;
            let resolution = CheckedVariantResolution::try_new(variant, selected_ordinal)
                .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
            Ok((
                CheckedExpression::typed_value(
                    value,
                    effects,
                    CheckedExpressionResolution::Variant(resolution),
                ),
                None,
            ))
        }
        PreparedExpressionFact::ProjectNominalTypeValue(prepared) => {
            if sealed_record.is_some() {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let (shell, nominal) = prepared.into_parts();
            let nominal = seal_project_nominal(&nominal, symbols, types)?;
            let type_value = project_nominals.issue_type_value(&nominal)?;
            let (value, effects) = shell.seal_value(owner, types)?;
            if value.type_selection() != CheckedTypeSelection::Expected
                || !effects.is_empty()
                || value.source_type() != &type_value.ty()
                || &nominal != type_value.nominal()
            {
                return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
            }
            Ok((
                CheckedExpression::typed_value(
                    value,
                    effects,
                    CheckedExpressionResolution::TypeValue(type_value),
                ),
                None,
            ))
        }
        PreparedExpressionFact::ProjectField(prepared) => {
            if sealed_record.is_some() {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let (shell, receiver, fields) = prepared.into_parts();
            let mut selections = Vec::with_capacity(fields.len());
            let mut last_type = None;
            for field in fields {
                let super::prepared::PreparedProjectFieldSelection {
                    nominal,
                    declaration_ordinal,
                    field_type,
                    diagnostic_name,
                } = field;
                let nominal = seal_project_nominal(&nominal, symbols, types)?;
                let field_type = types.canonical(&field_type)?;
                let field_type_digest = types.digest(&field_type)?;
                let semantic_field = project_nominals
                    .get(nominal.identity())
                    .filter(|definition| definition.nominal() == &nominal)
                    .and_then(|definition| definition.fields())
                    .and_then(|fields| fields.get(usize::try_from(declaration_ordinal).ok()?))
                    .filter(|field| {
                        field.declaration_ordinal() == declaration_ordinal
                            && field.ty() == &field_type
                            && field.semantic_id()
                                == AcceptedRecordFieldSemanticId::issue(
                                    nominal.identity(),
                                    declaration_ordinal,
                                    field_type_digest,
                                )
                    })
                    .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                let runtime_field = RuntimeRecordFieldId::try_from_zero_based_ordinal(
                    usize::try_from(semantic_field.declaration_ordinal())
                        .map_err(|_| FinalSemanticAnalysisError::InvalidNominalOwner)?,
                )
                .map_err(|_| FinalSemanticAnalysisError::InvalidNominalOwner)?;
                let generics = crate::types::StableGenericReferenceUseCollector::collect_in_scope(
                    &nominal.ty(),
                    nominal.scope(),
                )
                .map_err(NominalSchemaProjectionError::from)?;
                if generics.types().is_empty() && generics.consts().is_empty() {
                    let projected = context
                        .get_cached(&nominal)?
                        .record_field(declaration_ordinal)
                        .filter(|projected| {
                            projected.field_type() == field_type_digest
                                && projected.runtime_field() == runtime_field
                        })
                        .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                    debug_assert_eq!(projected.runtime_field(), runtime_field);
                }
                let semantic_id =
                    CheckedRecordFieldSemanticId::Project(AcceptedRecordFieldSemanticId::issue(
                        nominal.identity(),
                        declaration_ordinal,
                        field_type_digest,
                    ));
                let selection = crate::final_analysis::CheckedFieldSelection::try_new(
                    nominal.identity(),
                    semantic_id,
                    declaration_ordinal,
                    Some(runtime_field),
                    field_type_digest,
                    diagnostic_name,
                )
                .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                selections.push(selection);
                last_type = Some(field_type);
            }
            let (value, effects) = shell.seal_value(owner, types)?;
            if last_type.as_ref() != Some(value.source_type()) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let access = match receiver {
                crate::final_analysis::CheckedFieldReceiver::Binding(base) => {
                    crate::final_analysis::CheckedFieldAccess::try_binding(
                        crate::final_analysis::CheckedPlace::new(
                            base,
                            selections.into_boxed_slice(),
                        ),
                    )
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?
                }
                crate::final_analysis::CheckedFieldReceiver::Expression(_)
                    if selections.len() == 1 =>
                {
                    crate::final_analysis::CheckedFieldAccess::new(
                        selections
                            .pop()
                            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
                        receiver,
                    )
                }
                _ => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
            };
            let checked = CheckedExpression::typed_value(
                value,
                effects,
                CheckedExpressionResolution::Select(
                    crate::final_analysis::CheckedSelectResolution::Field(access),
                ),
            );
            Ok((checked, None))
        }
        PreparedExpressionFact::ProjectRecord(prepared) => {
            let (shell, _, prepared_fields) = prepared.into_parts();
            let sealed_record = sealed_record
                .filter(|sealed| sealed.fields.len() == prepared_fields.len())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            let (value, effects) = shell.seal_value(owner, types)?;
            if value.source_type() != &sealed_record.nominal.ty() {
                return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
            }
            Ok((
                CheckedExpression::typed_value(
                    value,
                    effects,
                    CheckedExpressionResolution::Nominal(sealed_record.nominal),
                ),
                Some(sealed_record.fields),
            ))
        }
        PreparedExpressionFact::Resolved(prepared) if sealed_record.is_none() => {
            Ok((prepared.seal(owner, types)?, None))
        }
        _ => Err(FinalSemanticAnalysisError::UnsealedPreparedC2Owner),
    }
}

struct SealedRecordPatternField {
    source_ordinal: u32,
    declaration_ordinal: u32,
    runtime_field: Option<RuntimeRecordFieldId>,
    semantic_id: CheckedRecordFieldSemanticId,
    ty: TypeKind,
    source: CheckedRecordPatternSource,
}

enum SealedRecordPatternOwner {
    Project {
        nominal: CheckedProjectNominal,
        layout: TypeLayoutHash,
        field_count: u32,
    },
    Environment {
        record: crate::env::nominal::AcceptedEnvironmentRecord,
    },
    VariantPayload {
        payload: crate::types::CheckedVariantPayload,
        field_count: u32,
    },
}

struct SealedRecordPattern {
    owner: SealedRecordPatternOwner,
    fields: Box<[SealedRecordPatternField]>,
    rest: CheckedRecordPatternRest,
}

fn preseal_record_patterns(
    patterns: &BTreeMap<arcweft_lang_hir::identity::PatternId, PreparedPatternFact>,
    locals: &BTreeMap<arcweft_lang_hir::identity::LocalId, super::CheckedBinding>,
    context: &RuntimeNominalProjectionSeal,
    coordinates: &SemanticCoordinateIndex<'_, '_>,
    symbols: &ProjectSymbolTable,
    types: &mut PublicationTypes<'_, '_>,
) -> Result<
    BTreeMap<arcweft_lang_hir::identity::PatternId, SealedRecordPattern>,
    FinalSemanticAnalysisError,
> {
    patterns
        .iter()
        .filter_map(|(owner, fact)| {
            let PreparedPatternFact::Record(prepared) = fact else {
                return None;
            };
            Some((|| {
                let (sealed_owner, projection) = match prepared.owner() {
                    PreparedRecordPatternOwner::Project(nominal) => {
                        let nominal =
                            seal_project_nominal(nominal, symbols, &mut types.source(*owner)?)?;
                        let projection = context.get_cached(&nominal)?;
                        if projection.kind() != RuntimeProjectNominalKind::Record {
                            return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
                        }
                        (
                            SealedRecordPatternOwner::Project {
                                nominal,
                                layout: projection.layout(),
                                field_count: u32::try_from(projection.record_fields().len())
                                    .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?,
                            },
                            Some(projection),
                        )
                    }
                    PreparedRecordPatternOwner::Environment { record } => (
                        SealedRecordPatternOwner::Environment {
                            record: record.clone(),
                        },
                        None,
                    ),
                    PreparedRecordPatternOwner::VariantPayload {
                        payload,
                        field_count,
                    } => {
                        let mut source = types.source(*owner)?;
                        let payload_type = TypeKind::VariantPayload(Box::new(payload.clone()));
                        let TypeKind::VariantPayload(payload) = source.canonical(&payload_type)?
                        else {
                            return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
                        };
                        let fields = payload
                            .shape()
                            .record_fields()
                            .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                        if u32::try_from(fields.len()).ok() != Some(*field_count) {
                            return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
                        }
                        (
                            SealedRecordPatternOwner::VariantPayload {
                                payload: payload
                                    .try_seal()
                                    .map_err(|_| FinalSemanticAnalysisError::InvalidNominalOwner)?,
                                field_count: *field_count,
                            },
                            None,
                        )
                    }
                };
                let mut fields = Vec::with_capacity(prepared.fields().len());
                for field in prepared.fields() {
                    let mut source_types = types.source(*owner)?;
                    let ty = source_types.canonical(field.field_type())?;
                    let field_type = source_types.digest(&ty)?;
                    let declaration_ordinal = field.coordinate().declaration_ordinal();
                    let field_index = usize::try_from(declaration_ordinal)
                        .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?;
                    let (runtime_field, semantic_id) = match (&sealed_owner, projection) {
                        (SealedRecordPatternOwner::Project { nominal, .. }, Some(projection)) => {
                            let projected = projection
                                .record_field(declaration_ordinal)
                                .filter(|projected| projected.field_type() == field_type)
                                .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                            (
                                Some(projected.runtime_field()),
                                CheckedRecordFieldSemanticId::Project(
                                    AcceptedRecordFieldSemanticId::issue(
                                        nominal.identity(),
                                        declaration_ordinal,
                                        field_type,
                                    ),
                                ),
                            )
                        }
                        (SealedRecordPatternOwner::Environment { record }, None) => {
                            let expected = record
                                .semantics()
                                .fields()
                                .get(field_index)
                                .filter(|expected| {
                                    expected.ordinal() == declaration_ordinal
                                        && expected.ty() == &ty
                                })
                                .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                            (
                                None,
                                CheckedRecordFieldSemanticId::Environment(expected.semantic_id()),
                            )
                        }
                        (SealedRecordPatternOwner::VariantPayload { payload, .. }, None) => {
                            let expected = payload
                                .shape()
                                .record_fields()
                                .and_then(|fields| fields.get(field_index))
                                .filter(|expected| {
                                    expected.ordinal() == declaration_ordinal
                                        && expected.ty() == &ty
                                })
                                .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                            (
                                None,
                                CheckedRecordFieldSemanticId::VariantPayload(
                                    expected.semantic_id(),
                                ),
                            )
                        }
                        _ => return Err(FinalSemanticAnalysisError::InvalidNominalOwner),
                    };
                    let source = match field.source() {
                        PreparedRecordPatternSource::Pattern(source) => {
                            let checked = patterns
                                .get(&source)
                                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                            if types.source(source)?.canonical(checked.ty())? != ty {
                                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                            }
                            CheckedRecordPatternSource::pattern(
                                source,
                                StablePatternCoordinate::new([
                                    StablePatternCoordinateStep::RecordField {
                                        field: semantic_id,
                                        source_ordinal: field.source_ordinal(),
                                    },
                                ]),
                            )
                        }
                        PreparedRecordPatternSource::Binding(source) => {
                            let checked = locals
                                .get(&source)
                                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                            if checked.ty() != &ty {
                                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                            }
                            CheckedRecordPatternSource::from_binding(
                                CheckedRecordBindingSource::from_evidence(
                                    coordinates
                                        .binding_evidence(source)
                                        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?,
                                ),
                            )
                        }
                    };
                    fields.push(SealedRecordPatternField {
                        source_ordinal: field.source_ordinal(),
                        declaration_ordinal,
                        runtime_field,
                        semantic_id,
                        ty,
                        source,
                    });
                }
                let rest = match prepared.rest() {
                    PreparedRecordPatternRest::Absent => CheckedRecordPatternRest::Absent,
                    PreparedRecordPatternRest::Ignore => CheckedRecordPatternRest::Ignore,
                    PreparedRecordPatternRest::Binding(source) => {
                        let ty = types.source(*owner)?.canonical(prepared.ty())?;
                        locals
                            .get(&source)
                            .filter(|binding| binding.ty() == &ty)
                            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                        CheckedRecordPatternRest::Binding(
                            CheckedRecordBindingSource::from_evidence(
                                coordinates
                                    .binding_evidence(source)
                                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?,
                            ),
                        )
                    }
                };
                Ok((
                    *owner,
                    SealedRecordPattern {
                        owner: sealed_owner,
                        fields: fields.into_boxed_slice(),
                        rest,
                    },
                ))
            })())
        })
        .collect()
}

fn seal_prepared_pattern(
    _owner: arcweft_lang_hir::identity::PatternId,
    fact: PreparedPatternFact,
    project_nominals: &super::nominal_semantic::ProjectNominalSemanticCatalog,
    sealed_record: Option<SealedRecordPattern>,
    resolved_types: &BTreeMap<TypeId, TypeKind>,
    types: &mut PublicationSourceTypes<'_, '_>,
) -> Result<CheckedPattern, FinalSemanticAnalysisError> {
    match fact {
        PreparedPatternFact::Variant(prepared) => {
            let (ty, owner, selected_ordinal) = prepared.into_parts();
            let ty = types.canonical(&ty)?;
            let owner = owner.try_map_types(&mut |ty| types.canonical(ty))?;
            if ty != owner.ty() {
                return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
            }
            let owner = seal_variant_owner(owner, project_nominals)?;
            let resolution = CheckedVariantResolution::try_new(owner, selected_ordinal)
                .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
            Ok(CheckedPattern::new(
                ty,
                CheckedPatternResolution::Variant(resolution),
            ))
        }
        PreparedPatternFact::Record(prepared) => {
            let (ty, prepared_owner, prepared_fields, prepared_rest) = prepared.into_parts();
            let sealed_record = sealed_record
                .filter(|sealed| sealed.fields.len() == prepared_fields.len())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            let mut fields = Vec::with_capacity(prepared_fields.len());
            for (field, sealed) in prepared_fields
                .into_vec()
                .into_iter()
                .zip(sealed_record.fields.into_vec())
            {
                let (source_ordinal, identity, _, source) = field.into_parts();
                let declaration_ordinal = identity.declaration_ordinal();
                let source_matches = match source {
                    PreparedRecordPatternSource::Pattern(source) => {
                        sealed.source.raw_pattern() == Some(source)
                    }
                    PreparedRecordPatternSource::Binding(source) => sealed
                        .source
                        .binding()
                        .is_some_and(|binding| binding.raw() == source),
                };
                if !source_matches
                    || source_ordinal != sealed.source_ordinal
                    || declaration_ordinal != sealed.declaration_ordinal
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                fields.push(CheckedRecordPatternField::try_new(
                    source_ordinal,
                    declaration_ordinal,
                    sealed.runtime_field,
                    sealed.semantic_id,
                    sealed.ty,
                    sealed.source,
                )?);
            }
            let owner = match (prepared_owner, sealed_record.owner) {
                (
                    PreparedRecordPatternOwner::Project(_),
                    SealedRecordPatternOwner::Project {
                        nominal,
                        layout,
                        field_count,
                    },
                ) => CheckedRecordPatternOwner::project(nominal, layout, field_count),
                (
                    PreparedRecordPatternOwner::Environment { record },
                    SealedRecordPatternOwner::Environment {
                        record: sealed_record,
                    },
                ) if record == sealed_record => CheckedRecordPatternOwner::environment(record),
                (
                    PreparedRecordPatternOwner::VariantPayload {
                        payload: _,
                        field_count,
                    },
                    SealedRecordPatternOwner::VariantPayload {
                        payload: sealed_payload,
                        field_count: sealed_field_count,
                    },
                ) if field_count == sealed_field_count => {
                    CheckedRecordPatternOwner::variant_payload(sealed_payload)
                        .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?
                }
                _ => return Err(FinalSemanticAnalysisError::InvalidNominalOwner),
            };
            let ty = types.canonical(&ty)?;
            if types.digest(&ty)? != owner.semantic_type() {
                return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
            }
            let rest_matches = match (&prepared_rest, &sealed_record.rest) {
                (PreparedRecordPatternRest::Absent, CheckedRecordPatternRest::Absent)
                | (PreparedRecordPatternRest::Ignore, CheckedRecordPatternRest::Ignore) => true,
                (
                    PreparedRecordPatternRest::Binding(raw),
                    CheckedRecordPatternRest::Binding(checked),
                ) => *raw == checked.raw(),
                _ => false,
            };
            if !rest_matches {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let record =
                CheckedRecordPattern::try_new(owner, fields.into_boxed_slice(), sealed_record.rest)
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            Ok(CheckedPattern::new(
                ty,
                CheckedPatternResolution::Record(record),
            ))
        }
        PreparedPatternFact::TypedBinding(binding) if sealed_record.is_none() => {
            binding.seal(resolved_types, types)
        }
        PreparedPatternFact::Resolved(pattern) if sealed_record.is_none() => pattern.seal(types),
        _ => Err(FinalSemanticAnalysisError::WrongPayloadFamily),
    }
}

fn seal_variant_owner(
    prepared: crate::final_analysis::PreparedVariantOwnerSeed,
    project_nominals: &super::nominal_semantic::ProjectNominalSemanticCatalog,
) -> Result<CheckedVariantOwner, FinalSemanticAnalysisError> {
    Ok(prepared.seal(|nominal, prepared_cases| {
        let ty = TypeKind::ProjectNominal(nominal);
        let definition = project_nominals
            .get(ty.semantic_identity_digest()?)
            .filter(|definition| definition.nominal().ty() == ty)
            .ok_or(super::CheckedVariantOwnerError::MissingProjectDefinition)?;
        let cases = definition
            .cases()
            .ok_or(super::CheckedVariantOwnerError::MissingProjectDefinition)?;
        if cases.len() != prepared_cases.len() {
            return Err(super::CheckedVariantOwnerError::MissingProjectDefinition);
        }
        for (accepted, prepared) in cases.iter().zip(prepared_cases) {
            let payload = prepared
                .payload()
                .map(|shape| {
                    shape
                        .try_seal(
                            crate::types::VariantPayloadOwnerFamily::Project,
                            definition.nominal().identity(),
                            prepared.ordinal(),
                            definition.nominal().scope(),
                        )
                        .map_err(|reason| super::CheckedVariantOwnerError::Payload {
                            ordinal: prepared.ordinal(),
                            reason,
                        })
                })
                .transpose()?
                .unwrap_or(crate::types::VariantPayloadShape::Unit);
            if accepted.ordinal() != prepared.ordinal()
                || !accepted.payload().has_same_diagnostic_schema(&payload)
                || prepared.diagnostic_name() != Some(accepted.diagnostic_name())
            {
                return Err(super::CheckedVariantOwnerError::MissingProjectDefinition);
            }
        }
        Ok(definition.nominal().clone())
    })?)
}
impl FinalSemanticAnalysis {
    /// Borrows the sole runtime projection sealed for one semantic nominal
    /// identity. Entry/runtime consumers cannot reconstruct or reproject a
    /// schema from a role key after final publication.
    pub fn runtime_nominal_projection(
        &self,
        semantic_type: SemanticTypeDigest,
    ) -> Option<&RuntimeProjectNominalProjection> {
        self.runtime_nominals().get_semantic(semantic_type)
    }

    /// Borrows the exact sealed runtime relation for one checked field.
    /// Accepted environment fields deliberately return `None`: they have no
    /// executable project-layout coordinate and must be rejected by the
    /// compiler before runtime semantic fact publication.
    pub fn project_runtime_field<'a>(
        &'a self,
        selection: &CheckedFieldSelection,
    ) -> Result<Option<RuntimeProjectFieldProjection<'a>>, NominalSchemaProjectionError> {
        let CheckedRecordFieldSemanticId::Project(semantic_id) = selection.field() else {
            let CheckedRecordFieldSemanticId::Environment(semantic_id) = selection.field() else {
                unreachable!("checked record field identity is a closed algebra");
            };
            return if selection.runtime_field().is_none()
                && semantic_id
                    == crate::env::nominal::AcceptedEnvironmentFieldSemanticId::issue(
                        selection.owner_type(),
                        selection.declaration_ordinal(),
                        selection.field_type(),
                    )
            {
                Ok(None)
            } else {
                Err(NominalSchemaProjectionError::InvalidProjectFieldRelation {
                    owner: selection.owner_type(),
                    ordinal: selection.declaration_ordinal(),
                })
            };
        };
        let owner = self
            .runtime_nominal_projection(selection.owner_type())
            .filter(|owner| owner.kind() == RuntimeProjectNominalKind::Record)
            .ok_or(NominalSchemaProjectionError::MissingCachedProjection {
                semantic_type: selection.owner_type(),
            })?;
        let field = owner
            .record_field(selection.declaration_ordinal())
            .filter(|field| {
                selection.runtime_field() == Some(field.runtime_field())
                    && selection.field_type() == field.field_type()
                    && semantic_id
                        == AcceptedRecordFieldSemanticId::issue(
                            selection.owner_type(),
                            field.declaration_ordinal(),
                            field.field_type(),
                        )
            })
            .ok_or(NominalSchemaProjectionError::InvalidProjectFieldRelation {
                owner: selection.owner_type(),
                ordinal: selection.declaration_ordinal(),
            })?;
        Ok(Some(RuntimeProjectFieldProjection { owner, field }))
    }

    /// Borrows one runtime nominal only after validating the complete sealed
    /// Entry-role relation. The Entry digest domain remains Entry-owned; the
    /// compiler neither recomputes it nor compares it with the unrelated
    /// runtime layout-hash domain.
    pub fn checked_entry_runtime_nominal(
        &self,
        role: &crate::entry::CheckedNominalRole,
    ) -> Result<&RuntimeProjectNominalProjection, NominalSchemaProjectionError> {
        let semantic_type = role.semantic_type();
        let projection = self
            .runtime_nominal_projection(semantic_type)
            .ok_or(NominalSchemaProjectionError::MissingCachedProjection { semantic_type })?;
        if projection.nominal() != role.runtime_nominal()
            || projection.layout() != role.layout()
            || &crate::entry::nominal_schema_digest(projection.layout()) != role.schema_digest()
        {
            return Err(NominalSchemaProjectionError::InvalidEntryNominalRelation {
                semantic_type,
            });
        }
        Ok(projection)
    }
}

impl CheckedFieldSelection {
    /// Projects this selection only through the final sealed nominal catalog.
    pub fn project_runtime_field<'a>(
        &self,
        analysis: &'a FinalSemanticAnalysis,
    ) -> Result<Option<RuntimeProjectFieldProjection<'a>>, NominalSchemaProjectionError> {
        analysis.project_runtime_field(self)
    }
}

#[cfg(test)]
#[path = "nominal_schema/tests.rs"]
mod tests;
