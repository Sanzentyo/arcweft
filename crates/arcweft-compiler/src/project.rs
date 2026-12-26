//! Multi-module project compilation driver.
//!
//! Source loading stays in `arcweft-project-loader`. This module consumes a
//! Sans I/O `ProjectSources` value, admits the complete revision-bound parsed
//! source set into one HIR transaction, and retains the same shared
//! module-preserving `Arc<HirProject>` for every semantic and runtime consumer.

mod analysis;
mod cache_batch;
mod deterministic;
mod dialogue_profile;
mod entry_runtime;
#[cfg(test)]
mod entry_tests;
mod failure;
mod registration;

pub use analysis::{ProjectAnalysisLease, ProjectCompilationLease};
pub use arcweft_lang_sema::assertion::AssertionBuildProfile;
pub(crate) use cache_batch::PendingProjectCompileStores;
#[cfg(test)]
use cache_batch::PendingStoreTransitionError;
pub use cache_batch::{InMemoryProjectCompileCache, NoProjectCompileCache, ProjectCompileCache};
pub use deterministic::{CompiledDeterministicFunction, DeterministicFunctionCompileError};
pub use dialogue_profile::{
    CheckedDialogueProfile, DialogueProfileAdmissionError, DialogueProfileOwner,
};
pub(crate) use entry_runtime::EntryRuntimeProjection;
use entry_runtime::runtime_entry_lowering_input;
pub use failure::ProjectCompileFailureReport;
pub use registration::{
    AcceptedLaunchProfileInput, ProjectCompilationContext, ProjectEntrySelection,
    ProjectEntrySelectionKind,
};

use crate::view::CompiledViewProduct;
use crate::{fx_catalog::CompiledFxCatalog, lower, parse, style, view};
use arcweft_bundle::fx_definitions::FxDefinitions;
use arcweft_lang_hir::{
    database::HirDatabase,
    identity::{HirDatabaseCreateError, HirDatabaseId, HirSnapshotId},
    lowering::{HirLoweringControl, HirModuleKey, LoweringRequest},
    module::HirModule,
    project::{HirPackageModuleKey, HirProject, HirProjectBuilder, HirProjectModule},
    symbol::{CallablePackageId, ProjectSymbolTable},
};
#[cfg(test)]
use arcweft_lang_sema::env::TypeCheckEnv;
use arcweft_lang_sema::{
    entry::{CheckedEntryCatalog, CheckedEntryDiagnostic, CheckedEntryKind},
    final_analysis::{
        FinalSemanticAnalysisControl, FinalSemanticAnalysisError, FinalSemanticCatalogs,
        FinalSemanticProjectError, analyze_final_project,
        project_callable_tail_recovery_diagnostics,
    },
    project_index::{ProgramHash, ProjectSemanticIndex},
    proof_return::classify_proof_return_project,
    registration::ProjectRegistrationFacts,
};
use arcweft_lang_syntax::{
    ast::module_path::CanonicalModulePath,
    incremental::{ParsedSource, SyntaxDiagnostic, SyntaxParseStats},
    lint::{SyntaxLint, lint_id_policy},
};
use arcweft_manifest_model::ProjectLocaleSpec;
use arcweft_presentation::fx::FxDefinition;
use arcweft_project::{
    graph::CompileUnitId,
    sources::{ProjectSourceFile, ProjectSources},
};
use arcweft_runtime_plan::flow::RuntimePlanLowerReport;
#[cfg(test)]
use arcweft_source::SourceDocumentId;
use arcweft_source::{
    Diagnostic, DiagnosticLabel, DiagnosticSeverity, SourceDocument, SourceDocumentIdentity,
    SourceName, SourceSetRevision,
};
use arcweft_verify::{
    Severity as VerificationSeverity, VerificationReport, verify_project_for_runtime,
};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    sync::{Arc, atomic::AtomicBool},
};
use thiserror::Error;

/// Stable project compilation phase used by diagnostics and profiles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectCompileStage {
    Parse,
    Lint,
    HirLower,
    HirProject,
    Registration,
    Readiness,
    TypeCheck,
    EntryBinding,
    EntrySelection,
    StyleLower,
    FxLower,
    ViewLower,
    DialogueProfileAdmission,
    RuntimePlanLower,
}

/// Whether one unit reused its in-process incremental artifact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectCompileCacheStatus {
    Disabled,
    Hit,
    Miss,
}

/// Structured project compiler diagnostic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectCompileDiagnostic {
    module: Option<CanonicalModulePath>,
    stage: ProjectCompileStage,
    sources: Vec<ProjectDiagnosticSource>,
    syntax_diagnostic: Option<SyntaxDiagnostic>,
    diagnostic: Diagnostic,
}

/// Source snapshot attached to diagnostics produced from one loaded project file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectDiagnosticSource {
    document: SourceDocument,
}

/// Independently parsed and lowered source module.
#[derive(Clone)]
pub struct CompiledProjectModule {
    module: CanonicalModulePath,
    compile_unit: CompileUnitId,
    syntax_lints: Vec<SyntaxLint>,
    syntax_stats: SyntaxParseStats,
    parsed: ParsedSource,
    hir: Arc<HirModule>,
}

/// Compiler-owned final-HIR session reused only within one process build session.
pub struct ProjectCompilationSession {
    constants: arcweft_runtime_plan::flow::ConstValues,
    hir: HirDatabase,
    accepted_hir_project: Option<(HirProjectCacheKey, Arc<HirProject>)>,
}

/// Private exact-snapshot key for the session's last accepted HIR project.
#[derive(Clone, Debug, Eq, PartialEq)]
struct HirProjectCacheKey {
    root_package: CallablePackageId,
    modules: Box<[(HirPackageModuleKey, SourceDocumentIdentity, HirSnapshotId)]>,
}

/// Deterministic content/dependency key for one compile unit.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ProjectCompileUnitFingerprint([u8; 32]);

/// One compile unit's public build summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectCompileUnitSummary {
    id: CompileUnitId,
    modules: Vec<CanonicalModulePath>,
    fingerprint: ProjectCompileUnitFingerprint,
    cache_status: ProjectCompileCacheStatus,
}

/// Fully compiled project bound to one exact module-preserving HIR generation.
pub struct CompiledProject {
    constants: arcweft_runtime_plan::flow::ConstValues,
    analysis: Arc<ProjectAnalysisLease>,
    verification: Arc<VerificationReport>,
    style: style::CompiledViewStyleArtifact,
    fx_definitions: FxDefinitions,
    view_product: CompiledViewProduct,
    dialogue_profile: CheckedDialogueProfile,
    locale: ProjectLocaleSpec,
    runtime_plan: RuntimePlanLowerReport,
    #[cfg(test)]
    runtime_facts: arcweft_runtime_plan::semantic_facts::RuntimePlanSemanticFacts,
}

/// Immutable pre-executable compiler product retained for typed tooling.
///
/// This lease is assembled only after every module and the module-preserving
/// HIR project have committed. Executable compilation either retains this
/// exact allocation or returns it with a later-stage failure; no consumer may
/// rebuild the project, symbol table, or parsed sources from text.
pub struct ProjectToolingLease {
    modules: Arc<[CompiledProjectModule]>,
    units: Arc<[ProjectCompileUnitSummary]>,
    hir_project: Arc<HirProject>,
    symbols: Arc<ProjectSymbolTable>,
    diagnostics: Arc<[ProjectCompileDiagnostic]>,
}

impl std::fmt::Debug for ProjectToolingLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProjectToolingLease")
            .field("hir_database", &self.hir_project.database_id())
            .field("modules", &self.modules.len())
            .field("compile_units", &self.units.len())
            .field("symbol_world", self.symbols.world())
            .field("symbol_revision", self.symbols.revision())
            .field("diagnostics", &self.diagnostics.len())
            .finish()
    }
}

