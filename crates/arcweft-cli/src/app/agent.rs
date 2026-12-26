use super::commands::{AgentCommand, AgentRagCommand, AgentScriptCommand};
use super::local_embedding::{
    DEFAULT_LOCAL_EMBEDDING_DIMENSIONS, DEFAULT_LOCAL_EMBEDDING_MODEL_ID,
    DEFAULT_LOCAL_EMBEDDING_MODEL_REVISION, MAX_LOCAL_EMBEDDING_DIMENSIONS,
    local_hash_query_embedding,
};
use super::project::ProfileOptions;
use super::runtime::options::CliRuntimeStepMode;
use super::runtime::parse::parse_runtime_binding_arg;
use super::shared::print_json;
use arcweft_agent_protocol::{
    artifact::RequiredEntity,
    ids::{AgentResourceUri, AgentRunId, PublicId as AgentPublicId, SessionId, StableHash},
    protocol::{
        ActionResult, AgentAction, AgentHostResponse, AgentProjectGraph, AgentSessionInfo,
        CaptureFormat, CaptureRequest, CaptureResult, ObservationEnvelope, ObserveRequest,
    },
    resource::{AgentResource, AgentResourceBody, AgentResourceKind},
    trace::{AgentTraceKind, AgentTraceRecord},
    value::AgentValue,
};
use arcweft_agent_runner::{
    config::{AgentControllerRunConfig, AgentControllerRunReport, AgentRunnerConfig},
    policy::{RuntimeAgentCapability, RuntimeAgentPolicy},
    runner::AgentRunner,
    session::{AgentSession, DisabledRagService},
};
use arcweft_bundle::{ArcweftBundle, BundleKind};
use arcweft_compiler::{agent, agent_project};
use arcweft_core::value::RuntimeBinding;
use arcweft_debug_model::{
    chunk::{
        ChunkId, ChunkSourceKind, DebugChunk, PrivacyClass, SourceAnchor as DebugSourceAnchor,
    },
    diagnostic::DebugDiagnostic,
    embedding::EmbeddingModelDescriptor,
    event::{DebugEvent, DebugEventKind},
    graph::{DebugGraphEdge, DebugGraphSymbol},
    rag::{RagContextItem, RagContextPack, RagQuery, SearchChannel},
    script::{DebugScriptRun, DebugScriptRunFinish, DebugScriptRunOutcome},
    session::{DebugSession, DebugSessionStatus},
    sink::DebugEventSink,
    source::DebugSourceFile,
};
use arcweft_debug_sqlite::store::DebugStore;
use arcweft_id::PublicId as SemaPublicId;
use arcweft_lang_sema::{
    project_index::{EntitySymbol, ProjectCallableSymbol, ProjectSemanticIndex},
    types::TypeKind,
};
use arcweft_runtime_host::NativeAdapterRegistrar;
use arcweft_source::SourceAnchor;
use clap::{Args, ValueEnum};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, path::Path};

#[cfg(feature = "native-capture")]
use super::project::{load_and_check_selection, resolve_source_selection};

#[cfg(feature = "native-capture")]
use arcweft_agent_protocol::image::AgentImageScope;
#[cfg(feature = "native-capture")]
use arcweft_core::engine::FlowFiberStatus;
#[cfg(feature = "native-capture")]
use arcweft_runtime_host::NativeTaskBridge;

pub(in crate::app) const AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH: u32 = 1280;
pub(in crate::app) const AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT: u32 = 720;
const AGENT_DEBUG_RUNTIME_STALE_AFTER_MILLIS: i64 = 24 * 60 * 60 * 1000;
const AGENT_DEBUG_RUNTIME_STALE_REASON: &str = "runtime_session_start";

#[derive(Args, Clone, Debug)]
pub(super) struct AgentObserveArgs {
    #[command(flatten)]
    options: AgentObserveOptions,
    #[arg(long, group = "capture_scope", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    view: Option<String>,
    #[arg(long, group = "capture_scope", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    layer: Option<String>,
    #[arg(long, group = "capture_scope", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    object: Option<String>,
}

