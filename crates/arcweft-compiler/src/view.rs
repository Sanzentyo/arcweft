//! Compiler-owned publication of one validated final-HIR View product.
//!
//! The legacy View AST and flattened-HIR readers are deliberately absent.
//! Authored View lowering is admitted only from the accepted arena HIR and its
//! generation-bound semantic analysis.

use std::{collections::BTreeMap, sync::Arc};

use arcweft_bundle::{
    resource_codec::{
        SourceMapBuildError, SourceMapDocumentInput, SourceMapSection, ValidatedViewProduct,
        ViewDefinitionResource, ViewInputResource, ViewInstructionSpan, ViewParameterResource,
        ViewProductBuildError, ViewProductValidationError, ViewProductValidationLimits,
        ViewProgramResource, ViewProgramStyleResources, ViewResourceMergeError,
        ViewTextBlockBounds, ViewTextBlockResource, ViewTextResource, ViewValueInputResource,
        view::{
            DialogueTextProjection, ViewActionButtonActionResource, ViewActionButtonResource,
            ViewDefinitionRef, ViewFxArgumentBindingRef, ViewFxArgumentSourceRef,
            ViewParameterRole, ViewProgramInstruction, ViewRuntimeButtonBounds, ViewTextSourceKind,
            ViewTextSourceRecord, ViewTextSurface, ViewValueInputNamespace, ViewValueInputSource,
        },
    },
    standard_view,
};
use arcweft_id::DeclarationIdentityFamily;
use arcweft_id::view::ViewId;
use arcweft_interaction_model::presentation::PresentationImage;
use arcweft_lang_hir::{
    expr::HirCallArgument,
    identity::{CaptureId, ExprId, ItemId, LocalId},
    item::{HirItemKind, HirViewDeclaration},
    leaf::{HirLiteral, HirStringLiteral},
    module::HirModule,
    project::HirProject,
    scope::CaptureAccess,
    source_index::{
        HirExprSourceRole, HirItemSourceRole, HirSourcePresence, HirSourceQuery, HirSourceSite,
        HirViewSourceRole,
    },
    symbol::ProjectSymbolTable,
};
use arcweft_lang_sema::{
    CheckedOwnershipError, CheckedOwnershipLimits,
    callable::{
        CallableValidator, CheckedCallApplicationDigest, CheckedCallArgumentSlotSource,
        CheckedCallReceiverProjection, CheckedCallSite,
    },
    dialogue_view::{DialogueCharacterProjection, DialogueProjectionCoordinate},
    final_analysis::{
        CheckedBindingRole, CheckedExpressionResolution, CheckedFxBindingDecision,
        CheckedSelectResolution, CheckedViewCall, CheckedViewFxApplication, CheckedViewFxBinding,
        CheckedViewValueProgram, FinalSemanticAnalysis,
    },
    registration::RegisteredSemanticWorld,
    types::TypeKind,
};
use arcweft_presentation::fx::{
    FxDefinitionParameterType, FxId, FxRuntimeType, ValueInstruction, ValueProgramSchema,
    ValueProgramValidationError,
};
use arcweft_project::sources::ProjectSources;
use arcweft_resource_model::registry::{ResourceTypeRegistry, ResourceTypeRegistryDigest};
use arcweft_source::{
    Diagnostic, DiagnosticSeverity, SourceDocumentIdentity, SourceRange, SourceSetRevision,
    SourceSpan,
};
use arcweft_view::{
    ViewHandlerProgramId, ViewHandlerResult, ViewHandlerValueTypeId, ViewParameterCoordinate,
    ViewProgramId, ViewValueProgram, ViewValueProgramId, style::ViewStyleSheetId,
};
use thiserror::Error;

use crate::{fx_catalog::CompiledFxCatalog, style::CompiledViewStyleArtifact};

mod parts;

// Canonical baseline layout retained from the authored-View runtime contract.
// Explicit typed layout/modifier facts will override these values when that
// semantic slice is connected; the compiler never derives them from source
// spelling or text length.
const VIEW_ROOT_X_MILLI: i32 = 48_000;
const VIEW_ROOT_Y_MILLI: i32 = 48_000;
const VIEW_TEXT_WIDTH_MILLI: u32 = 420_000;
const VIEW_TEXT_LINE_HEIGHT_MILLI: u32 = 24_000;
const VIEW_SIBLING_GAP_MILLI: u32 = 16_000;

/// One compiler candidate containing the only accepted View/Style catalog.
#[derive(Clone, Debug)]
pub struct CompiledViewProduct {
    product: Arc<ValidatedViewProduct>,
    text: Option<ViewTextResource>,
    input: Option<ViewInputResource>,
    image_objects: Vec<PresentationImage>,
    view_sources: BTreeMap<ViewId, SourceSpan>,
    style_sources: BTreeMap<ViewStyleSheetId, SourceSpan>,
    authored_sources: SourceSetRevision,
    resource_types: ResourceTypeRegistryDigest,
    runtime_programs: Arc<[CheckedViewRuntimeProgram]>,
}

/// Compiler-private checked owner of one mount-time View handler program.
#[derive(Clone, Debug)]
pub(crate) struct CheckedViewHandlerProgram {
    id: ViewHandlerProgramId,
    captures: Box<[CheckedViewHandlerCapture]>,
    result: ViewHandlerResult,
}

/// Sole executable admission inventory for handler and declaration-default roots.
#[derive(Clone, Debug)]
pub(crate) struct CheckedViewRuntimeProgram {
    id: ViewHandlerProgramId,
    result: ViewHandlerValueTypeId,
    admission: Arc<arcweft_lang_sema::final_analysis::CheckedDeterministicProgram>,
    match_catalog: Option<Arc<arcweft_lang_sema::final_analysis::CompilerLocalViewMatchCatalogRow>>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ViewMatchSourceJoinKind {
    Missing,
    Duplicate,
    Unexpected,
}

/// Join between a checked closure capture and its retained execution input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CheckedViewHandlerCapture {
    local: LocalId,
    schema: arcweft_view::ViewExecutionInput,
}

/// Final-HIR inputs for one atomic View-product publication.
pub(crate) struct ViewProjectLowerer<'a> {
    hir_project: &'a HirProject,
    semantic_analysis: &'a FinalSemanticAnalysis,
    registered_world: &'a RegisteredSemanticWorld,
    style: &'a CompiledViewStyleArtifact,
    fx_catalog: &'a CompiledFxCatalog,
    source_map: SourceMapSection,
    resource_types: &'a ResourceTypeRegistry,
}