impl std::fmt::Debug for CompiledProjectModule {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CompiledProjectModule")
            .field("module", &self.module)
            .field("compile_unit", &self.compile_unit)
            .field("syntax_lints", &self.syntax_lints)
            .field("syntax_stats", &self.syntax_stats)
            .field("parsed", &self.parsed)
            .field("source", &self.hir.provenance().source_identity())
            .field("hir_snapshot", &self.hir.snapshot_id())
            .finish()
    }
}

impl std::fmt::Debug for CompiledProject {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CompiledProject")
            .field("analysis", &self.analysis)
            .field("verification", &self.verification)
            .field("style", &self.style)
            .field("fx_definitions", &self.fx_definitions)
            .field("view_product", &self.view_product)
            .field("dialogue_profile", &self.dialogue_profile)
            .field("runtime_plan", &self.runtime_plan)
            .finish()
    }
}

/// Original cause when a phase rejects a typed semantic or lowering operation.
#[derive(Debug, Error)]
pub enum ProjectCompileCause {
    #[error(transparent)]
    Semantic(Box<FinalSemanticAnalysisError>),
    #[error(transparent)]
    Reachability(Box<lower::RuntimeReachabilityProjectionError>),
    #[error(transparent)]
    Projection(Box<lower::RuntimeSemanticProjectionError>),
}

/// Project compilation failure.
#[derive(Debug, Error)]
#[error("Arcweft project compilation failed during {stage}")]
pub struct ProjectCompileError {
    stage: ProjectCompileStage,
    diagnostics: Vec<ProjectCompileDiagnostic>,
    lease: Option<ProjectCompilationLease>,
    #[source]
    cause: Option<ProjectCompileCause>,
}

impl ProjectCompileStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Parse => "parse",
            Self::Lint => "lint",
            Self::HirLower => "hir-lower",
            Self::HirProject => "hir-project",
            Self::Registration => "registration",
            Self::Readiness => "readiness",
            Self::TypeCheck => "type-check",
            Self::EntryBinding => "entry-binding",
            Self::EntrySelection => "entry-selection",
            Self::StyleLower => "style-lower",
            Self::FxLower => "fx-lower",
            Self::ViewLower => "view-lower",
            Self::DialogueProfileAdmission => "dialogue-profile-admission",
            Self::RuntimePlanLower => "runtime-plan-lower",
        }
    }
}

impl std::fmt::Display for ProjectCompileStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ProjectCompileCacheStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Hit => "hit",
            Self::Miss => "miss",
        }
    }

    pub const fn is_hit(self) -> bool {
        matches!(self, Self::Hit)
    }
}

impl ProjectCompileDiagnostic {
    pub fn module(&self) -> Option<&CanonicalModulePath> {
        self.module.as_ref()
    }

    pub const fn stage(&self) -> ProjectCompileStage {
        self.stage
    }

    /// The snapshot identified by the primary span, or the reporting module
    /// for a diagnostic without a primary span.
    pub fn source(&self) -> Option<&ProjectDiagnosticSource> {
        match self.diagnostic.span() {
            Some(span) => self.source_for(span.source()),
            None => self.sources.first(),
        }
    }

    /// Only documents used by the primary span, related labels and edits
    /// are retained on linked diagnostics. Paths alone never select a revision.
    pub fn source_for(&self, id: &SourceDocumentIdentity) -> Option<&ProjectDiagnosticSource> {
        self.sources
            .iter()
            .find(|source| source.document().identity() == id)
    }

    pub fn sources(&self) -> &[ProjectDiagnosticSource] {
        &self.sources
    }

    /// Original revision-bound grammar diagnostic, when syntax recovery produced it.
    pub const fn syntax_diagnostic(&self) -> Option<&SyntaxDiagnostic> {
        self.syntax_diagnostic.as_ref()
    }

    pub const fn diagnostic(&self) -> &Diagnostic {
        &self.diagnostic
    }
}

impl ProjectDiagnosticSource {
    pub fn new(document: SourceDocument) -> Self {
        Self { document }
    }

    pub const fn name(&self) -> &SourceName {
        self.document.display_name()
    }

    pub const fn document(&self) -> &SourceDocument {
        &self.document
    }

    pub fn text(&self) -> Option<&str> {
        Some(self.document.text())
    }
}

impl ProjectCompileUnitFingerprint {
    pub const fn as_bytes(self) -> [u8; 32] {
        self.0
    }

    pub fn to_hex(self) -> String {
        self.0
            .iter()
            .fold(String::with_capacity(64), |mut hex, byte| {
                write!(&mut hex, "{byte:02x}").expect("writing to String cannot fail");
                hex
            })
    }
}

impl ProjectCompileUnitSummary {
    pub const fn id(&self) -> CompileUnitId {
        self.id
    }

    pub fn modules(&self) -> &[CanonicalModulePath] {
        &self.modules
    }

    pub const fn fingerprint(&self) -> ProjectCompileUnitFingerprint {
        self.fingerprint
    }

    pub const fn cache_status(&self) -> ProjectCompileCacheStatus {
        self.cache_status
    }
}

impl CompiledProjectModule {
    pub const fn module(&self) -> &CanonicalModulePath {
        &self.module
    }

    pub const fn compile_unit(&self) -> CompileUnitId {
        self.compile_unit
    }

    /// Exact source identity retained by this source-backed compiled module.
    ///
    /// # Panics
    ///
    /// Panics only if the compiler violates its construction invariant and
    /// stores a synthetic HIR module in a compiled project source slot.
    pub fn source(&self) -> &SourceDocumentIdentity {
        self.hir.provenance().source_identity()
    }

    /// Non-blocking syntax lints produced from this accepted module source.
    pub fn syntax_lints(&self) -> &[SyntaxLint] {
        &self.syntax_lints
    }

    pub fn syntax_warnings(&self) -> usize {
        parse::count_warning_lints(&self.syntax_lints)
    }

    pub const fn syntax_stats(&self) -> &SyntaxParseStats {
        &self.syntax_stats
    }

    pub const fn parsed(&self) -> &ParsedSource {
        &self.parsed
    }

    pub const fn hir(&self) -> &Arc<HirModule> {
        &self.hir
    }
}

impl ProjectCompilationSession {
    /// Creates the sole final-HIR database for one compiler session.
    pub fn try_new() -> Result<Self, HirDatabaseCreateError> {
        Ok(Self {
            hir: HirDatabase::try_new()?,
            accepted_hir_project: None,
            constants: arcweft_runtime_plan::flow::ConstValues::default(),
        })
    }

    pub const fn hir_database_id(&self) -> HirDatabaseId {
        self.hir.database_id()
    }
}

impl HirProjectCacheKey {
    fn new(root_package: CallablePackageId, modules: &[HirProjectModule]) -> Self {
        let mut modules = modules
            .iter()
            .map(|module| {
                (
                    module.key(),
                    module.source().clone(),
                    module.module().snapshot_id(),
                )
            })
            .collect::<Vec<_>>();
        modules.sort();
        Self {
            root_package,
            modules: modules.into_boxed_slice(),
        }
    }
}

impl CompiledProject {
    /// Evidence for every evaluated const in this generation.
    pub fn const_queries(
        &self,
    ) -> impl ExactSizeIterator<Item = &arcweft_runtime_plan::flow::ConstQuery> {
        self.constants.queries()
    }

    /// Exact semantic ancestor of this verified and lowered project.
    pub const fn analysis_lease(&self) -> &Arc<ProjectAnalysisLease> {
        &self.analysis
    }

    /// Returns verifier evidence bound to the same accepted HIR and semantic generation.
    pub const fn verification(&self) -> &Arc<VerificationReport> {
        &self.verification
    }

    pub const fn style(&self) -> &style::CompiledViewStyleArtifact {
        &self.style
    }