#[cfg(feature = "native-capture")]
impl AgentObserveArgs {
    fn into_options(self) -> AgentObserveOptions {
        let scope = match (self.view, self.layer, self.object) {
            (None, None, None) => AgentImageScope::Viewport,
            (Some(id), None, None) => AgentImageScope::View { id },
            (None, Some(id), None) => AgentImageScope::Layer { id },
            (None, None, Some(id)) => AgentImageScope::Object { id },
            _ => unreachable!("clap enforces the exclusive capture scope group"),
        };
        AgentObserveOptions {
            scope,
            ..self.options
        }
    }
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentObserveOptions {
    path: Option<PathBuf>,
    #[command(flatten)]
    profile: ProfileOptions,
    #[arg(long)]
    entry: Option<String>,
    #[arg(long, default_value_t = 8)]
    steps: usize,
    #[arg(long = "capture-step")]
    capture_step: Option<usize>,
    #[arg(long, value_enum, default_value_t = CliRuntimeStepMode::Drain)]
    mode: CliRuntimeStepMode,
    #[arg(long, default_value_t = 64)]
    max_ops: usize,
    #[arg(long = "view-value", value_parser = parse_runtime_binding_arg)]
    view_values: Vec<RuntimeBinding>,
    #[arg(long = "viewport-width", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH)]
    viewport_width: u32,
    #[arg(long = "viewport-height", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT)]
    viewport_height: u32,
    #[arg(long, value_enum)]
    image: Option<AgentObserveImageKind>,
    #[arg(long, value_enum)]
    capture: Option<AgentObserveCaptureKind>,
    #[cfg(feature = "native-capture")]
    #[arg(skip)]
    scope: AgentImageScope,
    #[arg(long)]
    page: Option<usize>,
    #[arg(long = "capture-time")]
    capture_time_seconds: Option<f32>,
    #[arg(long, value_enum)]
    resource: Option<AgentObserveResourceKind>,
    #[arg(long)]
    read_uri: Option<String>,
    #[arg(long)]
    mcp: bool,
    #[arg(long, value_enum, default_value_t = AgentObserveMcpFormat::Read)]
    mcp_format: AgentObserveMcpFormat,
    #[arg(long, value_enum, default_value_t = AgentContentPolicyMode::Strict)]
    content_policy_mode: AgentContentPolicyMode,
    #[arg(long)]
    out: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentHitTestOptions {
    path: Option<PathBuf>,
    #[command(flatten)]
    profile: ProfileOptions,
    #[arg(long)]
    entry: Option<String>,
    #[arg(long, default_value_t = 8)]
    steps: usize,
    #[arg(long = "capture-step")]
    capture_step: Option<usize>,
    #[arg(long, value_enum, default_value_t = CliRuntimeStepMode::Drain)]
    mode: CliRuntimeStepMode,
    #[arg(long, default_value_t = 64)]
    max_ops: usize,
    #[arg(long = "view-value", value_parser = parse_runtime_binding_arg)]
    view_values: Vec<RuntimeBinding>,
    #[arg(long = "viewport-width", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH)]
    viewport_width: u32,
    #[arg(long = "viewport-height", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT)]
    viewport_height: u32,
    #[arg(long = "capture-time")]
    capture_time_seconds: Option<f32>,
    #[arg(long)]
    x: u32,
    #[arg(long)]
    y: u32,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentMcpOptions {
    #[arg(long, value_enum, default_value_t = AgentContentPolicyMode::Strict)]
    content_policy_mode: AgentContentPolicyMode,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, ValueEnum)]
pub(super) enum AgentContentPolicyMode {
    #[default]
    Strict,
    LocalDev,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentReplOptions {
    #[cfg(feature = "native-capture")]
    path: Option<PathBuf>,
    #[cfg(feature = "native-capture")]
    #[command(flatten)]
    profile: ProfileOptions,
    #[cfg(feature = "native-capture")]
    #[arg(long)]
    entry: Option<String>,
    #[cfg(feature = "native-capture")]
    #[arg(long, default_value_t = 1)]
    steps: usize,
    #[cfg(feature = "native-capture")]
    #[arg(long = "capture-step")]
    capture_step: Option<usize>,
    #[cfg(feature = "native-capture")]
    #[arg(long, value_enum, default_value_t = CliRuntimeStepMode::Drain)]
    mode: CliRuntimeStepMode,
    #[cfg(feature = "native-capture")]
    #[arg(long, default_value_t = 64)]
    max_ops: usize,
    #[cfg(feature = "native-capture")]
    #[arg(long = "view-value", value_parser = parse_runtime_binding_arg)]
    view_values: Vec<RuntimeBinding>,
    #[cfg(feature = "native-capture")]
    #[arg(long = "viewport-width", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH)]
    viewport_width: u32,
    #[cfg(feature = "native-capture")]
    #[arg(long = "viewport-height", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT)]
    viewport_height: u32,
    #[cfg(feature = "native-capture")]
    #[arg(long = "capture-time")]
    capture_time_seconds: Option<f32>,
    #[cfg(feature = "native-capture")]
    #[arg(long = "debug-db")]
    debug_db: Option<PathBuf>,
    #[arg(long)]
    trace: Option<PathBuf>,
    #[arg(long = "read-only")]
    read_only: bool,
    #[arg(long)]
    connect: Option<String>,
    #[arg(long)]
    input: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentRagIndexOptions {
    #[arg(long)]
    source: Vec<PathBuf>,
    #[arg(long = "debug-db")]
    debug_db: PathBuf,
    #[arg(long)]
    changed: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentRagQueryOptions {
    #[arg(long)]
    trace: Option<PathBuf>,
    #[arg(long)]
    source: Vec<PathBuf>,
    #[arg(long)]
    query: String,
    #[arg(long = "root")]
    roots: Vec<String>,
    #[arg(long, default_value_t = 1)]
    graph_depth: u32,
    #[arg(long, default_value_t = 8)]
    limit: usize,
    #[arg(long, default_value_t = 32 * 1024)]
    max_context_bytes: usize,
    #[arg(long, value_parser = parse_agent_privacy_class, default_value = "project")]
    max_privacy: PrivacyClass,
    #[arg(long = "debug-db")]
    debug_db: Option<PathBuf>,
    #[arg(long = "local-embedding")]
    local_embedding: bool,
    #[arg(long = "local-embedding-model-id", default_value = DEFAULT_LOCAL_EMBEDDING_MODEL_ID)]
    local_embedding_model_id: String,
    #[arg(
        long = "local-embedding-model-revision",
        default_value = DEFAULT_LOCAL_EMBEDDING_MODEL_REVISION
    )]
    local_embedding_model_revision: String,
    #[arg(long = "local-embedding-dimensions", default_value_t = DEFAULT_LOCAL_EMBEDDING_DIMENSIONS)]
    local_embedding_dimensions: u32,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentRagExplainOptions {
    query_id: String,
    #[arg(long = "debug-db")]
    debug_db: PathBuf,
    #[arg(long, value_parser = parse_agent_privacy_class, default_value = "project")]
    max_privacy: PrivacyClass,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentRagContextReadOptions {
    query_id: String,
    chunk_id: String,
    #[arg(long = "debug-db")]
    debug_db: PathBuf,
    #[arg(long, default_value_t = 4096)]
    max_bytes: usize,
    #[arg(long, value_parser = parse_agent_privacy_class, default_value = "project")]
    max_privacy: PrivacyClass,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentScriptCheckOptions {
    path: PathBuf,
    #[arg(long = "controller-entry", default_value = "entry.agent.main")]
    controller_entry: String,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentScriptBuildOptions {
    path: PathBuf,
    #[arg(long, short = 'o')]
    output: PathBuf,
    #[arg(long = "controller-entry", default_value = "entry.agent.main")]
    controller_entry: String,
    #[arg(long)]
    json: bool,
    #[arg(long = "signal", value_parser = parse_agent_script_signal_arg)]
    signals: Vec<AgentScriptSignalArg>,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentScriptRunOptions {
    path: PathBuf,
    #[arg(long = "controller-entry", default_value = "entry.agent.main")]
    controller_entry: String,
    #[arg(long)]
    json: bool,
    #[cfg(feature = "native-capture")]
    #[arg(long = "native-source")]
    native_source: Option<PathBuf>,
    #[cfg(feature = "native-capture")]
    #[command(flatten)]
    native_profile: ProfileOptions,
    #[cfg(feature = "native-capture")]
    #[arg(long)]
    entry: Option<String>,
    #[cfg(feature = "native-capture")]
    #[arg(long = "native-steps", default_value_t = 8)]
    native_steps: usize,
    #[cfg(feature = "native-capture")]
    #[arg(long = "native-mode", value_enum, default_value_t = CliRuntimeStepMode::Drain)]
    native_mode: CliRuntimeStepMode,
    #[cfg(feature = "native-capture")]
    #[arg(long = "native-max-ops", default_value_t = 64)]
    native_max_ops: usize,
    #[cfg(feature = "native-capture")]
    #[arg(long = "view-value", value_parser = parse_runtime_binding_arg)]
    view_values: Vec<RuntimeBinding>,
    #[cfg(feature = "native-capture")]
    #[arg(long = "viewport-width", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH)]
    viewport_width: u32,
    #[cfg(feature = "native-capture")]
    #[arg(long = "viewport-height", default_value_t = AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT)]
    viewport_height: u32,
    #[cfg(feature = "native-capture")]
    #[arg(long = "capture-time")]
    capture_time_seconds: Option<f32>,
    #[arg(long, default_value_t = 256)]
    max_steps: usize,
    #[arg(long, default_value_t = 1024)]
    max_ops: usize,
    #[arg(long = "signal", value_parser = parse_agent_script_signal_arg)]
    signals: Vec<AgentScriptSignalArg>,
    #[arg(long = "state", value_parser = parse_agent_script_state_arg)]
    states: Vec<AgentScriptStateArg>,
    #[arg(long = "trace-out")]
    trace_out: Option<PathBuf>,
    #[arg(long = "blob-dir")]
    blob_dir: Option<PathBuf>,
    #[arg(long = "debug-db")]
    debug_db: Option<PathBuf>,
    #[arg(long, default_value = "run.cli")]
    run_id: String,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentScriptReplayOptions {
    path: PathBuf,
    #[arg(long)]
    expect: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug)]
pub(super) struct AgentScriptTraceOptions {
    path: PathBuf,
    #[arg(long = "blob-dir")]
    blob_dir: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Debug)]
pub(in crate::app::agent) struct AgentScriptSignalArg {
    id: String,
    value: AgentValue,
    ty: TypeKind,
}

#[derive(Clone, Debug)]
pub(in crate::app::agent) struct AgentScriptStateArg {
    path: String,
    value: AgentValue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum AgentObserveImageKind {
    Overlay,
    RawRgba,
    Png,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum AgentObserveCaptureKind {
    Color,
    ObjectId,
    Mask,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum AgentObserveResourceKind {
    Observation,
    Objects,
    Views,
    PresentationTree,
    Overlay,
    Image,
    Logs,
    Signals,
    Audio,
    All,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum AgentObserveMcpFormat {
    Read,
    List,
    ToolResult,
}

#[cfg(all(test, feature = "native-capture"))]
mod mcp_fixture;
#[cfg(feature = "native-capture")]
mod mcp_stdio;
#[cfg(feature = "native-capture")]
mod native;

#[cfg(feature = "native-capture")]
pub(super) fn agent_command(
    command: AgentCommand,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), ExitCode> {
    match command {
        AgentCommand::Rag { command } => agent_rag_command(*command),
        AgentCommand::Script { command } => agent_script_command(*command, adapter_registrars),
        command => native::agent_command(command, adapter_registrars),
    }
}

#[cfg(not(feature = "native-capture"))]
pub(super) fn agent_command(
    command: AgentCommand,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), ExitCode> {
    match command {
        AgentCommand::Rag { command } => agent_rag_command(*command),
        AgentCommand::Script { command } => agent_script_command(*command, adapter_registrars),
        AgentCommand::Observe(_)
        | AgentCommand::HitTest(_)
        | AgentCommand::Mcp(_)
        | AgentCommand::Repl(_) => {
            eprintln!("error: this arcw agent command requires the native-capture feature");
            Err(ExitCode::FAILURE)
        }
    }
}

mod rag;
mod script;

use rag::agent_rag_command;
use rag::source_index::parse_agent_privacy_class;
use script::{
    agent_script_command, agent_trace_kind_name, parse_agent_script_signal_arg,
    parse_agent_script_state_arg,
};

#[cfg(test)]
mod tests {
    use super::rag::{
        AgentRagQueryConfig, AgentRagQueryResult, RagCandidate, persist_agent_rag_query_result,
    };
    use super::*;

    fn test_hash(value: &str) -> StableHash {
        StableHash::new(format!("blake3:{value}")).expect("test hash is nonempty")
    }

    fn config() -> AgentRagQueryConfig {
        AgentRagQueryConfig {
            roots: Vec::new(),
            graph_depth: 1,
            limit: 2,
            max_context_bytes: 4096,
            max_privacy: PrivacyClass::Project,
            local_embedding: None,
        }
    }

    fn select(config: AgentRagQueryConfig, candidates: &[RagCandidate]) -> RagContextPack {
        config
            .execute("alpha", &[], None, candidates.to_vec())
            .unwrap()
            .pack
    }

    fn test_chunk(
        id: &str,
        semantic_hash: Option<StableHash>,
        source_anchor: Option<DebugSourceAnchor>,
    ) -> DebugChunk {
        DebugChunk {
            id: ChunkId::new(id),
            program_hash: None,
            source_kind: ChunkSourceKind::Source,
            source_key: id.to_owned(),
            title: id.to_owned(),
            body: format!("alpha context {id}"),
            content_hash: test_hash(id),
            semantic_hash,
            source_anchor,
            entity_ids: Vec::new(),
            privacy: PrivacyClass::Project,
            metadata: BTreeMap::new(),
            created_unix_ms: 0,
        }
    }

    fn test_candidate(chunk: DebugChunk) -> RagCandidate {
        RagCandidate::new(chunk, SearchChannel::Lexical)
    }

    fn item_ids(pack: &RagContextPack) -> Vec<&str> {
        pack.items
            .iter()
            .map(|item| item.chunk_id.as_str())
            .collect()
    }

    #[test]
    fn entity_and_graph_matches_require_stable_identifiers() {
        let root = AgentPublicId::new("choice.listen").unwrap();
        let mut referenced = test_chunk("choice.listen_more", None, None);
        referenced.title = "alpha".to_owned();
        referenced.body = format!("alpha {}", root.as_str());
        let mut declared = test_chunk("other", None, None);
        declared.title.clone_from(&referenced.title);
        declared.body.clone_from(&referenced.body);
        declared.entity_ids.push(root.clone());
        let candidates = [test_candidate(referenced), test_candidate(declared)];
        let pack = select(
            AgentRagQueryConfig {
                roots: vec![root],
                ..config()
            },
            &candidates,
        );
        assert_eq!(item_ids(&pack), ["other", "choice.listen_more"]);
        assert_eq!(
            pack.items[0].channels,
            BTreeSet::from([
                SearchChannel::Lexical,
                SearchChannel::Graph,
                SearchChannel::ExactEntity,
            ])
        );
        assert_eq!(
            pack.items[1].channels,
            BTreeSet::from([SearchChannel::Lexical])
        );
    }

    #[test]
    fn agent_rag_context_pack_deduplicates_semantic_hashes() {
        let candidates = vec![
            test_candidate(test_chunk(
                "chunk:a",
                Some(test_hash("same-semantic")),
                None,
            )),
            test_candidate(test_chunk(
                "chunk:b",
                Some(test_hash("same-semantic")),
                None,
            )),
            test_candidate(test_chunk(
                "chunk:c",
                Some(test_hash("unique-semantic")),
                None,
            )),
        ];

        let pack = select(config(), &candidates);

        assert_eq!(item_ids(&pack), vec!["chunk:a", "chunk:c"]);
    }

    #[test]
    fn persisted_queries_with_distinct_graph_roots_do_not_overwrite_each_other() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("query.sqlite3");
        let candidates = ["first", "second"].map(|id| test_candidate(test_chunk(id, None, None)));
        let queries = ["first", "second"].map(|root| {
            let options = AgentRagQueryConfig {
                roots: vec![AgentPublicId::new(root).unwrap()],
                limit: 1,
                ..config()
            };
            let pack = select(options, &candidates);
            assert_eq!(item_ids(&pack), [root]);
            let result = AgentRagQueryResult {
                pack,
                candidates: candidates.to_vec(),
                source_indexes: Vec::new(),
            };
            persist_agent_rag_query_result(&path, &result, "cli").unwrap();
            result.pack
        });
        assert_ne!(queries[0].query.query_id, queries[1].query.query_id);
        let store = DebugStore::open(&path).unwrap();
        for expected in queries {
            let audit = store
                .rag_query_audit_with_max_privacy(&expected.query.query_id, PrivacyClass::Project)
                .unwrap();
            assert_eq!(audit.pack.query, expected.query);
            assert_eq!(audit.pack.items, expected.items);
        }
    }

    #[test]
    fn overlapping_providers_contribute_once_per_channel_and_cannot_lower_privacy() {
        let original = test_candidate(test_chunk("same", None, None));
        let mut vector = original.clone();
        vector.record_score(SearchChannel::Vector, 0.9);
        let both = select(config(), &[original.clone(), vector.clone()]);
        assert_eq!(both.items.len(), 1);
        assert_eq!(
            both.items[0].channels,
            BTreeSet::from([SearchChannel::Lexical, SearchChannel::Vector])
        );
        let duplicate = select(
            config(),
            &[original.clone(), vector.clone(), vector.clone()],
        );
        assert_eq!(duplicate, both);
        vector.chunk.privacy = PrivacyClass::Secret;
        assert!(select(config(), &[original, vector]).items.is_empty());
    }

    #[test]
    fn context_uses_the_provider_score_and_limits_utf8_after_privacy_filtering() {
        let mut internal = test_candidate(test_chunk("internal", None, None));
        internal.chunk.privacy = PrivacyClass::Secret;
        let mut visible = test_candidate(test_chunk("visible", None, None));
        visible.chunk.body = "あいう".to_owned();
        visible.record_score(SearchChannel::Vector, 0.9);
        let candidates = [internal, visible];
        let pack = select(
            AgentRagQueryConfig {
                max_context_bytes: 5,
                ..config()
            },
            &candidates,
        );
        assert_eq!(item_ids(&pack), ["visible"]);
        assert_eq!(
            pack.items[0].channels,
            BTreeSet::from([SearchChannel::Vector])
        );
        assert_eq!(pack.items[0].body, "あ");
        assert_eq!(pack.items[0].body_prefix(2), "");
        assert!(pack.truncated);
    }

    #[test]
    fn agent_rag_context_pack_deduplicates_overlapping_source_spans() {
        let candidates = vec![
            test_candidate(test_chunk(
                "chunk:a",
                None,
                Some(DebugSourceAnchor {
                    path: "game.arcw".to_owned(),
                    start_byte: 0,
                    end_byte: 20,
                }),
            )),
            test_candidate(test_chunk(
                "chunk:b",
                None,
                Some(DebugSourceAnchor {
                    path: "game.arcw".to_owned(),
                    start_byte: 10,
                    end_byte: 30,
                }),
            )),
            test_candidate(test_chunk(
                "chunk:c",
                None,
                Some(DebugSourceAnchor {
                    path: "game.arcw".to_owned(),
                    start_byte: 30,
                    end_byte: 40,
                }),
            )),
        ];

        let pack = select(config(), &candidates);

        assert_eq!(item_ids(&pack), vec!["chunk:a", "chunk:c"]);
    }
}