/// Failure to build one complete compiler-owned View product.
#[derive(Debug, Error)]
pub(crate) enum ViewProjectLowerError {
    #[error(transparent)]
    TaskPlanBinding(#[from] arcweft_core::task::ViewTaskPlanValidationError),
    #[error("{kind:?} retained View Match source for runtime program {program}")]
    MatchSourceJoin {
        program: ViewHandlerProgramId,
        kind: ViewMatchSourceJoinKind,
    },
    #[error(transparent)]
    ViewMatchCatalog(#[from] arcweft_lang_sema::final_analysis::CompilerLocalViewMatchCatalogError),
    #[error(transparent)]
    GenericScope(#[from] arcweft_lang_sema::types::GenericScopeError),
    #[error("project source module `{module}` has no matching lowered HIR module")]
    MissingHirProjectModule { module: String },
    #[error("project source module `{module}` is bound to {actual:?}, not HIR source {expected:?}")]
    ProjectHirSourceMismatch {
        module: String,
        expected: Box<SourceDocumentIdentity>,
        actual: Box<SourceDocumentIdentity>,
    },
    #[error("final-HIR View item {owner:?} has no checked View-product projection")]
    MissingCheckedViewProjection { owner: ItemId },
    #[error("final-HIR View item {owner:?} has no valid View identity")]
    InvalidViewIdentity { owner: ItemId },
    #[error("final-HIR View item {owner:?} is missing source role {role}")]
    MissingViewSource { owner: ItemId, role: &'static str },
    #[error("final-HIR View item {owner:?} has an invalid part export at ordinal {ordinal}")]
    InvalidViewPartExport { owner: ItemId, ordinal: u32 },
    #[error("View part exports exceed the product limit of {limit} entries")]
    TooManyViewPartExports { limit: usize },
    #[error(transparent)]
    ViewPartName(#[from] arcweft_view::part::ViewPartNameError),
    #[error("final-HIR View item {owner:?} has an unsupported parameter at ordinal {ordinal}")]
    InvalidViewParameter { owner: ItemId, ordinal: usize },
    #[error(
        "retained View {owner:?} type {value_type:?} is not snapshot-retainable as an unrestricted value"
    )]
    InvalidRetainedValueType {
        owner: ItemId,
        value_type: Box<TypeKind>,
    },
    #[error("retained View {owner:?} ownership admission failed: {source}")]
    RetainedValueOwnership {
        owner: ItemId,
        #[source]
        source: Box<arcweft_lang_sema::final_analysis::CheckedLocalUseError>,
    },
    #[error("checked View Fx application {expression:?} is inconsistent with its final authority")]
    InvalidViewFxApplication { expression: ExprId },
    #[error(
        "checked View Fx application {expression:?} references missing compiled definition `{definition}`"
    )]
    MissingCompiledFxDefinition {
        expression: ExprId,
        definition: FxId,
    },
    #[error("checked View value program {expression:?} is invalid after global input projection")]
    InvalidViewValueProgram {
        expression: ExprId,
        #[source]
        source: ValueProgramValidationError,
    },
    #[error("checked View value input count {actual} exceeds the u16 slot domain")]
    TooManyViewValueInputs { actual: usize },
    #[error("semantic analysis does not belong to the accepted HIR generation")]
    SemanticGenerationMismatch,
    #[error("View program {owner:?} has an invalid execution context: {source}")]
    InvalidProgramContext {
        owner: ItemId,
        source: Box<arcweft_lang_sema::final_analysis::CheckedExecutionContextError>,
    },
    #[error("View program {owner:?} cannot be extracted as a deterministic program: {source}")]
    InvalidProgramAdmission {
        owner: ItemId,
        source: Box<arcweft_lang_sema::final_analysis::CheckedProgramAdmissionError>,
    },
    #[error("View program {owner:?} has an invalid semantic transcript: {source}")]
    InvalidProgramTranscript {
        owner: ItemId,
        source: Box<arcweft_lang_sema::final_analysis::CheckedSemanticTranscriptError>,
    },
    #[error(
        "View handler {owner:?} capture {capture:?} of {value_type:?} is not snapshot-retainable: {source}"
    )]
    InvalidViewHandlerCaptureOwnership {
        owner: ItemId,
        capture: CaptureId,
        value_type: Box<TypeKind>,
        #[source]
        source: CheckedOwnershipError,
    },
    #[error(transparent)]
    ProductSource(#[from] ViewProductBuildError),
    #[error(transparent)]
    Product(#[from] ViewProductValidationError),
    #[error(transparent)]
    MatchSource(#[from] arcweft_core::pattern::MatchSourceMaterializationError),
    #[error(transparent)]
    SourceMap(#[from] SourceMapBuildError),
    #[error(transparent)]
    ProjectSourcePath(#[from] arcweft_project::sources::ProjectSourcePathError),
    #[error(transparent)]
    Merge(#[from] ViewResourceMergeError),
    #[error(transparent)]
    StyleModel(#[from] arcweft_view::style::ViewStyleModelError),
    #[error(transparent)]
    StyleSheetIdentity(#[from] arcweft_view::style::ViewStyleSheetIdError),
    #[error(transparent)]
    SourceIdentity(#[from] arcweft_source::ProductSourceIdentityError),
}

impl CompiledViewProduct {
    pub(crate) fn bind_runtime_task_plans(
        &self,
        sources: &[arcweft_runtime_plan::flow::RuntimeViewMatchTaskPlanSource],
        analysis: &FinalSemanticAnalysis,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
        limits: ViewProductValidationLimits,
    ) -> Result<(), ViewProjectLowerError> {
        if u64::try_from(sources.len())
            .map_err(|_| arcweft_core::task::ViewTaskPlanValidationError::ArithmeticOverflow)?
            > limits.validation_work
        {
            return Err(arcweft_core::task::ViewTaskPlanValidationError::WorkLimitExceeded.into());
        }
        let mut expected = Vec::with_capacity(sources.len());
        let mut bindings = Vec::with_capacity(sources.len());
        let mut originals: BTreeMap<_, _> = self
            .runtime_programs
            .iter()
            .filter_map(|runtime| {
                runtime
                    .match_catalog
                    .as_deref()
                    .map(|catalog| (runtime.id, catalog))
            })
            .collect();
        for source in sources {
            let catalog = source.catalog();
            let original = originals
                .remove(&source.program())
                .ok_or(arcweft_core::task::ViewTaskPlanValidationError::BindingSetMismatch)?;
            if !std::ptr::eq(original, catalog) {
                return Err(
                    arcweft_core::task::ViewTaskPlanValidationError::AdmissionMismatch.into(),
                );
            }
            catalog.validate_source(analysis, project)?;
            expected.push(source.coordinate().clone());
            bindings.push(
                arcweft_bundle::resource_codec::view::ViewTaskPlanBindingSource::new(
                    catalog.program_id().clone(),
                    catalog.accepted_revision(),
                    catalog.site(),
                    catalog.admission(),
                    source.coordinate().clone(),
                ),
            );
        }
        if !originals.is_empty() {
            return Err(arcweft_core::task::ViewTaskPlanValidationError::BindingSetMismatch.into());
        }
        self.product.bind_task_plans(&expected, bindings, limits)?;
        Ok(())
    }

    pub const fn product(&self) -> &Arc<ValidatedViewProduct> {
        &self.product
    }

    pub(crate) fn seal_runtime_task_plans(
        &self,
        limits: ViewProductValidationLimits,
    ) -> Result<(), ViewProjectLowerError> {
        self.product.seal_task_plan_bindings(limits)?;
        Ok(())
    }

    pub const fn text(&self) -> Option<&ViewTextResource> {
        self.text.as_ref()
    }

    pub const fn input(&self) -> Option<&ViewInputResource> {
        self.input.as_ref()
    }

    pub fn image_objects(&self) -> &[PresentationImage] {
        &self.image_objects
    }

    pub fn view_source(&self, id: &ViewId) -> Option<&SourceSpan> {
        self.view_sources.get(id)
    }

    pub fn style_source(&self, id: &ViewStyleSheetId) -> Option<&SourceSpan> {
        self.style_sources.get(id)
    }

    pub const fn authored_source_revision(&self) -> SourceSetRevision {
        self.authored_sources
    }

    pub fn product_source_revision(&self) -> SourceSetRevision {
        self.product.source_map().source_set_revision()
    }

    pub const fn resource_type_registry_digest(&self) -> ResourceTypeRegistryDigest {
        self.resource_types
    }

    pub(crate) fn runtime_programs(&self) -> &[CheckedViewRuntimeProgram] {
        &self.runtime_programs
    }

    pub fn match_catalog_rows(
        &self,
    ) -> impl Iterator<Item = &arcweft_lang_sema::final_analysis::CompilerLocalViewMatchCatalogRow>
    {
        self.runtime_programs
            .iter()
            .filter_map(|program| program.match_catalog.as_deref())
    }
}

impl CheckedViewRuntimeProgram {
    pub(crate) fn runtime_admission(
        &self,
    ) -> arcweft_runtime_plan::semantic_facts::RuntimePureProgramAdmission {
        use arcweft_runtime_plan::semantic_facts::RuntimePureProgramAdmission;
        match &self.match_catalog {
            Some(source) => RuntimePureProgramAdmission::ViewMatch(Arc::clone(source)),
            None => RuntimePureProgramAdmission::Ordinary(Arc::clone(&self.admission)),
        }
    }

    fn bind_match_catalogs(
        mut programs: Vec<Self>,
        analysis: &FinalSemanticAnalysis,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
        product: &ValidatedViewProduct,
    ) -> Result<Vec<Self>, ViewProjectLowerError> {
        let mut sources = BTreeMap::new();
        if let Some(current) = product.program() {
            for instruction in &current.resource().instructions {
                if let ViewProgramInstruction::Match { program, .. } = instruction
                    && sources.insert(program.execution.program, program).is_some()
                {
                    return Err(ViewProjectLowerError::MatchSourceJoin {
                        program: program.execution.program,
                        kind: ViewMatchSourceJoinKind::Duplicate,
                    });
                }
            }
        }
        for runtime in &mut programs {
            if runtime.admission.input_abi().match_selection().is_none() {
                continue;
            }
            let current = product
                .program()
                .ok_or(ViewProjectLowerError::SemanticGenerationMismatch)?;
            let source =
                sources
                    .remove(&runtime.id)
                    .ok_or(ViewProjectLowerError::MatchSourceJoin {
                        program: runtime.id,
                        kind: ViewMatchSourceJoinKind::Missing,
                    })?;
            runtime.match_catalog = Some(Arc::new(runtime.admission.view_match_catalog_row(
                analysis,
                project,
                current.program_id().clone(),
                current.accepted_revision(),
                &source.source,
            )?));
        }
        if let Some(program) = sources.keys().next() {
            return Err(ViewProjectLowerError::MatchSourceJoin {
                program: *program,
                kind: ViewMatchSourceJoinKind::Unexpected,
            });
        }
        Ok(programs)
    }

    #[cfg(test)]
    pub(crate) fn admission(
        &self,
    ) -> &Arc<arcweft_lang_sema::final_analysis::CheckedDeterministicProgram> {
        &self.admission
    }
    pub(crate) const fn id(&self) -> ViewHandlerProgramId {
        self.id
    }

    pub(crate) const fn result(&self) -> ViewHandlerValueTypeId {
        self.result
    }
}

impl ViewProjectLowerError {
    pub(crate) fn diagnostic(&self) -> Diagnostic {
        let code = match self {
            Self::InvalidRetainedValueType { .. } => "compiler.view.retained_type",
            Self::InvalidViewHandlerCaptureOwnership { .. } => "compiler.view.handler_capture",
            Self::InvalidProgramAdmission { source, .. }
                if matches!(
                    source.as_ref(),
                    arcweft_lang_sema::final_analysis::CheckedProgramAdmissionError::Suspension
                ) =>
            {
                "compiler.view.expression_may_suspend"
            }
            Self::ProjectSourcePath(
                arcweft_project::sources::ProjectSourcePathError::OutsideRoot { .. },
            ) => "compiler.view.source_outside_root",
            _ => "compiler.view.lower",
        };
        Diagnostic::new(DiagnosticSeverity::Error, self.to_string()).with_code(code)
    }
}

/// Compiler context for the canonical semantic Copy/Move type authority.
/// Dynamic producer/ingress evidence remains mandatory for callable carriers;
/// this admission rejects layouts that can never satisfy that requirement.
struct ViewRetainedTypeAdmission<'a> {
    analysis: &'a FinalSemanticAnalysis,
    owner: ItemId,
    scope: &'a arcweft_lang_sema::types::GenericScope,
}

impl ViewRetainedTypeAdmission<'_> {
    fn admit(&self, value_type: &TypeKind) -> Result<(), ViewProjectLowerError> {
        let capability = self
            .analysis
            .type_copy_capability(value_type, self.scope)
            .map_err(|source| ViewProjectLowerError::RetainedValueOwnership {
                owner: self.owner,
                source: Box::new(source),
            })?;
        if capability.may_admit_unrestricted() {
            Ok(())
        } else {
            Err(ViewProjectLowerError::InvalidRetainedValueType {
                owner: self.owner,
                value_type: Box::new(value_type.clone()),
            })
        }
    }
}

impl<'a> ViewProjectLowerer<'a> {
    pub(crate) fn for_project(
        hir_project: &'a HirProject,
        semantic_analysis: &'a FinalSemanticAnalysis,
        symbols: &ProjectSymbolTable,
        registered_world: &'a RegisteredSemanticWorld,
        style: &'a CompiledViewStyleArtifact,
        fx_catalog: &'a CompiledFxCatalog,
        project: &ProjectSources,
        resource_types: &'a ResourceTypeRegistry,
    ) -> Result<Self, ViewProjectLowerError> {
        let project_view = hir_project.view();
        for source in project.modules() {
            let module = source.module();
            let expected = project_view.module(module).ok_or_else(|| {
                ViewProjectLowerError::MissingHirProjectModule {
                    module: module.to_string(),
                }
            })?;
            if expected.provenance().source_identity() != source.document().identity() {
                return Err(ViewProjectLowerError::ProjectHirSourceMismatch {
                    module: module.to_string(),
                    expected: Box::new(expected.provenance().source_identity().clone()),
                    actual: Box::new(source.document().identity().clone()),
                });
            }
            semantic_analysis
                .validate_module_generation(expected, symbols)
                .map_err(|_| ViewProjectLowerError::SemanticGenerationMismatch)?;
        }
        let source_map = project_source_map(project)?;
        Ok(Self {
            hir_project,
            semantic_analysis,
            registered_world,
            style,
            fx_catalog,
            source_map,
            resource_types,
        })
    }

    pub(crate) fn lower(self) -> Result<CompiledViewProduct, ViewProjectLowerError> {
        let executable = self
            .hir_project
            .analysis_view()
            .map_err(|_| ViewProjectLowerError::SemanticGenerationMismatch)?;
        let authored = lower_authored_views(
            executable,
            self.semantic_analysis,
            self.registered_world,
            self.fx_catalog,
        )?;

        let authored_sources = self.source_map.source_set_revision();
        let standard_view_source = standard_view::dialogue_view_source_document();
        let standard_style_source = standard_view::dialogue_style_source_document();
        let source_map = self
            .source_map
            .try_with_document(&standard_view_source)?
            .try_with_document(&standard_style_source)?;
        // The authored program can reference both its inline patches and the
        // project's named sheets. Assemble their complete catalog first, keeping
        // the inline patch inventory at its original dense coordinates.
        let authored_styles = ViewProgramStyleResources::new(None, Some(authored.style)).merge(
            ViewProgramStyleResources::new(None, Some(self.style.resource().clone())),
        )?;
        let resources = ViewProgramStyleResources::new(authored.program, authored_styles.style)
            .merge(ViewProgramStyleResources::new(
                Some(standard_view::dialogue_program()),
                Some(standard_view::dialogue_style()),
            ))?;
        let product = ValidatedViewProduct::try_new(
            Some(source_map),
            resources.program,
            resources.style,
            ViewProductValidationLimits::default(),
        )?;

        let standard_view_span = standard_view_source
            .span(SourceRange::new(0, standard_view_source.text().len()))
            .expect("the generated standard View document owns its complete UTF-8 range");
        let standard_style_span = standard_style_source
            .span(SourceRange::new(0, standard_style_source.text().len()))
            .expect("the generated standard Style document owns its complete UTF-8 range");
        let mut view_sources = authored.sources;
        if view_sources
            .insert(standard_view::dialogue_view_id(), standard_view_span)
            .is_some()
        {
            unreachable!("authored View identities cannot replace the reserved standard View")
        }
        let standard_style_id =
            ViewStyleSheetId::try_new_engine_owned(standard_view::DIALOGUE_STYLE_ID)
                .expect("the generated standard Style identity is canonical");
        let mut style_sources = self.style.sources().clone();
        if style_sources
            .insert(standard_style_id, standard_style_span)
            .is_some()
        {
            unreachable!("authored Style identities cannot replace the reserved standard Style")
        }

        let text = merge_view_text(standard_view::dialogue_text(), authored.text);
        let runtime_programs = CheckedViewRuntimeProgram::bind_match_catalogs(
            authored.runtime_programs,
            self.semantic_analysis,
            executable,
            &product,
        )?;
        Ok(CompiledViewProduct {
            product: Arc::new(product),
            text: Some(text),
            input: None,
            image_objects: Vec::new(),
            view_sources,
            style_sources,
            authored_sources,
            resource_types: self.resource_types.digest(),
            runtime_programs: runtime_programs.into(),
        })
    }
}

struct AuthoredViewArtifact {
    style: arcweft_bundle::resource_codec::view::ViewStyleResource,
    program: Option<ViewProgramResource>,
    text: ViewTextResource,
    sources: BTreeMap<ViewId, SourceSpan>,
    runtime_programs: Vec<CheckedViewRuntimeProgram>,
}

struct AuthoredViewLowering {
    match_source_budget: arcweft_core::pattern::MatchSourceMaterializationBudget,
    style_patches: Vec<arcweft_view::style::ViewStylePatch>,
    style_sources: Vec<arcweft_source::ProductSourceRef>,
    style_ranges: Vec<arcweft_bundle::resource_codec::SourceRangeRef>,
    definitions: Vec<ViewDefinitionResource>,
    program_sources: Vec<arcweft_source::ProductSourceRef>,
    exported_parts: Vec<arcweft_bundle::resource_codec::view::ViewExportedPart>,
    value_programs: Vec<ViewValueProgram>,
    value_inputs: Vec<ViewValueInputResource>,
    global_value_inputs:
        BTreeMap<(ViewDefinitionRef, ViewParameterCoordinate), GlobalViewValueInput>,
    global_parameter_types: Vec<FxRuntimeType>,
    instructions: Vec<ViewProgramInstruction>,
    text_blocks: Vec<ViewTextBlockResource>,
    action_buttons: Vec<ViewActionButtonResource>,
    text: ViewTextResource,
    sources: BTreeMap<ViewId, SourceSpan>,
    handlers: Vec<CheckedViewHandlerProgram>,
    runtime_programs: Vec<CheckedViewRuntimeProgram>,
}

struct PreparedAuthoredView<'a> {
    module: &'a HirModule,
    owner: ItemId,
    declaration: &'a HirViewDeclaration,
    id: ViewId,
    construction_identity: arcweft_core::presentation::RuntimePresentationViewIdentity,
    parameters: BTreeMap<LocalId, CheckedViewParameter>,
    parameter_resources: Vec<ViewParameterResource>,
    parameter_contract: arcweft_lang_sema::callable::CheckedCallableParameterContract,
    source: SourceSpan,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct GlobalViewValueInput {
    slot: u16,
    value_type: FxRuntimeType,
}

fn checked_nested_view_declaration(
    analysis: &FinalSemanticAnalysis,
    expression: ExprId,
) -> Option<&arcweft_lang_hir::symbol::CallableDeclarationKey> {
    let candidate = analysis
        .call(expression)?
        .selected_application()?
        .core()
        .candidates()
        .selected();
    let arcweft_lang_sema::callable::CallableCandidateId::Project(declaration) = candidate.id()
    else {
        return None;
    };
    (declaration.owner() == arcweft_lang_hir::symbol::CallableDeclarationOwner::View)
        .then_some(declaration)
}

fn collect_view_fx_inputs(
    owner: ItemId,
    root: ExprId,
    analysis: &FinalSemanticAnalysis,
    view: &ViewDefinitionRef,
    inputs: &mut BTreeMap<(ViewDefinitionRef, ViewParameterCoordinate), FxRuntimeType>,
) -> Result<(), ViewProjectLowerError> {
    let expression = root;
    let checked = analysis
        .expression(expression)
        .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner })?;
    if let CheckedExpressionResolution::ViewFxApplication(application) = checked.resolution() {
        for argument in application.arguments() {
            let CheckedFxBindingDecision::Explicit(CheckedViewFxBinding::Reactive(program)) =
                argument.decision()
            else {
                continue;
            };
            if program.inputs().len() != program.program().schema().parameter_types().len() {
                return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
            }
            for input in program.inputs() {
                let key = (view.clone(), input.parameter());
                match inputs.entry(key) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(input.value_type());
                    }
                    std::collections::btree_map::Entry::Occupied(entry)
                        if *entry.get() == input.value_type() => {}
                    std::collections::btree_map::Entry::Occupied(_) => {
                        return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
                    }
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CheckedViewModifierProjection {
    application: CheckedCallApplicationDigest,
    receiver: ExprId,
}

fn checked_view_modifier_projection(
    analysis: &FinalSemanticAnalysis,
    owner: ItemId,
    expression: ExprId,
) -> Result<CheckedViewModifierProjection, ViewProjectLowerError> {
    let application = analysis
        .call(expression)
        .and_then(arcweft_lang_sema::callable::CallTargetFacts::selected_application)
        .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner })?;
    if application.core().application_site().raw() != CheckedCallSite::HirCall(expression) {
        return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner });
    }
    let CheckedCallReceiverProjection::Operand { source, .. } =
        application.core().execution().receiver()
    else {
        return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner });
    };
    let CheckedCallArgumentSlotSource::Expression(receiver) = source.raw() else {
        return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner });
    };
    if let Some(fx) =
        analysis
            .expression(expression)
            .and_then(|checked| match checked.resolution() {
                CheckedExpressionResolution::ViewFxApplication(application) => Some(application),
                _ => None,
            })
        && (fx.outer_application() != application.digest()
            || fx.receiver_expression() != Some(receiver))
    {
        return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
    }
    Ok(CheckedViewModifierProjection {
        application: application.digest(),
        receiver,
    })
}

