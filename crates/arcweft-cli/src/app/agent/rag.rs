use super::script::trace::ValidatedScriptTrace;
use super::{
    AgentPublicId, AgentRagCommand, AgentRagContextReadOptions, AgentRagExplainOptions,
    AgentRagIndexOptions, AgentRagQueryOptions, BTreeMap, BTreeSet, ChunkId, ChunkSourceKind,
    DebugChunk, DebugDiagnostic, DebugGraphEdge, DebugGraphSymbol, DebugSession,
    DebugSessionStatus, DebugSourceAnchor, DebugSourceFile, DebugStore, EmbeddingModelDescriptor,
    EntitySymbol, ExitCode, MAX_LOCAL_EMBEDDING_DIMENSIONS, Path, PathBuf, PrivacyClass,
    ProjectCallableSymbol, ProjectSemanticIndex, RagContextItem, RagContextPack, RagQuery,
    SearchChannel, SemaPublicId, SessionId, SourceAnchor, StableHash, agent_trace_kind_name, fs,
    local_hash_query_embedding, print_json,
};

pub(in crate::app::agent) mod source_index;
pub(super) use arcweft_rag::context::RagCandidate;
use arcweft_rag::context::{allowed_candidates, context_pack, unique_candidates};
use source_index::{
    AgentProgramGraphSummary, AgentRagCandidateMeta, AgentSourceRagIndex, agent_content_hash,
    agent_program_graph_symbol, agent_program_source_file_graph_edge,
    agent_program_summary_rag_candidate, agent_rag_candidate, agent_rag_root, agent_rag_sources,
    agent_trace_record_entity_ids,
};
pub(super) fn agent_rag_command(command: AgentRagCommand) -> Result<(), ExitCode> {
    match command {
        AgentRagCommand::Index(options) => agent_rag_index_command(&options),
        AgentRagCommand::Query(options) => agent_rag_query_command(&options),
        AgentRagCommand::Explain(options) => agent_rag_explain_command(&options),
        AgentRagCommand::ContextRead(options) => agent_rag_context_read_command(&options),
    }
}

pub(super) fn agent_rag_index_command(options: &AgentRagIndexOptions) -> Result<(), ExitCode> {
    match agent_rag_index_report(options) {
        Ok(report) => {
            if options.json {
                return print_json(&report);
            }
            println!(
                "{}: indexed {} chunk(s), skipped {} unchanged chunk(s), sources indexed={}, skipped={}",
                report.path,
                report.indexed_chunks,
                report.skipped_unchanged_chunks,
                report.indexed_sources,
                report.skipped_unchanged_sources
            );
            Ok(())
        }
        Err(error) => {
            eprintln!("agent rag index: {error}");
            Err(ExitCode::FAILURE)
        }
    }
}

pub(super) fn agent_rag_query_command(options: &AgentRagQueryOptions) -> Result<(), ExitCode> {
    match agent_rag_query_result(options) {
        Ok(result) => {
            if let Some(path) = &options.debug_db
                && let Err(error) = persist_agent_rag_query_result(path, &result, "cli")
            {
                eprintln!("{}: {error}", path.display());
                return Err(ExitCode::FAILURE);
            }
            let pack = result.pack;
            if options.json {
                print_json(&pack)?;
            } else {
                println!(
                    "{}: {} item(s), truncated={}",
                    agent_rag_query_input_label(options),
                    pack.items.len(),
                    pack.truncated
                );
                for item in &pack.items {
                    println!(
                        "- {} [{}] score={:.6}",
                        item.title,
                        item.chunk_id.as_str(),
                        item.fused_score
                    );
                }
            }
            Ok(())
        }
        Err(error) => {
            eprintln!("{}: {error}", agent_rag_query_input_label(options));
            Err(ExitCode::FAILURE)
        }
    }
}

pub(super) fn agent_rag_explain_command(options: &AgentRagExplainOptions) -> Result<(), ExitCode> {
    let query_id = options.query_id.trim();
    if query_id.is_empty() {
        eprintln!("agent rag explain: query id must not be empty");
        return Err(ExitCode::from(2));
    }
    match agent_rag_persisted_audit(&options.debug_db, query_id, options.max_privacy) {
        Ok(audit) => {
            let report = AgentRagExplainReport {
                path: options.debug_db.display().to_string(),
                query_id: query_id.to_owned(),
                session_id: audit.session_id.as_ref().map(|id| id.as_str().to_owned()),
                run_id: audit.run_id.as_ref().map(|id| id.as_str().to_owned()),
                max_privacy: options.max_privacy,
                status: audit.status,
                created_unix_ms: audit.created_unix_ms,
                query: audit.pack.query,
                item_count: audit.pack.items.len(),
                truncated: audit.pack.truncated,
                items: audit
                    .pack
                    .items
                    .iter()
                    .map(RagContextItem::summary)
                    .collect(),
            };
            if options.json {
                return print_json(&report);
            }
            println!(
                "{}: RAG query {} status={} item(s)={} truncated={} max_privacy={}",
                report.path,
                report.query_id,
                report.status,
                report.item_count,
                report.truncated,
                report.max_privacy.as_str()
            );
            for item in &report.items {
                println!(
                    "- {} [{}] score={:.6}",
                    item.title,
                    item.chunk_id.as_str(),
                    item.fused_score
                );
            }
            Ok(())
        }
        Err(error) => {
            eprintln!("agent rag explain: {error}");
            Err(ExitCode::FAILURE)
        }
    }
}