    pub fn fx_definitions(&self) -> &[FxDefinition] {
        self.fx_definitions.definitions()
    }

    pub const fn view_product(&self) -> &CompiledViewProduct {
        &self.view_product
    }

    /// Dialogue presentation admitted against this project's exact View/Style
    /// product. Direct source compilation receives a typed project-default
    /// owner rather than an unchecked runtime fallback.
    pub const fn dialogue_profile(&self) -> &CheckedDialogueProfile {
        &self.dialogue_profile
    }

    /// Project-wide locale accepted with this exact compilation transaction.
    pub const fn locale(&self) -> &ProjectLocaleSpec {
        &self.locale
    }

    pub const fn runtime_plan(&self) -> &RuntimePlanLowerReport {
        &self.runtime_plan
    }

    #[cfg(test)]
    pub(crate) const fn runtime_facts(
        &self,
    ) -> &arcweft_runtime_plan::semantic_facts::RuntimePlanSemanticFacts {
        &self.runtime_facts
    }

    /// Binds this exact compiled project's assertion sites to the canonical
    /// runtime-plan artifact key selected by the cache/build owner.
    ///
    /// The returned capability is session-only: it joins persisted assertion
    /// failures to this project's HIR identities without placing those
    /// identities in the artifact or deriving a second digest.
    pub fn execution_diagnostic_context(
        &self,
        artifact_key: arcweft_project::artifact::RuntimePlanArtifactKey,
    ) -> Result<
        crate::runtime_diagnostics::ExecutionDiagnosticContext,
        crate::runtime_diagnostics::ExecutionDiagnosticContextError,
    > {
        crate::runtime_diagnostics::ExecutionDiagnosticContext::try_from_runtime_plan_artifact(
            artifact_key,
            &self.runtime_plan,
        )
    }
}

impl ProjectToolingLease {
    fn new(
        modules: Vec<CompiledProjectModule>,
        units: Vec<ProjectCompileUnitSummary>,
        hir_project: Arc<HirProject>,
        symbols: Arc<ProjectSymbolTable>,
        diagnostics: Vec<ProjectCompileDiagnostic>,
    ) -> Self {
        Self {
            modules: modules.into(),
            units: units.into(),
            hir_project,
            symbols,
            diagnostics: diagnostics.into(),
        }
    }

    pub fn modules(&self) -> &[CompiledProjectModule] {
        &self.modules
    }

    pub fn compile_units(&self) -> &[ProjectCompileUnitSummary] {
        &self.units
    }

    pub const fn hir_project(&self) -> &Arc<HirProject> {
        &self.hir_project
    }

    pub fn project_symbols(&self) -> &ProjectSymbolTable {
        &self.symbols
    }

    pub fn diagnostics(&self) -> &[ProjectCompileDiagnostic] {
        &self.diagnostics
    }
}

/// Compiles a project without retaining reusable unit artifacts.
pub fn compile_project(
    session: &mut ProjectCompilationSession,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    context: &ProjectCompilationContext,
) -> Result<CompiledProject, ProjectCompileError> {
    compile_project_with_cache(
        session,
        project,
        parsed_sources,
        context,
        &mut NoProjectCompileCache,
    )
}

/// Compiles all project modules in deterministic compile-unit order.
///
/// Revision-bound parsed-source admission, linting, and HIR lowering are split
/// and cacheable per SCC unit. This boundary never reparses project text.
/// Project-wide semantic and runtime consumers read the same exact
/// `Arc<HirProject>`; no linked clone or source reconstruction is admitted.
///
/// # Panics
///
/// Panics only if the module graph inside `ProjectSources` references a module
/// that is absent from the same validated `ProjectSources` inventory.
pub fn compile_project_with_cache<C>(
    session: &mut ProjectCompilationSession,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    context: &ProjectCompilationContext,
    cache: &mut C,
) -> Result<CompiledProject, ProjectCompileError>
where
    C: ProjectCompileCache,
{
    compile_project_with_optional_profile(session, project, parsed_sources, context, cache, None)
}

/// Observes the same project compilation and products using a host stopwatch.
pub fn compile_project_profiled(
    session: &mut ProjectCompilationSession,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    context: &ProjectCompilationContext,
    profile: &mut arcweft_profile::Recorder<'_>,
) -> Result<CompiledProject, ProjectCompileError> {
    compile_project_with_optional_profile(
        session,
        project,
        parsed_sources,
        context,
        &mut NoProjectCompileCache,
        Some(profile),
    )
}

fn compile_project_with_optional_profile<C: ProjectCompileCache>(
    session: &mut ProjectCompilationSession,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    context: &ProjectCompilationContext,
    cache: &mut C,
    profile: Option<&mut arcweft_profile::Recorder<'_>>,
) -> Result<CompiledProject, ProjectCompileError> {
    let previous = session.constants.clone();
    let product = assemble_project_with_cache(
        session,
        project,
        parsed_sources,
        context,
        cache,
        profile,
        |analysis, executable, profile| {
            compile_analyzed_project(analysis, executable, project, context, &previous, profile)
        },
    )?;
    session.constants = product.constants.clone();
    Ok(product)
}

/// Admits the project through final semantic analysis for verification and tooling.
/// The lease contains the exact HIR and checked facts used by full compilation.
pub fn analyze_project(
    session: &mut ProjectCompilationSession,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    context: &ProjectCompilationContext,
) -> Result<Arc<ProjectAnalysisLease>, ProjectCompileError> {
    assemble_project_with_cache(
        session,
        project,
        parsed_sources,
        context,
        &mut NoProjectCompileCache,
        None,
        |analysis, _, _| {
            validate_entry_selection(analysis.checked_entries(), context.entry_selection())?;
            Ok(Arc::clone(analysis))
        },
    )
}