fn lower_authored_views(
    project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    analysis: &FinalSemanticAnalysis,
    registered_world: &RegisteredSemanticWorld,
    fx_catalog: &CompiledFxCatalog,
) -> Result<AuthoredViewArtifact, ViewProjectLowerError> {
    let mut views = project
        .items()
        .filter_map(|item| match item.item().kind() {
            HirItemKind::View(view) => Some(prepare_authored_view(
                item.module(),
                item.id(),
                view,
                analysis,
                registered_world,
            )),
            _ => None,
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut input_types = BTreeMap::new();
    for view in &views {
        let definition = ViewDefinitionRef::new(view.id.clone());
        for entry in view.declaration.body() {
            let region = match entry {
                arcweft_lang_hir::item::HirViewBodyEntry::Value(value) => {
                    analysis.expression_execution_region(*value)
                }
                arcweft_lang_hir::item::HirViewBodyEntry::Statement(statement) => {
                    analysis.statement_execution_region(*statement)
                }
            }
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: view.owner })?;
            for expression in region.expressions() {
                collect_view_fx_inputs(
                    view.owner,
                    *expression,
                    analysis,
                    &definition,
                    &mut input_types,
                )?;
            }
        }
    }
    let global_value_inputs = input_types
        .into_iter()
        .enumerate()
        .map(|(slot, (key, value_type))| {
            let slot = u16::try_from(slot)
                .map_err(|_| ViewProjectLowerError::TooManyViewValueInputs { actual: slot + 1 })?;
            Ok::<_, ViewProjectLowerError>((key, GlobalViewValueInput { slot, value_type }))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    for view in &mut views {
        let definition = ViewDefinitionRef::new(view.id.clone());
        for (ordinal, parameter) in view.parameter_resources.iter_mut().enumerate() {
            let coordinate = ViewParameterCoordinate::try_from_index(ordinal).ok_or(
                ViewProjectLowerError::InvalidViewParameter {
                    owner: view.owner,
                    ordinal,
                },
            )?;
            if let Some(input) = global_value_inputs.get(&(definition.clone(), coordinate)) {
                if parameter.role == ViewParameterRole::Dialogue {
                    return Err(ViewProjectLowerError::InvalidViewParameter {
                        owner: view.owner,
                        ordinal,
                    });
                }
                parameter.value_type = Some(input.value_type);
                parameter.value_slot = Some(input.slot);
            }
        }
    }
    let global_parameter_types = global_value_inputs
        .values()
        .map(|input| input.value_type)
        .collect::<Vec<_>>();
    let value_inputs = global_value_inputs
        .iter()
        .map(|((view, parameter), input)| ViewValueInputResource {
            namespace: ViewValueInputNamespace::Parameter,
            slot: input.slot,
            value_type: input.value_type,
            source: ViewValueInputSource::DefinitionParameter {
                view: view.clone(),
                parameter: *parameter,
            },
        })
        .collect();
    let mut output = AuthoredViewLowering {
        match_source_budget: arcweft_core::pattern::MatchSourceMaterializationBudget::new(
            ViewProductValidationLimits::default().match_source_bytes,
        ),
        style_patches: Vec::new(),
        style_sources: Vec::new(),
        style_ranges: Vec::new(),
        definitions: Vec::new(),
        program_sources: Vec::new(),
        exported_parts: Vec::new(),
        value_programs: Vec::new(),
        value_inputs,
        global_value_inputs,
        global_parameter_types,
        instructions: Vec::new(),
        text_blocks: Vec::new(),
        action_buttons: Vec::new(),
        text: ViewTextResource::default(),
        sources: BTreeMap::new(),
        handlers: Vec::new(),
        runtime_programs: Vec::new(),
    };
    for view in &views {
        lower_authored_view(
            project,
            view,
            analysis,
            registered_world,
            fx_catalog,
            &mut output,
        )?;
    }
    let program_id = output.definitions.first().map(|first| {
        ViewProgramId::try_new(format!(
            "view.program.{}",
            first.public_id.view_id().as_str()
        ))
        .expect("an accepted View identity produces a canonical program identity")
    });
    let program = program_id.map(|program_id| ViewProgramResource {
        program_id,
        source_refs: output.program_sources,
        definitions: output.definitions,
        value_programs: output.value_programs,
        value_inputs: output.value_inputs,
        instructions: output.instructions,
        exported_parts: output.exported_parts,
        handlers: output
            .handlers
            .iter()
            .map(
                |handler| arcweft_bundle::resource_codec::view::ViewHandlerRef {
                    program: handler.id,
                    captures: handler
                        .captures
                        .iter()
                        .map(|capture| capture.schema)
                        .collect(),
                    result: handler.result.clone(),
                },
            )
            .collect(),
        text_blocks: output.text_blocks,
        action_buttons: output.action_buttons,
        ..ViewProgramResource::default()
    });
    Ok(AuthoredViewArtifact {
        style: arcweft_bundle::resource_codec::view::ViewStyleResource {
            style_program_id: "view.style.elements".to_owned(),
            program: arcweft_view::style::ViewStyleProgram::try_new(
                Vec::new(),
                output.style_patches,
            )?,
            source_refs: output.style_sources,
            source_map_refs: output.style_ranges,
            ..Default::default()
        },
        program,
        text: output.text,
        sources: output.sources,
        runtime_programs: output.runtime_programs,
    })
}

fn prepare_authored_view<'a>(
    module: &'a HirModule,
    owner: ItemId,
    view: &'a HirViewDeclaration,
    analysis: &FinalSemanticAnalysis,
    world: &RegisteredSemanticWorld,
) -> Result<PreparedAuthoredView<'a>, ViewProjectLowerError> {
    if view.header().family() != DeclarationIdentityFamily::View {
        return Err(ViewProjectLowerError::InvalidViewIdentity { owner });
    }
    let view_id = ViewId::try_from(
        view.header()
            .public_id()
            .resolved()
            .ok_or(ViewProjectLowerError::InvalidViewIdentity { owner })?
            .clone(),
    )
    .map_err(|_| ViewProjectLowerError::InvalidViewIdentity { owner })?;
    let source = view_source_span(module, owner, HirViewSourceRole::Whole, "whole declaration")?;
    let mut parameters = BTreeMap::new();
    let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner };
    let declaration = world
        .symbols()
        .callable_at_source(
            module.snapshot_id(),
            owner,
            arcweft_lang_hir::source_index::HirCallableSourceOwner::ViewItem,
        )
        .ok_or_else(invalid)?;
    let checked = analysis
        .checked_callables()
        .project_callable(declaration.declaration())
        .map_err(|_| invalid())?;
    let construction_identity =
        arcweft_core::presentation::RuntimePresentationViewIdentity::from_checked_declaration(
            checked.id().semantic_digest().into_bytes(),
        )
        .map_err(|_| invalid())?;
    let parameter_contract = checked
        .parameter_contract(
            arcweft_lang_sema::callable::CallableGroupIndex::try_from_usize(0)
                .expect("initial View parameter group fits"),
        )
        .map_err(|_| invalid())?;
    let parameter_resources = view
        .parameters()
        .iter()
        .enumerate()
        .map(|(ordinal, parameter)| {
            if parameter.locals().len() != 1 {
                return Err(ViewProjectLowerError::InvalidViewParameter { owner, ordinal });
            }
            let local = parameter.locals()[0];
            let local_fact = analysis
                .local(local)
                .ok_or(ViewProjectLowerError::InvalidViewParameter { owner, ordinal })?;
            ViewRetainedTypeAdmission {
                analysis,
                owner,
                scope: parameter_contract.scope(),
            }
            .admit(
                parameter_contract
                    .parameters()
                    .get(ordinal)
                    .ok_or_else(invalid)?,
            )?;
            let name = module
                .resolve_local(local)
                .map_err(|_| ViewProjectLowerError::InvalidViewParameter { owner, ordinal })?
                .name()
                .as_str()
                .to_owned();
            let coordinate = ViewParameterCoordinate::try_from_index(ordinal)
                .ok_or(ViewProjectLowerError::InvalidViewParameter { owner, ordinal })?;
            let semantic_type = ViewHandlerValueTypeId::from_semantic_digest(
                *parameter_contract
                    .parameter_identity(ordinal)
                    .map_err(|_| invalid())?
                    .as_bytes(),
            );
            parameters.insert(
                local,
                CheckedViewParameter {
                    coordinate,
                    name: name.clone(),
                    value_type: semantic_type,
                },
            );
            Ok(ViewParameterResource {
                ordinal: u16::try_from(ordinal)
                    .map_err(|_| ViewProjectLowerError::InvalidViewParameter { owner, ordinal })?,
                name,
                role: if local_fact.role() == CheckedBindingRole::DialogueViewParameter {
                    ViewParameterRole::Dialogue
                } else {
                    ViewParameterRole::Value
                },
                semantic_type,
                value_type: None,
                value_slot: None,
                default_program: None,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PreparedAuthoredView {
        module,
        owner,
        declaration: view,
        id: view_id,
        construction_identity,
        parameters,
        parameter_resources,
        parameter_contract,
        source,
    })
}

fn lower_view_parameter_defaults(
    project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    view: &PreparedAuthoredView<'_>,
    analysis: &FinalSemanticAnalysis,
    world: &RegisteredSemanticWorld,
    output: &mut AuthoredViewLowering,
) -> Result<Vec<ViewParameterResource>, ViewProjectLowerError> {
    let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner: view.owner };
    let declaration = world
        .symbols()
        .callable_at_source(
            view.module.snapshot_id(),
            view.owner,
            arcweft_lang_hir::source_index::HirCallableSourceOwner::ViewItem,
        )
        .ok_or_else(invalid)?;
    let callable = analysis
        .checked_callables()
        .project_callable(declaration.declaration())
        .map_err(|_| invalid())?;
    let mut parameters = view.parameter_resources.clone();
    for (coordinate, default) in callable.parameter_defaults() {
        let ordinal = coordinate.parameter().get();
        if coordinate.group().get() != 0
            || view
                .declaration
                .parameters()
                .get(ordinal)
                .and_then(|parameter| parameter.default())
                != Some(default.source())
        {
            return Err(invalid());
        }
        let parameter = parameters.get_mut(ordinal).ok_or_else(invalid)?;
        if view
            .declaration
            .parameters()
            .get(ordinal)
            .and_then(|parameter| parameter.locals().first())
            .and_then(|local| analysis.local(*local))
            .ok_or_else(invalid)?
            .ty()
            .semantic_identity_digest()?
            .as_bytes()
            != default
                .binding_type()
                .semantic_identity_digest()?
                .as_bytes()
        {
            return Err(invalid());
        }
        let binding = ViewExpressionLowerer {
            module: view.module,
            project,
            analysis,
            world,
            owner: view.owner,
            view: &view.id,
            parameters: &view.parameters,
            locals: &BTreeMap::new(),
            output,
        }
        .lower(default.source())?;
        if binding.inputs.iter().any(|input| {
            input
                .parameter()
                .is_none_or(|parameter| parameter.index() >= ordinal)
        }) || analysis
            .expression(default.source())
            .and_then(|expression| expression.value_type())
            .ok_or_else(invalid)?
            .semantic_identity_digest()?
            .as_bytes()
            != default.result().as_bytes()
        {
            return Err(invalid());
        }
        parameter.default_program = Some(binding);
    }
    Ok(parameters)
}

fn lower_authored_view(
    project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    view: &PreparedAuthoredView<'_>,
    analysis: &FinalSemanticAnalysis,
    registered_world: &RegisteredSemanticWorld,
    fx_catalog: &CompiledFxCatalog,
    output: &mut AuthoredViewLowering,
) -> Result<(), ViewProjectLowerError> {
    if output
        .sources
        .insert(view.id.clone(), view.source.clone())
        .is_some()
    {
        return Err(ViewProjectLowerError::InvalidViewIdentity { owner: view.owner });
    }
    let start = u32::try_from(output.instructions.len())
        .map_err(|_| ViewProjectLowerError::MissingCheckedViewProjection { owner: view.owner })?;
    {
        let mut lowerer = AuthoredViewBodyLowerer {
            project,
            module: view.module,
            owner: view.owner,
            analysis,
            registered_world,
            fx_catalog,
            parameters: &view.parameters,
            view: &view.id,
            text_ordinal: 0,
            element_ordinal: 0,
            locals: BTreeMap::new(),
            output,
        };
        for entry in view.declaration.body() {
            match entry {
                arcweft_lang_hir::item::HirViewBodyEntry::Value(value) => {
                    lowerer.lower_value(*value)?;
                }
                arcweft_lang_hir::item::HirViewBodyEntry::Statement(statement) => {
                    lowerer.lower_statement(*statement)?
                }
            }
        }
    }
    let end = u32::try_from(output.instructions.len())
        .map_err(|_| ViewProjectLowerError::MissingCheckedViewProjection { owner: view.owner })?;
    parts::lower_view_part_exports(view, output)?;
    let parameters =
        lower_view_parameter_defaults(project, view, analysis, registered_world, output)?;
    output.definitions.push(ViewDefinitionResource {
        public_id: ViewDefinitionRef::new(view.id.clone()),
        construction_identity: Some(view.construction_identity),
        body: ViewInstructionSpan::new(start, end),
        styles: Vec::new(),
        parameters,
        parameter_contract: match view.parameter_contract.schema() {
            arcweft_lang_sema::types::TypeKind::Function { binder, .. } if !binder.is_empty() => {
                Some(arcweft_id::RuntimeSemanticTypeId::from_semantic_digest(
                    *view
                        .parameter_contract
                        .schema()
                        .semantic_identity_digest()?
                        .as_bytes(),
                ))
            }
            _ => None,
        },
        state_schema_hash: view_schema_hash(&view.id, &view.parameters),
    });
    Ok(())
}

/// Projects ordinary checked expression programs into one retained View's input ABI.
struct ViewExpressionLowerer<'a> {
    project: arcweft_lang_hir::project::HirAnalysisProjectView<'a>,
    module: &'a HirModule,
    analysis: &'a FinalSemanticAnalysis,
    world: &'a RegisteredSemanticWorld,
    owner: ItemId,
    view: &'a ViewId,
    parameters: &'a BTreeMap<LocalId, CheckedViewParameter>,
    locals: &'a BTreeMap<LocalId, arcweft_view::ViewLocalOutput>,
    output: &'a mut AuthoredViewLowering,
}

