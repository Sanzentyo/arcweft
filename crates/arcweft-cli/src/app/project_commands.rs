//! Cargo-like project commands and the rustc-like single-source compiler route.

use super::bundle::{
    BundleInputs, build_patch_bundle_artifact_from_awfb_bytes, write_bundle_artifact,
    write_patch_bundle_artifact,
};
use super::diagnostics::emit_diagnostics;
use super::progress::{CliProgress, CliProgressStatus};
use super::project::{
    ProfileOptions, ProjectDiagnosticOutput, SourceSelection, compiled_verification_report,
    load_and_check_selection, profile_project_compilation_context, project_compilation_context,
    report_source_path_error, resolve_source_selection, semantic_context_for_selection,
};
use super::runtime::profile::compile_accepted_project_runtime_plan;
use super::runtime::run::watch_inputs;
use super::runtime_artifact::accepted_build_snapshot;
use super::shared::print_json;
use crate::output::FinalSemanticProfileStats;
use arcweft_bundle::{
    ArcweftBundle, BundleFormat, BundleVirtualFile,
    container::{BundleSectionKind, BundleView, ReadBudget, SectionDescriptor},
    patch::BundlePatchArtifact,
    patch::encode_patch_bundle,
};
use arcweft_compiler::{
    incremental::runtime_plan_artifact_key,
    persistent::{
        ActualBytecodeUnitFactsInput, ActualLinkPlanFactsInput, BytecodeUnitFactsInput,
        HirBodyFactsInput, InterfaceSummaryFactsInput, LinkPlanFactsInput, ParsedSyntaxFactsInput,
        PersistentFactsError, TypecheckGateFactsInput, actual_bytecode_unit_payload,
        actual_link_plan_payload, bytecode_unit_payload, hir_body_object, hir_body_payload,
        interface_summary_object, interface_summary_payload, link_plan_payload,
        parsed_syntax_payload, typecheck_gate_object, typecheck_gate_payload,
    },
    project::{
        CompiledProject, CompiledProjectModule, InMemoryProjectCompileCache, NoProjectCompileCache,
        ProjectCompilationSession, ProjectCompileCache, ProjectCompileCacheStatus,
        compile_project_with_cache,
    },
    runtime_diagnostics::runtime_artifact_fingerprint,
};
use arcweft_core::effect::RuntimeArtifactFingerprint;
use arcweft_id::VirtualPathSpace;
use arcweft_lang_hir::{item::HirItemFamily, project::HirProject};
use arcweft_lang_syntax::incremental::{ParsedSource, SyntaxDatabase};
use arcweft_manifest_model::NormalizedProjectPath;
use arcweft_project::{
    artifact::{ArtifactKey, ArtifactKeyInput, ArtifactKind, RuntimePlanArtifactKey},
    fingerprint::{BuildDigest, NamedDigest},
    incremental::{BuildSnapshot, CacheRecordStatus, InvalidationReason, QueryKind, QuerySnapshot},
    persistent_object::{
        AwboEnvelope, BytecodeLinkConservativeReason, BytecodeLinkIdentityOwner,
        BytecodeLinkProducerFamily, BytecodeUnitObject, CompilerBuildIdentity, CompilerObjectKey,
        CompilerObjectKind, CompilerObjectPayload, HirBodyObject, InterfaceSummaryObject,
        LinkDescriptorObject,
    },
    sources::ProjectSourceFile,
};
use arcweft_project_loader::cache::{
    persistent_query::{
        PersistentQueryReadOutcome, PersistentQueryReadRequest, PersistentQueryWriteRequest,
    },
    store::{CacheStoreError, FilesystemCacheStore},
};
use arcweft_project_loader::project::{LoadedProject, ProjectLoadError};
use arcweft_source::SourceDocument;
use arcweft_verify::{
    BackendKind, Severity, VerificationDiagnostic, VerificationMode, VerificationPolicy,
    VerificationReport,
};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsStr,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

/// Project-wide `arcw check` options.
#[derive(Args, Clone, Debug)]
pub(in crate::app) struct ProjectCheckOptions {
    #[command(flatten)]
    profile: ProfileOptions,
    path: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

/// Project-wide `arcw build` options.
#[derive(Args, Clone, Debug)]
pub(in crate::app) struct ProjectBuildOptions {
    #[command(flatten)]
    profile: ProfileOptions,
    #[arg(long)]
    release: bool,
    #[arg(long)]
    target_dir: Option<PathBuf>,
    #[arg(long)]
    watch: bool,
    #[arg(long, default_value_t = 250)]
    watch_poll_ms: u64,
    #[arg(long, hide = true, default_value_t = 0)]
    watch_iterations: usize,
    #[arg(long)]
    patch_base: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

/// Direct, rustc-like single-source compilation options.
#[derive(Args, Clone, Debug)]
pub(in crate::app) struct CompileOptions {
    input: PathBuf,
    #[arg(long, value_enum, default_value = "check")]
    emit: CompileEmit,
    #[arg(short = 'o', long)]
    output: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

/// Direct compiler output selected by `arcw compile --emit`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(in crate::app) enum CompileEmit {
    Check,
    Hir,
    Plan,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProjectBuildMode {
    Dev,
    Release,
}

struct ProjectCommandState {
    session: Arc<Mutex<ProjectCommandSession>>,
    loaded: LoadedProject,
    selection: SourceSelection,
    source_document: Arc<SourceDocument>,
    compiled: Arc<CompiledProject>,
    verification: VerificationReport,
    snapshot: BuildSnapshot,
}

struct ProjectCommandSession {
    syntax: Arc<Mutex<SyntaxDatabase>>,
    compiler: Arc<Mutex<ProjectCompilationSession>>,
    previous: Option<LoadedProject>,
}

impl ProjectCommandSession {
    fn try_new() -> Result<Self, ExitCode> {
        let syntax = SyntaxDatabase::try_new().map_err(|error| {
            eprintln!("error: failed to create project syntax session: {error}");
            ExitCode::FAILURE
        })?;
        let compiler = ProjectCompilationSession::try_new().map_err(|error| {
            eprintln!("error: failed to create project compiler session: {error}");
            ExitCode::FAILURE
        })?;
        Ok(Self {
            syntax: Arc::new(Mutex::new(syntax)),
            compiler: Arc::new(Mutex::new(compiler)),
            previous: None,
        })
    }
}

struct ProjectBuildArtifacts {
    bundle_path: PathBuf,
    metadata_path: PathBuf,
    plan_path: PathBuf,
    snapshot_path: PathBuf,
    cache_root: PathBuf,
    cache_records: Vec<ProjectBuildCacheRecordReport>,
    bundle_bytes: Vec<u8>,
    snapshot: BuildSnapshot,
}

#[derive(Clone, Debug, Serialize)]
struct ProjectBuildCacheRecordReport {
    query: QueryKind,
    artifact_kind: ArtifactKind,
    logical_item: String,
    status: &'static str,
    key: String,
    object_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reuse_evidence: Option<ProjectBuildPersistentReuseEvidence>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
enum ProjectBuildPersistentReuseEvidence {
    ActualReusable {
        producer_family: BytecodeLinkProducerFamily,
        identity_owner: BytecodeLinkIdentityOwner,
        identity: String,
    },
    Conservative {
        producer_family: BytecodeLinkProducerFamily,
        identity_owner: BytecodeLinkIdentityOwner,
        reason: BytecodeLinkConservativeReason,
        missing_identity: &'static str,
        consumer_boundary: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        follow_up_sequence: Option<&'static str>,
    },
}

impl ProjectBuildPersistentReuseEvidence {
    const fn is_actual_reusable(&self) -> bool {
        matches!(self, Self::ActualReusable { .. })
    }
}

struct ProjectBuildCacheInputs<'a> {
    state: &'a ProjectCommandState,
    report: &'a ProjectCommandReport,
    snapshot: &'a BuildSnapshot,
    cache_root: &'a Path,
    build_input_digest: BuildDigest,
    plan_bytes: &'a [u8],
    bundle_bytes: &'a [u8],
    hit_bundle_key: Option<ArtifactKey>,
}

const RUNTIME_PLAN_ARTIFACT_SCHEMA_VERSION: u32 = 1;

/// Single current persisted runtime-plan cache receipt.
///
/// Runtime plans are admitted in-memory graphs and have no context-free wire
/// form. The typed artifact key is the cache identity; persisting that identity
/// is sufficient because this receipt is used only as reuse evidence and never
/// reconstructs an executable plan.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct RuntimePlanArtifactEnvelope {
    schema_version: u32,
    artifact_fingerprint: RuntimeArtifactFingerprint,
}

struct PersistentQueryWriteThroughResult {
    queries: Vec<QuerySnapshot>,
    reports: Vec<ProjectBuildCacheRecordReport>,
}

struct PersistentQueryWriteContext<'a> {
    state: &'a ProjectCommandState,
    snapshot: &'a BuildSnapshot,
    cache_root: &'a Path,
    store: &'a FilesystemCacheStore,
    incremental: bool,
    persistent_artifacts: &'a FullBuildPersistentArtifactContext,
}

struct ProjectBuildBundleOutput {
    bundle_bytes: Vec<u8>,
    bundle_cache_hit: bool,
    persistent_artifacts: FullBuildPersistentArtifactContext,
}

#[derive(Clone, Debug)]
struct FullBuildPersistentArtifactContext {
    bytecode_units: Vec<FullBuildBytecodeUnitArtifact>,
    link_plan: Option<FullBuildLinkPlanArtifact>,
    conservative_reason: Option<FullBuildConservativeReason>,
}

#[derive(Clone, Debug)]
struct FullBuildBytecodeUnitArtifact {
    module: String,
    runtime_plan_unit_digest: BuildDigest,
    canonical_awbc_bytes: Vec<u8>,
    awbc_schema_digest: BuildDigest,
    verifier_policy_digest: BuildDigest,
    codegen_policy_digest: BuildDigest,
    relocation_import_table_digest: BuildDigest,
}

#[derive(Clone, Debug)]
struct FullBuildLinkPlanArtifact {
    module: String,
    package: String,
    ordered_unit_identities: Vec<NamedDigest>,
    entrypoint_digest: BuildDigest,
    resource_section_digest: BuildDigest,
    adapter_requirements_digest: BuildDigest,
    patch_compatibility_digest: BuildDigest,
    product_build_options_digest: BuildDigest,
}

#[derive(Clone, Debug)]
struct FullBuildConservativeReason {
    bytecode: BytecodeLinkConservativeReason,
    link: BytecodeLinkConservativeReason,
}

struct PersistentQueryWriteItem {
    query: QueryKind,
    artifact_key: ArtifactKey,
    object_key: CompilerObjectKey,
    logical_item: String,
    payload: CompilerObjectPayload,
    object_digest: BuildDigest,
    expected_link_descriptor: Option<LinkDescriptorObject>,
    reuse_evidence: Option<ProjectBuildPersistentReuseEvidence>,
}

#[derive(Serialize)]
struct ProjectCommandReport {
    status: &'static str,
    package: String,
    manifest: NormalizedProjectPath,
    selected_profile: Option<String>,
    selected_source: NormalizedProjectPath,
    modules: Vec<ProjectModuleReport>,
    compile_units: Vec<ProjectCompileUnitReport>,
    syntax_warnings: usize,
    flows: usize,
    line_task_groups: usize,
    verifier_diagnostics: usize,
    obligations: usize,
    unsafe_audits: usize,
}

#[derive(Serialize)]
struct ProjectModuleReport {
    module: String,
    source: NormalizedProjectPath,
    source_hash: String,
}

#[derive(Serialize)]
struct ProjectCompileUnitReport {
    id: usize,
    modules: Vec<String>,
    fingerprint: String,
    cache: &'static str,
}

#[derive(Serialize)]
struct CompileReport {
    status: &'static str,
    input: String,
    emit: &'static str,
    output: Option<String>,
    syntax_warnings: usize,
    flows: usize,
    line_task_groups: usize,
    verifier_diagnostics: usize,
    obligations: usize,
    unsafe_audits: usize,
    semantic: FinalSemanticProfileStats,
}

impl CompileEmit {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Hir => "hir",
            Self::Plan => "plan",
        }
    }

    fn output_path(
        self,
        input: &Path,
        explicit: Option<&Path>,
    ) -> Result<Option<PathBuf>, &'static str> {
        match (self, explicit) {
            (Self::Check, None) => Ok(None),
            (Self::Check, Some(_)) => Err("--output cannot be used with --emit check"),
            (Self::Hir | Self::Plan, Some(path)) => Ok(Some(path.to_path_buf())),
            (Self::Hir, None) => Ok(Some(input.with_extension("hir"))),
            (Self::Plan, None) => Ok(Some(input.with_extension("plan"))),
        }
    }
}