pub(super) fn agent_rag_context_read_command(
    options: &AgentRagContextReadOptions,
) -> Result<(), ExitCode> {
    let query_id = options.query_id.trim();
    if query_id.is_empty() {
        eprintln!("agent rag context-read: query id must not be empty");
        return Err(ExitCode::from(2));
    }
    if options.chunk_id.trim().is_empty() {
        eprintln!("agent rag context-read: chunk id must not be empty");
        return Err(ExitCode::from(2));
    }
    if options.max_bytes == 0 {
        eprintln!("agent rag context-read --max-bytes must be at least 1");
        return Err(ExitCode::from(2));
    }
    match agent_rag_context_read_report(options, query_id) {
        Ok(report) => {
            if options.json {
                return print_json(&report);
            }
            println!(
                "{}: RAG context {} from query {} bytes={} truncated={}",
                report.path,
                report.chunk_id.as_str(),
                report.query_id,
                report.item.body.len(),
                report.body_truncated
            );
            println!("{}", report.item.body);
            Ok(())
        }
        Err(error) => {
            eprintln!("agent rag context-read: {error}");
            Err(ExitCode::FAILURE)
        }
    }
}

pub(super) fn agent_rag_index_report(
    options: &AgentRagIndexOptions,
) -> Result<AgentRagIndexReport, String> {
    if options.source.is_empty() {
        return Err("agent rag index requires at least one --source file or directory".to_owned());
    }
    let source_indexes = agent_rag_sources(&options.source)?;
    let Some(first) = source_indexes.first() else {
        return Err("agent rag index found no .arcw source files".to_owned());
    };
    let program_hash = first.source_file.program_hash.clone();
    let source_index_refs = source_indexes.iter().collect::<Vec<_>>();
    let store = DebugStore::open(&options.debug_db)
        .map_err(|error| format!("failed to open RAG debug DB: {error}"))?;
    store
        .upsert_program(&program_hash, None, None, 0)
        .map_err(|error| format!("failed to index RAG program: {error}"))?;

    let mut source_reports = Vec::new();
    let mut indexed_chunks = 0usize;
    let mut skipped_unchanged_chunks = 0usize;
    for source_index in &source_indexes {
        let (report, indexed_for_source, skipped_for_source) =
            agent_rag_index_source(&store, source_index, options.changed)?;
        indexed_chunks = indexed_chunks.saturating_add(indexed_for_source);
        skipped_unchanged_chunks = skipped_unchanged_chunks.saturating_add(skipped_for_source);
        source_reports.push(report);
    }
    let (indexed_program_chunks, skipped_program_chunks) = agent_rag_index_program_summary_chunk(
        &store,
        &program_hash,
        &source_index_refs,
        options.changed,
    )?;
    indexed_chunks = indexed_chunks.saturating_add(indexed_program_chunks);
    skipped_unchanged_chunks = skipped_unchanged_chunks.saturating_add(skipped_program_chunks);
    agent_rag_index_program_graph(&store, &program_hash, &source_index_refs)?;
    let indexed_sources = source_reports
        .iter()
        .filter(|source| source.indexed)
        .count();
    let skipped_unchanged_sources = source_reports
        .iter()
        .filter(|source| !source.indexed)
        .count();
    let session_id = agent_rag_index_session_id(&program_hash, options.changed)?;
    store
        .upsert_session(&DebugSession {
            session_id: session_id.clone(),
            program_hash: Some(program_hash.clone()),
            profile: "rag".to_owned(),
            transport: "cli".to_owned(),
            started_unix_ms: 0,
            ended_unix_ms: Some(0),
            status: DebugSessionStatus::Finished,
            metadata: agent_rag_index_session_metadata(
                options,
                &source_reports,
                indexed_sources,
                skipped_unchanged_sources,
                indexed_chunks,
                skipped_unchanged_chunks,
            ),
        })
        .map_err(|error| format!("failed to record RAG index session: {error}"))?;
    Ok(AgentRagIndexReport {
        path: options.debug_db.display().to_string(),
        session_id: session_id.as_str().to_owned(),
        changed_only: options.changed,
        program_hash: program_hash.as_str().to_owned(),
        sources: source_reports,
        indexed_sources,
        skipped_unchanged_sources,
        indexed_chunks,
        skipped_unchanged_chunks,
    })
}