#[allow(
    clippy::too_many_lines,
    reason = "the runtime artifact transaction assembles and seals the products of one checked project"
)]
fn compile_analyzed_project(
    analysis: &Arc<ProjectAnalysisLease>,
    executable: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    project: &ProjectSources,
    context: &ProjectCompilationContext,
    previous: &arcweft_runtime_plan::flow::ConstValues,
    mut profile: Option<&mut arcweft_profile::Recorder<'_>>,
) -> Result<CompiledProject, ProjectCompileError> {
    use arcweft_profile::{Phase, Recorder, measure};
    let hir_project = analysis.hir_project();
    let registered_world = analysis.registered_world();
    let final_analysis = analysis.final_analysis();
    let checked_entries = final_analysis.checked_entries();
    let verification = measure(profile.as_deref_mut(), Phase::Verification, || {
        verify_project_for_runtime(executable, registered_world, final_analysis.as_ref())
    })
    .map_err(|error| {
        let diagnostic = match &error {
            arcweft_verify::RuntimeVerificationError::Input(_) => {
                Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                    .with_code("verify.project.input")
            }
            arcweft_verify::RuntimeVerificationError::PromotionExecutionUnavailable { request } => {
                request.annotate_diagnostic(
                    Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                        .with_code("verify.promotion.execution_unavailable")
                        .with_label(arcweft_source::DiagnosticLabel::primary(
                            request.source().clone(),
                            None,
                        )),
                )
            }
        };
        linked_error_with_compilation_sources(
            ProjectCompileStage::RuntimePlanLower,
            context,
            [diagnostic],
        )
    })?;
    let verification_errors = verification
        .report()
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == VerificationSeverity::Error)
        .map(|diagnostic| project_verification_diagnostic(diagnostic, context))
        .collect::<Vec<_>>();
    if !verification_errors.is_empty() {
        return Err(linked_error_with_compilation_sources(
            ProjectCompileStage::RuntimePlanLower,
            context,
            verification_errors,
        ));
    }
    validate_entry_selection(checked_entries, context.entry_selection())?;
    let plan_start = profile.as_deref().map(Recorder::now_millis);
    let runtime_reachability = lower::project_runtime_reachability(
        executable,
        registered_world.symbols(),
        final_analysis.as_ref(),
        checked_entries,
        context.entry_selection().map_or(
            lower::RuntimeEmissionMode::CheckAll,
            lower::RuntimeEmissionMode::SelectedEntry,
        ),
    )
    .and_then(|reachability| {
        lower::validate_reachable_runtime_callables(
            registered_world.symbols(),
            final_analysis.as_ref(),
            &reachability,
        )?;
        Ok(reachability)
    })
    .map_err(runtime_reachability_error)?;
    if let Some((profile, start)) = profile.as_deref_mut().zip(plan_start) {
        profile.record_since(Phase::RuntimePlan, start);
    }
    let view_start = profile.as_deref().map(Recorder::now_millis);
    let style = style::lower_project_view_styles(hir_project, final_analysis.as_ref()).map_err(
        |error| {
            linked_error(
                ProjectCompileStage::StyleLower,
                [
                    Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                        .with_code("style.lower"),
                ],
            )
        },
    )?;
    let fx_catalog = CompiledFxCatalog::lower(final_analysis.as_ref()).map_err(|error| {
        linked_error(
            ProjectCompileStage::FxLower,
            [Diagnostic::new(DiagnosticSeverity::Error, error.to_string()).with_code("fx.lower")],
        )
    })?;
    let view_product = view::ViewProjectLowerer::for_project(
        hir_project,
        final_analysis.as_ref(),
        registered_world.symbols(),
        registered_world,
        &style,
        &fx_catalog,
        project,
        context.resource_types(),
    )
    .and_then(view::ViewProjectLowerer::lower)
    .map_err(|error| {
        linked_error_with_registration_sources(
            ProjectCompileStage::ViewLower,
            context.facts(),
            [error.diagnostic()],
        )
    })?;
    if let Some((profile, start)) = profile.as_deref_mut().zip(view_start) {
        profile.record_since(Phase::ViewLowering, start);
    }
    let plan_start = profile.as_deref().map(Recorder::now_millis);
    let pure_programs = view_product.runtime_programs().iter()
        .map(|program| {
            let fact = lower::programs::project_view(
                program,registered_world.symbols(),registered_world,final_analysis,
            )?;
            if fact.result().identity().as_bytes() != program.result().as_bytes() {
                return Err(lower::RuntimeSemanticProjectionError::Facts(Box::new(
                    arcweft_runtime_plan::semantic_facts::RuntimeSemanticFactsError::InvalidPureProgram {
                        program: program.id(),
                    },
                )));
            }
            Ok(fact)
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| runtime_projection_error(executable,context,error))?;
    let program_reachability = lower::project_program_reachability(
        executable,
        registered_world.symbols(),
        final_analysis.as_ref(),
        pure_programs.iter().map(|program| program.admission()),
    )
    .and_then(|reachability| {
        lower::validate_reachable_runtime_callables(
            registered_world.symbols(),
            final_analysis.as_ref(),
            &reachability,
        )?;
        Ok(reachability)
    })
    .map_err(runtime_reachability_error)?;
    let dialogue_profile_input = if let Some(input) = context.accepted_launch_profile() {
        dialogue_profile::DialogueProfileAdmissionInput::Launch(input)
    } else {
        let topology_sources = SourceSetRevision::try_for_identities(
            std::iter::once(project.manifest_document().identity()).chain(
                project
                    .modules()
                    .map(|source| source.document().identity()),
            ),
        )
        .map_err(|error| {
            linked_error(
                ProjectCompileStage::DialogueProfileAdmission,
                [Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                    .with_code("profile.dialogue.project-source-revision")
                    .with_label(DiagnosticLabel::primary(
                        project.manifest_document().start_span(),
                        Some(
                            "the project-default dialogue profile could not bind this source inventory"
                                .to_owned(),
                        ),
                    ))],
            )
        })?;
        dialogue_profile::DialogueProfileAdmissionInput::ProjectDefault {
            manifest: project.manifest_document(),
            topology_sources,
        }
    };
    let dialogue_profile = CheckedDialogueProfile::try_admit(
        dialogue_profile_input,
        &view_product,
        context.resource_types(),
    )
    .map_err(|error| {
        linked_error_with_compilation_sources(
            ProjectCompileStage::DialogueProfileAdmission,
            context,
            [error.diagnostic()],
        )
    })?;
    let runtime_facts = lower::RuntimeProjection {
        project: executable,
        symbols: registered_world.symbols(),
        world: registered_world,
        analysis: final_analysis,
        verification: &verification,
        dialogue_profile: Some(&dialogue_profile),
        fx_catalog: &fx_catalog,
        instantiation_control: context.instantiation_control(),
    }
    .project_products(
        &runtime_reachability,
        Some(&program_reachability),
        &pure_programs,
        Some(previous),
    )
    .map_err(|error| runtime_projection_error(executable, context, error))?;
    let entry_runtime_input = runtime_entry_lowering_input(
        executable,
        registered_world,
        registered_world.symbols(),
        final_analysis,
        &runtime_reachability,
        &runtime_facts,
        context.command_policy(),
    )
    .map_err(|error| linked_error(ProjectCompileStage::RuntimePlanLower, [error.diagnostic()]))?;
    let prepared = arcweft_runtime_plan::flow::prepare_runtime_plan_with_stats(
        executable,
        &runtime_facts,
        &entry_runtime_input,
    )
    .map_err(|errors| {
        linked_error(
            ProjectCompileStage::RuntimePlanLower,
            errors.into_iter().map(|error| error.diagnostic()),
        )
    })?;
    view_product
        .bind_runtime_task_plans(
            prepared.view_task_plans(),
            final_analysis,
            executable,
            arcweft_bundle::resource_codec::ViewProductValidationLimits::default(),
        )
        .map_err(|error| linked_error(ProjectCompileStage::ViewLower, [error.diagnostic()]))?;
    let authority = view_product
        .product()
        .program()
        .map(|program| program as &dyn arcweft_core::task::ViewTaskPlanAuthority);
    let runtime_plan = prepared
        .finish(
            arcweft_core::plan::RuntimeTaskPlanSealLimits::default(),
            authority,
        )
        .map_err(|errors| {
            linked_error(
                ProjectCompileStage::RuntimePlanLower,
                errors.into_iter().map(|error| error.diagnostic()),
            )
        })?;
    runtime_plan.plan.verify().map_err(|error| {
        linked_error(
            ProjectCompileStage::RuntimePlanLower,
            [
                Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                    .with_code("compiler.runtime_plan_verify"),
            ],
        )
    })?;

    view_product
        .seal_runtime_task_plans(
            arcweft_bundle::resource_codec::ViewProductValidationLimits::default(),
        )
        .map_err(|error| linked_error(ProjectCompileStage::ViewLower, [error.diagnostic()]))?;

    if let Some((profile, start)) = profile.zip(plan_start) {
        profile.record_since(Phase::RuntimePlan, start);
    }
    Ok(CompiledProject {
        constants: runtime_facts.const_values().clone(),
        analysis: Arc::clone(analysis),
        verification: Arc::new(verification.into_report()),
        style,
        fx_definitions: fx_catalog.into_definitions(),
        view_product,
        dialogue_profile,
        locale: context.project_locale().clone(),
        runtime_plan,
        #[cfg(test)]
        runtime_facts,
    })
}