impl ViewExpressionLowerer<'_> {
    fn lower(
        &mut self,
        value: ExprId,
    ) -> Result<arcweft_view::ViewExpressionProgram, ViewProjectLowerError> {
        use arcweft_lang_sema::final_analysis::CheckedExecutionSource;
        self.lower_source(CheckedExecutionSource::EvaluateValue(value))
    }

    fn lower_source(
        &mut self,
        source: arcweft_lang_sema::final_analysis::CheckedExecutionSource,
    ) -> Result<arcweft_view::ViewExpressionProgram, ViewProjectLowerError> {
        use arcweft_lang_sema::final_analysis::{
            CheckedExecutionInputRole, CheckedExecutionSource, CheckedMatchLimits,
        };
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner };
        let context = self
            .analysis
            .checked_execution_context(self.project, self.world.symbols(), source.clone(), None)
            .map_err(|source| ViewProjectLowerError::InvalidProgramContext {
                owner: self.owner,
                source: Box::new(source),
            })?;
        let declaration = self
            .world
            .symbols()
            .callable_at_source(
                self.module.snapshot_id(),
                self.owner,
                arcweft_lang_hir::source_index::HirCallableSourceOwner::ViewItem,
            )
            .ok_or_else(invalid)?;
        let callable = self
            .analysis
            .checked_callables()
            .project_callable(declaration.declaration())
            .map_err(|_| invalid())?;
        context
            .environment()
            .validate_callable_owner(callable.id(), self.analysis.hir_topology())
            .map_err(|source| ViewProjectLowerError::InvalidProgramContext {
                owner: self.owner,
                source: Box::new(source),
            })?;
        let admission = Arc::new(
            context
                .checked_deterministic_program(source.clone())
                .map_err(|source| ViewProjectLowerError::InvalidProgramAdmission {
                    owner: self.owner,
                    source: Box::new(source),
                })?,
        );
        let abi = admission.input_abi();
        if !abi.parameters().is_empty() {
            return Err(invalid());
        }
        let result = abi.result().value_type().ok_or_else(invalid)?;
        let type_scope = abi.environment().type_scope();
        let retention = ViewRetainedTypeAdmission {
            analysis: self.analysis,
            owner: self.owner,
            scope: &type_scope,
        };
        retention.admit(result)?;
        let result_type = ViewHandlerValueTypeId::from_semantic_digest(
            *abi.environment().semantic_type_identity(result)?.as_bytes(),
        );
        let inputs = abi
            .inputs()
            .iter()
            .filter(|input| matches!(input.role(), CheckedExecutionInputRole::Free))
            .map(|input| {
                retention.admit(input.binding().ty())?;
                let value_type = ViewHandlerValueTypeId::from_semantic_digest(
                    *abi.environment()
                        .semantic_type_identity(input.binding().ty())?
                        .as_bytes(),
                );
                let source = if let Some(binding) = self.parameters.get(&input.binding().local()) {
                    if value_type != binding.value_type {
                        return Err(invalid());
                    }
                    arcweft_view::ViewExecutionInputSource::Parameter(binding.coordinate)
                } else {
                    let binding = self
                        .locals
                        .get(&input.binding().local())
                        .ok_or_else(invalid)?;
                    if value_type != binding.value_type {
                        return Err(invalid());
                    }
                    arcweft_view::ViewExecutionInputSource::Local(binding.coordinate)
                };
                Ok(arcweft_view::ViewExecutionInput { source, value_type })
            })
            .collect::<Result<Vec<_>, ViewProjectLowerError>>()?
            .into_boxed_slice();
        let semantic = match source {
            CheckedExecutionSource::EvaluateValue(value) => *self
                .analysis
                .checked_expression_semantic_digest(
                    self.project,
                    self.world.symbols(),
                    value,
                    CheckedMatchLimits::PRODUCTION,
                )
                .map_err(|source| ViewProjectLowerError::InvalidProgramTranscript {
                    owner: self.owner,
                    source: Box::new(source),
                })?
                .as_bytes(),
            CheckedExecutionSource::ExportBinding(statement)
            | CheckedExecutionSource::ExportIteration(statement) => *self
                .analysis
                .checked_statement_semantic_digest(
                    self.project,
                    self.world.symbols(),
                    statement,
                    CheckedMatchLimits::PRODUCTION,
                )
                .map_err(|source| ViewProjectLowerError::InvalidProgramTranscript {
                    owner: self.owner,
                    source: Box::new(source),
                })?
                .as_bytes(),
            CheckedExecutionSource::SelectMatch(_) => *abi
                .match_selection()
                .ok_or_else(invalid)?
                .checked_match()
                .semantic_digest()
                .as_bytes(),
            CheckedExecutionSource::InvokeBody(_) | CheckedExecutionSource::ExportMutation(_) => {
                return Err(invalid());
            }
        };
        let mut digest = blake3::Hasher::new();
        digest.update(b"arcweft.view.expression.v1\0");
        digest.update(&(self.view.as_str().len() as u64).to_le_bytes());
        digest.update(self.view.as_str().as_bytes());
        digest.update(&semantic);
        if matches!(source, CheckedExecutionSource::SelectMatch(_)) {
            digest.update(admission.view_match_site()?.as_bytes());
        }
        let id = ViewHandlerProgramId::from_checked_digest(*digest.finalize().as_bytes());
        if self
            .output
            .runtime_programs
            .iter()
            .any(|program| program.id == id)
        {
            return Err(invalid());
        }
        self.output
            .runtime_programs
            .push(CheckedViewRuntimeProgram {
                id,
                result: result_type,
                admission,
                match_catalog: None,
            });
        Ok(arcweft_view::ViewExpressionProgram {
            program: id,
            inputs,
            result_type,
        })
    }
}

struct AuthoredViewBodyLowerer<'a> {
    project: arcweft_lang_hir::project::HirAnalysisProjectView<'a>,
    module: &'a HirModule,
    owner: ItemId,
    analysis: &'a FinalSemanticAnalysis,
    registered_world: &'a RegisteredSemanticWorld,
    fx_catalog: &'a CompiledFxCatalog,
    parameters: &'a BTreeMap<LocalId, CheckedViewParameter>,
    view: &'a ViewId,
    text_ordinal: u32,
    element_ordinal: u32,
    locals: BTreeMap<LocalId, arcweft_view::ViewLocalOutput>,
    output: &'a mut AuthoredViewLowering,
}

#[derive(Clone, Debug)]
struct CheckedViewParameter {
    coordinate: ViewParameterCoordinate,
    name: String,
    value_type: ViewHandlerValueTypeId,
}

enum AuthoredViewBranchBody<'a> {
    Value(ExprId),
    Statements(&'a [arcweft_lang_hir::identity::StmtId]),
    Statement(arcweft_lang_hir::identity::StmtId),
}