impl ProjectBuildMode {
    const fn from_release(release: bool) -> Self {
        if release { Self::Release } else { Self::Dev }
    }

    const fn directory(self) -> &'static str {
        match self {
            Self::Dev => "debug",
            Self::Release => "release",
        }
    }

    const fn verification_mode(self) -> VerificationMode {
        match self {
            Self::Dev => VerificationMode::Dev,
            Self::Release => VerificationMode::Release,
        }
    }
}

impl ProjectCommandState {
    fn require_verification(&self, json: bool) -> Result<(), ExitCode> {
        require_verification(
            &self.verification,
            &self.source_document,
            self.loaded
                .sources()
                .modules()
                .map(|source| source.document().as_ref()),
            json,
        )
    }
}

/// Keep the diagnostic's source revision and actions for both direct and
/// multi-module builds, including rejections before any artifact is written.
fn require_verification<'a>(
    report: &VerificationReport,
    primary: &'a SourceDocument,
    documents: impl Iterator<Item = &'a SourceDocument>,
    json: bool,
) -> Result<(), ExitCode> {
    if !report.has_blocking_runtime_safety_gaps() {
        return Ok(());
    }
    let documents = documents.collect::<Vec<_>>();
    let mut diagnostics = Vec::with_capacity(report.diagnostics.len());
    for diagnostic in &report.diagnostics {
        let document = diagnostic
            .source
            .as_ref()
            .and_then(|span| {
                documents
                    .iter()
                    .copied()
                    .find(|doc| doc.identity() == span.source())
            })
            .unwrap_or(primary);
        let source = diagnostic.source_diagnostic(document);
        if json {
            diagnostics.push(source);
        } else {
            emit_diagnostics(document, &[source]);
        }
    }
    if json {
        let kind = report
            .has_missing_unsafe_audit_metadata()
            .then_some(arcweft_verify::ProofObligationKind::UnsafeLifetimeAudit);
        print_json(
            &arcweft_compiler::project::ProjectCompileFailureReport::from_verification(
                &diagnostics,
                kind,
            ),
        )?;
    }
    Err(ExitCode::FAILURE)
}

impl ProjectCommandReport {
    fn from_state(state: &ProjectCommandState) -> Result<Self, ExitCode> {
        let failed = state.verification.has_blocking_runtime_safety_gaps();
        let sources = state.loaded.sources();
        let manifest = sources.manifest_path();
        let name = manifest
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| {
                eprintln!(
                    "error: invalid project manifest name {}",
                    manifest.display()
                );
                ExitCode::FAILURE
            })?;
        let manifest = NormalizedProjectPath::new(name).map_err(|error| {
            eprintln!("error: invalid manifest path: {error}");
            ExitCode::FAILURE
        })?;
        Ok(Self {
            status: if failed { "failed" } else { "ok" },
            package: sources.package().id.as_str().to_owned(),
            manifest,
            selected_profile: state
                .selection
                .profile()
                .map(|profile| profile.id().as_str().to_owned()),
            selected_source: sources
                .authored_source_path(sources.root_module().module())
                .map_err(report_source_path_error)?,
            modules: sources
                .modules()
                .map(|source| {
                    Ok(ProjectModuleReport {
                        module: source.module().to_string(),
                        source: sources.authored_source_path(source.module())?,
                        source_hash: source.source_revision().to_hex(),
                    })
                })
                .collect::<Result<_, _>>()
                .map_err(report_source_path_error)?,
            compile_units: state
                .compiled
                .analysis_lease()
                .compile_units()
                .iter()
                .map(|unit| ProjectCompileUnitReport {
                    id: unit.id().index(),
                    modules: unit.modules().iter().map(ToString::to_string).collect(),
                    fingerprint: unit.fingerprint().to_hex(),
                    cache: unit.cache_status().as_str(),
                })
                .collect(),
            syntax_warnings: state.compiled.analysis_lease().syntax_warnings(),
            flows: state
                .compiled
                .analysis_lease()
                .hir_project()
                .view()
                .items()
                .filter(|item| item.item().kind().family() == HirItemFamily::Flow)
                .count(),
            line_task_groups: state.compiled.runtime_plan().plan.line_task_groups().len(),
            verifier_diagnostics: state.verification.diagnostics.len(),
            obligations: state.verification.obligations.len(),
            unsafe_audits: state.verification.unsafe_audit_count(),
        })
    }
}

pub(super) fn project_check_command(options: &ProjectCheckOptions) -> Result<(), ExitCode> {
    if let Some(path) = &options.path {
        if options.profile.profile.is_some() {
            eprintln!("error: source path and --profile cannot be used together");
            return Err(ExitCode::from(2));
        }
        return compile_command(&CompileOptions {
            input: path.clone(),
            emit: CompileEmit::Check,
            output: None,
            json: options.json,
        });
    }

    let progress = CliProgress::new(!options.json);
    let state = progress.run(CliProgressStatus::Checking, "project", || {
        ProjectCompileRequest::new(&options.profile, VerificationMode::Dev, options.json)
            .compile(&mut NoProjectCompileCache)
    })?;
    state.require_verification(options.json)?;
    let report = ProjectCommandReport::from_state(&state)?;
    if options.json {
        print_json(&report)?;
    } else {
        emit_verification_diagnostics(&state.source_document, &state.verification);
        println!(
            "{}: {} ({} module(s), {} compile unit(s), {} warning(s), {} obligation(s))",
            report.status,
            report.package,
            report.modules.len(),
            report.compile_units.len(),
            report.syntax_warnings,
            report.obligations,
        );
    }
    status_result(report.status)
}

pub(super) fn project_build_command(options: &ProjectBuildOptions) -> Result<(), ExitCode> {
    if options.watch && options.json {
        eprintln!("error: `arcw build --watch` cannot be combined with `--json`");
        return Err(ExitCode::from(2));
    }
    let mode = ProjectBuildMode::from_release(options.release);
    let mut compile_cache = InMemoryProjectCompileCache::default();
    let progress = CliProgress::new(!options.json);
    let state = compile_project_build_state(options, mode, &mut compile_cache, progress)?;
    let report = ProjectCommandReport::from_state(&state)?;
    state.require_verification(options.json)?;
    let target_root = project_build_target_root(options, &state, mode);
    let artifacts = progress.run(
        CliProgressStatus::Writing,
        format!("{} artifacts", mode.directory()),
        || write_project_build_artifacts(&state, &report, &target_root),
    )?;
    let mut patch_artifacts = Vec::new();
    if let Some(base) = options.patch_base.as_ref() {
        patch_artifacts.push(
            progress.run(CliProgressStatus::Writing, "patch artifact", || {
                write_project_build_patch_from_base(
                    base,
                    &artifacts.bundle_bytes,
                    &target_root,
                    state.loaded.sources().package().id.as_str(),
                )
            })?,
        );
    }

    if options.watch {
        println!(
            "watch: built {} (metadata={}, plan={}, snapshot={}, cache={} record(s) at {})",
            artifacts.bundle_path.display(),
            artifacts.metadata_path.display(),
            artifacts.plan_path.display(),
            artifacts.snapshot_path.display(),
            artifacts.cache_records.len(),
            artifacts.cache_root.display(),
        );
        project_build_watch_loop(
            options,
            mode,
            &target_root,
            state,
            artifacts.snapshot.clone(),
            artifacts.bundle_bytes,
            &mut compile_cache,
        )?;
        return Ok(());
    }

    let artifact_paths = project_build_artifact_paths(&artifacts, &patch_artifacts);
    if options.json {
        print_json(&serde_json::json!({
            "report": report,
            "artifacts": artifact_paths,
            "cache": {
                "root": artifacts.cache_root,
                "records": artifacts.cache_records,
            },
        }))?;
    } else {
        println!(
            "Finished `{}` profile: {} module(s), {} compile unit(s)",
            mode.directory(),
            report.modules.len(),
            report.compile_units.len(),
        );
        for artifact in artifact_paths {
            println!("  {artifact}");
        }
        println!(
            "  cache: {} record(s) at {}",
            artifacts.cache_records.len(),
            artifacts.cache_root.display()
        );
    }
    Ok(())
}

fn compile_project_build_state(
    options: &ProjectBuildOptions,
    mode: ProjectBuildMode,
    compile_cache: &mut InMemoryProjectCompileCache,
    progress: CliProgress,
) -> Result<ProjectCommandState, ExitCode> {
    progress.run(
        CliProgressStatus::Building,
        format!("{} project", mode.directory()),
        || {
            let request = ProjectCompileRequest::new(
                &options.profile,
                mode.verification_mode(),
                options.json,
            );
            if options.watch {
                request.compile(compile_cache)
            } else {
                request.compile(&mut NoProjectCompileCache)
            }
        },
    )
}

fn project_build_target_root(
    options: &ProjectBuildOptions,
    state: &ProjectCommandState,
    mode: ProjectBuildMode,
) -> PathBuf {
    options
        .target_dir
        .clone()
        .unwrap_or_else(|| state.loaded.sources().target_root())
        .join(mode.directory())
}