#[allow(
    clippy::too_many_lines,
    reason = "semantic analysis owns the pending cache transaction through the selected assembly boundary"
)]
fn assemble_project_with_cache<C, T>(
    session: &mut ProjectCompilationSession,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    context: &ProjectCompilationContext,
    cache: &mut C,
    mut profile: Option<&mut arcweft_profile::Recorder<'_>>,
    assemble: impl FnOnce(
        &Arc<ProjectAnalysisLease>,
        arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
        Option<&mut arcweft_profile::Recorder<'_>>,
    ) -> Result<T, ProjectCompileError>,
) -> Result<T, ProjectCompileError>
where
    C: ProjectCompileCache,
{
    use arcweft_profile::{Phase, measure};
    project_source_documents(project, context.facts())?;
    let hir_lowering_control = HirLoweringControl::new();
    let (modules, summaries, mut pending_stores, registration_prelude, mut recovery_diagnostics) =
        measure(profile.as_deref_mut(), Phase::ParseAndLower, || {
            compile_project_units(
                &mut session.hir,
                project,
                parsed_sources,
                context,
                cache,
                hir_lowering_control,
            )
        })?;

    let mut attempted_project_cache_key = None;
    let result = (|| {
        let package =
            CallablePackageId::try_new(project.package().id.as_str()).map_err(|error| {
                linked_error(
                    ProjectCompileStage::HirProject,
                    [
                        Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                            .with_code("hir.project.package"),
                    ],
                )
            })?;
        let mut project_modules = Vec::with_capacity(modules.len());
        for module in &modules {
            let bound = HirProjectModule::try_new(
                &session.hir,
                &package,
                module.module(),
                module.source(),
                Arc::clone(module.hir()),
            )
            .map_err(|error| {
                linked_error(
                    ProjectCompileStage::HirProject,
                    [
                        Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                            .with_code("hir.project.module"),
                    ],
                )
            })?;
            project_modules.push(bound);
        }
        let project_cache_key = HirProjectCacheKey::new(package.clone(), &project_modules);
        attempted_project_cache_key = Some(project_cache_key.clone());
        let hir_project = if let Some((cached_key, cached_project)) =
            session.accepted_hir_project.as_ref()
            && cached_key == &project_cache_key
        {
            Arc::clone(cached_project)
        } else {
            let mut project_builder = HirProjectBuilder::new(&session.hir, package);
            for module in project_modules {
                project_builder.insert_module(module).map_err(|error| {
                    linked_error(
                        ProjectCompileStage::HirProject,
                        [
                            Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                                .with_code("hir.project"),
                        ],
                    )
                })?;
            }
            Arc::new(project_builder.finish().map_err(|error| {
                linked_error(
                    ProjectCompileStage::HirProject,
                    [
                        Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                            .with_code("hir.project"),
                    ],
                )
            })?)
        };
        let mut semantic_tail_diagnostics = Vec::new();
        for module in &modules {
            let projected = project_callable_tail_recovery_diagnostics(
                module.hir(),
                registration_prelude.symbols(),
                module.parsed().document(),
            )
            .map_err(|error| {
                linked_error(
                    ProjectCompileStage::TypeCheck,
                    [
                        Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                            .with_code("sema.recovery_projection"),
                    ],
                )
            })?;
            let source = ProjectDiagnosticSource::new(module.parsed().document().clone());
            semantic_tail_diagnostics.extend(projected.into_iter().map(|projected| {
                ProjectCompileDiagnostic {
                    module: Some(module.module().clone()),
                    stage: ProjectCompileStage::TypeCheck,
                    sources: vec![source.clone()],
                    syntax_diagnostic: None,
                    diagnostic: projected.into_diagnostic(),
                }
            }));
        }
        let has_semantic_tail_diagnostics = !semantic_tail_diagnostics.is_empty();
        recovery_diagnostics.extend(semantic_tail_diagnostics);
        let tooling = Arc::new(ProjectToolingLease::new(
            modules,
            summaries,
            Arc::clone(&hir_project),
            Arc::clone(registration_prelude.symbol_lease()),
            recovery_diagnostics,
        ));

        let (analysis, executable) =
            measure(profile.as_deref_mut(), Phase::SemanticAnalysis, || {
                if tooling
                    .diagnostics()
                    .iter()
                    .any(|issue| issue.stage() == ProjectCompileStage::Lint)
                {
                    return Err(linked_error(
                        ProjectCompileStage::Lint,
                        std::iter::empty::<Diagnostic>(),
                    ));
                }
                if has_semantic_tail_diagnostics {
                    return Err(linked_error(
                        ProjectCompileStage::TypeCheck,
                        std::iter::empty::<Diagnostic>(),
                    ));
                }
                let registered_world = registration::finish_proof_return_registration(
                    hir_project.as_ref(),
                    registration_prelude,
                    context,
                )?;
                let executable = hir_project.analysis_view().map_err(|error| {
                    let arcweft_lang_hir::project::HirProjectAnalysisError::RecoveredModule {
                        module,
                        ..
                    } = error;
                    linked_error(
                        ProjectCompileStage::Readiness,
                        [Diagnostic::new(
                            DiagnosticSeverity::Error,
                            format!(
                                "fix the syntax errors in module `{module}` before compiling it"
                            ),
                        )
                        .with_code("hir.project.analysis")],
                    )
                })?;
                // A complete HIR can still carry a blocking declaration lint.
                // Preserve the tooling lease and its original diagnostics, but
                // never publish an executable or cache entry in that case.
                if let Some(blocking) = tooling
                    .diagnostics()
                    .iter()
                    .find(|issue| issue.diagnostic().severity() == DiagnosticSeverity::Error)
                {
                    return Err(linked_error(
                        blocking.stage(),
                        std::iter::empty::<Diagnostic>(),
                    ));
                }
                let semantic_cancellation = AtomicBool::new(false);
                let final_analysis = Arc::new(
                    analyze_final_project(
                        executable,
                        registered_world.symbols(),
                        FinalSemanticCatalogs::production(&registered_world),
                        FinalSemanticAnalysisControl::new(&semantic_cancellation)
                            .with_assertion_build_profile(context.assertion_build_profile()),
                    )
                    .map_err(|error| match error {
                        FinalSemanticProjectError::Semantic(error) => linked_error(
                            ProjectCompileStage::TypeCheck,
                            error.diagnostics_for(executable),
                        )
                        .with_cause(ProjectCompileCause::Semantic(error)),
                        FinalSemanticProjectError::Entry(diagnostics) => {
                            linked_error_with_registration_sources(
                                ProjectCompileStage::EntryBinding,
                                context.facts(),
                                diagnostics.iter().map(entry_binding_diagnostic),
                            )
                        }
                    })?,
                );
                let semantic_index = Arc::new(
                    ProjectSemanticIndex::try_from_final_project(
                        project_program_hash(
                            project.package().id.as_str(),
                            tooling.compile_units(),
                        ),
                        executable,
                        registered_world.symbols(),
                        final_analysis.as_ref(),
                    )
                    .map_err(|error| {
                        linked_error(
                            ProjectCompileStage::TypeCheck,
                            [
                                Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                                    .with_code("sema.project_index"),
                            ],
                        )
                    })?,
                );
                Ok((
                    Arc::new(ProjectAnalysisLease::new(
                        Arc::clone(&tooling),
                        Arc::new(context.clone()),
                        registered_world,
                        context.assertion_build_profile(),
                        final_analysis,
                        semantic_index,
                    )),
                    executable,
                ))
            })
            .map_err(|error: ProjectCompileError| {
                error.with_compilation_lease(ProjectCompilationLease::Hir(Arc::clone(&tooling)))
            })?;
        let assembled = (|| {
            let final_analysis = analysis.final_analysis();
            let callable_errors = final_analysis
                .call_diagnostics()
                .filter(|diagnostic| {
                    diagnostic.severity()
                        == arcweft_lang_sema::callable::CallableDiagnosticSeverity::Error
                })
                .map(arcweft_lang_sema::callable::CallableDiagnostic::to_source_diagnostic)
                .collect::<Vec<_>>();
            if !callable_errors.is_empty() {
                return Err(linked_error_with_compilation_sources(
                    ProjectCompileStage::TypeCheck,
                    context,
                    callable_errors,
                ));
            }
            assemble(&analysis, executable, profile)
        })()
        .map_err(|error: ProjectCompileError| {
            error.with_compilation_lease(ProjectCompilationLease::Analyzed(Arc::clone(&analysis)))
        })?;
        Ok((analysis, assembled))
    })();
    match result {
        Ok((analysis, assembled)) => {
            session.accepted_hir_project = Some((
                attempted_project_cache_key
                    .expect("successful assembly constructed one exact HIR project cache key"),
                Arc::clone(analysis.hir_project()),
            ));
            pending_stores
                .flush(cache)
                .expect("pending compiler stores are finalized exactly once after assembly");
            Ok(assembled)
        }
        Err(error) => {
            pending_stores.discard();
            Err(error)
        }
    }
}

