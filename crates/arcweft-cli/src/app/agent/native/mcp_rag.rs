use super::{
    AgentMcpState, AgentObservedObject, AgentRagCandidateMeta, AgentRagQueryConfig, AgentResource,
    AgentResourceBody, BTreeMap, ChunkSourceKind, DEFAULT_LOCAL_EMBEDDING_DIMENSIONS,
    DEFAULT_LOCAL_EMBEDDING_MODEL_ID, DEFAULT_LOCAL_EMBEDDING_MODEL_REVISION, DebugRagQueryAudit,
    DebugStore, EmbeddingModelDescriptor, MAX_LOCAL_EMBEDDING_DIMENSIONS, McpCallToolResult,
    NativeAdapterRegistrar, Path, PathBuf, PrivacyClass, PublicId, RagCandidate, RagContextItem,
    RagContextPack, SearchChannel, agent_mcp_bool_argument, agent_mcp_debug_store_path,
    agent_mcp_json_tool_result, agent_mcp_non_empty_string_argument,
    agent_mcp_observation_state_summary, agent_mcp_observe_if_requested,
    agent_mcp_resource_privacy, agent_mcp_u32_argument, agent_mcp_usize_argument,
    agent_rag_candidate, agent_rag_json_candidate, agent_rag_root, agent_trace_record_entity_ids,
    persist_agent_rag_query_result,
};

pub(super) fn agent_mcp_call_rag_query(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let query_text = arguments
        .get("query")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .ok_or_else(|| "arcweft.rag.query requires non-empty arguments.query".to_owned())?;
    let limit = agent_mcp_usize_argument(arguments, "limit")?.unwrap_or(8);
    if limit == 0 {
        return Err("arcweft.rag.query argument limit must be at least 1".to_owned());
    }
    let max_context_bytes =
        agent_mcp_usize_argument(arguments, "max_context_bytes")?.unwrap_or(32 * 1024);
    if max_context_bytes == 0 {
        return Err("arcweft.rag.query argument max_context_bytes must be at least 1".to_owned());
    }
    let graph_depth =
        agent_mcp_u32_argument(arguments, "graph_depth", "arcweft.rag.query")?.unwrap_or(1);
    let roots = agent_mcp_rag_roots(arguments)?;
    let max_privacy = agent_mcp_max_privacy_argument(arguments, "arcweft.rag.query")?;
    let local_embedding =
        agent_mcp_bool_argument(arguments, "local_embedding", "arcweft.rag.query")?
            .unwrap_or(false);
    if local_embedding && agent_mcp_optional_debug_store_path(arguments).is_none() {
        return Err("arcweft.rag.query local_embedding requires arguments.path".to_owned());
    }
    let config = AgentRagQueryConfig {
        roots,
        graph_depth,
        limit,
        max_context_bytes,
        max_privacy,
        local_embedding: local_embedding
            .then(|| agent_mcp_rag_local_embedding_model(arguments))
            .transpose()?,
    };
    let result = config.execute(
        query_text,
        &agent_mcp_rag_source_inputs(arguments)?,
        agent_mcp_optional_debug_store_path(arguments).map(Path::new),
        agent_mcp_rag_candidates(state)?,
    )?;
    if result.candidates.is_empty() {
        return Err(
            "arcweft.rag.query requires an observation, trace, source or indexed context"
                .to_owned(),
        );
    }
    if let Some(path) = agent_mcp_optional_debug_store_path(arguments) {
        persist_agent_rag_query_result(std::path::Path::new(path), &result, "mcp")?;
    }
    let pack = result.pack;
    let value = serde_json::to_value(&pack)
        .map_err(|error| format!("failed to serialize Agent RAG context pack: {error}"))?;
    state.rag_context_packs.push(pack);
    agent_mcp_json_tool_result(&value, "RAG context pack")
}

enum RagReadSource<'a> {
    Cached(&'a RagContextPack),
    Stored(Box<DebugRagQueryAudit>),
}

struct RagReadback<'a> {
    source: RagReadSource<'a>,
    max_privacy: PrivacyClass,
}