fn write_project_build_artifacts(
    state: &ProjectCommandState,
    report: &ProjectCommandReport,
    target_root: &Path,
) -> Result<ProjectBuildArtifacts, ExitCode> {
    fs::create_dir_all(target_root).map_err(|error| {
        eprintln!(
            "error: failed to create build directory {}: {error}",
            target_root.display()
        );
        ExitCode::FAILURE
    })?;
    let package = state.loaded.sources().package().id.as_str();
    let metadata_path = target_root.join(format!("{package}.project.json"));
    let plan_path = target_root.join(format!("{package}.plan"));
    let snapshot_path = target_root.join(format!("{package}.snapshot.json"));
    let bundle_path = target_root.join(format!("{package}.awfb"));
    write_json_file(&metadata_path, &report)?;
    let runtime_plan_key = runtime_plan_artifact_key(&state.snapshot, &state.compiled);
    let receipt = RuntimePlanArtifactEnvelope::for_key(runtime_plan_key).map_err(|error| {
        eprintln!("error: invalid canonical runtime-plan artifact key: {error}");
        ExitCode::FAILURE
    })?;
    let expected_runtime_artifact = receipt.artifact_fingerprint;
    let plan_bytes = receipt.encode().map_err(|error| {
        eprintln!("error: failed to encode runtime-plan artifact: {error}");
        ExitCode::FAILURE
    })?;
    fs::write(&plan_path, &plan_bytes).map_err(|error| {
        eprintln!("error: failed to write {}: {error}", plan_path.display());
        ExitCode::FAILURE
    })?;

    let cache_root = project_cache_root(target_root);
    let inputs = BundleInputs::collect(
        &state.selection,
        &state.compiled,
        &state.source_document,
        [VirtualPathSpace::Asset],
    )?;
    let build_input_digest = project_build_input_digest(state, runtime_plan_key, inputs.files());
    let bundle_key = project_build_artifact_key(
        state,
        QueryKind::BundleIndex,
        ArtifactKind::BundleIndex,
        "program-awfb",
        build_input_digest,
    );
    let ProjectBuildBundleOutput {
        bundle_bytes,
        bundle_cache_hit,
        persistent_artifacts,
    } = read_cached_project_bundle(&cache_root, bundle_key, expected_runtime_artifact)
        .map_or_else(
            || compile_project_bundle_output(state, &plan_bytes, inputs),
            |bytes| project_build_bundle_output_from_bytes(state, &plan_bytes, bytes, true),
        )?;
    let mut phases = Vec::new();
    write_bundle_artifact(&bundle_path, bundle_bytes.clone(), &mut phases)?;
    let content_root = awfb_content_root_digest(&bundle_bytes)?;
    let mut snapshot = state.snapshot.clone().with_content_root(content_root);
    let persistent_write_through =
        store_persistent_query_write_through(state, &snapshot, &cache_root, &persistent_artifacts)?;
    snapshot = snapshot.with_additional_queries(persistent_write_through.queries);
    write_json_file(&snapshot_path, &snapshot)?;
    let cache_inputs = ProjectBuildCacheInputs {
        state,
        report,
        snapshot: &snapshot,
        cache_root: &cache_root,
        build_input_digest,
        plan_bytes: &plan_bytes,
        bundle_bytes: &bundle_bytes,
        hit_bundle_key: bundle_cache_hit.then_some(bundle_key),
    };
    let mut cache_records = persistent_write_through.reports;
    cache_records.extend(store_project_build_cache_artifacts(&cache_inputs)?);
    Ok(ProjectBuildArtifacts {
        bundle_path,
        metadata_path,
        plan_path,
        snapshot_path,
        cache_root,
        cache_records,
        bundle_bytes,
        snapshot,
    })
}

fn project_build_artifact_paths(
    artifacts: &ProjectBuildArtifacts,
    patch_artifacts: &[PathBuf],
) -> Vec<String> {
    [
        artifacts.bundle_path.display().to_string(),
        artifacts.metadata_path.display().to_string(),
        artifacts.plan_path.display().to_string(),
        artifacts.snapshot_path.display().to_string(),
    ]
    .into_iter()
    .chain(
        patch_artifacts
            .iter()
            .map(|path| path.display().to_string()),
    )
    .collect()
}

fn project_cache_root(target_root: &Path) -> PathBuf {
    target_root
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("cache")
        .join("v1")
}

fn awfb_content_root_digest(bundle_bytes: &[u8]) -> Result<BuildDigest, ExitCode> {
    let view = BundleView::parse(bundle_bytes, ReadBudget::default()).map_err(|error| {
        eprintln!("error: failed to inspect generated AWFB content root: {error}");
        ExitCode::FAILURE
    })?;
    Ok(BuildDigest::from_bytes(view.content_root().as_bytes()))
}

fn compile_project_bundle_output(
    state: &ProjectCommandState,
    plan_bytes: &[u8],
    inputs: BundleInputs<'_>,
) -> Result<ProjectBuildBundleOutput, ExitCode> {
    let mut phases = Vec::new();
    let compiled = compile_accepted_project_runtime_plan(
        state.loaded.sources(),
        &state.selection,
        Arc::clone(&state.source_document),
        Arc::clone(&state.compiled),
        &mut phases,
    )?;
    let bundle = inputs.compile(compiled, None)?.bundle;
    let bundle_bytes = bundle
        .to_format_bytes(BundleFormat::Awfb)
        .map_err(|error| {
            eprintln!("error: failed to encode project bundle: {error}");
            ExitCode::FAILURE
        })?;
    project_build_bundle_output_from_bytes(state, plan_bytes, bundle_bytes, false)
}

fn project_build_bundle_output_from_bytes(
    state: &ProjectCommandState,
    plan_bytes: &[u8],
    bundle_bytes: Vec<u8>,
    bundle_cache_hit: bool,
) -> Result<ProjectBuildBundleOutput, ExitCode> {
    let persistent_artifacts =
        FullBuildPersistentArtifactContext::from_build_output(state, plan_bytes, &bundle_bytes)?;
    Ok(ProjectBuildBundleOutput {
        bundle_bytes,
        bundle_cache_hit,
        persistent_artifacts,
    })
}

impl FullBuildPersistentArtifactContext {
    fn from_build_output(
        state: &ProjectCommandState,
        plan_bytes: &[u8],
        bundle_bytes: &[u8],
    ) -> Result<Self, ExitCode> {
        let view = BundleView::parse(bundle_bytes, ReadBudget::default()).map_err(|error| {
            eprintln!("error: failed to inspect generated AWFB for persistent artifacts: {error}");
            ExitCode::FAILURE
        })?;
        let canonical_awbc_bytes = project_product_awbc_bytes_from_view(&view)?;
        let product_awbc_descriptor =
            required_bundle_section_descriptor(&view, BundleSectionKind::ProgramBytecode)?;
        let adapter_requirements_descriptor =
            required_bundle_section_descriptor(&view, BundleSectionKind::AdapterRequirements)?;
        let modules = state.compiled.analysis_lease().modules();
        let single_project_unit = modules.len() == 1
            && state.compiled.analysis_lease().compile_units().len() == 1
            && state
                .compiled
                .analysis_lease()
                .compile_units()
                .first()
                .is_some_and(|unit| unit.modules().len() == 1);
        if !single_project_unit {
            return Ok(Self {
                bytecode_units: Vec::new(),
                link_plan: None,
                conservative_reason: Some(FullBuildConservativeReason {
                    bytecode:
                        BytecodeLinkConservativeReason::FullBuildMultiModuleProductAwbcNotNarrowed,
                    link:
                        BytecodeLinkConservativeReason::FullBuildMultiModuleProductAwbcNotNarrowed,
                }),
            });
        }

        let module = modules
            .first()
            .expect("single_project_unit has one module")
            .module()
            .to_string();
        let package = state.loaded.sources().package().id.as_str().to_owned();
        let bytecode_unit = FullBuildBytecodeUnitArtifact {
            module: module.clone(),
            runtime_plan_unit_digest: BuildDigest::of(plan_bytes),
            canonical_awbc_bytes,
            awbc_schema_digest: bundle_section_schema_digest(product_awbc_descriptor),
            verifier_policy_digest: full_build_bytecode_verifier_policy_digest(),
            codegen_policy_digest: full_build_codegen_policy_digest(product_awbc_descriptor),
            relocation_import_table_digest: bundle_section_identity_digest(
                adapter_requirements_descriptor,
            ),
        };
        let unit_identity = bytecode_unit.unit_identity_digest();
        let link_plan = FullBuildLinkPlanArtifact {
            module: module.clone(),
            package,
            ordered_unit_identities: vec![NamedDigest::new(module, unit_identity)],
            entrypoint_digest: bundle_section_identity_digest(required_bundle_section_descriptor(
                &view,
                BundleSectionKind::Entrypoints,
            )?),
            resource_section_digest: full_build_resource_section_digest(&view),
            adapter_requirements_digest: bundle_section_identity_digest(
                adapter_requirements_descriptor,
            ),
            patch_compatibility_digest: full_build_patch_compatibility_digest(&view),
            product_build_options_digest: full_build_product_options_digest(state),
        };
        Ok(Self {
            bytecode_units: vec![bytecode_unit],
            link_plan: Some(link_plan),
            conservative_reason: None,
        })
    }

    fn bytecode_unit(&self, module: &str) -> Option<&FullBuildBytecodeUnitArtifact> {
        self.bytecode_units
            .iter()
            .find(|unit| unit.module == module)
    }

    fn link_plan(&self, module: &str) -> Option<&FullBuildLinkPlanArtifact> {
        self.link_plan.as_ref().filter(|plan| plan.module == module)
    }

    fn expected_link_descriptor(
        &self,
        kind: CompilerObjectKind,
        module: &str,
        object_key: &CompilerObjectKey,
    ) -> Option<LinkDescriptorObject> {
        let plan = (kind == CompilerObjectKind::LinkPlan)
            .then(|| self.link_plan(module))
            .flatten()?;
        Some(plan.descriptor(object_key.stage_inputs().dependency_body_digest_root()))
    }

    fn reuse_evidence(
        &self,
        kind: CompilerObjectKind,
        module: &str,
    ) -> Option<ProjectBuildPersistentReuseEvidence> {
        match kind {
            CompilerObjectKind::BytecodeUnit => self.bytecode_unit(module).map_or_else(
                || {
                    self.conservative_reason.as_ref().map(|reason| {
                        ProjectBuildPersistentReuseEvidence::Conservative {
                            producer_family: BytecodeLinkProducerFamily::FullBuild,
                            identity_owner:
                                BytecodeLinkIdentityOwner::FullBuildPersistentArtifactContext,
                            reason: reason.bytecode,
                            missing_identity: reason.bytecode.missing_identity(),
                            consumer_boundary: reason.bytecode.consumer_boundary(),
                            follow_up_sequence: reason.bytecode.follow_up_sequence(),
                        }
                    })
                },
                |unit| {
                    Some(ProjectBuildPersistentReuseEvidence::ActualReusable {
                        producer_family: BytecodeLinkProducerFamily::FullBuild,
                        identity_owner: BytecodeLinkIdentityOwner::FullBuildBytecodeUnitArtifact,
                        identity: unit.unit_identity_digest().to_hex(),
                    })
                },
            ),
            CompilerObjectKind::LinkPlan => self.link_plan(module).map_or_else(
                || {
                    self.conservative_reason.as_ref().map(|reason| {
                        ProjectBuildPersistentReuseEvidence::Conservative {
                            producer_family: BytecodeLinkProducerFamily::FullBuild,
                            identity_owner:
                                BytecodeLinkIdentityOwner::FullBuildPersistentArtifactContext,
                            reason: reason.link,
                            missing_identity: reason.link.missing_identity(),
                            consumer_boundary: reason.link.consumer_boundary(),
                            follow_up_sequence: reason.link.follow_up_sequence(),
                        }
                    })
                },
                |plan| {
                    Some(ProjectBuildPersistentReuseEvidence::ActualReusable {
                        producer_family: BytecodeLinkProducerFamily::FullBuild,
                        identity_owner: BytecodeLinkIdentityOwner::FullBuildLinkPlanArtifact,
                        identity: plan.link_identity_digest().to_hex(),
                    })
                },
            ),
            CompilerObjectKind::ParsedSyntax
            | CompilerObjectKind::InterfaceSummary
            | CompilerObjectKind::HirBody
            | CompilerObjectKind::TypecheckGate
            | CompilerObjectKind::LineTaskEvidence
            | CompilerObjectKind::RuntimePlanUnit => None,
        }
    }
}