fn project_program_hash(package: &str, units: &[ProjectCompileUnitSummary]) -> ProgramHash {
    let mut bytes = Vec::with_capacity(package.len() + units.len() * 32);
    bytes.extend_from_slice(package.as_bytes());
    for unit in units {
        bytes.extend_from_slice(&unit.fingerprint().as_bytes());
    }
    ProgramHash::new(blake3::hash(&bytes).to_hex().to_string())
}

type CompiledProjectUnits = (
    Vec<CompiledProjectModule>,
    Vec<ProjectCompileUnitSummary>,
    PendingProjectCompileStores,
    arcweft_lang_sema::registration::ProofReturnRegistrationPrelude,
    Vec<ProjectCompileDiagnostic>,
);

#[expect(
    clippy::too_many_lines,
    reason = "compile-unit admission is one atomic cache and diagnostic transaction"
)]
fn compile_project_units<C>(
    hir_database: &mut HirDatabase,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    context: &ProjectCompilationContext,
    cache: &mut C,
    hir_lowering_control: HirLoweringControl,
) -> Result<CompiledProjectUnits, ProjectCompileError>
where
    C: ProjectCompileCache,
{
    let fingerprints = build_unit_fingerprints(project);
    let package = CallablePackageId::try_new(project.package().id.as_str()).map_err(|error| {
        linked_error(
            ProjectCompileStage::HirProject,
            [
                Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                    .with_code("hir.project.package"),
            ],
        )
    })?;
    let incremental = project.build().incremental;
    let mut unit_statuses = BTreeMap::new();
    let mut cached_modules = BTreeMap::new();
    for &unit_id in project.graph().compile_order() {
        let fingerprint = fingerprints[&unit_id];
        let cached = incremental
            .then(|| cache.load(fingerprint))
            .flatten()
            .filter(|modules| {
                cached_unit_matches(hir_database, project, parsed_sources, unit_id, modules)
            });
        let status = if let Some(modules) = cached {
            for module in modules {
                cached_modules.insert(module.module().clone(), module);
            }
            ProjectCompileCacheStatus::Hit
        } else if incremental {
            ProjectCompileCacheStatus::Miss
        } else {
            ProjectCompileCacheStatus::Disabled
        };
        unit_statuses.insert(unit_id, status);
    }

    let mut requests = Vec::with_capacity(project.modules().len());
    let mut pending = BTreeMap::new();
    let mut recovery_diagnostics = Vec::new();
    for &unit_id in project.graph().compile_order() {
        let unit = project.graph().compile_unit(unit_id);
        for module in unit.modules() {
            let source = project
                .module(module)
                .expect("module graph only references loaded project sources");
            let parsed = parsed_sources.get(module).ok_or_else(|| {
                linked_error(
                    ProjectCompileStage::Parse,
                    [Diagnostic::new(
                        DiagnosticSeverity::Error,
                        format!("project has no accepted parsed source for `{module}`"),
                    )
                    .with_code("syntax.project.missing_snapshot")],
                )
            })?;
            let document = parsed.document();
            if document.identity() != source.document().identity()
                || document.text() != source.source()
            {
                return Err(module_error(
                    source,
                    document,
                    ProjectCompileStage::Parse,
                    [Diagnostic::new(
                        DiagnosticSeverity::Error,
                        "parsed source does not match the accepted project source",
                    )
                    .with_code("syntax.project.source_mismatch")],
                ));
            }
            recovery_diagnostics.extend(module_parse_diagnostics(
                source,
                document,
                parsed.diagnostics(),
            ));
            let syntax_stats = parsed.syntax_stats();
            let lints = lint_id_policy(parsed).map_err(|error| {
                module_error(
                    source,
                    document,
                    ProjectCompileStage::Lint,
                    [
                        Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                            .with_code("syntax.lint.projection"),
                    ],
                )
            })?;
            if parse::has_error_lints(&lints) {
                recovery_diagnostics.extend(
                    module_error(
                        source,
                        document,
                        ProjectCompileStage::Lint,
                        lints
                            .iter()
                            .filter(|lint| lint.severity() == DiagnosticSeverity::Error)
                            .map(SyntaxLint::diagnostic)
                            .cloned(),
                    )
                    .diagnostics,
                );
            }
            let key = HirModuleKey::new(
                package.clone(),
                source.module().clone(),
                document.identity().clone(),
            );
            let request = LoweringRequest::try_new(key, parsed).map_err(|error| {
                module_error(
                    source,
                    document,
                    ProjectCompileStage::HirLower,
                    [
                        Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                            .with_code("hir.lower.request"),
                    ],
                )
            })?;
            pending.insert(
                module.clone(),
                (unit_id, lints, syntax_stats, parsed.clone()),
            );
            if !cached_modules.contains_key(module) {
                requests.push(request);
            }
        }
    }
    let transaction = hir_database
        .stage_proof_return_project_with_retained(
            requests,
            cached_modules
                .values()
                .map(|module| Arc::clone(module.hir())),
            context.facts().world().clone(),
            *context.facts().symbol_revision(),
            context
                .facts()
                .documents()
                .map(|document| document.identity()),
            hir_lowering_control,
        )
        .map_err(|error| hir_project_lower_error(&error, "hir.lower.project_transaction"))?;
    let headers = transaction.headers().cloned().collect::<Vec<_>>();
    let generation = Arc::clone(transaction.generation());
    let header_view = transaction.header_view();
    let registration_prelude = registration::prepare_proof_return_registration(
        Arc::clone(&generation),
        header_view,
        context,
    )?;
    let classification = classify_proof_return_project(
        generation,
        &headers,
        header_view,
        registration_prelude.symbols(),
        registration_prelude.nominal_world(),
    )
    .map_err(|error| {
        linked_error(
            ProjectCompileStage::TypeCheck,
            [
                Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
                    .with_code("sema.proof_return"),
            ],
        )
    })?;
    let outputs = transaction
        .publish_modules_with_semantic_facts(hir_database, classification.into_facts())
        .map_err(|error| hir_project_lower_error(&error, "hir.lower.project_publish"))?;
    let mut modules = Vec::with_capacity(outputs.len());
    for hir in outputs {
        let module = hir.key().path().clone();
        let (compile_unit, syntax_lints, syntax_stats, parsed) = pending
            .remove(&module)
            .expect("published project transaction returns every accepted module exactly once");
        modules.push(CompiledProjectModule {
            module,
            compile_unit,
            syntax_lints,
            syntax_stats,
            parsed,
            hir,
        });
    }
    debug_assert!(pending.is_empty());
    modules.sort_by(|left, right| left.module().cmp(right.module()));

    let mut summaries = Vec::with_capacity(project.graph().compile_units().len());
    let mut pending_stores = PendingProjectCompileStores::new();
    for &unit_id in project.graph().compile_order() {
        let unit = project.graph().compile_unit(unit_id);
        let fingerprint = fingerprints[&unit_id];
        let compiled = modules
            .iter()
            .filter(|module| module.compile_unit() == unit_id)
            .cloned()
            .collect::<Vec<_>>();
        let cache_status = unit_statuses[&unit_id];
        if cache_status == ProjectCompileCacheStatus::Miss {
            pending_stores
                .push(fingerprint, compiled)
                .expect("pending stores remain collecting during project transaction");
        }
        summaries.push(ProjectCompileUnitSummary {
            id: unit_id,
            modules: unit.modules().to_vec(),
            fingerprint,
            cache_status,
        });
    }
    Ok((
        modules,
        summaries,
        pending_stores,
        registration_prelude,
        recovery_diagnostics,
    ))
}