fn agent_rag_index_source(
    store: &DebugStore,
    source_index: &AgentSourceRagIndex,
    changed_only: bool,
) -> Result<(AgentRagIndexedSourceReport, usize, usize), String> {
    let program_hash = &source_index.source_file.program_hash;
    agent_rag_index_graph(store, source_index)?;
    let mut indexed_chunks = 0usize;
    let mut skipped_unchanged_chunks = 0usize;
    for candidate in &source_index.candidates {
        if changed_only
            && store
                .chunk_is_indexed(program_hash, &candidate.chunk)
                .map_err(|error| format!("failed to check existing RAG chunk: {error}"))?
        {
            skipped_unchanged_chunks = skipped_unchanged_chunks.saturating_add(1);
            continue;
        }
        store
            .upsert_chunk(&candidate.chunk)
            .map_err(|error| format!("failed to index RAG chunk: {error}"))?;
        indexed_chunks = indexed_chunks.saturating_add(1);
    }

    Ok((
        AgentRagIndexedSourceReport {
            path: source_index.source_file.path.clone(),
            source_hash: source_index.source_file.content_hash.as_str().to_owned(),
            candidate_chunks: source_index.candidates.len(),
            indexed_chunks,
            skipped_unchanged_chunks,
            source_file_recorded: true,
            indexed: indexed_chunks > 0,
        },
        indexed_chunks,
        skipped_unchanged_chunks,
    ))
}

pub(super) fn agent_rag_index_program_summary_chunk(
    store: &DebugStore,
    program_hash: &StableHash,
    source_indexes: &[&AgentSourceRagIndex],
    changed_only: bool,
) -> Result<(usize, usize), String> {
    let candidate = agent_program_summary_rag_candidate(program_hash, source_indexes)?;
    if changed_only
        && store
            .chunk_is_indexed(program_hash, &candidate.chunk)
            .map_err(|error| format!("failed to check existing RAG program summary: {error}"))?
    {
        return Ok((0, 1));
    }
    let mut chunk = candidate.chunk;
    chunk.program_hash = Some(program_hash.clone());
    store
        .upsert_chunk(&chunk)
        .map_err(|error| format!("failed to index RAG program summary: {error}"))?;
    Ok((1, 0))
}

fn agent_rag_index_graph(store: &DebugStore, source: &AgentSourceRagIndex) -> Result<(), String> {
    store
        .upsert_source_file(&source.source_file)
        .map_err(|error| format!("failed to index RAG source file: {error}"))?;
    for symbol in &source.graph_symbols {
        store
            .upsert_graph_symbol(symbol)
            .map_err(|error| format!("failed to index RAG graph symbol: {error}"))?;
    }
    for edge in &source.graph_edges {
        store
            .upsert_graph_edge(edge)
            .map_err(|error| format!("failed to index RAG graph edge: {error}"))?;
    }
    Ok(())
}

pub(super) fn agent_rag_index_program_graph(
    store: &DebugStore,
    program_hash: &StableHash,
    source_indexes: &[&AgentSourceRagIndex],
) -> Result<(), String> {
    let summary = agent_program_graph_summary(source_indexes);
    store
        .upsert_graph_symbol(&agent_program_graph_symbol(program_hash, &summary))
        .map_err(|error| format!("failed to index RAG program graph symbol: {error}"))?;
    for source_index in source_indexes {
        store
            .upsert_graph_edge(&agent_program_source_file_graph_edge(
                program_hash,
                source_index,
            ))
            .map_err(|error| format!("failed to index RAG program source-file edge: {error}"))?;
    }
    Ok(())
}

pub(super) fn agent_program_graph_summary(
    source_indexes: &[&AgentSourceRagIndex],
) -> AgentProgramGraphSummary {
    let symbol_kinds = source_indexes
        .iter()
        .map(|source_index| agent_graph_symbol_kind_counts(&source_index.graph_symbols))
        .fold(BTreeMap::new(), agent_merge_kind_counts);
    let edge_kinds = source_indexes
        .iter()
        .map(|source_index| agent_graph_edge_kind_counts(&source_index.graph_edges))
        .fold(BTreeMap::new(), agent_merge_kind_counts);
    AgentProgramGraphSummary {
        sources: source_indexes.len(),
        source_graph_symbols: source_indexes
            .iter()
            .map(|source_index| source_index.graph_symbols.len())
            .sum(),
        source_graph_edges: source_indexes
            .iter()
            .map(|source_index| source_index.graph_edges.len())
            .sum(),
        candidate_chunks: source_indexes
            .iter()
            .map(|source_index| source_index.candidates.len())
            .sum(),
        source_bytes: source_indexes
            .iter()
            .map(|source_index| source_index.source_file.byte_len)
            .sum(),
        dynamic_control_flows: source_indexes
            .iter()
            .flat_map(|source_index| source_index.graph_symbols.iter())
            .filter(|symbol| agent_graph_symbol_has_dynamic_control(symbol))
            .count(),
        symbol_kinds,
        edge_kinds,
    }
}

pub(super) fn agent_graph_symbol_kind_counts(
    symbols: &[DebugGraphSymbol],
) -> BTreeMap<String, usize> {
    symbols.iter().fold(BTreeMap::new(), |mut counts, symbol| {
        *counts.entry(symbol.kind.clone()).or_insert(0) += 1;
        counts
    })
}

pub(super) fn agent_graph_edge_kind_counts(edges: &[DebugGraphEdge]) -> BTreeMap<String, usize> {
    edges.iter().fold(BTreeMap::new(), |mut counts, edge| {
        *counts.entry(edge.edge_kind.clone()).or_insert(0) += 1;
        counts
    })
}