impl FullBuildBytecodeUnitArtifact {
    fn unit_identity_digest(&self) -> BuildDigest {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"arcweft-full-build-bytecode-unit-identity-v1\0");
        extend_build_digest(&mut bytes, self.runtime_plan_unit_digest);
        extend_build_digest(&mut bytes, BuildDigest::of(&self.canonical_awbc_bytes));
        extend_build_digest(&mut bytes, self.awbc_schema_digest);
        extend_build_digest(&mut bytes, self.verifier_policy_digest);
        extend_build_digest(&mut bytes, self.codegen_policy_digest);
        extend_build_digest(&mut bytes, self.relocation_import_table_digest);
        BuildDigest::of(&bytes)
    }
}

impl FullBuildLinkPlanArtifact {
    fn descriptor(&self, dependency_body_digest_root: BuildDigest) -> LinkDescriptorObject {
        LinkDescriptorObject {
            ordered_unit_identities: self.ordered_unit_identities.clone(),
            entrypoint_digest: self.entrypoint_digest,
            resource_section_digest: self.resource_section_digest,
            adapter_requirements_digest: self.adapter_requirements_digest,
            patch_compatibility_digest: self.patch_compatibility_digest,
            product_build_options_digest: self.product_build_options_digest,
            dependency_body_digest_root,
        }
    }

    fn link_identity_digest(&self) -> BuildDigest {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"arcweft-full-build-link-plan-identity-v1\0");
        for unit in &self.ordered_unit_identities {
            bytes.extend_from_slice(unit.name().as_bytes());
            bytes.push(0);
            extend_build_digest(&mut bytes, unit.digest());
        }
        extend_build_digest(&mut bytes, self.entrypoint_digest);
        extend_build_digest(&mut bytes, self.resource_section_digest);
        extend_build_digest(&mut bytes, self.adapter_requirements_digest);
        extend_build_digest(&mut bytes, self.patch_compatibility_digest);
        extend_build_digest(&mut bytes, self.product_build_options_digest);
        BuildDigest::of(&bytes)
    }
}

fn project_product_awbc_bytes_from_view(view: &BundleView<'_>) -> Result<Vec<u8>, ExitCode> {
    let descriptor = required_bundle_section_descriptor(view, BundleSectionKind::ProgramBytecode)?;
    view.decoded_section(descriptor.id())
        .map_err(|error| {
            eprintln!("error: failed to decode generated AWFB ProgramBytecode section: {error}");
            ExitCode::FAILURE
        })?
        .ok_or_else(|| {
            eprintln!("error: generated AWFB ProgramBytecode section is not embedded");
            ExitCode::FAILURE
        })
}

fn required_bundle_section_descriptor<'a>(
    view: &'a BundleView<'_>,
    kind: BundleSectionKind,
) -> Result<&'a SectionDescriptor, ExitCode> {
    let mut matches = view
        .sections()
        .iter()
        .filter(|descriptor| descriptor.known_kind() == Some(kind));
    let Some(descriptor) = matches.next() else {
        eprintln!("error: generated AWFB is missing required {kind:?} section");
        return Err(ExitCode::FAILURE);
    };
    if matches.next().is_some() {
        eprintln!("error: generated AWFB contains multiple {kind:?} sections");
        return Err(ExitCode::FAILURE);
    }
    Ok(descriptor)
}

fn bundle_section_schema_digest(descriptor: &SectionDescriptor) -> BuildDigest {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"arcweft-awfb-product-awbc-section-schema-v1\0");
    if let Some(kind) = descriptor.known_kind() {
        bytes.extend_from_slice(&kind.encoded().to_le_bytes());
    }
    bytes.extend_from_slice(&descriptor.schema_version().to_le_bytes());
    BuildDigest::of(&bytes)
}

fn bundle_section_identity_digest(descriptor: &SectionDescriptor) -> BuildDigest {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"arcweft-awfb-section-identity-v1\0");
    bytes.extend_from_slice(&descriptor.kind_code().encoded().to_le_bytes());
    bytes.extend_from_slice(&descriptor.schema_version().to_le_bytes());
    bytes.extend_from_slice(&descriptor.decoded_size().to_le_bytes());
    bytes.extend_from_slice(&descriptor.content_digest().as_bytes());
    bytes.push(u8::from(descriptor.required()));
    bytes.push(descriptor.residency().encoded());
    BuildDigest::of(&bytes)
}

fn full_build_resource_section_digest(view: &BundleView<'_>) -> BuildDigest {
    let mut descriptors = view
        .sections()
        .iter()
        .filter(|descriptor| {
            !matches!(
                descriptor.known_kind(),
                Some(
                    BundleSectionKind::ProgramBytecode
                        | BundleSectionKind::Entrypoints
                        | BundleSectionKind::AdapterRequirements
                )
            )
        })
        .collect::<Vec<_>>();
    descriptors.sort_by_key(|descriptor| descriptor.id());
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"arcweft-full-build-resource-sections-v1\0");
    for descriptor in descriptors {
        bytes.extend_from_slice(&descriptor.id().as_bytes());
        bytes.extend_from_slice(&bundle_section_identity_digest(descriptor).as_bytes());
    }
    BuildDigest::of(&bytes)
}

fn full_build_patch_compatibility_digest(view: &BundleView<'_>) -> BuildDigest {
    let mut descriptors = view.sections().iter().collect::<Vec<_>>();
    descriptors.sort_by_key(|descriptor| descriptor.id());
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"arcweft-full-build-patch-compatibility-v1\0");
    for descriptor in descriptors {
        bytes.extend_from_slice(&descriptor.id().as_bytes());
        bytes.extend_from_slice(&descriptor.kind_code().encoded().to_le_bytes());
        if let Some(kind) = descriptor.known_kind() {
            bytes.extend_from_slice(kind.patch_default_compatibility().label().as_bytes());
        }
        bytes.push(0);
        bytes.extend_from_slice(&descriptor.content_digest().as_bytes());
    }
    BuildDigest::of(&bytes)
}

fn full_build_bytecode_verifier_policy_digest() -> BuildDigest {
    BuildDigest::of(
        b"arcweft-full-build-bytecode-verifier-policy-v1:awbc-read-through:require_entrypoint=false",
    )
}

fn full_build_codegen_policy_digest(descriptor: &SectionDescriptor) -> BuildDigest {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"arcweft-full-build-codegen-policy-v1\0");
    bytes.extend_from_slice(b"product-awbc-lowerer-default\0");
    bytes.extend_from_slice(&bundle_section_schema_digest(descriptor).as_bytes());
    BuildDigest::of(&bytes)
}

fn full_build_product_options_digest(state: &ProjectCommandState) -> BuildDigest {
    let project = state.snapshot.project();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"arcweft-full-build-product-options-v1\0");
    bytes.extend_from_slice(project.package().as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(project.profile().as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(project.target_triple().as_bytes());
    bytes.push(0);
    for feature in project.target_features() {
        bytes.extend_from_slice(feature.as_bytes());
        bytes.push(0);
    }
    bytes.extend_from_slice(b"bundle-format=awfb\0include-space=asset\0");
    extend_build_digest(&mut bytes, project.adapter_environment_digest());
    extend_build_digest(&mut bytes, project.launch_profile_digest());
    extend_build_digest(&mut bytes, project.declared_environment_digest());
    if let Some(profile) = state.selection.profile() {
        bytes.extend_from_slice(b"selection=profile\0");
        bytes.extend_from_slice(profile.id().as_str().as_bytes());
    } else {
        bytes.extend_from_slice(b"selection=project-default\0");
    }
    BuildDigest::of(&bytes)
}

fn persistent_feature_set_digest(features: &[String]) -> BuildDigest {
    let mut features = features.to_vec();
    features.sort();
    features.dedup();
    BuildDigest::of(features.join("\0").as_bytes())
}

fn extend_build_digest(bytes: &mut Vec<u8>, digest: BuildDigest) {
    bytes.extend_from_slice(&digest.as_bytes());
}

fn read_cached_project_bundle(
    cache_root: &Path,
    key: ArtifactKey,
    expected_runtime_artifact: RuntimeArtifactFingerprint,
) -> Option<Vec<u8>> {
    let store = FilesystemCacheStore::new(cache_root);
    let bytes = match store.read_artifact(QueryKind::BundleIndex, key) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!(
                "warning: ignoring invalid cached project bundle under {}: {error}",
                cache_root.display()
            );
            return None;
        }
    };
    let bytes = bytes?;
    let engine_resource_types = arcweft_resource_model::registry::ResourceTypeRegistry::empty();
    let bundle = match ArcweftBundle::from_awfb_slice_with_resource_types(
        &bytes,
        &engine_resource_types,
    ) {
        Ok(bundle) => bundle,
        Err(error) => {
            eprintln!(
                "warning: ignoring cached project bundle with invalid AWFB bytes under {}: {error}",
                cache_root.display()
            );
            return None;
        }
    };
    if bundle.manifest.runtime.artifact_fingerprint != expected_runtime_artifact {
        eprintln!(
            "warning: ignoring cached project bundle with a foreign runtime artifact under {}",
            cache_root.display()
        );
        return None;
    }
    Some(bytes)
}

#[derive(Debug, thiserror::Error)]
enum RuntimePlanArtifactError {
    #[error(transparent)]
    Cache(#[from] CacheStoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    InvalidFingerprint(#[from] arcweft_core::effect::RuntimeIdentityDecodeError),
    #[error(
        "unsupported runtime-plan artifact schema {actual}, expected {RUNTIME_PLAN_ARTIFACT_SCHEMA_VERSION}"
    )]
    UnsupportedSchema { actual: u32 },
    #[error("runtime-plan fingerprint {actual:?} differs from cache key {expected:?}")]
    FingerprintMismatch {
        expected: RuntimeArtifactFingerprint,
        actual: RuntimeArtifactFingerprint,
    },
}

impl RuntimePlanArtifactEnvelope {
    fn for_key(key: RuntimePlanArtifactKey) -> Result<Self, RuntimePlanArtifactError> {
        Ok(Self {
            schema_version: RUNTIME_PLAN_ARTIFACT_SCHEMA_VERSION,
            artifact_fingerprint: runtime_artifact_fingerprint(key)?,
        })
    }

    fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec_pretty(self)
    }

    fn read(
        store: &FilesystemCacheStore,
        key: RuntimePlanArtifactKey,
    ) -> Result<Option<Self>, RuntimePlanArtifactError> {
        store
            .read_artifact(QueryKind::RuntimePlan, key.artifact_key())?
            .map(|bytes| Self::decode(key, &bytes))
            .transpose()
    }

    fn decode(key: RuntimePlanArtifactKey, bytes: &[u8]) -> Result<Self, RuntimePlanArtifactError> {
        let receipt: Self = serde_json::from_slice(bytes)?;
        if receipt.schema_version != RUNTIME_PLAN_ARTIFACT_SCHEMA_VERSION {
            return Err(RuntimePlanArtifactError::UnsupportedSchema {
                actual: receipt.schema_version,
            });
        }
        let expected = runtime_artifact_fingerprint(key)?;
        if receipt.artifact_fingerprint != expected {
            return Err(RuntimePlanArtifactError::FingerprintMismatch {
                expected,
                actual: receipt.artifact_fingerprint,
            });
        }
        Ok(receipt)
    }
}

/// Watch paths notify the CLI about potential changes. The key is derived
/// from the accepted compilation, the selected topology and the captured files.
/// A concurrent edit must not relabel an earlier compilation with newer bytes.
fn project_build_input_digest(
    state: &ProjectCommandState,
    runtime_plan: RuntimePlanArtifactKey,
    files: &[BundleVirtualFile],
) -> BuildDigest {
    let mut bytes = b"arcweft-full-build-input-v1\0".to_vec();
    extend_build_digest(&mut bytes, runtime_plan.digest());
    extend_build_digest(&mut bytes, full_build_product_options_digest(state));
    for module in state.loaded.sources().modules() {
        bytes.extend_from_slice(b"module\0");
        let id = module.document().identity().id();
        extend_build_digest(&mut bytes, BuildDigest::of(id.as_str().as_bytes()));
    }
    if let Some(topology) = state.selection.profile_topology() {
        bytes.extend_from_slice(b"profile\0");
        bytes.extend_from_slice(topology.source_documents_revision().as_bytes());
        for resource in topology.resources() {
            if let Some(binary) = resource.binary_resource() {
                bytes.extend_from_slice(b"binary\0");
                let id = resource.id();
                let package = id
                    .owner()
                    .package_id()
                    .unwrap_or(state.snapshot.project().package());
                extend_build_digest(&mut bytes, BuildDigest::of(package.as_bytes()));
                extend_build_digest(&mut bytes, BuildDigest::of(id.path().as_str().as_bytes()));
                extend_build_digest(&mut bytes, binary.digest());
            }
        }
    }
    for file in files {
        bytes.extend_from_slice(b"virtual-file\0");
        extend_build_digest(&mut bytes, BuildDigest::of(file.space.as_str().as_bytes()));
        extend_build_digest(&mut bytes, BuildDigest::of(file.path.as_bytes()));
        extend_build_digest(&mut bytes, BuildDigest::of(&file.bytes));
    }
    BuildDigest::of(&bytes)
}

fn store_project_build_cache_artifacts(
    inputs: &ProjectBuildCacheInputs<'_>,
) -> Result<Vec<ProjectBuildCacheRecordReport>, ExitCode> {
    let package = inputs.state.loaded.sources().package().id.as_str();
    let store = FilesystemCacheStore::new(inputs.cache_root);
    let _lock = store.lock_package(package).map_err(|error| {
        eprintln!(
            "error: failed to acquire build cache lock under {}: {error}",
            inputs.cache_root.display()
        );
        ExitCode::FAILURE
    })?;
    let metadata_bytes = serde_json::to_vec_pretty(inputs.report).map_err(|error| {
        eprintln!("error: failed to encode project metadata for cache: {error}");
        ExitCode::FAILURE
    })?;
    let snapshot_bytes = serde_json::to_vec_pretty(inputs.snapshot).map_err(|error| {
        eprintln!("error: failed to encode build snapshot for cache: {error}");
        ExitCode::FAILURE
    })?;
    let runtime_plan_key =
        runtime_plan_artifact_key(&inputs.state.snapshot, &inputs.state.compiled);
    let runtime_plan_cache_hit = match RuntimePlanArtifactEnvelope::read(&store, runtime_plan_key) {
        Ok(cached) => cached.is_some(),
        Err(error) => {
            eprintln!(
                "warning: ignoring invalid cached runtime plan under {}: {error}",
                inputs.cache_root.display()
            );
            false
        }
    };
    [
        (
            QueryKind::TypeCheck,
            ArtifactKind::TypeCheckReport,
            "project-metadata",
            metadata_bytes.as_slice(),
        ),
        (
            QueryKind::RuntimePlan,
            ArtifactKind::RuntimePlan,
            "runtime-plan",
            inputs.plan_bytes,
        ),
        (
            QueryKind::LinkPlan,
            ArtifactKind::LinkPlan,
            "build-snapshot",
            snapshot_bytes.as_slice(),
        ),
        (
            QueryKind::BundleIndex,
            ArtifactKind::BundleIndex,
            "program-awfb",
            inputs.bundle_bytes,
        ),
    ]
    .into_iter()
    .map(|(query, artifact_kind, logical_item, bytes)| {
        let key = if query == QueryKind::RuntimePlan {
            runtime_plan_key.artifact_key()
        } else {
            project_build_artifact_key(
                inputs.state,
                query,
                artifact_kind,
                logical_item,
                inputs.build_input_digest,
            )
        };
        let record = store
            .store_artifact_with_logical_item(query, key, artifact_kind, Some(logical_item), bytes)
            .map_err(|error| {
                eprintln!(
                    "error: failed to store build cache artifact `{logical_item}` under {}: {error}",
                    inputs.cache_root.display()
                );
                ExitCode::FAILURE
            })?;
        Ok(ProjectBuildCacheRecordReport {
            query,
            artifact_kind,
            logical_item: logical_item.to_owned(),
            status: if inputs.hit_bundle_key == Some(key)
                || (query == QueryKind::RuntimePlan && runtime_plan_cache_hit)
            {
                "hit"
            } else {
                "stored"
            },
            key: key.to_string(),
            object_digest: record.object_digest().to_string(),
            reuse_evidence: None,
        })
    })
    .collect()
}

fn store_persistent_query_write_through(
    state: &ProjectCommandState,
    snapshot: &BuildSnapshot,
    cache_root: &Path,
    persistent_artifacts: &FullBuildPersistentArtifactContext,
) -> Result<PersistentQueryWriteThroughResult, ExitCode> {
    let sources = state.loaded.sources();
    let package = sources.package().id.as_str();
    let store = FilesystemCacheStore::new(cache_root);
    let _lock = store.lock_package(package).map_err(|error| {
        eprintln!(
            "error: failed to acquire persistent query cache lock under {}: {error}",
            cache_root.display()
        );
        ExitCode::FAILURE
    })?;
    let incremental = sources.build().incremental;
    let mut result = PersistentQueryWriteThroughResult {
        queries: Vec::new(),
        reports: Vec::new(),
    };
    let context = PersistentQueryWriteContext {
        state,
        snapshot,
        cache_root,
        store: &store,
        incremental,
        persistent_artifacts,
    };

    for source in sources.modules() {
        context.write_source(source, &mut result)?;
    }

    Ok(result)
}

impl PersistentQueryWriteContext<'_> {
    fn write_source(
        &self,
        source: &ProjectSourceFile,
        result: &mut PersistentQueryWriteThroughResult,
    ) -> Result<(), ExitCode> {
        let compiled = self
            .state
            .compiled
            .analysis_lease()
            .modules()
            .iter()
            .find(|module| module.module() == source.module())
            .expect("compiled project contains every loaded source module");
        let unit_cache_status = module_compile_cache_status(self.state, source);
        for kind in [
            CompilerObjectKind::ParsedSyntax,
            CompilerObjectKind::InterfaceSummary,
            CompilerObjectKind::HirBody,
            CompilerObjectKind::TypecheckGate,
            CompilerObjectKind::BytecodeUnit,
            CompilerObjectKind::LinkPlan,
        ] {
            if let Some(item) = self.write_item(source, compiled, kind)? {
                result.queries.push(commit_persistent_query_item(
                    self.store,
                    self.cache_root,
                    self.incremental,
                    unit_cache_status,
                    item,
                    &mut result.reports,
                )?);
            }
        }
        Ok(())
    }

    fn write_item(
        &self,
        source: &ProjectSourceFile,
        compiled: &CompiledProjectModule,
        kind: CompilerObjectKind,
    ) -> Result<Option<PersistentQueryWriteItem>, ExitCode> {
        let Some(query) = kind.safe_read_through_query_kind() else {
            return Ok(None);
        };
        let state = self.state;
        let snapshot = self.snapshot;
        let logical_item = persistent_query_logical_item(kind, source);
        let dependency_interface_digests = if matches!(
            kind,
            CompilerObjectKind::InterfaceSummary
                | CompilerObjectKind::HirBody
                | CompilerObjectKind::TypecheckGate
                | CompilerObjectKind::BytecodeUnit
                | CompilerObjectKind::LinkPlan
        ) {
            dependency_interface_digests(state, source)
        } else {
            Vec::new()
        };
        let dependency_body_digests = if matches!(
            kind,
            CompilerObjectKind::BytecodeUnit | CompilerObjectKind::LinkPlan
        ) {
            dependency_body_digests(state, source)
        } else {
            Vec::new()
        };
        let query_options_digest = persistent_query_options_digest(query);
        let object_key = CompilerObjectKey {
            kind,
            compiler: persistent_compiler_identity(snapshot),
            source_digest: BuildDigest::from(source.source_revision()),
            query_options_digest,
            dependency_interface_digests: dependency_interface_digests.clone(),
            dependency_body_digests: dependency_body_digests.clone(),
            environment_digest: snapshot.project().adapter_environment_digest(),
        }
        .canonicalized();
        let artifact_key = persistent_query_artifact_key(
            snapshot,
            query,
            &logical_item,
            object_key.source_digest,
            dependency_interface_digests,
            dependency_body_digests,
            query_options_digest,
        );
        let payload = self.payload(kind, &object_key, source, compiled)?;
        let object_digest = persistent_query_object_digest(&object_key, payload.clone())?;
        let module_label = source.module().to_string();
        let expected_link_descriptor =
            self.persistent_artifacts
                .expected_link_descriptor(kind, &module_label, &object_key);
        let reuse_evidence = self
            .persistent_artifacts
            .reuse_evidence(kind, &module_label);
        Ok(Some(PersistentQueryWriteItem {
            query,
            artifact_key,
            object_key,
            logical_item,
            payload,
            object_digest,
            expected_link_descriptor,
            reuse_evidence,
        }))
    }

    fn payload(
        &self,
        kind: CompilerObjectKind,
        object_key: &CompilerObjectKey,
        source: &ProjectSourceFile,
        compiled: &CompiledProjectModule,
    ) -> Result<CompilerObjectPayload, ExitCode> {
        let parsed = compiled.parsed();
        let module_label = source.module().to_string();
        match kind {
            CompilerObjectKind::ParsedSyntax => {
                let source_label = self
                    .state
                    .loaded
                    .sources()
                    .authored_source_path(source.module())
                    .map_err(report_source_path_error)?;
                parsed_syntax_payload(&ParsedSyntaxFactsInput {
                    key: object_key,
                    source_label: source_label.as_str(),
                    parsed,
                })
            }
            CompilerObjectKind::HirBody => hir_body_payload(&HirBodyFactsInput {
                key: object_key,
                module: &module_label,
                parsed,
                hir: compiled.hir(),
            }),
            CompilerObjectKind::InterfaceSummary => {
                interface_summary_payload(&InterfaceSummaryFactsInput {
                    key: object_key,
                    module: &module_label,
                    parsed,
                    hir: compiled.hir(),
                })
            }
            CompilerObjectKind::TypecheckGate => {
                typecheck_gate_payload_for_query(object_key, &module_label, compiled, parsed)
            }
            CompilerObjectKind::BytecodeUnit => bytecode_unit_payload_for_query(
                object_key,
                &module_label,
                compiled,
                parsed,
                self.persistent_artifacts,
            ),
            CompilerObjectKind::LinkPlan => link_plan_payload_for_query(
                object_key,
                &module_label,
                parsed,
                self.persistent_artifacts,
            ),
            CompilerObjectKind::LineTaskEvidence | CompilerObjectKind::RuntimePlanUnit => {
                unreachable!("safe query kind list is exhaustive")
            }
        }
        .map_err(|error| {
            eprintln!(
                "error: failed to build persistent query payload `{}`: {error}",
                persistent_query_logical_item(kind, source)
            );
            ExitCode::FAILURE
        })
    }
}