fn project_source_documents(
    project: &ProjectSources,
    facts: &ProjectRegistrationFacts,
) -> Result<BTreeMap<CanonicalModulePath, Arc<SourceDocument>>, ProjectCompileError> {
    project
        .modules()
        .map(|source| {
            let candidate = source.document();
            let document = facts
                .documents()
                .find(|document| document.identity().id() == candidate.identity().id())
                .filter(|document| {
                    document.identity() == candidate.identity()
                        && document.text() == candidate.text()
                })
                .cloned()
                .ok_or_else(|| {
                    linked_error(
                        ProjectCompileStage::HirProject,
                        [Diagnostic::new(
                            DiagnosticSeverity::Error,
                            format!(
                                "registration facts do not contain the accepted source document for `{}`",
                                source.path().display()
                            ),
                        )
                        .with_code("source.project_document")],
                    )
                })?;
            Ok((source.module().clone(), document))
        })
        .collect()
}

fn build_unit_fingerprints(
    project: &ProjectSources,
) -> BTreeMap<CompileUnitId, ProjectCompileUnitFingerprint> {
    let mut fingerprints: BTreeMap<CompileUnitId, ProjectCompileUnitFingerprint> = BTreeMap::new();
    for &unit_id in project.graph().compile_order() {
        let unit = project.graph().compile_unit(unit_id);
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"arcweft-project-compile-unit-v1\0");
        hasher.update(project.package().id.as_str().as_bytes());
        for module in unit.modules() {
            hasher.update(module.to_string().as_bytes());
            hasher.update(project.module(module).unwrap().source_revision().as_bytes());
        }
        for dependency in unit.dependencies() {
            let fingerprint = fingerprints
                .get(dependency)
                .expect("compile order places body dependency fingerprints first");
            hasher.update(&fingerprint.0);
        }
        fingerprints.insert(
            unit_id,
            ProjectCompileUnitFingerprint(*hasher.finalize().as_bytes()),
        );
    }
    fingerprints
}

fn cached_unit_matches(
    hir_database: &HirDatabase,
    project: &ProjectSources,
    parsed_sources: &BTreeMap<CanonicalModulePath, ParsedSource>,
    unit_id: CompileUnitId,
    cached: &[CompiledProjectModule],
) -> bool {
    let unit = project.graph().compile_unit(unit_id);
    if cached.len() != unit.modules().len() {
        return false;
    }

    let mut observed = BTreeMap::new();
    for module in cached {
        if observed.insert(module.module(), module).is_some() {
            return false;
        }
    }
    unit.modules().iter().all(|expected| {
        let Some(module) = observed.get(expected).copied() else {
            return false;
        };
        let Some(parsed) = parsed_sources.get(expected) else {
            return false;
        };
        let Some(source) = project.module(expected) else {
            return false;
        };
        let Some(current) = hir_database.current(module.hir().key()) else {
            return false;
        };
        module.compile_unit() == unit_id
            && module.parsed().is_same_snapshot(parsed)
            && parsed.document().identity() == source.document().identity()
            && module.hir().key().path() == expected
            && module.hir().key().source() == parsed.document().identity()
            && module.hir().provenance().syntax_snapshot() == parsed.snapshot_id()
            && module.hir().provenance().source_identity() == parsed.document().identity()
            && module.hir().is_analysis_ready()
            && Arc::ptr_eq(&current, module.hir())
    })
}

fn module_error(
    module_source: &ProjectSourceFile,
    document: &SourceDocument,
    stage: ProjectCompileStage,
    diagnostics: impl IntoIterator<Item = Diagnostic>,
) -> ProjectCompileError {
    let module = module_source.module().clone();
    let source = ProjectDiagnosticSource::new(document.clone());
    ProjectCompileError {
        stage,
        diagnostics: diagnostics
            .into_iter()
            .map(|diagnostic| ProjectCompileDiagnostic {
                module: Some(module.clone()),
                stage,
                sources: vec![source.clone()],
                syntax_diagnostic: None,
                diagnostic,
            })
            .collect(),
        lease: None,
        cause: None,
    }
}

fn hir_project_lower_error(
    error: &arcweft_lang_hir::lowering::HirLowerFailure,
    phase: &'static str,
) -> ProjectCompileError {
    use arcweft_lang_hir::lowering::HirLowerFailure;
    use arcweft_lang_syntax::patterns::PatternOrBindingIssue;

    let code = match error {
        HirLowerFailure::OrAlternativeBindingsMismatch { issue, .. } => match issue {
            PatternOrBindingIssue::CountMismatch { .. } => "hir.pattern.or_binding_count",
            PatternOrBindingIssue::PositionMismatch { .. } => "hir.pattern.or_binding_position",
        },
        _ => phase,
    };
    linked_error(
        ProjectCompileStage::HirLower,
        [Diagnostic::new(DiagnosticSeverity::Error, error.to_string()).with_code(code)],
    )
}

fn module_parse_diagnostics(
    module_source: &ProjectSourceFile,
    document: &SourceDocument,
    diagnostics: &[SyntaxDiagnostic],
) -> Vec<ProjectCompileDiagnostic> {
    let module = module_source.module().clone();
    let source = ProjectDiagnosticSource::new(document.clone());
    diagnostics
        .iter()
        .cloned()
        .map(|syntax_diagnostic| ProjectCompileDiagnostic {
            module: Some(module.clone()),
            stage: ProjectCompileStage::Parse,
            sources: vec![source.clone()],
            diagnostic: syntax_diagnostic.diagnostic(),
            syntax_diagnostic: Some(syntax_diagnostic),
        })
        .collect()
}

fn entry_binding_diagnostic(diagnostic: &CheckedEntryDiagnostic) -> Diagnostic {
    let mut rendered = Diagnostic::new(DiagnosticSeverity::Error, diagnostic.message())
        .with_code(diagnostic.code())
        .with_span(diagnostic.primary().clone());
    for related in diagnostic.related() {
        rendered = rendered.with_label(DiagnosticLabel::secondary(
            related.clone(),
            Some("related entry binding declaration".to_owned()),
        ));
    }
    rendered
}

fn validate_entry_selection(
    catalog: &CheckedEntryCatalog,
    selection: Option<&ProjectEntrySelection>,
) -> Result<(), ProjectCompileError> {
    let Some(selection) = selection else {
        return Ok(());
    };
    let Some(binding) = catalog.get_public(selection.id()) else {
        return Err(linked_error(
            ProjectCompileStage::EntrySelection,
            [Diagnostic::new(
                DiagnosticSeverity::Error,
                format!("selected source entry `{}` does not exist", selection.id()),
            )
            .with_code("compiler.entry_selection.missing")],
        ));
    };
    let actual = binding.kind();
    if entry_selection_kind_matches(selection.kind(), &actual) {
        Ok(())
    } else {
        Err(linked_error(
            ProjectCompileStage::EntrySelection,
            [Diagnostic::new(
                DiagnosticSeverity::Error,
                format!(
                    "selected source entry `{}` has kind `{}`, but the launch surface requires `{}`",
                    selection.id(),
                    actual.as_str(),
                    selection.kind().as_str(),
                ),
            )
            .with_code("compiler.entry_selection.kind_mismatch")],
        ))
    }
}