impl AuthoredViewBodyLowerer<'_> {
    fn lower_branch_body(
        &mut self,
        body: AuthoredViewBranchBody<'_>,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        let outer = self.locals.clone();
        self.output
            .instructions
            .push(ViewProgramInstruction::BeginScope);
        let nodes = match body {
            AuthoredViewBranchBody::Value(value) => self.lower_value(value)?,
            AuthoredViewBranchBody::Statements(statements) => {
                for &statement in statements {
                    self.lower_statement(statement)?;
                }
                Vec::new()
            }
            AuthoredViewBranchBody::Statement(statement) => {
                self.lower_statement(statement)?;
                Vec::new()
            }
        };
        self.output
            .instructions
            .push(ViewProgramInstruction::EndScope);
        self.locals = outer;
        Ok(nodes)
    }

    fn lower_conditional(
        &mut self,
        condition: ExprId,
        then_body: AuthoredViewBranchBody<'_>,
        else_body: Option<AuthoredViewBranchBody<'_>>,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        let owner = self.owner;
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner };
        let condition = ViewExpressionLowerer {
            module: self.module,
            project: self.project,
            analysis: self.analysis,
            world: self.registered_world,
            owner: self.owner,
            view: self.view,
            parameters: self.parameters,
            locals: &self.locals,
            output: self.output,
        }
        .lower(condition)?;
        let branch = self.output.instructions.len();
        self.output
            .instructions
            .push(ViewProgramInstruction::Branch {
                condition,
                then_span: 0,
                else_span: None,
                source: None,
            });
        let mut nodes = self.lower_branch_body(then_body)?;
        let then_end = self.output.instructions.len();
        let then_span = u32::try_from(then_end - branch - 1).map_err(|_| invalid())?;
        let else_span = if let Some(body) = else_body {
            nodes.extend(self.lower_branch_body(body)?);
            Some(u32::try_from(self.output.instructions.len() - then_end).map_err(|_| invalid())?)
        } else {
            None
        };
        let ViewProgramInstruction::Branch {
            then_span: stored_then,
            else_span: stored_else,
            ..
        } = &mut self.output.instructions[branch]
        else {
            return Err(invalid());
        };
        *stored_then = then_span;
        *stored_else = else_span;
        Ok(nodes)
    }

    fn lower_match(
        &mut self,
        owner: arcweft_lang_hir::project::HirMatchOwner,
        matched: arcweft_lang_hir::project::HirMatchView<'_>,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        let view_owner = self.owner;
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner: view_owner };
        let execution = ViewExpressionLowerer {
            module: self.module,
            project: self.project,
            analysis: self.analysis,
            world: self.registered_world,
            owner: self.owner,
            view: self.view,
            parameters: self.parameters,
            locals: &self.locals,
            output: self.output,
        }
        .lower_source(
            arcweft_lang_sema::final_analysis::CheckedExecutionSource::SelectMatch(owner),
        )?;
        let admission = Arc::clone(
            &self
                .output
                .runtime_programs
                .last()
                .ok_or_else(invalid)?
                .admission,
        );
        let selection = admission
            .input_abi()
            .match_selection()
            .ok_or_else(invalid)?;
        if selection.outputs().len() != matched.arms().len() {
            return Err(invalid());
        }
        let source = selection
            .checked_match()
            .source_definition()
            .materialize_source(&mut self.output.match_source_budget)?;
        let index = self.output.instructions.len();
        self.output
            .instructions
            .push(ViewProgramInstruction::Match {
                program: arcweft_view::ViewMatchProgram {
                    execution: execution.clone(),
                    source: Arc::new(source),
                    arms: Box::new([]),
                },
                source: None,
            });
        let outer = self.locals.clone();
        let mut ordinal = 0usize;
        let mut arms = Vec::new();
        let mut nodes = Vec::new();
        for (arm, bindings) in matched.arms().zip(selection.outputs()) {
            self.locals = outer.clone();
            let mut outputs = Vec::new();
            for binding in bindings {
                let output = arcweft_view::ViewLocalOutput {
                    coordinate: arcweft_view::ViewLocalCoordinate {
                        program: execution.program,
                        output: u16::try_from(ordinal).map_err(|_| invalid())?,
                    },
                    value_type: ViewHandlerValueTypeId::from_semantic_digest(
                        *admission
                            .input_abi()
                            .environment()
                            .semantic_type_identity(binding.ty())?
                            .as_bytes(),
                    ),
                };
                ordinal += 1;
                if self.locals.insert(binding.local(), output).is_some() {
                    return Err(invalid());
                }
                outputs.push(output);
            }
            let start = self.output.instructions.len();
            let body = match arm.body() {
                arcweft_lang_hir::project::HirMatchArmBodyView::Value(value) => {
                    AuthoredViewBranchBody::Value(value)
                }
                arcweft_lang_hir::project::HirMatchArmBodyView::Body(body) => {
                    AuthoredViewBranchBody::Statements(
                        body.ordinary_statements().ok_or_else(invalid)?,
                    )
                }
            };
            nodes.extend(self.lower_branch_body(body)?);
            arms.push(arcweft_view::ViewMatchArm {
                body_span: u32::try_from(self.output.instructions.len() - start)
                    .map_err(|_| invalid())?,
                outputs: outputs.into_boxed_slice(),
            });
        }
        self.locals = outer;
        let ViewProgramInstruction::Match { program, .. } = &mut self.output.instructions[index]
        else {
            return Err(invalid());
        };
        program.arms = arms.into_boxed_slice();
        Ok(nodes)
    }

    fn lower_repeat(
        &mut self,
        owner: arcweft_lang_hir::identity::StmtId,
        iteration: &arcweft_lang_hir::stmt::HirForStmt,
    ) -> Result<(), ViewProjectLowerError> {
        let view_owner = self.owner;
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner: view_owner };
        let key = iteration.key().ok_or_else(invalid)?;
        let execution = ViewExpressionLowerer {
            module: self.module,
            project: self.project,
            analysis: self.analysis,
            world: self.registered_world,
            owner: self.owner,
            view: self.view,
            parameters: self.parameters,
            locals: &self.locals,
            output: self.output,
        }
        .lower_source(
            arcweft_lang_sema::final_analysis::CheckedExecutionSource::ExportIteration(owner),
        )?;
        let admission = self.output.runtime_programs.last().ok_or_else(invalid)?;
        let outer = self.locals.clone();
        let mut outputs = Vec::new();
        for (index, binding) in admission
            .admission
            .input_abi()
            .binding_outputs()
            .iter()
            .enumerate()
        {
            let output = arcweft_view::ViewLocalOutput {
                coordinate: arcweft_view::ViewLocalCoordinate {
                    program: execution.program,
                    output: u16::try_from(index).map_err(|_| invalid())?,
                },
                value_type: ViewHandlerValueTypeId::from_semantic_digest(
                    *admission
                        .admission
                        .input_abi()
                        .environment()
                        .semantic_type_identity(binding.ty())?
                        .as_bytes(),
                ),
            };
            if self.locals.insert(binding.local(), output).is_some() {
                return Err(invalid());
            }
            outputs.push(output);
        }
        let key = ViewExpressionLowerer {
            module: self.module,
            project: self.project,
            analysis: self.analysis,
            world: self.registered_world,
            owner: self.owner,
            view: self.view,
            parameters: self.parameters,
            locals: &self.locals,
            output: self.output,
        }
        .lower(key)?;
        let index = self.output.instructions.len();
        let site = self
            .analysis
            .statement_origin(owner)
            .map_err(|_| invalid())?
            .coordinate()
            .path()
            .retained_view_evaluation_site()
            .map_err(|_| invalid())?;
        self.output
            .instructions
            .push(ViewProgramInstruction::RepeatKeyed {
                site,
                program: arcweft_view::ViewRepeatProgram {
                    source: arcweft_view::ViewBindingProgram {
                        lifetime: arcweft_view::ViewBindingLifetime::Derived,
                        execution,
                        outputs: outputs.into_boxed_slice(),
                    },
                    key,
                    body_span: 0,
                },
                source: None,
            });
        let start = self.output.instructions.len();
        self.lower_branch_body(AuthoredViewBranchBody::Statements(
            iteration.body().ordinary_statements().ok_or_else(invalid)?,
        ))?;
        let span = u32::try_from(self.output.instructions.len() - start).map_err(|_| invalid())?;
        self.locals = outer;
        let ViewProgramInstruction::RepeatKeyed { program, .. } =
            &mut self.output.instructions[index]
        else {
            return Err(invalid());
        };
        program.body_span = span;
        Ok(())
    }
    fn lower_statement(
        &mut self,
        statement: arcweft_lang_hir::identity::StmtId,
    ) -> Result<(), ViewProjectLowerError> {
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner };
        let row = self.module.resolve_stmt(statement).map_err(|_| invalid())?;
        if let arcweft_lang_hir::stmt::HirStmtKind::For(iteration) = row.kind() {
            return self.lower_repeat(statement, iteration);
        }
        if let arcweft_lang_hir::stmt::HirStmtKind::Match(matched) = row.kind() {
            return self
                .lower_match(
                    statement.into(),
                    arcweft_lang_hir::project::HirMatchView::Statement(matched),
                )
                .map(|_| ());
        }
        if let arcweft_lang_hir::stmt::HirStmtKind::If(branch) = row.kind() {
            let then_body = AuthoredViewBranchBody::Statements(
                branch
                    .then_body()
                    .ordinary_statements()
                    .ok_or_else(invalid)?,
            );
            let else_body = match branch.else_branch() {
                Some(arcweft_lang_hir::stmt::HirConditionalElseBranch::Body(body)) => {
                    Some(AuthoredViewBranchBody::Statements(
                        body.ordinary_statements().ok_or_else(invalid)?,
                    ))
                }
                Some(arcweft_lang_hir::stmt::HirConditionalElseBranch::ElseIf(statement)) => {
                    Some(AuthoredViewBranchBody::Statement(*statement))
                }
                None => None,
            };
            return self
                .lower_conditional(branch.condition(), then_body, else_body)
                .map(|_| ());
        }

        match row.kind().evaluation_plan() {
            arcweft_lang_hir::stmt::HirStmtEvaluationPlan::Binding {
                input,
                locals,
                storage,
                ..
            } => {
                if storage == arcweft_lang_hir::stmt::HirBindingStorage::Derived
                    && !locals.is_empty()
                    && locals.iter().all(|local| {
                        self.analysis.local(*local).is_some_and(|local| {
                            matches!(local.ty(), TypeKind::CompileTimeCallable(_))
                        })
                    })
                {
                    return self.lower_value(input).map(|_| ());
                }
                let execution = ViewExpressionLowerer {
                    module: self.module,
                    project: self.project,
                    analysis: self.analysis,
                    world: self.registered_world,
                    owner: self.owner,
                    view: self.view,
                    parameters: self.parameters,
                    locals: &self.locals,
                    output: self.output,
                }
                .lower_source(
                    arcweft_lang_sema::final_analysis::CheckedExecutionSource::ExportBinding(
                        statement,
                    ),
                )?;
                let admission = self.output.runtime_programs.last().ok_or_else(invalid)?;
                let lifetime = match storage {
                    arcweft_lang_hir::stmt::HirBindingStorage::Derived => {
                        arcweft_view::ViewBindingLifetime::Derived
                    }
                    arcweft_lang_hir::stmt::HirBindingStorage::RetainedState => {
                        let fields = admission
                            .admission
                            .input_abi()
                            .binding_outputs()
                            .iter()
                            .map(|binding| {
                                let field = self
                                    .analysis
                                    .retained_state_field_identity(self.module, binding.local())
                                    .map(arcweft_view::ViewStateFieldId)
                                    .map_err(|_| invalid())?;
                                let origin = self
                                    .analysis
                                    .local_binding_origin(binding.local())
                                    .map_err(|_| invalid())?;
                                Ok::<_, ViewProjectLowerError>(arcweft_view::ViewRetainedField {
                                    field,
                                    access: if origin.declaration().is_mutable_binding() {
                                        arcweft_view::ViewStateFieldAccess::ReadWrite
                                    } else {
                                        arcweft_view::ViewStateFieldAccess::ReadOnly
                                    },
                                })
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        arcweft_view::ViewBindingLifetime::Retained {
                            fields: fields.into_boxed_slice(),
                        }
                    }
                };
                let mut outputs = Vec::new();
                for (index, binding) in admission
                    .admission
                    .input_abi()
                    .binding_outputs()
                    .iter()
                    .enumerate()
                {
                    let output = arcweft_view::ViewLocalOutput {
                        coordinate: arcweft_view::ViewLocalCoordinate {
                            program: execution.program,
                            output: u16::try_from(index).map_err(|_| invalid())?,
                        },
                        value_type: ViewHandlerValueTypeId::from_semantic_digest(
                            *admission
                                .admission
                                .input_abi()
                                .environment()
                                .semantic_type_identity(binding.ty())?
                                .as_bytes(),
                        ),
                    };
                    if self.locals.insert(binding.local(), output).is_some() {
                        return Err(invalid());
                    }
                    outputs.push(output);
                }
                self.output
                    .instructions
                    .push(ViewProgramInstruction::BindLocal {
                        program: arcweft_view::ViewBindingProgram {
                            lifetime,
                            execution,
                            outputs: outputs.into_boxed_slice(),
                        },
                        source: None,
                    });
                Ok(())
            }
            arcweft_lang_hir::stmt::HirStmtEvaluationPlan::Value {
                kind: arcweft_lang_hir::stmt::HirStmtValuePlanKind::Expression,
                expression: Some(expression),
                ..
            } => self.lower_value(expression).map(|_| ()),
            _ => Err(invalid()),
        }
    }

    fn lower_value(&mut self, value: ExprId) -> Result<Vec<usize>, ViewProjectLowerError> {
        let expression = self.module.resolve_expr(value).map_err(|_| {
            ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner }
        })?;
        let checked = self
            .analysis
            .expression(value)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        if let arcweft_lang_hir::expr::HirExprKind::Match(matched) = expression.kind() {
            return self.lower_match(
                value.into(),
                arcweft_lang_hir::project::HirMatchView::Expression(matched),
            );
        }
        if let arcweft_lang_hir::expr::HirExprKind::If(branch) = expression.kind() {
            return self.lower_conditional(
                branch.condition(),
                AuthoredViewBranchBody::Value(branch.then_branch()),
                Some(AuthoredViewBranchBody::Value(branch.else_branch())),
            );
        }
        if let arcweft_lang_hir::expr::HirExprKind::Block(block) = expression.kind() {
            let outer = self.locals.clone();
            self.output
                .instructions
                .push(ViewProgramInstruction::BeginScope);
            for &statement in block.statements() {
                self.lower_statement(statement)?;
            }
            let nodes = self.lower_value(block.tail())?;
            self.output
                .instructions
                .push(ViewProgramInstruction::EndScope);
            self.locals = outer;
            return Ok(nodes);
        }
        if matches!(expression.kind(), arcweft_lang_hir::expr::HirExprKind::Unit) {
            return Ok(Vec::new());
        }
        if matches!(checked.value_type(), Some(TypeKind::CompileTimeCallable(_))) {
            return Ok(Vec::new());
        }
        if let CheckedExpressionResolution::ViewCall(CheckedViewCall::ContainerBody(application)) =
            checked.resolution()
        {
            let header = self
                .analysis
                .expression(application.header())
                .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
            return match header.resolution() {
                CheckedExpressionResolution::ViewCall(CheckedViewCall::Element(element)) => self
                    .lower_element(
                        element.element(),
                        element.arguments(),
                        Some(application.body()),
                    ),
                CheckedExpressionResolution::CompileTimeCallee(
                    arcweft_lang_sema::final_analysis::CheckedCompileTimeCallee::View(
                        arcweft_lang_sema::types::ViewCallableId::Element(element),
                    ),
                ) => self.lower_element(*element, &[], Some(application.body())),
                _ => Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner }),
            };
        }
        let arcweft_lang_hir::expr::HirExprKind::Call(call) = expression.kind() else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        if checked_nested_view_declaration(self.analysis, value).is_some() {
            return self.lower_nested_view(value, call);
        }
        let CheckedExpressionResolution::ViewCall(kind) = checked.resolution() else {
            return match checked.resolution() {
                CheckedExpressionResolution::ViewFxApplication(application) => {
                    self.lower_fx_modifier(value, application)
                }
                CheckedExpressionResolution::Call => self.lower_modifier(value, call),
                _ => Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner }),
            };
        };
        match kind {
            CheckedViewCall::Element(element_call) => {
                self.lower_element(element_call.element(), element_call.arguments(), None)
            }
            CheckedViewCall::ContainerBody(_) => {
                Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })
            }
            CheckedViewCall::Text | CheckedViewCall::RichText => {
                let [HirCallArgument::Positional { .. }] = call.arguments() else {
                    return Err(ViewProjectLowerError::MissingCheckedViewProjection {
                        owner: self.owner,
                    });
                };
                let argument = call.arguments()[0].value();
                let surface = if matches!(kind, CheckedViewCall::RichText) {
                    ViewTextSurface::RichText
                } else {
                    ViewTextSurface::Text
                };
                self.lower_text(argument, surface)
            }
        }
    }

    fn lower_element(
        &mut self,
        element: arcweft_view::ViewElementKind,
        arguments: &[arcweft_lang_sema::final_analysis::CheckedViewElementArgument],
        body: Option<ExprId>,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        if arguments
            .iter()
            .any(|argument| !argument.role().accepts_element(element))
        {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        }
        let styles = self.lower_element_style(
            Some(element),
            arguments
                .iter()
                .map(|argument| (argument.role(), argument.value())),
        )?;
        let part = arguments
            .iter()
            .find(|argument| argument.role() == arcweft_view::ViewElementArgumentRole::Part)
            .map(|argument| self.checked_part(argument.value()).cloned())
            .transpose()?;
        let ordinal = self.element_ordinal;
        self.element_ordinal = self
            .element_ordinal
            .checked_add(1)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        let target = arguments
            .iter()
            .find(|argument| argument.role() == arcweft_view::ViewElementArgumentRole::Target)
            .map(|argument| {
                let invalid =
                    || ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner };
                let Some(CheckedExpressionResolution::CompileTimeScalar(scalar)) = self
                    .analysis
                    .expression(argument.value())
                    .map(|checked| checked.resolution())
                else {
                    return Err(invalid());
                };
                let arcweft_lang_sema::final_analysis::CheckedCompileTimeScalar::PublicId(target) =
                    scalar.value()
                else {
                    return Err(invalid());
                };
                Ok(target.as_str().to_owned())
            })
            .transpose()?
            .unwrap_or_else(|| format!("node.{}.{}", self.view.as_str(), ordinal));
        let node = self.output.instructions.len();
        self.output
            .instructions
            .push(if element == arcweft_view::ViewElementKind::Scroll {
                ViewProgramInstruction::OpenScroll {
                    target: target.clone(),
                    policy: Default::default(),
                    styles,
                    part,
                    source: None,
                }
            } else {
                ViewProgramInstruction::OpenElement {
                    element,
                    target: Some(target.clone()),
                    styles,
                    part,
                    key: None,
                    source: None,
                }
            });
        if element.is_text_input() {
            let invalid =
                || ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner };
            let value = arguments
                .iter()
                .find(|argument| argument.role() == arcweft_view::ViewElementArgumentRole::Value)
                .ok_or_else(invalid)?;
            let local = self
                .locals
                .get(&value.retained_input().ok_or_else(invalid)?)
                .ok_or_else(invalid)?;
            let value = arcweft_view::ViewExecutionInput {
                source: arcweft_view::ViewExecutionInputSource::Local(local.coordinate),
                value_type: local.value_type,
            };
            let text = arguments
                .iter()
                .filter(|argument| {
                    matches!(
                        argument.role(),
                        arcweft_view::ViewElementArgumentRole::Label
                            | arcweft_view::ViewElementArgumentRole::Placeholder
                    )
                })
                .map(|argument| {
                    let program = ViewExpressionLowerer {
                        module: self.module,
                        project: self.project,
                        analysis: self.analysis,
                        world: self.registered_world,
                        owner: self.owner,
                        view: self.view,
                        parameters: self.parameters,
                        locals: &self.locals,
                        output: self.output,
                    }
                    .lower(argument.value())?;
                    Ok(match argument.role() {
                        arcweft_view::ViewElementArgumentRole::Label => {
                            arcweft_view::ViewTextInputTextArgument::Label { program }
                        }
                        arcweft_view::ViewElementArgumentRole::Placeholder => {
                            arcweft_view::ViewTextInputTextArgument::Placeholder { program }
                        }
                        _ => unreachable!("text argument roles are exhaustive"),
                    })
                })
                .collect::<Result<Box<[_]>, ViewProjectLowerError>>()?;
            let mut purpose = if element == arcweft_view::ViewElementKind::SecureField {
                arcweft_presentation::text_input::TextInputPurpose::Password
            } else {
                arcweft_presentation::text_input::TextInputPurpose::Text
            };
            let mut enter_key = arcweft_presentation::text_input::EnterKeyHint::Default;
            for argument in arguments
                .iter()
                .filter(|argument| argument.role().compile_time_enum_domain().is_some())
            {
                let Some(CheckedExpressionResolution::CompileTimeEnum(value)) = self
                    .analysis
                    .expression(argument.value())
                    .map(|fact| fact.resolution())
                else {
                    return Err(invalid());
                };
                match argument.role() {
                    arcweft_view::ViewElementArgumentRole::Purpose => {
                        purpose = (*value).try_into().map_err(|_| invalid())?
                    }
                    arcweft_view::ViewElementArgumentRole::EnterKey => {
                        enter_key = (*value).try_into().map_err(|_| invalid())?
                    }
                    _ => unreachable!("text input policy roles are exhaustive"),
                }
            }
            self.output
                .instructions
                .push(ViewProgramInstruction::BindTextInput {
                    value,
                    text,
                    purpose,
                    enter_key,
                    source: None,
                });
        }
        if element.is_action_control() {
            let label = format!("button.label.{}.{}", self.view.as_str(), ordinal);
            let mut label_kind = ViewTextSourceKind::Literal {
                value: arcweft_view::ViewElementArgumentRole::DEFAULT_LABEL.to_owned(),
            };
            let mut inputs = Vec::new();
            for argument in arguments.iter().filter(|argument| {
                matches!(
                    argument.role(),
                    arcweft_view::ViewElementArgumentRole::Label
                        | arcweft_view::ViewElementArgumentRole::Enabled
                )
            }) {
                let program = ViewExpressionLowerer {
                    module: self.module,
                    project: self.project,
                    analysis: self.analysis,
                    world: self.registered_world,
                    owner: self.owner,
                    view: self.view,
                    parameters: self.parameters,
                    locals: &self.locals,
                    output: self.output,
                }
                .lower(argument.value())?;
                match argument.role() {
                    arcweft_view::ViewElementArgumentRole::Label => {
                        label_kind = ViewTextSourceKind::Program { program };
                        inputs.push(
                            arcweft_bundle::resource_codec::view::ViewActionButtonInput::Label {
                                text_source: label.clone(),
                            },
                        );
                    }
                    arcweft_view::ViewElementArgumentRole::Enabled => {
                        inputs.push(
                            arcweft_bundle::resource_codec::view::ViewActionButtonInput::Enabled {
                                value: arcweft_view::ViewExpressionValue::Program { program },
                            },
                        );
                    }
                    _ => unreachable!("element argument projection was checked"),
                }
            }
            if !inputs.iter().any(|input| {
                matches!(
                    input,
                    arcweft_bundle::resource_codec::view::ViewActionButtonInput::Label { .. }
                )
            }) {
                inputs.push(
                    arcweft_bundle::resource_codec::view::ViewActionButtonInput::Label {
                        text_source: label.clone(),
                    },
                );
            }
            if !inputs.iter().any(|input| {
                matches!(
                    input,
                    arcweft_bundle::resource_codec::view::ViewActionButtonInput::Enabled { .. }
                )
            }) {
                inputs.push(
                    arcweft_bundle::resource_codec::view::ViewActionButtonInput::Enabled {
                        value: arcweft_view::ViewExpressionValue::constant(
                            arcweft_view::ViewElementArgumentRole::DEFAULT_ENABLED,
                        ),
                    },
                );
            }
            self.output.text.sources.push(ViewTextSourceRecord {
                public_id: label.clone(),
                kind: label_kind,
                source: None,
            });
            self.output.action_buttons.push(ViewActionButtonResource {
                public_id: target.clone(),
                view: Some(self.view.as_str().to_owned()),
                containing_scroll_region: None,
                inputs: inputs.into_boxed_slice(),
                action: ViewActionButtonActionResource::Noop,
                bounds: ViewRuntimeButtonBounds::new(
                    VIEW_ROOT_X_MILLI,
                    VIEW_ROOT_Y_MILLI,
                    VIEW_TEXT_WIDTH_MILLI,
                    VIEW_TEXT_LINE_HEIGHT_MILLI,
                ),
                source: None,
            });
        }
        if let Some(body) = body {
            self.lower_value(body)?;
        }
        self.output
            .instructions
            .push(ViewProgramInstruction::CloseElement);
        Ok(vec![node])
    }
    fn lower_nested_view(
        &mut self,
        value: ExprId,
        call: &arcweft_lang_hir::expr::HirCallInvocation,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        use arcweft_lang_sema::callable::{
            CheckedCallArgumentPassing, CheckedCallOperandDestination,
        };
        let owner = self.owner;
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner };
        let declaration =
            checked_nested_view_declaration(self.analysis, value).ok_or_else(invalid)?;
        let symbol = self
            .registered_world
            .symbols()
            .callable(declaration)
            .ok_or_else(invalid)?;
        let target_module = self
            .project
            .module(declaration.module())
            .ok_or_else(invalid)?;
        if target_module.snapshot_id() != symbol.source_snapshot() {
            return Err(invalid());
        }
        let target = target_module
            .resolve_item(symbol.source_item())
            .map_err(|_| invalid())?;
        let HirItemKind::View(target) = target.kind() else {
            return Err(invalid());
        };
        let view = ViewId::try_from(
            target
                .header()
                .public_id()
                .resolved()
                .ok_or_else(invalid)?
                .clone(),
        )
        .map_err(|_| invalid())?;
        let application = self
            .analysis
            .call(value)
            .and_then(|facts| facts.selected_application())
            .ok_or_else(invalid)?;
        if application.core().application_site().raw() != CheckedCallSite::HirCall(value) {
            return Err(invalid());
        }
        if let arcweft_lang_hir::expr::HirCallCallee::Value { value } = call.callee() {
            self.lower_value(*value)?;
        }
        let mut arguments = Vec::new();
        for argument in application.core().execution().arguments() {
            let [slot] = argument.slots() else {
                return Err(invalid());
            };
            let CheckedCallOperandDestination::Parameter(coordinate) = slot.destination() else {
                return Err(invalid());
            };
            if coordinate.group().get() != 0
                || argument.passing() == CheckedCallArgumentPassing::Spread
            {
                return Err(invalid());
            }
            let CheckedCallArgumentSlotSource::Expression(source) = slot.source().raw() else {
                return Err(invalid());
            };
            let name = if argument.passing() == CheckedCallArgumentPassing::Named {
                let parameter = application
                    .core()
                    .candidates()
                    .selected()
                    .schema()
                    .group(coordinate.group())
                    .and_then(|group| group.parameter(coordinate.parameter()))
                    .ok_or_else(invalid)?;
                Some(parameter.name().ok_or_else(invalid)?.as_str().to_owned())
            } else {
                None
            };
            let value = ViewExpressionLowerer {
                module: self.module,
                project: self.project,
                analysis: self.analysis,
                world: self.registered_world,
                owner: self.owner,
                view: self.view,
                parameters: self.parameters,
                locals: &self.locals,
                output: self.output,
            }
            .lower(source)?;
            arguments.push(
                arcweft_bundle::resource_codec::view::ViewCallArgumentBindingRef {
                    ordinal: u16::try_from(coordinate.parameter().get()).map_err(|_| invalid())?,
                    name,
                    value,
                },
            );
        }
        let node = self.output.instructions.len();
        let site = self
            .analysis
            .expression_origin(value)
            .map_err(|_| invalid())?
            .coordinate()
            .retained_view_evaluation_site()
            .map_err(|_| invalid())?;
        self.output
            .instructions
            .push(ViewProgramInstruction::CallView {
                site,
                view: ViewDefinitionRef::new(view),
                arguments,
                styles: Vec::new(),
                part: None,
                key: None,
                source: None,
            });
        Ok(vec![node])
    }

    fn lower_element_style(
        &mut self,
        element: Option<arcweft_view::ViewElementKind>,
        arguments: impl IntoIterator<Item = (arcweft_view::ViewElementArgumentRole, ExprId)>,
    ) -> Result<Vec<arcweft_view::style::ViewStyleApplicationTarget>, ViewProjectLowerError> {
        use arcweft_lang_sema::final_analysis::CheckedCompileTimeScalar;
        use arcweft_primitives::LengthUnit;
        use arcweft_view::{
            ViewElementArgumentRole,
            style::{
                ViewLengthMilli, ViewPosition, ViewPropertyKind, ViewSpecifiedValue,
                ViewStyleApplicationTarget, ViewStyleAssignOp, ViewStyleDeclaration,
                ViewStylePatch, ViewStylePatchId, ViewStyleSourceId,
            },
        };
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner };
        let mut declarations = Vec::new();
        for (role, value) in arguments {
            if matches!(
                role,
                ViewElementArgumentRole::Value
                    | ViewElementArgumentRole::Label
                    | ViewElementArgumentRole::Placeholder
                    | ViewElementArgumentRole::Enabled
                    | ViewElementArgumentRole::Part
                    | ViewElementArgumentRole::Target
                    | ViewElementArgumentRole::Purpose
                    | ViewElementArgumentRole::EnterKey
            ) {
                continue;
            }
            let property = role
                .geometry_property()
                .or_else(|| element.and_then(|element| role.style_property(element)))
                .ok_or_else(invalid)?;
            let checked = self.analysis.expression(value).ok_or_else(invalid)?;
            let CheckedExpressionResolution::CompileTimeScalar(scalar) = checked.resolution()
            else {
                return Err(invalid());
            };
            let milli = match (role, scalar.value()) {
                (ViewElementArgumentRole::Spacing, CheckedCompileTimeScalar::Int(value)) => {
                    i32::try_from(*value)
                        .ok()
                        .and_then(|value| value.checked_mul(1_000))
                        .filter(|value| *value >= 0)
                        .ok_or_else(invalid)?
                }
                (
                    ViewElementArgumentRole::X
                    | ViewElementArgumentRole::Y
                    | ViewElementArgumentRole::Width
                    | ViewElementArgumentRole::Height,
                    CheckedCompileTimeScalar::Length(length),
                ) if length.unit == LengthUnit::Px => length.milli,
                _ => return Err(invalid()),
            };
            let lookup = self
                .module
                .source_site(
                    self.module.provenance().source_identity(),
                    HirSourceQuery::Expr {
                        owner: value,
                        role: HirExprSourceRole::Whole,
                    },
                )
                .map_err(|_| invalid())?;
            let HirSourcePresence::Present(HirSourceSite::Span(span)) = lookup.presence() else {
                return Err(invalid());
            };
            let source = arcweft_source::ProductSourceRef::try_for_identity(span.source())?;
            if !self.output.style_sources.contains(&source) {
                self.output.style_sources.push(source.clone());
            }
            let source_id = ViewStyleSourceId::new(
                u32::try_from(self.output.style_ranges.len()).map_err(|_| invalid())?,
            );
            self.output.style_ranges.push(
                arcweft_bundle::resource_codec::SourceRangeRef::try_for_source(
                    &self.output.style_sources,
                    &source,
                    u32::try_from(span.range().start()).map_err(|_| invalid())?,
                    u32::try_from(span.range().end()).map_err(|_| invalid())?,
                )?,
            );
            if matches!(
                role,
                ViewElementArgumentRole::X | ViewElementArgumentRole::Y
            ) && !declarations
                .iter()
                .any(|declaration: &ViewStyleDeclaration| {
                    declaration.property() == ViewPropertyKind::Position
                })
            {
                declarations.push(ViewStyleDeclaration::new(
                    ViewPropertyKind::Position,
                    ViewSpecifiedValue::Position {
                        value: ViewPosition::Absolute,
                    },
                    ViewStyleAssignOp::Replace,
                    source_id,
                )?);
            }
            declarations.push(ViewStyleDeclaration::new(
                property,
                ViewSpecifiedValue::Length {
                    value: ViewLengthMilli::new(milli),
                },
                ViewStyleAssignOp::Replace,
                source_id,
            )?);
        }
        if declarations.is_empty() {
            return Ok(Vec::new());
        }
        let id = ViewStylePatchId::new(
            u32::try_from(self.output.style_patches.len()).map_err(|_| invalid())?,
        );
        self.output
            .style_patches
            .push(ViewStylePatch::new(id, declarations));
        Ok(vec![ViewStyleApplicationTarget::inline(id)])
    }

    fn lower_fx_modifier(
        &mut self,
        expression: ExprId,
        application: &CheckedViewFxApplication,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        let definition_id = application.definition().definition();
        let definition = self.fx_catalog.get(definition_id).ok_or_else(|| {
            ViewProjectLowerError::MissingCompiledFxDefinition {
                expression,
                definition: definition_id.clone(),
            }
        })?;
        if definition.id() != definition_id
            || definition.parameter_layout().digest() != application.definition().layout()
        {
            return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
        }

        let mut arguments = Vec::new();
        for argument in application.arguments() {
            let abi_parameter = self
                .analysis
                .checked_fx_definitions()
                .abi_parameter(application.definition(), argument.parameter())
                .map_err(|_| ViewProjectLowerError::InvalidViewFxApplication { expression })?;
            let CheckedFxBindingDecision::Explicit(binding) = argument.decision() else {
                continue;
            };
            match binding {
                CheckedViewFxBinding::Closed(binding) => {
                    let Some(value) = binding.abi_value() else {
                        if abi_parameter.is_some() {
                            return Err(ViewProjectLowerError::InvalidViewFxApplication {
                                expression,
                            });
                        }
                        continue;
                    };
                    let parameter = abi_parameter
                        .ok_or(ViewProjectLowerError::InvalidViewFxApplication { expression })?;
                    let definition_parameter = definition
                        .parameters()
                        .get(usize::from(parameter.get()))
                        .filter(|row| row.index() == parameter)
                        .ok_or(ViewProjectLowerError::InvalidViewFxApplication { expression })?;
                    if definition_parameter.parameter_type() != value.parameter_type() {
                        return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
                    }
                    arguments.push(ViewFxArgumentBindingRef {
                        parameter,
                        source: ViewFxArgumentSourceRef::Closed(value.clone()),
                    });
                }
                CheckedViewFxBinding::Reactive(program) => {
                    let parameter = abi_parameter
                        .ok_or(ViewProjectLowerError::InvalidViewFxApplication { expression })?;
                    let definition_parameter = definition
                        .parameters()
                        .get(usize::from(parameter.get()))
                        .filter(|row| row.index() == parameter)
                        .ok_or(ViewProjectLowerError::InvalidViewFxApplication { expression })?;
                    if definition_parameter.parameter_type()
                        != FxDefinitionParameterType::Runtime(program.return_type())
                    {
                        return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
                    }
                    let program = self.lower_view_value_program(expression, program)?;
                    arguments.push(ViewFxArgumentBindingRef {
                        parameter,
                        source: ViewFxArgumentSourceRef::Reactive(program),
                    });
                }
            }
        }
        arguments.sort_by_key(|argument| argument.parameter);
        if arguments
            .windows(2)
            .any(|pair| pair[0].parameter == pair[1].parameter)
        {
            return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
        }

        let projection = checked_view_modifier_projection(self.analysis, self.owner, expression)?;
        if projection.application != application.outer_application() {
            return Err(ViewProjectLowerError::InvalidViewFxApplication { expression });
        }
        let nodes = self.lower_value(projection.receiver)?;
        self.output
            .instructions
            .push(ViewProgramInstruction::ApplyFx {
                fx: definition_id.clone(),
                parameter_layout: application.definition().layout(),
                arguments,
                key_program: None,
                application_ordinal: application.ordinal().get(),
                source: None,
            });
        Ok(nodes)
    }

    fn lower_view_value_program(
        &mut self,
        expression: ExprId,
        checked: &CheckedViewValueProgram,
    ) -> Result<ViewValueProgramId, ViewProjectLowerError> {
        let id = ViewValueProgramId(
            u32::try_from(self.output.value_programs.len())
                .map_err(|_| ViewProjectLowerError::InvalidViewFxApplication { expression })?,
        );
        let schema = ValueProgramSchema::new(
            self.output.global_parameter_types.clone(),
            Vec::new(),
            checked.return_type(),
        );
        let view = ViewDefinitionRef::new(self.view.clone());
        let mut instructions = Vec::with_capacity(checked.program().instructions().len());
        for instruction in checked.program().instructions() {
            let instruction = match instruction {
                ValueInstruction::LoadParameter { parameter } => {
                    let input = checked
                        .inputs()
                        .get(usize::from(parameter.slot().get()))
                        .filter(|input| input.value_type() == parameter.runtime_type())
                        .ok_or(ViewProjectLowerError::InvalidViewFxApplication { expression })?;
                    let global = self
                        .output
                        .global_value_inputs
                        .get(&(view.clone(), input.parameter()))
                        .filter(|global| global.value_type == input.value_type())
                        .ok_or(ViewProjectLowerError::InvalidViewFxApplication { expression })?;
                    let parameter = schema
                        .parameter_ref(usize::from(global.slot))
                        .filter(|parameter| parameter.runtime_type() == input.value_type())
                        .ok_or(ViewProjectLowerError::InvalidViewFxApplication { expression })?;
                    ValueInstruction::LoadParameter { parameter }
                }
                instruction => instruction.clone(),
            };
            instructions.push(instruction);
        }
        let program = ViewValueProgram::validate(id, schema, instructions).map_err(|source| {
            ViewProjectLowerError::InvalidViewValueProgram { expression, source }
        })?;
        self.output.value_programs.push(program);
        Ok(id)
    }

    fn checked_part(
        &self,
        value: ExprId,
    ) -> Result<&arcweft_view::ViewPartLocalName, ViewProjectLowerError> {
        match self
            .analysis
            .expression(value)
            .map(|expression| expression.resolution())
        {
            Some(CheckedExpressionResolution::ViewPartName(name)) => Ok(name),
            Some(CheckedExpressionResolution::CompileTimeScalar(scalar)) => match scalar.original()
            {
                CheckedExpressionResolution::ViewPartName(name) => Ok(name),
                _ => Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner }),
            },
            _ => Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner }),
        }
    }

    fn lower_modifier(
        &mut self,
        owner: ExprId,
        call: &arcweft_lang_hir::expr::HirCallInvocation,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        use arcweft_lang_sema::{callable::ViewModifierId, final_analysis::CheckedValueResolution};
        let view_owner = self.owner;
        let invalid = || ViewProjectLowerError::MissingCheckedViewProjection { owner: view_owner };
        let application = self
            .analysis
            .call(owner)
            .and_then(|fact| fact.selected_application())
            .ok_or_else(invalid)?;
        let CallableValidator::ViewModifier(modifier) = application
            .core()
            .candidates()
            .selected()
            .schema()
            .validator()
        else {
            return Err(invalid());
        };
        let modifier = *modifier;
        if modifier.event().is_some() {
            return self.lower_handler_modifier(owner, call);
        }
        let projection = checked_view_modifier_projection(self.analysis, self.owner, owner)?;
        let [argument] = application.core().execution().arguments() else {
            return Err(invalid());
        };
        let [slot] = argument.slots() else {
            return Err(invalid());
        };
        let argument = slot.source().owner();
        let part = if modifier == ViewModifierId::Part {
            Some(self.checked_part(argument)?.clone())
        } else {
            None
        };
        let styles = if let Some(role) = modifier.geometry() {
            self.lower_element_style(None, [(role, argument)])?
        } else if modifier == ViewModifierId::Style {
            let id = match self
                .analysis
                .expression(argument)
                .map(|value| value.resolution())
            {
                Some(CheckedExpressionResolution::Value(CheckedValueResolution::ProjectItem(
                    item,
                ))) => item.public_id(),
                Some(CheckedExpressionResolution::Value(
                    CheckedValueResolution::ImportedProjectEntity(entity),
                )) => entity.target().symbol().public_id(),
                _ => return Err(invalid()),
            };
            vec![arcweft_view::style::ViewStyleApplicationTarget::named(
                ViewStyleSheetId::try_new(id.as_str())?,
            )]
        } else if modifier == ViewModifierId::Part {
            Vec::new()
        } else {
            return Err(invalid());
        };
        let nodes = self.lower_value(projection.receiver)?;
        for &node in &nodes {
            let instruction = self.output.instructions.get_mut(node).ok_or_else(invalid)?;
            instruction
                .styles_mut()
                .ok_or_else(invalid)?
                .extend(styles.iter().cloned());
            if let Some(part) = &part {
                let target = instruction.part_mut().ok_or_else(invalid)?;
                if target.is_some() {
                    return Err(invalid());
                }
                *target = Some(part.clone());
            }
        }
        Ok(nodes)
    }

    fn lower_handler_modifier(
        &mut self,
        owner: ExprId,
        call: &arcweft_lang_hir::expr::HirCallInvocation,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        let application = self
            .analysis
            .call(owner)
            .and_then(arcweft_lang_sema::callable::CallTargetFacts::selected_application)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        let CallableValidator::ViewModifier(modifier) = application
            .core()
            .candidates()
            .selected()
            .schema()
            .validator()
        else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let modifier = *modifier;
        let event = modifier
            .event()
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        let [group] = application.core().candidates().selected().schema().groups() else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let [_parameter] = group.parameters() else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let arcweft_lang_hir::expr::HirCallCallee::Value { value: callee } = call.callee() else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let select = self
            .module
            .resolve_expr(*callee)
            .ok()
            .and_then(|callee| match callee.kind() {
                arcweft_lang_hir::expr::HirExprKind::Select(select) => Some(select),
                _ => None,
            })
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        if !matches!(
            self.analysis
                .expression(*callee)
                .map(|checked| checked.resolution()),
            Some(CheckedExpressionResolution::Select(
                CheckedSelectResolution::Method(_)
            ))
        ) {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        }
        let [argument] = application.core().execution().arguments() else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let [slot] = argument.slots() else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let Some(
            expected_handler @ TypeKind::Function {
                params,
                return_type: handler_result_type,
                effects,
                ..
            },
        ) = slot.expected()
        else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        if !params.is_empty() || !effects.is_empty() {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        }
        let handler_value_role = modifier
            .handler_value_role(handler_result_type)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        let handler_source = slot.source().owner();
        if call.arguments().len() != 1 || call.arguments()[0].value() != handler_source {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        }

        let checked_handler = self
            .analysis
            .expression(handler_source)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        let CheckedExpressionResolution::Closure(closure) = checked_handler.resolution() else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let arcweft_lang_hir::expr::HirExprKind::Closure(_) = self
            .module
            .resolve_expr(handler_source)
            .map_err(|_| ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?
            .kind()
        else {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        };
        let handler_type = checked_handler
            .value_type()
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        if closure.owner() != handler_source || handler_type != expected_handler {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        }
        let source = arcweft_lang_sema::final_analysis::CheckedExecutionSource::InvokeBody(
            arcweft_lang_sema::final_analysis::CheckedExecutionBodyOwner::CallableValue(
                handler_source,
            ),
        );
        let context = self
            .analysis
            .checked_execution_context(
                self.project,
                self.registered_world.symbols(),
                source.clone(),
                None,
            )
            .map_err(|source| ViewProjectLowerError::InvalidProgramContext {
                owner: self.owner,
                source: Box::new(source),
            })?;
        let input_abi = context
            .checked_execution_input_abi(source.clone())
            .map_err(|source| ViewProjectLowerError::InvalidProgramContext {
                owner: self.owner,
                source: Box::new(source),
            })?;
        let transition = modifier != arcweft_lang_sema::callable::ViewModifierId::OnActivate
            || handler_value_role != arcweft_view::ViewHandlerTransitionValueRole::DialogueAction
            || input_abi.inputs().iter().any(|input| {
                input.role() == &arcweft_lang_sema::final_analysis::CheckedExecutionInputRole::Free
                    && input.uses().iter().any(|usage| {
                        usage
                            .access()
                            .place_access()
                            .is_some_and(|access| access.mode().writes())
                    })
            });
        let source = if transition {
            arcweft_lang_sema::final_analysis::CheckedExecutionSource::ExportMutation(
                arcweft_lang_sema::final_analysis::CheckedExecutionBodyOwner::CallableValue(
                    handler_source,
                ),
            )
        } else {
            source
        };
        let admission = Arc::new(context.checked_deterministic_program(source).map_err(
            |source| ViewProjectLowerError::InvalidProgramAdmission {
                owner: self.owner,
                source: Box::new(source),
            },
        )?);
        let captures = closure
            .captures()
            .iter()
            .map(|capture| {
                let capture_id = capture.capture();
                if capture.mode() != CaptureAccess::Read
                    && !admission
                        .input_abi()
                        .binding_outputs()
                        .iter()
                        .any(|output| output.local() == capture.local())
                {
                    return Err(ViewProjectLowerError::MissingCheckedViewProjection {
                        owner: self.owner,
                    });
                }
                let capture_fact = self.analysis.capture(capture_id).ok_or(
                    ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner },
                )?;
                let value_type = ViewHandlerValueTypeId::from_semantic_digest(
                    *capture_fact.ty().semantic_identity_digest()?.as_bytes(),
                );
                let source = if let Some(parameter) = self.parameters.get(&capture.local()) {
                    if parameter.value_type != value_type {
                        return Err(ViewProjectLowerError::MissingCheckedViewProjection {
                            owner: self.owner,
                        });
                    }
                    arcweft_view::ViewExecutionInputSource::Parameter(parameter.coordinate)
                } else {
                    let local = self.locals.get(&capture.local()).ok_or(
                        ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner },
                    )?;
                    if local.value_type != value_type {
                        return Err(ViewProjectLowerError::MissingCheckedViewProjection {
                            owner: self.owner,
                        });
                    }
                    arcweft_view::ViewExecutionInputSource::Local(local.coordinate)
                };
                let certified_copy = admission
                    .input_abi()
                    .inputs()
                    .iter()
                    .find(|input| input.binding().local() == capture.local())
                    .and_then(|input| input.copy_evidence())
                    .is_some_and(|evidence| evidence.ty().as_bytes() == value_type.as_bytes());
                if !certified_copy {
                    self.registered_world
                        .checked_ownership(
                            self.analysis,
                            capture_fact.ty(),
                            CheckedOwnershipLimits::PRODUCTION,
                        )
                        .map_err(|source| {
                            ViewProjectLowerError::InvalidViewHandlerCaptureOwnership {
                                owner: self.owner,
                                capture: capture_id,
                                value_type: Box::new(capture_fact.ty().clone()),
                                source,
                            }
                        })?;
                }
                let hir_capture = self.module.resolve_capture(capture_id).map_err(|_| {
                    ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner }
                })?;
                if hir_capture.closure() != handler_source || hir_capture.local() != capture.local()
                {
                    return Err(ViewProjectLowerError::MissingCheckedViewProjection {
                        owner: self.owner,
                    });
                }
                Ok(CheckedViewHandlerCapture {
                    local: capture.local(),
                    schema: arcweft_view::ViewExecutionInput { source, value_type },
                })
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_boxed_slice();
        let captures_by_local = captures
            .iter()
            .map(|capture| (capture.local, *capture))
            .collect::<BTreeMap<_, _>>();
        let captures = admission
            .input_abi()
            .inputs()
            .iter()
            .filter(|input| {
                matches!(
                    input.role(),
                    arcweft_lang_sema::final_analysis::CheckedExecutionInputRole::Free
                )
            })
            .map(|input| {
                captures_by_local
                    .get(&input.binding().local())
                    .copied()
                    .ok_or(ViewProjectLowerError::MissingCheckedViewProjection {
                        owner: self.owner,
                    })
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_boxed_slice();
        let program_id = modifier
            .handler_program_id(application, &admission)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        if self
            .output
            .handlers
            .iter()
            .any(|handler| handler.id == program_id)
        {
            return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner });
        }
        let handler_result_role = if transition {
            let writes = admission
                .input_abi()
                .binding_outputs()
                .iter()
                .map(|output| {
                    let input = captures
                        .iter()
                        .position(|capture| capture.local == output.local())
                        .ok_or(ViewProjectLowerError::MissingCheckedViewProjection {
                            owner: self.owner,
                        })?;
                    let field = self
                        .analysis
                        .retained_state_field_identity(self.module, output.local())
                        .map_err(|source| ViewProjectLowerError::InvalidProgramContext {
                            owner: self.owner,
                            source: Box::new(source.into()),
                        })?;
                    arcweft_view::ViewHandlerStateWrite::try_new(
                        input,
                        arcweft_view::ViewStateFieldId(field),
                    )
                    .ok_or(
                        ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner },
                    )
                })
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            arcweft_view::ViewHandlerResultRole::StateTransition {
                value: handler_value_role,
                writes,
            }
        } else {
            arcweft_view::ViewHandlerResultRole::DialogueAction
        };
        let publication_type = admission
            .input_abi()
            .result()
            .value_type()
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner: self.owner })?;
        let result = ViewHandlerResult::new(
            handler_result_role,
            ViewHandlerValueTypeId::from_semantic_digest(
                *publication_type.semantic_identity_digest()?.as_bytes(),
            ),
        );
        self.output
            .runtime_programs
            .push(CheckedViewRuntimeProgram {
                id: program_id,
                result: result.value_type(),
                admission,
                match_catalog: None,
            });
        self.output.handlers.push(CheckedViewHandlerProgram {
            id: program_id,
            captures,
            result,
        });

        let nodes = self.lower_value(select.target())?;
        self.output
            .instructions
            .push(ViewProgramInstruction::BindHandler {
                event,
                handler: program_id,
                source: None,
            });
        Ok(nodes)
    }

    fn lower_text(
        &mut self,
        value: ExprId,
        surface: ViewTextSurface,
    ) -> Result<Vec<usize>, ViewProjectLowerError> {
        let owner = self.owner;
        let source_kind = self.text_source_kind(value, surface)?;
        let ordinal = self.text_ordinal;
        self.text_ordinal = self
            .text_ordinal
            .checked_add(1)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner })?;
        let text_source = format!("text.{}.{}", self.view.as_str(), ordinal);
        let text_block = format!("text.block.{}.{}", self.view.as_str(), ordinal);
        self.output.text.sources.push(ViewTextSourceRecord {
            public_id: text_source.clone(),
            kind: source_kind,
            source: None,
        });
        let node = self.output.instructions.len();
        self.output
            .instructions
            .push(ViewProgramInstruction::EmitText {
                text_source: text_source.clone(),
                text_block: text_block.clone(),
                styles: Vec::new(),
                part: None,
                source: None,
            });
        self.output.text_blocks.push(
            ViewTextBlockResource::new(
                text_block,
                Some(self.view.as_str().to_owned()),
                None,
                text_source,
                ViewTextBlockBounds::new(
                    VIEW_ROOT_X_MILLI,
                    VIEW_ROOT_Y_MILLI.saturating_add(
                        i32::try_from(ordinal).unwrap_or(i32::MAX).saturating_mul(
                            i32::try_from(
                                VIEW_TEXT_LINE_HEIGHT_MILLI.saturating_add(VIEW_SIBLING_GAP_MILLI),
                            )
                            .expect("canonical View layout increment fits i32"),
                        ),
                    ),
                    VIEW_TEXT_WIDTH_MILLI,
                    VIEW_TEXT_LINE_HEIGHT_MILLI,
                ),
            )
            .with_surface(surface),
        );
        Ok(vec![node])
    }

    fn text_source_kind(
        &mut self,
        value: ExprId,
        surface: ViewTextSurface,
    ) -> Result<ViewTextSourceKind, ViewProjectLowerError> {
        let owner = self.owner;
        let source_kind = match self
            .analysis
            .expression(value)
            .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner })?
            .resolution()
        {
            CheckedExpressionResolution::Literal(HirLiteral::String(HirStringLiteral::Value(
                value,
            ))) => ViewTextSourceKind::Literal {
                value: value.to_string(),
            },
            CheckedExpressionResolution::Select(CheckedSelectResolution::DialogueView {
                projection,
                ..
            }) => {
                let target = self
                    .analysis
                    .local_inspection_root(value)
                    .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner })?;
                let parameter = self
                    .parameters
                    .get(&target)
                    .cloned()
                    .ok_or(ViewProjectLowerError::MissingCheckedViewProjection { owner })?;
                let projection = match (surface, projection) {
                    (
                        ViewTextSurface::Text,
                        DialogueProjectionCoordinate::Character(
                            DialogueCharacterProjection::DisplayName,
                        ),
                    ) => DialogueTextProjection::CharacterDisplayName,
                    (
                        ViewTextSurface::RichText,
                        DialogueProjectionCoordinate::Field(
                            arcweft_core::value::RuntimeDialogueViewField::Content,
                        ),
                    ) => DialogueTextProjection::Content,
                    _ => {
                        return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner });
                    }
                };
                ViewTextSourceKind::Dialogue {
                    parameter: parameter.name,
                    projection,
                }
            }
            _ => {
                if surface != ViewTextSurface::Text
                    || !matches!(
                        self.analysis
                            .expression(value)
                            .and_then(|expression| expression.value_type()),
                        Some(arcweft_lang_sema::types::TypeKind::String)
                    )
                {
                    return Err(ViewProjectLowerError::MissingCheckedViewProjection { owner });
                }
                let program = ViewExpressionLowerer {
                    module: self.module,
                    project: self.project,
                    analysis: self.analysis,
                    world: self.registered_world,
                    owner,
                    view: self.view,
                    parameters: self.parameters,
                    locals: &self.locals,
                    output: self.output,
                }
                .lower(value)?;
                ViewTextSourceKind::Program { program }
            }
        };
        Ok(source_kind)
    }
}