pub(super) fn agent_merge_kind_counts(
    mut left: BTreeMap<String, usize>,
    right: BTreeMap<String, usize>,
) -> BTreeMap<String, usize> {
    for (kind, count) in right {
        *left.entry(kind).or_insert(0) += count;
    }
    left
}

pub(super) fn agent_graph_symbol_has_dynamic_control(symbol: &DebugGraphSymbol) -> bool {
    symbol
        .metadata
        .get("flow_control")
        .and_then(|value| value.get("has_dynamic_control"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

pub(super) fn agent_rag_context_read_report(
    options: &AgentRagContextReadOptions,
    query_id: &str,
) -> Result<AgentRagContextReadReport, String> {
    let audit = agent_rag_persisted_audit(&options.debug_db, query_id, options.max_privacy)?;
    let mut item = audit
        .pack
        .items
        .into_iter()
        .find(|item| item.chunk_id.as_str() == options.chunk_id.trim())
        .ok_or_else(|| {
            format!(
                "could not find chunk id `{}` in persisted RAG query `{query_id}`",
                options.chunk_id.trim()
            )
        })?;
    let body_truncated = item.truncate_body(options.max_bytes);
    Ok(AgentRagContextReadReport {
        path: options.debug_db.display().to_string(),
        query_id: query_id.to_owned(),
        chunk_id: item.chunk_id.clone(),
        max_privacy: options.max_privacy,
        max_bytes: options.max_bytes,
        body_truncated,
        item,
    })
}

pub(super) fn agent_rag_persisted_audit(
    path: &Path,
    query_id: &str,
    max_privacy: PrivacyClass,
) -> Result<arcweft_debug_sqlite::store::DebugRagQueryAudit, String> {
    let store = DebugStore::open(path).map_err(|error| {
        format!(
            "failed to open persisted RAG debug DB `{}`: {error}",
            path.display()
        )
    })?;
    store
        .rag_query_audit_with_max_privacy(query_id, max_privacy)
        .map_err(|error| {
            format!(
                "failed to read persisted RAG query `{query_id}` from `{}`: {error}",
                path.display()
            )
        })
}

pub(super) fn agent_rag_query_input_label(options: &AgentRagQueryOptions) -> String {
    match (&options.trace, options.source.as_slice()) {
        (Some(trace), []) => trace.display().to_string(),
        (None, [source]) => source.display().to_string(),
        (Some(trace), [source]) => {
            format!("trace {} + source {}", trace.display(), source.display())
        }
        (Some(trace), sources) => {
            format!("trace {} + {} sources", trace.display(), sources.len())
        }
        (None, [_source, rest @ ..]) => format!("{} sources", rest.len().saturating_add(1)),
        (None, []) => "agent rag query".to_owned(),
    }
}

/// Validated query inputs common to the command line and MCP.
#[derive(Clone, serde::Serialize)]
pub(super) struct AgentRagQueryConfig {
    pub(super) roots: Vec<AgentPublicId>,
    pub(super) graph_depth: u32,
    pub(super) limit: usize,
    pub(super) max_context_bytes: usize,
    pub(super) max_privacy: PrivacyClass,
    pub(super) local_embedding: Option<EmbeddingModelDescriptor>,
}

/// Cache provenance includes every admitted input to scoring or selection.
/// Exclude mutable database bookkeeping and provider display metadata.
#[derive(serde::Serialize)]
struct RagCandidateIdentity<'a> {
    id: &'a ChunkId,
    kind: ChunkSourceKind,
    source_key: &'a str,
    title: &'a str,
    content_hash: &'a StableHash,
    semantic_hash: Option<&'a StableHash>,
    source_anchor: Option<&'a DebugSourceAnchor>,
    entity_ids: &'a [AgentPublicId],
    privacy: PrivacyClass,
    preferred_channel: SearchChannel,
    provider_scores: Vec<(SearchChannel, u64)>,
}

impl<'a> From<&'a RagCandidate> for RagCandidateIdentity<'a> {
    fn from(candidate: &'a RagCandidate) -> Self {
        let chunk = &candidate.chunk;
        Self {
            id: &chunk.id,
            kind: chunk.source_kind,
            source_key: &chunk.source_key,
            title: &chunk.title,
            content_hash: &chunk.content_hash,
            semantic_hash: chunk.semantic_hash.as_ref(),
            source_anchor: chunk.source_anchor.as_ref(),
            entity_ids: &chunk.entity_ids,
            privacy: chunk.privacy,
            preferred_channel: candidate.preferred_channel,
            provider_scores: candidate
                .scores()
                .map(|(channel, score)| (channel, score.to_bits()))
                .collect(),
        }
    }
}

impl AgentRagQueryConfig {
    pub(super) fn execute(
        self,
        text: &str,
        inputs: &[PathBuf],
        debug_db: Option<&Path>,
        mut candidates: Vec<RagCandidate>,
    ) -> Result<AgentRagQueryResult, String> {
        let mut source_indexes = agent_rag_sources(inputs)?;
        if self.graph_depth > 0
            && !self.roots.is_empty()
            && PrivacyClass::Project.is_allowed_by(self.max_privacy)
        {
            let roots = self
                .roots
                .iter()
                .map(AgentPublicId::as_str)
                .collect::<BTreeSet<_>>();
            for source in &mut source_indexes {
                arcweft_rag::context::score_source_graph(
                    &mut source.candidates,
                    &source.graph_symbols,
                    &source.graph_edges,
                    &roots,
                    self.graph_depth,
                );
            }
        }
        let program_hash = if let Some(first) = source_indexes.first() {
            let refs = source_indexes.iter().collect::<Vec<_>>();
            let hash = first.source_file.program_hash.clone();
            candidates.extend(
                source_indexes
                    .iter()
                    .flat_map(|index| index.candidates.iter().cloned()),
            );
            candidates.push(agent_program_summary_rag_candidate(&hash, &refs)?);
            Some(hash)
        } else {
            None
        };
        if let Some(path) = debug_db {
            candidates.extend(agent_rag_debug_db_candidates(path, text, &self)?);
        }
        let candidates = unique_candidates(candidates);
        let admitted = allowed_candidates(&candidates, self.max_privacy);
        let query = self.into_query(text, program_hash, &admitted);
        let pack = context_pack(query, &admitted);
        Ok(AgentRagQueryResult {
            pack,
            candidates,
            source_indexes,
        })
    }

    fn into_query(
        self,
        text: &str,
        program_hash: Option<StableHash>,
        candidates: &[&RagCandidate],
    ) -> RagQuery {
        let mut inputs = candidates
            .iter()
            .copied()
            .map(RagCandidateIdentity::from)
            .collect::<Vec<_>>();
        inputs.sort_unstable_by_key(|input| input.id);
        let mut hasher = blake3::Hasher::new();
        serde_json::to_writer(&mut hasher, &("arcweft.rag.context.v1", inputs))
            .expect("candidate identities contain only serializable scalar fields and lists");
        let context_hash = StableHash::from_blake3_bytes(hasher.finalize().into());
        let program_hash = program_hash.unwrap_or_else(|| context_hash.clone());
        let seed = serde_json::to_vec(&(
            "arcweft.rag.query.v1",
            text,
            &program_hash,
            &context_hash,
            &self,
        ))
        .expect("query identity contains only strings, lists, enums and integer limits");
        RagQuery {
            query_id: agent_content_hash(seed),
            text: text.to_owned(),
            program_hash,
            roots: self.roots,
            graph_depth: self.graph_depth,
            limit: self.limit,
            max_context_bytes: self.max_context_bytes,
        }
    }
}

pub(super) struct AgentRagQueryResult {
    pub(super) pack: RagContextPack,
    pub(super) candidates: Vec<RagCandidate>,
    pub(super) source_indexes: Vec<AgentSourceRagIndex>,
}

#[derive(serde::Serialize)]
pub(super) struct AgentRagIndexReport {
    pub(super) path: String,
    pub(super) session_id: String,
    pub(super) changed_only: bool,
    pub(super) program_hash: String,
    pub(super) sources: Vec<AgentRagIndexedSourceReport>,
    pub(super) indexed_sources: usize,
    pub(super) skipped_unchanged_sources: usize,
    pub(super) indexed_chunks: usize,
    pub(super) skipped_unchanged_chunks: usize,
}

#[derive(serde::Serialize)]
pub(super) struct AgentRagIndexedSourceReport {
    pub(super) path: String,
    pub(super) source_hash: String,
    pub(super) candidate_chunks: usize,
    pub(super) indexed_chunks: usize,
    pub(super) skipped_unchanged_chunks: usize,
    pub(super) source_file_recorded: bool,
    pub(super) indexed: bool,
}

pub(super) fn agent_rag_index_session_id(
    program_hash: &StableHash,
    changed_only: bool,
) -> Result<SessionId, String> {
    let suffix = agent_content_hash(format!(
        "cli:index:{}:{changed_only}",
        program_hash.as_str()
    ))
    .replace(':', ".");
    SessionId::new(format!("session.rag.index.cli.{suffix}"))
        .map_err(|error| format!("failed to build RAG index session id: {error}"))
}

pub(super) fn agent_rag_index_session_metadata(
    options: &AgentRagIndexOptions,
    sources: &[AgentRagIndexedSourceReport],
    indexed_sources: usize,
    skipped_unchanged_sources: usize,
    indexed_chunks: usize,
    skipped_unchanged_chunks: usize,
) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([
        ("operation".to_owned(), serde_json::json!("index")),
        (
            "changed_only".to_owned(),
            serde_json::json!(options.changed),
        ),
        (
            "indexed_sources".to_owned(),
            serde_json::json!(indexed_sources),
        ),
        (
            "skipped_unchanged_sources".to_owned(),
            serde_json::json!(skipped_unchanged_sources),
        ),
        (
            "indexed_chunks".to_owned(),
            serde_json::json!(indexed_chunks),
        ),
        (
            "skipped_unchanged_chunks".to_owned(),
            serde_json::json!(skipped_unchanged_chunks),
        ),
        (
            "sources".to_owned(),
            serde_json::json!(
                sources
                    .iter()
                    .map(|source| {
                        serde_json::json!({
                            "path": source.path,
                            "source_hash": source.source_hash,
                            "candidate_chunks": source.candidate_chunks,
                            "indexed_chunks": source.indexed_chunks,
                            "skipped_unchanged_chunks": source.skipped_unchanged_chunks,
                            "source_file_recorded": source.source_file_recorded,
                            "indexed": source.indexed,
                        })
                    })
                    .collect::<Vec<_>>()
            ),
        ),
    ])
}