fn typecheck_gate_payload_for_query(
    object_key: &CompilerObjectKey,
    module_label: &str,
    compiled: &CompiledProjectModule,
    parsed: &ParsedSource,
) -> Result<CompilerObjectPayload, PersistentFactsError> {
    let (interface_summary, hir_body) =
        interface_and_hir_sibling_objects(object_key, module_label, compiled, parsed)?;
    typecheck_gate_payload(&TypecheckGateFactsInput {
        key: object_key,
        module: module_label,
        parsed,
        interface_summary: &interface_summary,
        hir_body: &hir_body,
    })
}

fn bytecode_unit_payload_for_query(
    object_key: &CompilerObjectKey,
    module_label: &str,
    compiled: &CompiledProjectModule,
    parsed: &ParsedSource,
    persistent_artifacts: &FullBuildPersistentArtifactContext,
) -> Result<CompilerObjectPayload, PersistentFactsError> {
    let (interface_summary, hir_body) =
        interface_and_hir_sibling_objects(object_key, module_label, compiled, parsed)?;
    let typecheck_key = sibling_persistent_object_key(
        object_key,
        CompilerObjectKind::TypecheckGate,
        QueryKind::TypeCheck,
    );
    let typecheck_gate = typecheck_gate_object(&TypecheckGateFactsInput {
        key: &typecheck_key,
        module: module_label,
        parsed,
        interface_summary: &interface_summary,
        hir_body: &hir_body,
    })?;
    if let Some(actual) = persistent_artifacts.bytecode_unit(module_label) {
        return actual_bytecode_unit_payload(&ActualBytecodeUnitFactsInput {
            key: object_key,
            module: module_label,
            parsed,
            hir_body: &hir_body,
            typecheck_gate: &typecheck_gate,
            runtime_plan_unit_digest: actual.runtime_plan_unit_digest,
            canonical_awbc_bytes: &actual.canonical_awbc_bytes,
            awbc_schema_digest: actual.awbc_schema_digest,
            verifier_policy_digest: actual.verifier_policy_digest,
            codegen_policy_digest: actual.codegen_policy_digest,
            target_profile_digest: object_key.query_options_digest,
            feature_set_digest: persistent_feature_set_digest(
                &object_key.compiler.enabled_features,
            ),
            relocation_import_table_digest: actual.relocation_import_table_digest,
        });
    }
    bytecode_unit_payload(&BytecodeUnitFactsInput {
        key: object_key,
        module: module_label,
        parsed,
        hir_body: &hir_body,
        typecheck_gate: &typecheck_gate,
    })
}

fn link_plan_payload_for_query(
    object_key: &CompilerObjectKey,
    module_label: &str,
    parsed: &ParsedSource,
    persistent_artifacts: &FullBuildPersistentArtifactContext,
) -> Result<CompilerObjectPayload, PersistentFactsError> {
    if let Some(actual) = persistent_artifacts.link_plan(module_label) {
        return actual_link_plan_payload(&ActualLinkPlanFactsInput {
            key: object_key,
            package: &actual.package,
            parsed,
            ordered_unit_identities: actual.ordered_unit_identities.clone(),
            entrypoint_digest: actual.entrypoint_digest,
            resource_section_digest: actual.resource_section_digest,
            adapter_requirements_digest: actual.adapter_requirements_digest,
            patch_compatibility_digest: actual.patch_compatibility_digest,
            product_build_options_digest: actual.product_build_options_digest,
        });
    }
    link_plan_payload(&LinkPlanFactsInput {
        key: object_key,
        package: module_label,
        parsed,
        ordered_unit_digests: vec![NamedDigest::new(
            module_label.to_owned(),
            BytecodeUnitObject::conservative_canonical_bytecode_digest(),
        )],
        product_build_options_digest: persistent_query_options_digest(QueryKind::LinkPlan),
    })
}

fn interface_and_hir_sibling_objects(
    object_key: &CompilerObjectKey,
    module_label: &str,
    compiled: &CompiledProjectModule,
    parsed: &ParsedSource,
) -> Result<(InterfaceSummaryObject, HirBodyObject), PersistentFactsError> {
    let interface_key = sibling_persistent_object_key(
        object_key,
        CompilerObjectKind::InterfaceSummary,
        QueryKind::Interface,
    );
    let hir_key =
        sibling_persistent_object_key(object_key, CompilerObjectKind::HirBody, QueryKind::HirBody);
    let interface_summary = interface_summary_object(&InterfaceSummaryFactsInput {
        key: &interface_key,
        module: module_label,
        parsed,
        hir: compiled.hir(),
    })?;
    let hir_body = hir_body_object(&HirBodyFactsInput {
        key: &hir_key,
        module: module_label,
        parsed,
        hir: compiled.hir(),
    })?;
    Ok((interface_summary, hir_body))
}

fn sibling_persistent_object_key(
    source: &CompilerObjectKey,
    kind: CompilerObjectKind,
    query: QueryKind,
) -> CompilerObjectKey {
    CompilerObjectKey {
        kind,
        compiler: source.compiler.clone(),
        source_digest: source.source_digest,
        query_options_digest: persistent_query_options_digest(query),
        dependency_interface_digests: source.dependency_interface_digests.clone(),
        dependency_body_digests: source.dependency_body_digests.clone(),
        environment_digest: source.environment_digest,
    }
    .canonicalized()
}

fn commit_persistent_query_item(
    store: &FilesystemCacheStore,
    cache_root: &Path,
    incremental: bool,
    unit_cache_status: ProjectCompileCacheStatus,
    item: PersistentQueryWriteItem,
    reports: &mut Vec<ProjectBuildCacheRecordReport>,
) -> Result<QuerySnapshot, ExitCode> {
    let (status, written_digest) = if incremental {
        let mut read_request =
            PersistentQueryReadRequest::new(item.query, item.artifact_key, item.object_key.clone());
        if let Some(descriptor) = item.expected_link_descriptor.clone() {
            read_request = read_request.with_expected_link_descriptor(descriptor);
        }
        let read = store.read_persistent_query(&read_request);
        let status = persistent_query_status_after_read(
            &read,
            item.object_key.kind,
            unit_cache_status,
            item.reuse_evidence.as_ref(),
        );
        let receipt = store
            .write_persistent_query(&PersistentQueryWriteRequest::new(
                item.query,
                item.artifact_key,
                item.object_key,
                item.logical_item.clone(),
                item.payload,
            ))
            .map_err(|error| {
                eprintln!(
                    "error: failed to write persistent query object `{}` under {}: {error}",
                    item.logical_item,
                    cache_root.display()
                );
                ExitCode::FAILURE
            })?;
        reports.push(ProjectBuildCacheRecordReport {
            query: item.query,
            artifact_kind: receipt.artifact_kind,
            logical_item: item.logical_item,
            status: status.as_str(),
            key: item.artifact_key.to_string(),
            object_digest: receipt.object_digest.to_string(),
            reuse_evidence: item.reuse_evidence,
        });
        (status, receipt.object_digest)
    } else {
        (
            CacheRecordStatus::Rebuilt {
                reason: InvalidationReason::OptionsChanged,
            },
            item.object_digest,
        )
    };
    Ok(QuerySnapshot::new(
        item.query,
        item.artifact_key,
        written_digest,
        status,
    ))
}

fn persistent_query_status_after_read(
    read: &PersistentQueryReadOutcome,
    object_kind: CompilerObjectKind,
    unit_cache_status: ProjectCompileCacheStatus,
    reuse_evidence: Option<&ProjectBuildPersistentReuseEvidence>,
) -> CacheRecordStatus {
    let read_status = read.cache_record_status();
    if unit_cache_status.is_hit() && persistent_read_status_did_not_feed_build(&read_status) {
        return persistent_query_status_from_unit_cache_hit(object_kind, reuse_evidence);
    }

    match read_status {
        CacheRecordStatus::Hit
            if reuse_evidence
                .is_some_and(ProjectBuildPersistentReuseEvidence::is_actual_reusable) =>
        {
            CacheRecordStatus::Hit
        }
        CacheRecordStatus::Hit => {
            let policy = reuse_evidence
                .and_then(|evidence| match evidence {
                    ProjectBuildPersistentReuseEvidence::Conservative { reason, .. } => {
                        Some(reason.policy())
                    }
                    ProjectBuildPersistentReuseEvidence::ActualReusable { .. } => None,
                })
                .unwrap_or("full_build_shadow_validation_rebuilt_after_persistent_read_through");
            CacheRecordStatus::HitThenRebuilt {
                reason: InvalidationReason::ConservativeInvalidation {
                    policy: policy.to_owned(),
                },
            }
        }
        CacheRecordStatus::HitThenRebuilt { reason } => {
            CacheRecordStatus::HitThenRebuilt { reason }
        }
        CacheRecordStatus::Miss { reason } | CacheRecordStatus::Rebuilt { reason } => {
            CacheRecordStatus::Rebuilt { reason }
        }
        CacheRecordStatus::Stored => CacheRecordStatus::Stored,
    }
}

fn persistent_read_status_did_not_feed_build(status: &CacheRecordStatus) -> bool {
    matches!(
        status,
        CacheRecordStatus::Miss { .. } | CacheRecordStatus::Rebuilt { .. }
    )
}