impl<'a> RagReadback<'a> {
    fn load(
        arguments: &serde_json::Value,
        state: &'a AgentMcpState,
        tool: &str,
    ) -> Result<Self, String> {
        let max_privacy = agent_mcp_max_privacy_argument(arguments, tool)?;
        let query_id = arguments
            .get("query_id")
            .map(|value| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| format!("{tool} requires a non-empty query_id"))
            })
            .transpose()?;
        let cached = state
            .rag_context_packs
            .iter()
            .rev()
            .find(|pack| query_id.is_none_or(|id| pack.query.query_id == id));
        let source = if let Some(pack) = cached {
            RagReadSource::Cached(pack)
        } else {
            let query_id = query_id
                .ok_or_else(|| format!("{tool} requires a prior arcweft.rag.query call"))?;
            let path = agent_mcp_debug_store_path(arguments);
            let store = DebugStore::open(path)
                .map_err(|error| format!("{tool} failed to open `{path}`: {error}"))?;
            let audit = store
                .rag_query_audit_with_max_privacy(query_id, max_privacy)
                .map_err(|error| {
                    format!("{tool} failed to read RAG query `{query_id}` from `{path}`: {error}")
                })?;
            RagReadSource::Stored(Box::new(audit))
        };
        Ok(Self {
            source,
            max_privacy,
        })
    }

    fn pack(&self) -> &RagContextPack {
        match &self.source {
            RagReadSource::Cached(pack) => pack,
            RagReadSource::Stored(audit) => &audit.pack,
        }
    }

    fn items(&self) -> impl Iterator<Item = &RagContextItem> {
        self.pack().visible_items(self.max_privacy)
    }
}

pub(super) fn agent_mcp_call_rag_explain(
    arguments: &serde_json::Value,
    state: &AgentMcpState,
) -> Result<McpCallToolResult, String> {
    let read = RagReadback::load(arguments, state, "arcweft.rag.explain")?;
    let pack = read.pack();
    let items = read
        .items()
        .map(RagContextItem::summary)
        .collect::<Vec<_>>();
    let mut value = serde_json::json!({
        "schema_version": pack.schema_version,
        "query": pack.query,
        "item_count": items.len(),
        "truncated": pack.truncated,
        "items": items,
    });
    if let RagReadSource::Stored(audit) = &read.source {
        value["session_id"] = serde_json::json!(audit.session_id);
        value["run_id"] = serde_json::json!(audit.run_id);
        value["status"] = serde_json::json!(audit.status);
        value["created_unix_ms"] = serde_json::json!(audit.created_unix_ms);
        value["source"] = serde_json::json!("debug_store");
    }
    agent_mcp_json_tool_result(&value, "RAG explanation")
}

#[derive(serde::Serialize)]
struct RagItemRead<'a> {
    query_id: &'a str,
    #[serde(flatten)]
    summary: arcweft_debug_model::rag::RagItemSummary<'a>,
    body: &'a str,
    truncated: bool,
    returned_bytes: usize,
}

pub(super) fn agent_mcp_call_rag_context_read(
    arguments: &serde_json::Value,
    state: &AgentMcpState,
) -> Result<McpCallToolResult, String> {
    let chunk_id = agent_mcp_non_empty_string_argument(arguments, "chunk_id")
        .ok_or_else(|| "arcweft.rag.context.read requires arguments.chunk_id".to_owned())?;
    let max_bytes = agent_mcp_usize_argument(arguments, "max_bytes")?.unwrap_or(8192);
    if max_bytes == 0 {
        return Err("arcweft.rag.context.read argument max_bytes must be at least 1".to_owned());
    }
    let read = RagReadback::load(arguments, state, "arcweft.rag.context.read")?;
    let query_id = read.pack().query.query_id.as_str();
    let item = read
        .items()
        .find(|item| item.chunk_id.as_str() == chunk_id)
        .ok_or_else(|| {
            format!(
                "arcweft.rag.context.read could not find chunk_id `{chunk_id}` in query {query_id}"
            )
        })?;
    let body = item.body_prefix(max_bytes);
    let value = serde_json::json!(RagItemRead {
        query_id,
        summary: item.summary(),
        body,
        truncated: body.len() < item.body.len(),
        returned_bytes: body.len(),
    });
    agent_mcp_json_tool_result(&value, "RAG context item")
}