#[derive(serde::Serialize)]
pub(super) struct AgentRagExplainReport<'a> {
    pub(super) path: String,
    pub(super) query_id: String,
    pub(super) session_id: Option<String>,
    pub(super) run_id: Option<String>,
    pub(super) max_privacy: PrivacyClass,
    pub(super) status: String,
    pub(super) created_unix_ms: i64,
    pub(super) query: RagQuery,
    pub(super) item_count: usize,
    pub(super) truncated: bool,
    pub(super) items: Vec<arcweft_debug_model::rag::RagItemSummary<'a>>,
}

#[derive(serde::Serialize)]
pub(super) struct AgentRagContextReadReport {
    pub(super) path: String,
    pub(super) query_id: String,
    pub(super) chunk_id: ChunkId,
    pub(super) max_privacy: PrivacyClass,
    pub(super) max_bytes: usize,
    pub(super) body_truncated: bool,
    pub(super) item: RagContextItem,
}

pub(super) fn agent_rag_query_result(
    options: &AgentRagQueryOptions,
) -> Result<AgentRagQueryResult, String> {
    let query_text = options.query.trim();
    if options.trace.is_none() && options.source.is_empty() && options.debug_db.is_none() {
        return Err(
            "agent rag query requires --trace, --source, --debug-db, or a combination of them"
                .to_owned(),
        );
    }
    if query_text.is_empty() {
        return Err("agent rag query requires a non-empty --query".to_owned());
    }
    if options.limit == 0 {
        return Err("agent rag query --limit must be at least 1".to_owned());
    }
    if options.max_context_bytes == 0 {
        return Err("agent rag query --max-context-bytes must be at least 1".to_owned());
    }
    if options.local_embedding && options.debug_db.is_none() {
        return Err("agent rag query --local-embedding requires --debug-db".to_owned());
    }
    let config = AgentRagQueryConfig {
        roots: options
            .roots
            .iter()
            .map(|root| agent_rag_root(root))
            .collect::<Result<_, _>>()?,
        graph_depth: options.graph_depth,
        limit: options.limit,
        max_context_bytes: options.max_context_bytes,
        max_privacy: options.max_privacy,
        local_embedding: options
            .local_embedding
            .then(|| agent_rag_local_embedding_model(options))
            .transpose()?,
    };
    let candidates = if let Some(trace) = &options.trace {
        let validated =
            ValidatedScriptTrace::read(trace, None).map_err(|error| error.to_string())?;
        agent_trace_rag_candidates(&validated)?
    } else {
        Vec::new()
    };
    config.execute(
        query_text,
        &options.source,
        options.debug_db.as_deref(),
        candidates,
    )
}