fn persistent_query_status_from_unit_cache_hit(
    object_kind: CompilerObjectKind,
    reuse_evidence: Option<&ProjectBuildPersistentReuseEvidence>,
) -> CacheRecordStatus {
    if reuse_evidence.is_some_and(ProjectBuildPersistentReuseEvidence::is_actual_reusable) {
        return CacheRecordStatus::Hit;
    }

    let policy = reuse_evidence
        .and_then(|evidence| match evidence {
            ProjectBuildPersistentReuseEvidence::Conservative { reason, .. } => {
                Some(reason.policy())
            }
            ProjectBuildPersistentReuseEvidence::ActualReusable { .. } => None,
        })
        .or_else(|| object_kind.conservative_read_through_policy());

    if let Some(policy) = policy {
        CacheRecordStatus::HitThenRebuilt {
            reason: InvalidationReason::ConservativeInvalidation {
                policy: policy.to_owned(),
            },
        }
    } else {
        CacheRecordStatus::Hit
    }
}

fn persistent_query_object_digest(
    object_key: &CompilerObjectKey,
    payload: arcweft_project::persistent_object::CompilerObjectPayload,
) -> Result<BuildDigest, ExitCode> {
    let envelope = AwboEnvelope::new(object_key, payload).map_err(|error| {
        eprintln!("error: failed to build persistent query envelope: {error}");
        ExitCode::FAILURE
    })?;
    let bytes = envelope.encode().map_err(|error| {
        eprintln!("error: failed to encode persistent query envelope: {error}");
        ExitCode::FAILURE
    })?;
    Ok(BuildDigest::of(&bytes))
}

fn persistent_query_artifact_key(
    snapshot: &BuildSnapshot,
    query: QueryKind,
    logical_item: &str,
    source_digest: BuildDigest,
    dependency_interface_digests: Vec<NamedDigest>,
    dependency_body_digests: Vec<NamedDigest>,
    query_options_digest: BuildDigest,
) -> ArtifactKey {
    let project = snapshot.project();
    ArtifactKey::derive(&ArtifactKeyInput {
        compiler_build_id: project.compiler_build_id().to_owned(),
        query,
        artifact_kind: query.artifact_kind(),
        target_triple: project.target_triple().to_owned(),
        target_features: project.target_features().to_vec(),
        profile: project.profile().to_owned(),
        package: project.package().to_owned(),
        logical_item: logical_item.to_owned(),
        source_digest,
        dependency_interface_digests,
        dependency_body_digests,
        adapter_environment_digest: project.adapter_environment_digest(),
        launch_profile_digest: project.launch_profile_digest(),
        declared_environment_digest: project.declared_environment_digest(),
        format_options_digest: query_options_digest,
    })
}

fn persistent_compiler_identity(snapshot: &BuildSnapshot) -> CompilerBuildIdentity {
    CompilerBuildIdentity {
        package_version: env!("CARGO_PKG_VERSION").to_owned(),
        git_commit: option_env!("VERGEN_GIT_SHA")
            .or(option_env!("GIT_COMMIT_HASH"))
            .unwrap_or(snapshot.project().compiler_build_id())
            .to_owned(),
        rustc: option_env!("RUSTC_VERSION")
            .unwrap_or("rustc-unknown")
            .to_owned(),
        target: snapshot.project().target_triple().to_owned(),
        enabled_features: snapshot.project().target_features().to_vec(),
    }
    .canonicalized()
}

fn persistent_query_options_digest(query: QueryKind) -> BuildDigest {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"arcweft-persistent-query-options-v1\0");
    bytes.extend_from_slice(query.cache_namespace().as_bytes());
    BuildDigest::of(&bytes)
}

fn persistent_query_logical_item(kind: CompilerObjectKind, source: &ProjectSourceFile) -> String {
    format!("{}:{}", kind.cache_namespace(), source.module())
}

fn dependency_interface_digests(
    state: &ProjectCommandState,
    source: &ProjectSourceFile,
) -> Vec<NamedDigest> {
    source
        .dependencies()
        .iter()
        .map(|dependency| {
            let module = dependency.target();
            let digest = state
                .snapshot
                .modules()
                .iter()
                .find(|entry| entry.module() == module.to_string())
                .expect("snapshot contains dependency module fingerprint")
                .interface_digest();
            NamedDigest::new(module.to_string(), digest)
        })
        .collect()
}

fn dependency_body_digests(
    state: &ProjectCommandState,
    source: &ProjectSourceFile,
) -> Vec<NamedDigest> {
    source
        .dependencies()
        .iter()
        .map(|dependency| {
            let module = dependency.target();
            let digest = state
                .snapshot
                .modules()
                .iter()
                .find(|entry| entry.module() == module.to_string())
                .expect("snapshot contains dependency module fingerprint")
                .body_digest();
            NamedDigest::new(module.to_string(), digest)
        })
        .collect()
}

fn module_compile_cache_status(
    state: &ProjectCommandState,
    source: &ProjectSourceFile,
) -> ProjectCompileCacheStatus {
    let unit_id = state
        .loaded
        .sources()
        .graph()
        .unit_for_module(source.module())
        .expect("loaded module belongs to a compile unit");
    state
        .compiled
        .analysis_lease()
        .compile_units()
        .iter()
        .find(|unit| unit.id() == unit_id)
        .expect("compiled project records every compile unit")
        .cache_status()
}

fn project_build_artifact_key(
    state: &ProjectCommandState,
    query: QueryKind,
    artifact_kind: ArtifactKind,
    logical_item: &str,
    build_input_digest: BuildDigest,
) -> ArtifactKey {
    let project = state.snapshot.project();
    let modules = state.snapshot.modules();
    ArtifactKey::derive(&ArtifactKeyInput {
        compiler_build_id: project.compiler_build_id().to_owned(),
        query,
        artifact_kind,
        target_triple: project.target_triple().to_owned(),
        target_features: project.target_features().to_vec(),
        profile: project.profile().to_owned(),
        package: project.package().to_owned(),
        logical_item: logical_item.to_owned(),
        source_digest: build_input_digest,
        dependency_interface_digests: modules
            .iter()
            .map(|module| NamedDigest::new(module.module(), module.interface_digest()))
            .collect(),
        dependency_body_digests: modules
            .iter()
            .map(|module| NamedDigest::new(module.module(), module.body_digest()))
            .collect(),
        adapter_environment_digest: project.adapter_environment_digest(),
        launch_profile_digest: project.launch_profile_digest(),
        declared_environment_digest: project.declared_environment_digest(),
        format_options_digest: BuildDigest::of(query.cache_namespace().as_bytes()),
    })
}

fn write_project_build_patch_from_base(
    base: &Path,
    next_bytes: &[u8],
    target_root: &Path,
    package: &str,
) -> Result<PathBuf, ExitCode> {
    let base_bytes = fs::read(base).map_err(|error| {
        eprintln!(
            "error: failed to read patch base bundle {}: {error}",
            base.display()
        );
        ExitCode::FAILURE
    })?;
    let artifact = build_patch_bundle_artifact_from_awfb_bytes(&base_bytes, next_bytes)?;
    write_project_build_patch_artifact(target_root, package, &artifact)
}

fn write_project_build_patch_artifact(
    target_root: &Path,
    package: &str,
    artifact: &BundlePatchArtifact,
) -> Result<PathBuf, ExitCode> {
    let patch_output = project_build_patch_output_path(target_root, package, artifact);
    let patch_bytes = encode_patch_bundle(artifact).map_err(|error| {
        eprintln!("error: failed to encode build patch bundle: {error}");
        ExitCode::FAILURE
    })?;
    write_patch_bundle_artifact(&patch_output, patch_bytes)?;
    Ok(patch_output)
}

fn project_build_patch_output_path(
    target_root: &Path,
    package: &str,
    artifact: &BundlePatchArtifact,
) -> PathBuf {
    target_root.join("patches").join(format!(
        "{package}-{}-{}.awfb",
        artifact.manifest.base_content_root, artifact.manifest.target_content_root
    ))
}

fn project_build_watch_loop(
    options: &ProjectBuildOptions,
    mode: ProjectBuildMode,
    target_root: &Path,
    initial_state: ProjectCommandState,
    initial_snapshot: BuildSnapshot,
    mut base_bytes: Vec<u8>,
    compile_cache: &mut InMemoryProjectCompileCache,
) -> Result<(), ExitCode> {
    let session = Arc::clone(&initial_state.session);
    let mut selection = initial_state.selection;
    let mut base_snapshot = initial_snapshot;
    let mut inputs = watch_inputs(&selection)?;
    println!(
        "watch: tracking {} input(s) under {}",
        inputs.len(),
        target_root.display()
    );
    let max_iterations = (options.watch_iterations > 0).then_some(options.watch_iterations);
    let mut iterations = 0_usize;
    loop {
        if max_iterations.is_some_and(|max| iterations >= max) {
            return Ok(());
        }
        iterations += 1;
        thread::sleep(Duration::from_millis(options.watch_poll_ms));
        if let Err(code) = selection.refresh() {
            eprintln!("watch: project reload failed; keeping previous bundle active");
            if max_iterations.is_some() {
                return Err(code);
            }
            continue;
        }
        let next_inputs = watch_inputs(&selection)?;
        if next_inputs == inputs {
            continue;
        }
        match ProjectCompileRequest::new(&options.profile, mode.verification_mode(), options.json)
            .compile_in_session(compile_cache, Arc::clone(&session), Some(selection.clone()))
        {
            Ok(next_state) => {
                let report = ProjectCommandReport::from_state(&next_state)?;
                if report.status != "ok" {
                    emit_verification_diagnostics(
                        &next_state.source_document,
                        &next_state.verification,
                    );
                    eprintln!("watch: rebuild failed verification; keeping previous bundle active");
                    if max_iterations.is_some() {
                        return Err(ExitCode::FAILURE);
                    }
                    continue;
                }
                let artifacts = write_project_build_artifacts(&next_state, &report, target_root)?;
                let module_invalidations = artifacts
                    .snapshot
                    .module_invalidations_since(&base_snapshot);
                let query_invalidations = artifacts
                    .snapshot
                    .query_invalidations_since(&base_snapshot)
                    .into_iter()
                    .filter(|invalidation| !invalidation.reason().is_reusable())
                    .count();
                let compile_unit_hits = next_state
                    .compiled
                    .analysis_lease()
                    .compile_units()
                    .iter()
                    .filter(|unit| unit.cache_status().is_hit())
                    .count();
                let patch_artifact = build_patch_bundle_artifact_from_awfb_bytes(
                    &base_bytes,
                    &artifacts.bundle_bytes,
                )?;
                let package = next_state.loaded.sources().package().id.as_str();
                let patch_output =
                    write_project_build_patch_artifact(target_root, package, &patch_artifact)?;
                println!(
                    "watch: patch {} ({} operation(s), compatibility={}, modules_changed={}, queries_invalidated={}, compile_unit_hits={}, cache_records={})",
                    patch_output.display(),
                    patch_artifact.plan.operations.len(),
                    patch_artifact.manifest.compatibility.label(),
                    module_invalidations.len(),
                    query_invalidations,
                    compile_unit_hits,
                    artifacts.cache_records.len()
                );
                base_bytes = artifacts.bundle_bytes;
                base_snapshot = artifacts.snapshot.clone();
                selection = next_state.selection;
                inputs = next_inputs;
            }
            Err(code) => {
                eprintln!("watch: rebuild failed; keeping previous bundle active");
                if max_iterations.is_some() {
                    return Err(code);
                }
            }
        }
    }
}