pub(super) fn agent_mcp_rag_context_pack(
    state: &AgentMcpState,
    query_text: &str,
    roots: Vec<PublicId>,
    graph_depth: u32,
    limit: usize,
    max_context_bytes: usize,
    max_privacy: PrivacyClass,
) -> Result<RagContextPack, String> {
    let config = AgentRagQueryConfig {
        roots,
        graph_depth,
        limit,
        max_context_bytes,
        max_privacy,
        local_embedding: None,
    };
    config
        .execute(query_text, &[], None, agent_mcp_rag_candidates(state)?)
        .map(|result| result.pack)
}

pub(super) fn agent_mcp_rag_local_embedding_model(
    arguments: &serde_json::Value,
) -> Result<EmbeddingModelDescriptor, String> {
    let model_id = agent_mcp_non_empty_string_argument(arguments, "local_embedding_model_id")
        .unwrap_or(DEFAULT_LOCAL_EMBEDDING_MODEL_ID);
    let model_revision =
        agent_mcp_non_empty_string_argument(arguments, "local_embedding_model_revision")
            .unwrap_or(DEFAULT_LOCAL_EMBEDDING_MODEL_REVISION);
    let dimensions =
        agent_mcp_u32_argument(arguments, "local_embedding_dimensions", "arcweft.rag.query")?
            .unwrap_or(DEFAULT_LOCAL_EMBEDDING_DIMENSIONS);
    if dimensions == 0 {
        return Err(
            "arcweft.rag.query argument local_embedding_dimensions must be at least 1".to_owned(),
        );
    }
    if dimensions > MAX_LOCAL_EMBEDDING_DIMENSIONS {
        return Err(format!(
            "arcweft.rag.query argument local_embedding_dimensions must be at most {MAX_LOCAL_EMBEDDING_DIMENSIONS}"
        ));
    }
    Ok(EmbeddingModelDescriptor {
        model_id: model_id.to_owned(),
        model_revision: model_revision.to_owned(),
        dimensions,
    })
}