fn agent_rag_debug_db_candidates(
    path: &Path,
    query_text: &str,
    config: &AgentRagQueryConfig,
) -> Result<Vec<RagCandidate>, String> {
    let store = DebugStore::open(path)
        .map_err(|error| format!("agent rag query failed to open debug DB: {error}"))?;
    let search_limit = config.limit.saturating_mul(8).max(32);
    let mut candidates = Vec::new();
    if let Some(model) = &config.local_embedding {
        let vector_results = agent_rag_debug_db_vector_results(
            &store,
            path,
            query_text,
            model,
            search_limit,
            config.max_privacy,
        )?;
        if vector_results.is_empty() {
            agent_rag_record_local_embedding_fallback(&store, path, query_text, model)?;
        }
        candidates.extend(vector_results.into_iter().map(search_candidate));
    }
    let denied = |error: arcweft_debug_sqlite::store::DebugStoreError| {
        agent_rag_debug_db_search_error(path, &error)
    };
    let max = config.max_privacy;
    candidates.extend(
        store
            .entity_chunk_search(query_text, &config.roots, search_limit, max)
            .map_err(denied)?
            .into_iter()
            .map(|chunk| RagCandidate::new(chunk, SearchChannel::Lexical)),
    );
    candidates.extend(
        store
            .lexical_chunk_search_with_max_privacy(query_text, search_limit, max)
            .map_err(denied)?
            .into_iter()
            .map(search_candidate),
    );
    let mut add = |hits: Result<Vec<arcweft_debug_sqlite::store::ChunkSearchResult>, _>| -> Result<(), String> {
        candidates.extend(hits.map_err(denied)?.into_iter().map(agent_rag_candidate_from_search_result));
        Ok(())
    };
    add(store.graph_search_with_depth_and_max_privacy(
        query_text,
        config.graph_depth,
        search_limit,
        max,
    ))?;
    if config.graph_depth > 0 {
        for root in config.roots.iter().collect::<BTreeSet<_>>() {
            add(store.graph_from_root(root, config.graph_depth, search_limit, max))?;
        }
    }
    add(store.history_search_with_max_privacy(query_text, search_limit, max))?;
    add(store.diagnostic_search_with_max_privacy(query_text, search_limit, max))?;
    add(store.test_result_search_with_max_privacy(query_text, search_limit, max))?;
    Ok(candidates)
}