pub(super) fn compile_command(options: &CompileOptions) -> Result<(), ExitCode> {
    let selection = SourceSelection::Direct {
        path: options.input.clone(),
    };
    let progress = CliProgress::new(!options.json);
    let checked = progress.run(CliProgressStatus::Checking, options.input.display(), || {
        load_and_check_selection(
            &selection,
            None,
            ProjectDiagnosticOutput::for_json(options.json),
        )
    })?;
    let verification = progress.run(
        CliProgressStatus::Verifying,
        options.input.display(),
        || {
            Ok(compiled_verification_report(
                &checked.compiled,
                VerificationPolicy {
                    mode: VerificationMode::Dev,
                    backend: BackendKind::Emit,
                    allow_trusted_proofs: true,
                },
            ))
        },
    )?;
    require_verification(
        &verification,
        &checked.source_document,
        std::iter::once(checked.source_document.as_ref()),
        options.json,
    )?;

    let output = options
        .emit
        .output_path(&options.input, options.output.as_deref())
        .map_err(|message| {
            eprintln!("error: {message}");
            ExitCode::from(2)
        })?;
    match options.emit {
        CompileEmit::Check => {}
        CompileEmit::Hir => {
            let output_path = output.as_deref().expect("HIR emit has a default path");
            progress.run(CliProgressStatus::Writing, output_path.display(), || {
                write_text_artifact(
                    output_path,
                    &format_hir_project(checked.compiled.analysis_lease().hir_project()),
                )
            })?;
        }
        CompileEmit::Plan => {
            let plan = progress.run(CliProgressStatus::Compiling, "runtime plan", || {
                Ok::<_, ExitCode>(checked.runtime_plan().plan.clone())
            })?;
            let output_path = output.as_deref().expect("plan emit has a default path");
            progress.run(CliProgressStatus::Writing, output_path.display(), || {
                write_text_artifact(output_path, &format!("{plan:#?}\n"))
            })?;
        }
    }

    let report = CompileReport {
        status: "ok",
        input: options.input.display().to_string(),
        emit: options.emit.as_str(),
        output: output.as_ref().map(|path| path.display().to_string()),
        syntax_warnings: checked.syntax_warnings,
        flows: checked
            .compiled
            .analysis_lease()
            .hir_project()
            .view()
            .items()
            .filter(|item| item.item().family() == HirItemFamily::Flow)
            .count(),
        line_task_groups: checked.runtime_plan().plan.line_task_groups().len(),
        verifier_diagnostics: verification.diagnostics.len(),
        obligations: verification.obligations.len(),
        unsafe_audits: verification.unsafe_audit_count(),
        semantic: FinalSemanticProfileStats::from(
            checked.compiled.analysis_lease().final_analysis().as_ref(),
        ),
    };
    if options.json {
        print_json(&report)?;
    } else {
        println!(
            "ok: {} (emit={}, {} flow(s), {} line task group(s), {} warning(s), {} obligation(s))",
            options.input.display(),
            report.emit,
            report.flows,
            report.line_task_groups,
            report.syntax_warnings,
            report.obligations,
        );
        if let Some(output) = output {
            println!("  {}", output.display());
        }
    }
    Ok(())
}

/// A watch rebuild and an initial project check share the verification mode,
/// source selection and diagnostic transport chosen by the command.
struct ProjectCompileRequest<'a> {
    profile: &'a ProfileOptions,
    verification_mode: VerificationMode,
    diagnostics: ProjectDiagnosticOutput,
}

impl<'a> ProjectCompileRequest<'a> {
    const fn new(
        profile: &'a ProfileOptions,
        verification_mode: VerificationMode,
        json: bool,
    ) -> Self {
        Self {
            profile,
            verification_mode,
            diagnostics: ProjectDiagnosticOutput::for_json(json),
        }
    }

    fn compile(
        self,
        cache: &mut impl ProjectCompileCache,
    ) -> Result<ProjectCommandState, ExitCode> {
        let session = Arc::new(Mutex::new(ProjectCommandSession::try_new()?));
        self.compile_in_session(cache, session, None)
    }

    fn compile_in_session(
        self,
        compile_cache: &mut impl ProjectCompileCache,
        session: Arc<Mutex<ProjectCommandSession>>,
        previous_selection: Option<SourceSelection>,
    ) -> Result<ProjectCommandState, ExitCode> {
        let Self {
            profile,
            verification_mode,
            diagnostics,
        } = self;
        let (loaded, selection) = if let Some(selection) = previous_selection {
            let loaded = selection
                .loaded_project()
                .expect("project command selections retain their accepted loaded project")
                .clone();
            let mut guard = session.lock().map_err(|_| {
                eprintln!("error: project command session lock is poisoned");
                ExitCode::FAILURE
            })?;
            guard.previous = Some(loaded.clone());
            drop(guard);
            (loaded, selection)
        } else if profile.profile.is_some() {
            let selection = resolve_source_selection(None, profile)?;
            let loaded = selection
                .loaded_project()
                .expect("profile selections retain their accepted loaded project")
                .clone();
            (loaded, selection)
        } else {
            let mut guard = session.lock().map_err(|_| {
                eprintln!("error: project command session lock is poisoned");
                ExitCode::FAILURE
            })?;
            let loaded = load_project(profile, &mut guard)?;
            let selection = SourceSelection::from_loaded_project(
                loaded.clone(),
                Arc::clone(&guard.syntax),
                Arc::clone(&guard.compiler),
            );
            (loaded, selection)
        };
        let source_document = Arc::clone(
            loaded
                .module_document(loaded.sources().root_module().module())
                .expect("loaded projects retain their root source document"),
        );
        let semantic = semantic_context_for_selection(&selection, None)?;
        let context = if let Some(topology) = selection.profile_topology() {
            profile_project_compilation_context(topology, &semantic)?
        } else {
            project_compilation_context(&loaded, &selection, &semantic)?
        };
        let compiler = Arc::clone(
            selection
                .compiler_session()
                .expect("project command selections retain their compiler session"),
        );
        let compiled_project = {
            let mut session = compiler.lock().map_err(|_| {
                eprintln!("error: project compiler session lock is poisoned");
                ExitCode::FAILURE
            })?;
            compile_project_with_cache(
                &mut session,
                loaded.sources(),
                loaded.module_parsed_source_map(),
                &context,
                compile_cache,
            )
            .map_err(|error| diagnostics.emit(&error))?
        };
        let mut verification = compiled_verification_report(
            &compiled_project,
            VerificationPolicy {
                mode: verification_mode,
                backend: BackendKind::Emit,
                allow_trusted_proofs: verification_mode != VerificationMode::Release,
            },
        )
        .into_owned();
        append_release_dynamic_goto_diagnostics(
            &mut verification,
            &compiled_project,
            verification_mode,
        );
        let compiled_project = Arc::new(compiled_project);
        let snapshot = accepted_build_snapshot(&selection, loaded.sources(), &compiled_project);
        Ok(ProjectCommandState {
            session,
            loaded,
            selection,
            source_document,
            compiled: compiled_project,
            verification,
            snapshot,
        })
    }
}

fn append_release_dynamic_goto_diagnostics(
    verification: &mut VerificationReport,
    compiled: &CompiledProject,
    verification_mode: VerificationMode,
) {
    if verification_mode != VerificationMode::Release {
        return;
    }
    let index = compiled.analysis_lease().semantic_index();
    for (flow, summary) in index.flow_control_summaries() {
        let count = summary.dynamic_goto_count();
        if count == 0 {
            continue;
        }
        let identity = flow.canonical_key();
        verification.diagnostics.push(VerificationDiagnostic {
            id: format!("diagnostic.release.dynamic_goto.{identity}"),
            severity: Severity::Error,
            message: format!(
                "release build rejects {count} dynamic goto(s) in flow `{}`. Use static flow references or a finite manifest-backed set",
                flow.public_id().as_str()
            ),
            source: None,
            obligation: None,
            pending_owner: None,
            related_ids: vec![identity],
            actions: Vec::new(),
        });
    }
    verification
        .diagnostics
        .sort_by(|left, right| left.id.cmp(&right.id));
}

fn load_project(
    profile: &ProfileOptions,
    session: &mut ProjectCommandSession,
) -> Result<LoadedProject, ExitCode> {
    let explicit = profile.manifest.as_path();
    let manifest = if explicit.is_file() {
        explicit.to_path_buf()
    } else if explicit == Path::new("arcw.toml") {
        let current = env::current_dir().map_err(|error| {
            eprintln!("error: failed to resolve current directory: {error}");
            ExitCode::FAILURE
        })?;
        arcweft_project_loader::project::discover_manifest(&current)
            .map_err(|error| print_project_load_error(&error))?
    } else {
        explicit.to_path_buf()
    };
    let mut syntax = session.syntax.lock().map_err(|_| {
        eprintln!("error: project syntax session lock is poisoned");
        ExitCode::FAILURE
    })?;
    let loaded = if let Some(previous) = session
        .previous
        .as_ref()
        .filter(|previous| previous.sources().manifest_path() == manifest)
    {
        arcweft_project_loader::project::reload(&mut syntax, previous, &manifest)
    } else {
        arcweft_project_loader::project::load(&mut syntax, &manifest)
    }
    .map_err(|error| print_project_load_error(&error))?;
    drop(syntax);
    session.previous = Some(loaded.clone());
    Ok(loaded)
}

fn print_project_load_error(error: &ProjectLoadError) -> ExitCode {
    eprintln!("error: {error}");
    ExitCode::FAILURE
}

fn emit_verification_diagnostics(document: &SourceDocument, report: &VerificationReport) {
    let diagnostics = report.source_diagnostics(document);
    emit_diagnostics(document, &diagnostics);
}

fn status_result(status: &str) -> Result<(), ExitCode> {
    if status == "ok" {
        Ok(())
    } else {
        Err(ExitCode::FAILURE)
    }
}

fn write_json_file<T: Serialize>(path: &Path, value: &T) -> Result<(), ExitCode> {
    let json = serde_json::to_vec_pretty(value).map_err(|error| {
        eprintln!("error: failed to encode {}: {error}", path.display());
        ExitCode::FAILURE
    })?;
    fs::write(path, json).map_err(|error| {
        eprintln!("error: failed to write {}: {error}", path.display());
        ExitCode::FAILURE
    })
}

fn format_hir_project(project: &HirProject) -> String {
    let mut output = String::new();
    writeln!(
        output,
        "package={:?} database={:?}",
        project.package(),
        project.database_id()
    )
    .expect("writing final HIR metadata to a String cannot fail");
    let view = project.view();
    for item in view.items() {
        writeln!(
            output,
            "\nmodule={} item={:?}\n{:#?}",
            item.module_path(),
            item.id(),
            item.item()
        )
        .expect("writing final HIR item to a String cannot fail");
    }
    output
}

fn write_text_artifact(path: &Path, contents: &str) -> Result<(), ExitCode> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| {
            eprintln!("error: failed to create {}: {error}", parent.display());
            ExitCode::FAILURE
        })?;
    }
    fs::write(path, contents).map_err(|error| {
        eprintln!("error: failed to write {}: {error}", path.display());
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests;