fn view_schema_hash(view: &ViewId, parameters: &BTreeMap<LocalId, CheckedViewParameter>) -> u64 {
    let mut hasher = blake3::Hasher::new_derive_key("arcweft.view.state-schema.v1");
    hasher.update(view.as_str().as_bytes());
    for parameter in parameters.values() {
        hasher.update(&[0]);
        hasher.update(parameter.name.as_bytes());
        hasher.update(&parameter.coordinate.value().to_le_bytes());
        hasher.update(parameter.value_type.as_bytes());
    }
    let digest = hasher.finalize();
    u64::from_le_bytes(
        digest.as_bytes()[..8]
            .try_into()
            .expect("BLAKE3 digest has eight bytes"),
    )
}

fn view_source_span(
    module: &HirModule,
    owner: ItemId,
    role: HirViewSourceRole,
    label: &'static str,
) -> Result<SourceSpan, ViewProjectLowerError> {
    let lookup = module
        .source_site(
            module.provenance().source_identity(),
            HirSourceQuery::Item {
                owner,
                role: HirItemSourceRole::View(role),
            },
        )
        .map_err(|_| ViewProjectLowerError::MissingViewSource { owner, role: label })?;
    match lookup.presence() {
        HirSourcePresence::Present(HirSourceSite::Span(span)) => Ok(span.clone()),
        HirSourcePresence::Present(HirSourceSite::Insertion(_))
        | HirSourcePresence::AbsentOptional => {
            Err(ViewProjectLowerError::MissingViewSource { owner, role: label })
        }
    }
}

fn merge_view_text(mut standard: ViewTextResource, authored: ViewTextResource) -> ViewTextResource {
    standard.sources.extend(authored.sources);
    standard.localized.extend(authored.localized);
    standard
        .rich_text_documents
        .extend(authored.rich_text_documents);
    standard.display_frames.extend(authored.display_frames);
    standard.source_ranges.extend(authored.source_ranges);
    standard.reveal_policies.extend(authored.reveal_policies);
    standard.cursor_policies.extend(authored.cursor_policies);
    standard.redactions.extend(authored.redactions);
    standard
}

fn project_source_map(project: &ProjectSources) -> Result<SourceMapSection, ViewProjectLowerError> {
    SourceMapSection::check_document_count(project.modules().len())?;
    let root = project.root_module();
    let sources = std::iter::once(root).chain(
        project
            .modules()
            .filter(|source| source.module() != root.module()),
    );
    let inputs = sources
        .map(|source| {
            let path = project.authored_source_path(source.module())?;
            Ok(SourceMapDocumentInput::for_project_file(
                source.document(),
                &path,
            ))
        })
        .collect::<Result<Vec<_>, arcweft_project::sources::ProjectSourcePathError>>()?;
    Ok(SourceMapSection::try_from_inputs(&inputs)?)
}