fn search_candidate(result: arcweft_debug_sqlite::store::DebugChunkSearchResult) -> RagCandidate {
    let mut candidate = RagCandidate::new(result.chunk, result.hit.channel);
    if let Some(score) = result.hit.score {
        candidate.record_score(result.hit.channel, score);
    }
    candidate
}

fn agent_rag_record_local_embedding_fallback(
    store: &DebugStore,
    path: &Path,
    query: &str,
    model: &EmbeddingModelDescriptor,
) -> Result<(), String> {
    let diagnostic_id = format!(
        "agent-rag-local-embedding-fallback:{}",
        agent_content_hash(format!(
            "{}:{}:{}:{}",
            path.display(),
            query,
            model.model_id,
            model.model_revision
        ))
    );
    store
        .upsert_diagnostic(&DebugDiagnostic {
            diagnostic_id,
            program_hash: None,
            session_id: None,
            run_id: None,
            sequence: None,
            code: Some("AGENT_RAG_EMBEDDING_FALLBACK".to_owned()),
            severity: "warning".to_owned(),
            phase: "agent_rag".to_owned(),
            message: format!(
                "local embedding channel produced no hits for model {}@{}:{}; using lexical fallback channels",
                model.model_id, model.model_revision, model.dimensions
            ),
            source_path: Some(path.display().to_string()),
            start_byte: None,
            end_byte: None,
            related_ids: Vec::new(),
            payload: serde_json::json!({
                "provider": "local_hash",
                "model": {
                    "model_id": model.model_id,
                    "model_revision": model.model_revision,
                    "dimensions": model.dimensions,
                },
                "query": query,
                "fallback_channels": ["lexical", "graph", "history", "diagnostics", "test_result"],
                "reason": "no_vector_hits",
            }),
            created_unix_ms: 0,
        })
        .map_err(|error| {
            format!(
                "agent rag query failed to record local embedding fallback diagnostic in `{}`: {error}",
                path.display()
            )
        })
}

fn agent_rag_debug_db_vector_results(
    store: &DebugStore,
    path: &Path,
    query: &str,
    model: &EmbeddingModelDescriptor,
    search_limit: usize,
    max_privacy: PrivacyClass,
) -> Result<Vec<arcweft_debug_sqlite::store::DebugChunkSearchResult>, String> {
    let query_vector = local_hash_query_embedding(query, model.dimensions);
    store
        .vector_chunk_search_with_max_privacy(model, &query_vector, search_limit, max_privacy)
        .map_err(|error| agent_rag_debug_db_search_error(path, &error))
}

pub(super) fn agent_rag_local_embedding_model(
    options: &AgentRagQueryOptions,
) -> Result<EmbeddingModelDescriptor, String> {
    let model_id = options.local_embedding_model_id.trim();
    if model_id.is_empty() {
        return Err("agent rag query --local-embedding-model-id must not be empty".to_owned());
    }
    let model_revision = options.local_embedding_model_revision.trim();
    if model_revision.is_empty() {
        return Err(
            "agent rag query --local-embedding-model-revision must not be empty".to_owned(),
        );
    }
    if options.local_embedding_dimensions == 0 {
        return Err("agent rag query --local-embedding-dimensions must be at least 1".to_owned());
    }
    if options.local_embedding_dimensions > MAX_LOCAL_EMBEDDING_DIMENSIONS {
        return Err(format!(
            "agent rag query --local-embedding-dimensions must be at most {MAX_LOCAL_EMBEDDING_DIMENSIONS}"
        ));
    }
    Ok(EmbeddingModelDescriptor {
        model_id: model_id.to_owned(),
        model_revision: model_revision.to_owned(),
        dimensions: options.local_embedding_dimensions,
    })
}

pub(super) fn agent_rag_debug_db_search_error(
    path: &Path,
    error: &arcweft_debug_sqlite::store::DebugStoreError,
) -> String {
    format!(
        "agent rag query failed to search debug DB `{}`: {error}",
        path.display()
    )
}

fn agent_rag_candidate_from_search_result(
    result: arcweft_debug_sqlite::store::ChunkSearchResult,
) -> RagCandidate {
    let content_hash = StableHash::from_blake3_bytes(blake3::hash(result.body.as_bytes()).into());
    let mut candidate = RagCandidate::new(
        DebugChunk {
            id: result.hit.chunk_id,
            program_hash: None,
            source_kind: result.source_kind.chunk_kind(),
            source_key: format!("{}:{}", result.source_kind.as_str(), result.source_key),
            title: result.title,
            body: result.body,
            content_hash,
            semantic_hash: None,
            source_anchor: None,
            entity_ids: Vec::new(),
            privacy: result.privacy,
            metadata: BTreeMap::new(),
            created_unix_ms: 0,
        },
        result.hit.channel,
    );
    if let Some(score) = result.hit.score {
        candidate.record_score(result.hit.channel, score);
    }
    candidate
}