pub(super) fn agent_mcp_optional_debug_store_path(arguments: &serde_json::Value) -> Option<&str> {
    arguments
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

pub(super) fn agent_mcp_rag_source_inputs(
    arguments: &serde_json::Value,
) -> Result<Vec<PathBuf>, String> {
    let mut inputs = Vec::new();
    if let Some(source) = agent_mcp_non_empty_string_argument(arguments, "source") {
        inputs.push(PathBuf::from(source));
    }
    let Some(sources) = arguments.get("sources") else {
        return Ok(inputs);
    };
    match sources {
        serde_json::Value::String(source) => {
            let source = source.trim();
            if !source.is_empty() {
                inputs.push(PathBuf::from(source));
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                let source = item
                    .as_str()
                    .map(str::trim)
                    .filter(|source| !source.is_empty())
                    .ok_or_else(|| {
                        "arcweft.rag.query argument sources must contain non-empty strings"
                            .to_owned()
                    })?;
                inputs.push(PathBuf::from(source));
            }
        }
        _ => {
            return Err(
                "arcweft.rag.query argument sources must be a string or an array of strings"
                    .to_owned(),
            );
        }
    }
    Ok(inputs)
}

pub(super) fn agent_mcp_rag_candidates(state: &AgentMcpState) -> Result<Vec<RagCandidate>, String> {
    let mut candidates = Vec::new();
    if let Some(report) = &state.report {
        let summary = agent_mcp_observation_state_summary(report);
        candidates.push(agent_rag_json_candidate(
            "observation.summary",
            "Observation state summary",
            ChunkSourceKind::GraphSummary,
            SearchChannel::Summary,
            &summary,
            Vec::new(),
            PrivacyClass::Project,
        )?);
        candidates.push(agent_rag_json_candidate(
            "observation.actions",
            "Agent action targets",
            ChunkSourceKind::GraphSummary,
            SearchChannel::Graph,
            &serde_json::to_value(&report.actions)
                .map_err(|error| format!("failed to serialize Agent actions: {error}"))?,
            Vec::new(),
            PrivacyClass::Project,
        )?);
        for object in &report.objects {
            candidates.push(agent_rag_json_candidate(
                &format!("object.{}", object.id),
                &format!("Observed object {} role {}", object.id, object.role),
                ChunkSourceKind::GraphSummary,
                SearchChannel::Graph,
                &serde_json::to_value(object)
                    .map_err(|error| format!("failed to serialize observed object: {error}"))?,
                agent_mcp_object_entity_ids(object),
                PrivacyClass::Project,
            )?);
        }
        for signal in &report.signals {
            candidates.push(agent_rag_json_candidate(
                &format!("signal.{}", signal.name),
                &format!("Signal {}", signal.name),
                ChunkSourceKind::AgentTrace,
                SearchChannel::Trace,
                &serde_json::to_value(signal)
                    .map_err(|error| format!("failed to serialize Agent signal: {error}"))?,
                agent_mcp_public_ids([signal.name.as_str()]),
                PrivacyClass::Project,
            )?);
        }
        for metric in &report.metrics {
            candidates.push(agent_rag_json_candidate(
                &format!("metric.{}", metric.name),
                &format!("Metric {}", metric.name),
                ChunkSourceKind::AgentTrace,
                SearchChannel::Trace,
                &serde_json::to_value(metric)
                    .map_err(|error| format!("failed to serialize Agent metric: {error}"))?,
                agent_mcp_public_ids([metric.name.as_str()]),
                PrivacyClass::Project,
            )?);
        }
        for (index, log) in report.logs.iter().enumerate() {
            candidates.push(agent_rag_json_candidate(
                &format!("log.{index}"),
                &format!("Runtime log {} {}", log.level, index),
                ChunkSourceKind::AgentTrace,
                SearchChannel::Trace,
                &serde_json::to_value(log)
                    .map_err(|error| format!("failed to serialize runtime log: {error}"))?,
                Vec::new(),
                PrivacyClass::Project,
            )?);
        }
        for diagnostic in &report.diagnostics {
            candidates.push(agent_rag_json_candidate(
                &format!("diagnostic.{}.{}", diagnostic.step, candidates.len()),
                &format!(
                    "Diagnostic {:?} step {}",
                    diagnostic.severity, diagnostic.step
                ),
                ChunkSourceKind::Diagnostic,
                SearchChannel::Diagnostics,
                &serde_json::to_value(diagnostic)
                    .map_err(|error| format!("failed to serialize Agent diagnostic: {error}"))?,
                agent_mcp_public_ids(
                    [
                        diagnostic.source.as_deref(),
                        diagnostic.effect_id.as_deref(),
                    ]
                    .into_iter()
                    .flatten(),
                ),
                PrivacyClass::Project,
            )?);
        }
    }
    for resource in &state.trace_resources {
        candidates.extend(agent_mcp_trace_resource_rag_candidates(resource)?);
    }
    Ok(candidates)
}

fn trace_entity_ids(value: &serde_json::Value) -> Vec<PublicId> {
    let field = |key: &str| value.get(key).and_then(serde_json::Value::as_str);
    agent_trace_record_entity_ids(field("run_id"), field("session_id"), field("kind"))
}

pub(super) fn agent_mcp_trace_resource_rag_candidates(
    resource: &AgentResource,
) -> Result<Vec<RagCandidate>, String> {
    let AgentResourceBody::Json(value) = &resource.body else {
        return Ok(vec![agent_rag_candidate(
            &resource.uri,
            &format!("Trace resource {}", resource.uri),
            ChunkSourceKind::AgentTrace,
            SearchChannel::Trace,
            agent_mcp_resource_body_text(resource)?,
            AgentRagCandidateMeta {
                entity_ids: Vec::new(),
                privacy: agent_mcp_resource_privacy(resource),
                source_anchor: None,
                semantic_hash: None,
                metadata: BTreeMap::new(),
            },
        )]);
    };
    let Some(records) = value.as_array() else {
        return Ok(vec![agent_rag_json_candidate(
            &resource.uri,
            &format!("Trace resource {}", resource.uri),
            ChunkSourceKind::AgentTrace,
            SearchChannel::Trace,
            value,
            trace_entity_ids(value),
            PrivacyClass::for_payload(value),
        )?]);
    };
    records
        .iter()
        .enumerate()
        .map(|(index, record)| {
            let title = record
                .get("kind")
                .and_then(serde_json::Value::as_str)
                .map_or_else(
                    || format!("Trace record {index}"),
                    |kind| format!("Trace record {index} {kind}"),
                );
            agent_rag_json_candidate(
                &format!("{}.record.{index}", resource.uri),
                &title,
                ChunkSourceKind::AgentTrace,
                SearchChannel::Trace,
                record,
                trace_entity_ids(record),
                PrivacyClass::for_payload(record),
            )
        })
        .collect()
}

pub(super) fn agent_mcp_resource_body_text(resource: &AgentResource) -> Result<String, String> {
    match &resource.body {
        AgentResourceBody::Json(value) => serde_json::to_string_pretty(value)
            .map_err(|error| format!("failed to serialize Agent resource body: {error}")),
        AgentResourceBody::Text(text) => Ok(text.clone()),
        AgentResourceBody::BytesBase64(_) => Ok(format!(
            "binary resource {} mime_type={} hash={}",
            resource.uri, resource.mime_type, resource.hash
        )),
    }
}

pub(super) fn agent_mcp_rag_roots(arguments: &serde_json::Value) -> Result<Vec<PublicId>, String> {
    let Some(roots) = arguments.get("roots") else {
        return Ok(Vec::new());
    };
    let roots = roots
        .as_array()
        .ok_or_else(|| "arcweft.rag.query argument roots must be an array".to_owned())?;
    roots
        .iter()
        .map(|root| {
            let value = root
                .as_str()
                .ok_or_else(|| "arcweft.rag.query roots must contain only strings".to_owned())?;
            agent_rag_root(value)
        })
        .collect()
}

pub(super) fn agent_mcp_max_privacy_argument(
    arguments: &serde_json::Value,
    tool: &str,
) -> Result<PrivacyClass, String> {
    let Some(value) = arguments.get("max_privacy") else {
        return Ok(PrivacyClass::Project);
    };
    let value = value
        .as_str()
        .ok_or_else(|| format!("{tool} argument max_privacy must be a string"))?;
    PrivacyClass::parse(value).ok_or_else(|| {
        format!("{tool} argument max_privacy must be one of public, project, sensitive, or secret")
    })
}

pub(super) fn agent_mcp_observation_debug_read_privacy_error(
    resource: &str,
    privacy: PrivacyClass,
    max_privacy: PrivacyClass,
) -> Option<serde_json::Value> {
    (!privacy.is_allowed_by(max_privacy)).then(|| {
        serde_json::json!({
            "status": "blocked",
            "error": format!(
                "arcweft.{resource} is {privacy} and exceeds max_privacy {max_privacy}",
                privacy = privacy.as_str(),
                max_privacy = max_privacy.as_str(),
            ),
            "resource": resource,
            "privacy": privacy.as_str(),
            "max_privacy": max_privacy.as_str(),
        })
    })
}

pub(super) fn agent_mcp_object_entity_ids(object: &AgentObservedObject) -> Vec<PublicId> {
    agent_mcp_public_ids(
        [Some(object.id.as_str()), object.entity.as_deref()]
            .into_iter()
            .flatten(),
    )
}

pub(super) fn agent_mcp_public_ids<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<PublicId> {
    values
        .into_iter()
        .filter_map(|value| PublicId::new(value.to_owned()).ok())
        .collect()
}