fn entry_selection_kind_matches(
    selected: ProjectEntrySelectionKind,
    actual: &CheckedEntryKind,
) -> bool {
    matches!(
        (selected, actual),
        (ProjectEntrySelectionKind::Game, CheckedEntryKind::Game)
            | (ProjectEntrySelectionKind::Editor, CheckedEntryKind::Editor)
            | (ProjectEntrySelectionKind::Cli, CheckedEntryKind::Cli)
            | (ProjectEntrySelectionKind::Server, CheckedEntryKind::Server)
            | (
                ProjectEntrySelectionKind::Activity,
                CheckedEntryKind::Activity
            )
            | (ProjectEntrySelectionKind::Test, CheckedEntryKind::Test)
            | (ProjectEntrySelectionKind::Bench, CheckedEntryKind::Bench)
            | (ProjectEntrySelectionKind::Agent, CheckedEntryKind::Agent)
    )
}

fn linked_error(
    stage: ProjectCompileStage,
    diagnostics: impl IntoIterator<Item = Diagnostic>,
) -> ProjectCompileError {
    ProjectCompileError {
        stage,
        diagnostics: diagnostics
            .into_iter()
            .map(|diagnostic| ProjectCompileDiagnostic {
                module: None,
                stage,
                sources: Vec::new(),
                syntax_diagnostic: None,
                diagnostic,
            })
            .collect(),
        lease: None,
        cause: None,
    }
}

fn project_verification_diagnostic(
    diagnostic: &arcweft_verify::VerificationDiagnostic,
    context: &ProjectCompilationContext,
) -> Diagnostic {
    diagnostic
        .source
        .as_ref()
        .and_then(|source| {
            context
                .facts()
                .documents()
                .find(|document| document.identity() == source.source())
        })
        .map_or_else(
            || {
                Diagnostic::new(DiagnosticSeverity::Error, diagnostic.message.clone())
                    .with_code(diagnostic.id.clone())
            },
            |document| diagnostic.source_diagnostic(document),
        )
}

fn linked_error_with_registration_sources(
    stage: ProjectCompileStage,
    facts: &ProjectRegistrationFacts,
    diagnostics: impl IntoIterator<Item = Diagnostic>,
) -> ProjectCompileError {
    linked_error(stage, diagnostics).with_sources(facts.documents().map(|doc| (None, doc.as_ref())))
}

fn runtime_reachability_error(
    error: lower::RuntimeReachabilityProjectionError,
) -> ProjectCompileError {
    let diagnostic = Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
        .with_code(error.diagnostic_code());
    linked_error(ProjectCompileStage::RuntimePlanLower, [diagnostic])
        .with_cause(ProjectCompileCause::Reachability(Box::new(error)))
}

fn runtime_projection_error(
    project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    context: &ProjectCompilationContext,
    error: lower::RuntimeSemanticProjectionError,
) -> ProjectCompileError {
    use arcweft_lang_hir::source_index::{HirExprSourceRole, HirSourceQuery};
    use lower::RuntimeSemanticProjectionError as Error;
    let mut diagnostic = Diagnostic::new(DiagnosticSeverity::Error, error.to_string())
        .with_code(error.diagnostic_code());
    let label = match &error {
        Error::ConstEval { span, .. } => Some((span.clone(), "const block")),
        Error::CharacterDisplayName { owner, .. }
        | Error::MissingInterpolationWitness { owner }
        | Error::Dialogue {
            owner: Some(owner), ..
        } => project
            .modules()
            .find(|(_, module)| module.module_id() == owner.module())
            .and_then(|(_, module)| {
                // A postfix selector can allocate a semantic expression at an
                // insertion point. Its line site owns the authored application.
                if let Some(site) = module.dialogue_line_sites().for_semantic_expr(*owner) {
                    return Some(site.application_span().clone());
                }
                module
                    .source_anchor(HirSourceQuery::Expr {
                        owner: *owner,
                        role: HirExprSourceRole::Whole,
                    })
                    .ok()
                    .flatten()
            })
            .map(|span| (span, "dialogue expression")),
        _ => None,
    };
    if let Some((span, description)) = label {
        diagnostic =
            diagnostic.with_label(DiagnosticLabel::primary(span, Some(description.to_owned())));
    }
    linked_error_with_compilation_sources(
        ProjectCompileStage::RuntimePlanLower,
        context,
        [diagnostic],
    )
    .with_cause(ProjectCompileCause::Projection(Box::new(error)))
}

fn linked_error_with_compilation_sources(
    stage: ProjectCompileStage,
    context: &ProjectCompilationContext,
    diagnostics: impl IntoIterator<Item = Diagnostic>,
) -> ProjectCompileError {
    let manifest = context
        .accepted_launch_profile()
        .map(|input| input.manifest().document());
    let documents = context.facts().documents().chain(manifest);
    linked_error(stage, diagnostics).with_sources(documents.map(|doc| (None, doc.as_ref())))
}

impl ProjectCompileError {
    /// Select only snapshots referenced by this error from already accepted
    /// inputs. Never reopen a path, including when the project has changed.
    fn with_sources<'a>(
        mut self,
        documents: impl IntoIterator<Item = (Option<&'a CanonicalModulePath>, &'a SourceDocument)>,
    ) -> Self {
        if self.diagnostics.is_empty() {
            return self;
        }
        let documents: BTreeMap<_, _> = documents
            .into_iter()
            .map(|(module, document)| (document.identity(), (module, document)))
            .collect();
        for issue in &mut self.diagnostics {
            let diagnostic = &issue.diagnostic;
            let primary = diagnostic.span().map(arcweft_source::SourceSpan::source);
            let labels = diagnostic
                .labels()
                .iter()
                .map(|label| label.span().source());
            let edits = diagnostic
                .suggestions()
                .iter()
                .flat_map(arcweft_source::DiagnosticSuggestion::edits)
                .map(|edit| edit.span().source());
            for id in primary.into_iter().chain(labels).chain(edits) {
                let Some(&(module, document)) = documents.get(id) else {
                    continue;
                };
                if primary == Some(id) && issue.module.is_none() {
                    issue.module = module.cloned();
                }
                if !issue
                    .sources
                    .iter()
                    .any(|source| source.document().identity() == id)
                {
                    issue
                        .sources
                        .push(ProjectDiagnosticSource::new(document.clone()));
                }
            }
        }
        self
    }

    fn with_cause(mut self, cause: ProjectCompileCause) -> Self {
        debug_assert!(self.cause.is_none());
        self.cause = Some(cause);
        self
    }

    pub const fn cause(&self) -> Option<&ProjectCompileCause> {
        self.cause.as_ref()
    }

    /// Original final-semantic rejection from the type-check phase.
    pub fn semantic_error(&self) -> Option<&FinalSemanticAnalysisError> {
        match self.cause() {
            Some(ProjectCompileCause::Semantic(error)) => Some(error),
            _ => None,
        }
    }

    fn with_compilation_lease(mut self, lease: ProjectCompilationLease) -> Self {
        debug_assert!(self.lease.is_none());
        let tooling = lease.tooling_lease();
        self = self.with_sources(
            tooling
                .modules()
                .iter()
                .map(|module| (Some(module.module()), module.parsed().document())),
        );
        if !tooling.diagnostics().is_empty() {
            let mut diagnostics = tooling.diagnostics().to_vec();
            diagnostics.append(&mut self.diagnostics);
            self.diagnostics = diagnostics;
        }
        self.lease = Some(lease);
        self
    }

    pub const fn stage(&self) -> ProjectCompileStage {
        self.stage
    }

    pub fn diagnostics(&self) -> &[ProjectCompileDiagnostic] {
        &self.diagnostics
    }

    /// Latest fully constructed phase, retained even when a later phase fails.
    pub const fn compilation_lease(&self) -> Option<&ProjectCompilationLease> {
        self.lease.as_ref()
    }
}

#[cfg(test)]
mod tests;