pub(super) fn persist_agent_rag_query_result(
    path: &Path,
    result: &AgentRagQueryResult,
    transport: &str,
) -> Result<(), String> {
    let store = DebugStore::open(path)
        .map_err(|error| format!("agent rag query failed to open debug DB: {error}"))?;
    store
        .upsert_program(&result.pack.query.program_hash, None, None, 0)
        .map_err(|error| format!("agent rag query failed to index RAG program: {error}"))?;
    let session_id = agent_rag_query_session_id(transport, &result.pack.query.query_id)?;
    store
        .upsert_session(&DebugSession {
            session_id: session_id.clone(),
            program_hash: Some(result.pack.query.program_hash.clone()),
            profile: "rag".to_owned(),
            transport: transport.to_owned(),
            started_unix_ms: 0,
            ended_unix_ms: Some(0),
            status: DebugSessionStatus::Finished,
            metadata: agent_rag_query_session_metadata(result),
        })
        .map_err(|error| format!("agent rag query failed to record RAG session: {error}"))?;
    for candidate in &result.candidates {
        let mut chunk = candidate.chunk.clone();
        chunk
            .program_hash
            .get_or_insert_with(|| result.pack.query.program_hash.clone());
        store
            .upsert_chunk(&chunk)
            .map_err(|error| format!("agent rag query failed to index RAG chunk: {error}"))?;
    }
    if !result.source_indexes.is_empty() {
        for source in &result.source_indexes {
            agent_rag_index_graph(&store, source)?;
        }
        let source_index_refs = result.source_indexes.iter().collect::<Vec<_>>();
        agent_rag_index_program_graph(&store, &result.pack.query.program_hash, &source_index_refs)?;
    }
    store
        .record_rag_context_pack(&result.pack, Some(&session_id), None, None, "selected", 0)
        .map_err(|error| format!("agent rag query failed to record RAG audit: {error}"))
}

pub(super) fn agent_rag_query_session_id(
    transport: &str,
    query_id: &str,
) -> Result<SessionId, String> {
    let suffix = agent_content_hash(format!("{transport}:{query_id}")).replace(':', ".");
    SessionId::new(format!("session.rag.{transport}.{suffix}"))
        .map_err(|error| format!("failed to build RAG session id: {error}"))
}

pub(super) fn agent_rag_query_session_metadata(
    result: &AgentRagQueryResult,
) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([
        (
            "query_id".to_owned(),
            serde_json::json!(result.pack.query.query_id),
        ),
        (
            "query_text".to_owned(),
            serde_json::json!(result.pack.query.text),
        ),
        (
            "item_count".to_owned(),
            serde_json::json!(result.pack.items.len()),
        ),
        (
            "truncated".to_owned(),
            serde_json::json!(result.pack.truncated),
        ),
        (
            "roots".to_owned(),
            serde_json::json!(
                result
                    .pack
                    .query
                    .roots
                    .iter()
                    .map(AgentPublicId::as_str)
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "graph_depth".to_owned(),
            serde_json::json!(result.pack.query.graph_depth),
        ),
        (
            "max_context_bytes".to_owned(),
            serde_json::json!(result.pack.query.max_context_bytes),
        ),
    ])
}

fn agent_trace_rag_candidates(trace: &ValidatedScriptTrace) -> Result<Vec<RagCandidate>, String> {
    let records = &trace.records;
    let mut candidates = Vec::with_capacity(records.len() + 1);
    candidates.push(agent_rag_json_candidate(
        "trace.summary",
        "Agent trace summary",
        ChunkSourceKind::GraphSummary,
        SearchChannel::Summary,
        &serde_json::to_value(&trace.report)
            .map_err(|error| format!("failed to serialize trace summary: {error}"))?,
        Vec::new(),
        PrivacyClass::Project,
    )?);
    candidates.extend(
        records
            .iter()
            .map(|record| {
                let value = serde_json::to_value(record)
                    .map_err(|error| format!("failed to serialize trace record: {error}"))?;
                agent_rag_json_candidate(
                    &format!("trace.record.{}", record.sequence),
                    &format!(
                        "Trace record {} {}",
                        record.sequence,
                        agent_trace_kind_name(record.kind)
                    ),
                    ChunkSourceKind::AgentTrace,
                    SearchChannel::Trace,
                    &value,
                    agent_trace_record_entity_ids(
                        Some(record.run_id.as_str()),
                        record.session_id.as_ref().map(SessionId::as_str),
                        Some(agent_trace_kind_name(record.kind)),
                    ),
                    PrivacyClass::for_payload(&value),
                )
            })
            .collect::<Result<Vec<_>, _>>()?,
    );
    Ok(candidates)
}

pub(super) fn agent_rag_json_candidate(
    source_key: &str,
    title: &str,
    source_kind: ChunkSourceKind,
    preferred_channel: SearchChannel,
    value: &serde_json::Value,
    entity_ids: Vec<AgentPublicId>,
    privacy: PrivacyClass,
) -> Result<RagCandidate, String> {
    let body = serde_json::to_string_pretty(value)
        .map_err(|error| format!("failed to serialize RAG candidate body: {error}"))?;
    Ok(agent_rag_candidate(
        source_key,
        title,
        source_kind,
        preferred_channel,
        body,
        AgentRagCandidateMeta {
            entity_ids,
            privacy,
            source_anchor: None,
            semantic_hash: None,
            metadata: BTreeMap::new(),
        },
    ))
}
