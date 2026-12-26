use super::*;

pub(super) fn agent_mcp_observe_if_requested(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), String> {
    let Some(options) = observation_options(arguments)? else {
        return Ok(());
    };
    let observed = agent_mcp_run_observation(&options, adapter_registrars)?;
    agent_mcp_store_observation(state, observed);
    Ok(())
}

pub(super) fn agent_mcp_json_tool_result(
    value: &serde_json::Value,
    context: &str,
) -> Result<McpCallToolResult, String> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("failed to serialize Agent {context}: {error}"))?;
    Ok(McpCallToolResult {
        content: vec![McpContentBlock::Text { text }],
        is_error: false,
    })
}

pub(super) fn agent_mcp_json_tool_error(
    value: &serde_json::Value,
    context: &str,
) -> Result<McpCallToolResult, String> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("failed to serialize Agent {context}: {error}"))?;
    Ok(McpCallToolResult {
        content: vec![McpContentBlock::Text { text }],
        is_error: true,
    })
}

pub(super) fn agent_mcp_observation_state_summary(
    report: &AgentObservationReport,
) -> serde_json::Value {
    serde_json::json!({
        "status": report.status,
        "final_status": report.final_status,
        "tick": report.tick,
        "frame_id": report.frame_id,
        "state_hash": report.state_hash,
        "render_hash": report.render_hash,
        "source": report.source,
        "steps": report.steps,
        "task_requests": report.task_requests,
        "capture_time_millis": report.capture_time_millis,
    })
}

pub(super) fn agent_mcp_wait_report_value(
    report: &AgentObservationReport,
    matched: bool,
    stable_seen_before: u32,
    polls: u64,
) -> serde_json::Value {
    serde_json::json!({
        "matched": matched,
        "stable_seen_before": stable_seen_before,
        "polls": polls,
        "tick": report.tick,
        "frame_id": report.frame_id,
        "state_hash": report.state_hash,
        "render_hash": report.render_hash,
        "final_status": report.final_status,
        "signals": report.signals,
        "metrics": report.metrics,
    })
}

pub(super) fn agent_mcp_predicate_matches(
    predicate: &Predicate,
    report: &AgentObservationReport,
) -> bool {
    match predicate {
        Predicate::Compare { probe, op, value } => {
            agent_mcp_probe_value(probe, report).is_some_and(|actual| op.matches(&actual, value))
        }
        Predicate::Exists { probe } => agent_mcp_probe_value(probe, report).is_some(),
        Predicate::ActionEnabled { target } => report
            .actions
            .iter()
            .any(|action| action.enabled && action.target == target.as_str()),
        Predicate::DiagnosticsHasError => report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == AgentDiagnosticSeverity::Error),
        Predicate::All { predicates } => predicates
            .iter()
            .all(|predicate| agent_mcp_predicate_matches(predicate, report)),
        Predicate::Any { predicates } => predicates
            .iter()
            .any(|predicate| agent_mcp_predicate_matches(predicate, report)),
        Predicate::Not { predicate } => !agent_mcp_predicate_matches(predicate, report),
    }
}

pub(super) fn agent_mcp_probe_value(
    probe: &Probe,
    report: &AgentObservationReport,
) -> Option<AgentValue> {
    match probe {
        Probe::Signal { target } => agent_mcp_assignment_value(&report.signals, target.as_str()),
        Probe::Metric { target } => agent_mcp_assignment_value(&report.metrics, target.as_str()),
        Probe::StatePath { path } => serde_json::to_value(report)
            .ok()
            .and_then(|value| agent_json_path(&value, path.as_str()).cloned())
            .and_then(|value| agent_mcp_agent_value(&value).ok()),
        Probe::ObservationField { path } if path.as_str() == "tick" => {
            u64::try_from(report.tick).ok().map(AgentValue::U64)
        }
        Probe::ObservationField { path } if path.as_str() == "frame_id" => {
            Some(AgentValue::String(report.frame_id.clone()))
        }
        Probe::ObservationField { path } if path.as_str() == "state_hash" => {
            Some(AgentValue::String(report.state_hash.clone()))
        }
        Probe::ObservationField { path } if path.as_str() == "render_hash" => {
            Some(AgentValue::String(report.render_hash.clone()))
        }
        Probe::ObservationField { path } => path
            .as_str()
            .strip_prefix("signals.")
            .and_then(|signal| agent_mcp_assignment_value(&report.signals, signal))
            .or_else(|| {
                path.as_str()
                    .strip_prefix("metrics.")
                    .and_then(|metric| agent_mcp_assignment_value(&report.metrics, metric))
            })
            .or_else(|| {
                serde_json::to_value(report)
                    .ok()
                    .and_then(|value| agent_json_path(&value, path.as_str()).cloned())
                    .and_then(|value| agent_mcp_agent_value(&value).ok())
            }),
    }
}

pub(super) fn agent_mcp_assignment_value(
    assignments: &[AgentAssignment],
    name: &str,
) -> Option<AgentValue> {
    let target = PublicId::new(name.trim_start_matches('@')).ok()?;
    let mut matches = assignments
        .iter()
        .filter(|assignment| assignment.name.trim_start_matches('@') == target.as_str());
    let assignment = matches.next()?;
    matches.next().is_none().then(|| assignment.value.clone())
}

pub(super) fn agent_json_path<'a>(
    value: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    if path.is_empty() {
        return Some(value);
    }
    path.split('.').try_fold(value, |current, segment| {
        current.as_object().and_then(|object| object.get(segment))
    })
}

pub(super) fn agent_mcp_call_trace_read(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
) -> Result<McpCallToolResult, String> {
    let path = arguments
        .get("path")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "arcweft.trace.read requires arguments.path".to_owned())?;
    let records = super::read_and_validate_agent_trace_records(Path::new(path))?;
    let resource = trace_resource(&records)
        .map_err(|error| format!("failed to construct Agent trace resource: {error}"))?;
    state
        .trace_resources
        .retain(|cached| cached.uri != resource.uri);
    state.trace_resources.push(resource.clone());
    let published = agent_publish_resource_for_state(state, resource)?;
    tool_result_for_resource(&published)
        .map_err(|error| format!("failed to serialize MCP trace resource: {error}"))
}

pub(super) fn agent_mcp_run_observation(
    options: &AgentObserveOptions,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<AgentMcpObservation, String> {
    validate_agent_observe_options(options).map_err(|_| "invalid observe options".to_owned())?;
    let mut runtime = native_player_runtime_state_for_options(options, adapter_registrars)
        .map_err(|_| "failed to initialize player-backed MCP observe runtime".to_owned())?;
    let mut observed =
        observe_native_player_runtime(&mut runtime, &(options).into(), BundleStepInput::default())
            .map_err(|_| "failed to run player-backed MCP observe runtime".to_owned())?;
    let image_output =
        agent_observe_image_output(&mut observed.report, options, &observed.image_frames)
            .map_err(|_| "failed to build MCP observe image output".to_owned())?;
    Ok(AgentMcpObservation {
        report: observed.report,
        image_output,
        image_frames: observed.image_frames,
        runtime,
        frame_request: super::player_observation::NativeFrameObservationRequest::for_progress(
            options,
        ),
    })
}

pub(super) fn agent_mcp_observe_runtime(
    runtime: &mut NativeAgentRuntimeState,
    options: &super::player_observation::NativeFrameObservationRequest,
    step_input: BundleStepInput,
    _adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<AgentMcpFrame, String> {
    let observed = observe_native_player_runtime(runtime, options, step_input)
        .map_err(|_| "failed to run player-backed MCP observe runtime".to_owned())?;
    let resources = agent_observe_list_resources(&observed.report, None)
        .map_err(|_| "failed to build MCP action resources".to_owned())?;
    Ok(AgentMcpFrame {
        report: observed.report,
        image_output: None,
        image_frames: observed.image_frames,
        resources,
    })
}

#[derive(Debug, thiserror::Error)]
pub(super) enum ResourceReadError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("no observation or trace is available for this resource")]
    NotObserved,
    #[error("failed to read Agent resource `{0}`")]
    Unavailable(String),
    #[error("resource {uri} is {} and exceeds max_privacy {}", .privacy.as_str(), .max_privacy.as_str())]
    Blocked {
        uri: AgentResourceUri,
        privacy: PrivacyClass,
        max_privacy: PrivacyClass,
    },
    #[error("resource publication failed: {0}")]
    Publication(String),
    #[error("resource audit failed: {0}")]
    Audit(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl ResourceReadError {
    pub(super) fn blocked_details(&self) -> Option<serde_json::Value> {
        let Self::Blocked {
            uri,
            privacy,
            max_privacy,
        } = self
        else {
            return None;
        };
        Some(serde_json::json!({
            "status": "blocked",
            "error": self.to_string(),
            "resource": uri,
            "privacy": privacy,
            "max_privacy": max_privacy,
        }))
    }
}

impl AgentMcpState {
    /// Both MCP read surfaces resolve, authorize and publish the same resource.
    /// Only the tool surface can request a persistent audit.
    pub(super) fn read_resource<T>(
        &mut self,
        params: &serde_json::Value,
        surface: &str,
        audit_path: Option<&str>,
        encode: impl FnOnce(
            &arcweft_agent_policy::PublishedAgentResource,
        ) -> Result<T, serde_json::Error>,
    ) -> Result<T, ResourceReadError> {
        let max_privacy = agent_mcp_max_privacy_argument(params, surface)
            .map_err(ResourceReadError::InvalidRequest)?;
        let uri = agent_mcp_non_empty_string_argument(params, "uri").ok_or_else(|| {
            ResourceReadError::InvalidRequest(format!("{surface} requires a URI"))
        })?;
        let authorize = |resource: &AgentResource, privacy: PrivacyClass| {
            let allowed = privacy.is_allowed_by(max_privacy);
            if let Some(path) = audit_path {
                agent_mcp_audit_resource_read(path, uri, resource, privacy, max_privacy, allowed)
                    .map_err(ResourceReadError::Audit)?;
            }
            if allowed {
                Ok(())
            } else {
                Err(ResourceReadError::Blocked {
                    uri: resource.uri.clone(),
                    privacy,
                    max_privacy,
                })
            }
        };
        if let Some(entry) = self.published_resources.get(uri) {
            authorize(entry.published.resource(), entry.privacy)?;
            return Ok(encode(&entry.published)?);
        }
        let resource = self.resolve_resource(uri)?;
        authorize(&resource, agent_mcp_resource_privacy(&resource))?;
        let published = agent_publish_resource_for_state(self, resource)
            .map_err(ResourceReadError::Publication)?;
        Ok(encode(&published)?)
    }

    fn resolve_resource(&self, uri: &str) -> Result<AgentResource, ResourceReadError> {
        if let Some(resource) = agent_mcp_session_context_resource_for_uri(self, uri)?
            .or_else(|| agent_mcp_cached_trace_resource(self, uri))
            .or_else(|| agent_mcp_cached_capture_resource(self, uri))
        {
            return Ok(resource);
        }
        let report = self.report.as_ref().ok_or(ResourceReadError::NotObserved)?;
        let unavailable = |_| ResourceReadError::Unavailable(uri.to_owned());
        if let Some(image) =
            agent_observe_cached_image_resource(report, self.image_output.as_ref(), uri)
                .map_err(unavailable)?
        {
            return Ok(image);
        }
        agent_observe_resource_by_uri_with_page_and_time_and_frame_store(
            report,
            uri,
            None,
            agent_report_capture_time_seconds(report),
            &self.image_frames,
        )
        .map_err(unavailable)
    }
}

pub(super) fn agent_mcp_call_resource_read(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
) -> Result<McpCallToolResult, String> {
    match state.read_resource(
        arguments,
        "arcweft.resource.read",
        agent_mcp_optional_debug_store_path(arguments),
        tool_result_for_resource,
    ) {
        Ok(result) => Ok(result),
        Err(error) => match error.blocked_details() {
            Some(details) => agent_mcp_json_tool_error(&details, "resource privacy"),
            None => Err(error.to_string()),
        },
    }
}

fn agent_mcp_audit_resource_read(
    path: &str,
    requested_uri: &str,
    resource: &AgentResource,
    privacy: PrivacyClass,
    max_privacy: PrivacyClass,
    allowed: bool,
) -> Result<(), String> {
    let mut store = DebugStore::open(path).map_err(|error| {
        format!("arcweft.resource.read failed to open audit store `{path}`: {error}")
    })?;
    let session_id = SessionId::new("session.mcp.resource_read")
        .map_err(|error| format!("invalid MCP resource audit session id: {error}"))?;
    store
        .upsert_session(&DebugSession {
            session_id: session_id.clone(),
            program_hash: None,
            profile: "mcp".to_owned(),
            transport: "stdio".to_owned(),
            started_unix_ms: 0,
            ended_unix_ms: None,
            status: DebugSessionStatus::Running,
            metadata: BTreeMap::from([(
                "surface".to_owned(),
                serde_json::Value::String("arcweft.resource.read".to_owned()),
            )]),
        })
        .map_err(|error| {
            format!("arcweft.resource.read failed to upsert audit session in `{path}`: {error}")
        })?;
    let outcome = if allowed { "allowed" } else { "blocked" };
    let sequence = store.next_event_sequence(&session_id).map_err(|error| {
        format!("arcweft.resource.read failed to allocate audit sequence in `{path}`: {error}")
    })?;
    store
        .append(&DebugEvent {
            schema_version: 1,
            session_id,
            run_id: None,
            sequence,
            tick: None,
            kind: DebugEventKind::ResourceRead,
            payload: serde_json::json!({
                "surface": "arcweft.resource.read",
                "requested_uri": requested_uri,
                "resolved_uri": resource.uri,
                "kind": resource.kind,
                "mime_type": resource.mime_type,
                "hash": resource.hash,
                "privacy": privacy.as_str(),
                "max_privacy": max_privacy.as_str(),
                "outcome": outcome,
            }),
            created_unix_ms: 0,
        })
        .map_err(|error| {
            format!("arcweft.resource.read failed to write audit event to `{path}`: {error}")
        })?;
    Ok(())
}

pub(super) fn agent_mcp_resource_privacy(resource: &AgentResource) -> PrivacyClass {
    if resource.kind == AgentResourceKind::Image
        || resource.image.is_some()
        || matches!(resource.body, AgentResourceBody::BytesBase64(_))
    {
        return PrivacyClass::Sensitive;
    }
    match &resource.body {
        AgentResourceBody::Json(value) => PrivacyClass::for_payload(value),
        AgentResourceBody::Text(_) => PrivacyClass::Project,
        AgentResourceBody::BytesBase64(_) => PrivacyClass::Sensitive,
    }
}

pub(super) fn agent_mcp_current_resources(
    state: &AgentMcpState,
) -> Result<Vec<AgentResource>, ExitCode> {
    let mut resources = if let Some(report) = &state.report {
        agent_observe_list_resources(report, state.image_output.as_ref())?
    } else {
        Vec::new()
    };
    if let Some(context) = agent_mcp_session_context_resource(state).map_err(|error| {
        eprintln!("error: failed to build Agent session context: {error}");
        ExitCode::FAILURE
    })? {
        resources.retain(|candidate| candidate.uri != context.uri);
        resources.insert(0, context);
    }
    for resource in state
        .capture_resources
        .iter()
        .chain(state.trace_resources.iter())
    {
        resources.retain(|candidate| candidate.uri != resource.uri);
        resources.push(resource.clone());
    }
    Ok(resources)
}

fn agent_mcp_session_context_resource_for_uri(
    state: &AgentMcpState,
    uri: &str,
) -> Result<Option<AgentResource>, serde_json::Error> {
    agent_mcp_session_context_resource(state).map(|resource| {
        resource.filter(|resource| {
            resource.uri == uri
                || agent_uri_without_query(&resource.uri).is_some_and(|base| base == uri)
        })
    })
}

pub(super) fn agent_mcp_session_context_resource(
    state: &AgentMcpState,
) -> Result<Option<AgentResource>, serde_json::Error> {
    if state.report.is_none()
        && state.capture_resources.is_empty()
        && state.trace_resources.is_empty()
        && state.rag_context_packs.is_empty()
        && state.runtime.is_none()
    {
        return Ok(None);
    }
    let session_id = state
        .report
        .as_ref()
        .map_or("mcp", |report| report.session_id.as_str());
    let latest_observation = state.report.as_ref().map(|report| {
        serde_json::json!({
            "tick": report.tick,
            "frame_id": report.frame_id,
            "state_hash": report.state_hash,
            "render_hash": report.render_hash,
            "final_status": report.final_status,
            "capture_time_millis": report.capture_time_millis,
            "viewport": report.viewport,
            "counts": {
                "images": report.images.len(),
                "layers": report.layers.len(),
                "objects": report.objects.len(),
                "actions": report.actions.len(),
                "logs": report.logs.len(),
                "signals": report.signals.len(),
                "metrics": report.metrics.len(),
                "events": report.events.len(),
                "diagnostics": report.diagnostics.len(),
                "task_requests": report.task_requests,
            },
            "source_present": !report.source.is_empty(),
        })
    });
    let trace_resources = state
        .trace_resources
        .iter()
        .map(|resource| {
            serde_json::json!({
                "uri": resource.uri,
                "mime_type": resource.mime_type,
                "hash": resource.hash,
            })
        })
        .collect::<Vec<_>>();
    let rag_queries = state
        .rag_context_packs
        .iter()
        .map(|pack| {
            serde_json::json!({
                "query_id": pack.query.query_id,
                "text": pack.query.text,
                "item_count": pack.visible_items(PrivacyClass::Project).count(),
                "truncated": pack.truncated,
            })
        })
        .collect::<Vec<_>>();
    let body = serde_json::json!({
        "schema_version": 1,
        "kind": "session_context",
        "privacy_class": "project",
        "session_id": session_id,
        "observed": state.report.is_some(),
        "latest_observation": latest_observation,
        "resources": {
            "capture_resource_count": state.capture_resources.len(),
            "trace_resource_count": state.trace_resources.len(),
            "rag_query_count": state.rag_context_packs.len(),
            "cached_capture_uris": state.capture_resources.iter().map(|resource| &resource.uri).collect::<Vec<_>>(),
            "trace_resources": trace_resources,
            "rag_queries": rag_queries,
        },
        "runtime": {
            "native_runtime_active": state.runtime.is_some(),
            "shared_capture_session_active": state.runtime.is_some(),
        },
        "project": state.project_context.as_ref().map(AgentMcpProjectContext::to_json),
    });
    let bytes = serde_json::to_vec(&body)?;
    Ok(Some(AgentResource {
        uri: AgentResourceUri::new(format!("arcweft://session/{session_id}/context.json"))
            .expect("generated session context URI is nonempty"),
        kind: AgentResourceKind::SessionContext,
        mime_type: "application/json".to_owned(),
        hash: agent_content_hash(bytes),
        image: None,
        body: AgentResourceBody::Json(body),
    }))
}

fn agent_mcp_cached_trace_resource(state: &AgentMcpState, uri: &str) -> Option<AgentResource> {
    state
        .trace_resources
        .iter()
        .rev()
        .find(|resource| resource.uri == uri)
        .cloned()
}

fn agent_mcp_cached_capture_resource(state: &AgentMcpState, uri: &str) -> Option<AgentResource> {
    state
        .capture_resources
        .iter()
        .rev()
        .find(|resource| resource.uri == uri)
        .or_else(|| {
            if uri.contains('?') {
                return None;
            }
            state.capture_resources.iter().rev().find(|resource| {
                agent_uri_without_query(&resource.uri)
                    .is_some_and(|resource_uri| resource_uri == uri)
            })
        })
        .cloned()
}

pub(super) fn agent_mcp_latest_capture_resource(state: &AgentMcpState) -> Option<&AgentResource> {
    state.capture_resources.last()
}

pub(super) fn agent_uri_without_query(uri: &str) -> Option<&str> {
    uri.split_once('?').map(|(base, _)| base)
}

pub(super) fn agent_mcp_call_capture(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    let pending = observation_options(arguments)?
        .as_ref()
        .map(|options| agent_mcp_run_observation(options, adapter_registrars))
        .transpose()?;
    let (report, frames) = if let Some(observed) = &pending {
        (&observed.report, &observed.image_frames)
    } else {
        let report = state.report.as_ref().ok_or_else(|| {
            "arcweft.capture requires a current observation, source or profile".to_owned()
        })?;
        (report, &state.image_frames)
    };
    let request = agent_mcp_capture_request(arguments, report)?;
    let resource = agent_capture_resource(report, &request, frames)
        .map_err(|_| format!("failed to capture Agent image {}", request.uri))?;
    let published = agent_publish_resource_with_mode(state.content_policy_mode, resource.clone())?;
    let result = tool_result_for_resource(&published)
        .map_err(|error| format!("failed to serialize MCP capture resource: {error}"))?;

    // Commit the new frame and its references together, after policy and encoding succeed.
    if let Some(observed) = pending {
        agent_mcp_store_observation(state, observed);
    }
    state.published_resources.store(
        &resource.uri,
        agent_mcp_resource_privacy(&resource),
        published,
    );
    state
        .capture_resources
        .retain(|cached| cached.uri != resource.uri);
    state.capture_resources.push(resource);
    Ok(result)
}

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
enum CaptureScopeArgumentError {
    #[error("only one of view, layer, and object may be selected")]
    ConflictingTargets,
    #[error("capture argument {0} requires a non-empty string")]
    InvalidId(&'static str),
}

fn agent_mcp_capture_scope(
    arguments: &serde_json::Value,
) -> Result<AgentImageScope, CaptureScopeArgumentError> {
    let id = |name, value: &serde_json::Value| {
        value
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or(CaptureScopeArgumentError::InvalidId(name))
    };
    match (
        arguments.get("view"),
        arguments.get("layer"),
        arguments.get("object"),
    ) {
        (None, None, None) => Ok(AgentImageScope::Viewport),
        (Some(value), None, None) => Ok(AgentImageScope::View {
            id: id("view", value)?,
        }),
        (None, Some(value), None) => Ok(AgentImageScope::Layer {
            id: id("layer", value)?,
        }),
        (None, None, Some(value)) => Ok(AgentImageScope::Object {
            id: id("object", value)?,
        }),
        _ => Err(CaptureScopeArgumentError::ConflictingTargets),
    }
}

pub(super) fn agent_mcp_capture_request(
    arguments: &serde_json::Value,
    report: &AgentObservationReport,
) -> Result<AgentCaptureReadRequest, String> {
    if arguments.get("renderer").is_some() {
        return Err("arcweft.capture does not accept arguments.renderer".to_owned());
    }
    let text = |name| observation_text(arguments, name).map_err(|error| error.to_string());
    if let Some(uri) = text("uri")? {
        for key in ["format", "capture", "view", "layer", "object"] {
            if arguments.get(key).is_some() {
                return Err(format!("capture URI conflicts with {key}"));
            }
        }
        let mut request = agent_capture_request_from_uri(report, uri)
            .ok_or_else(|| format!("unsupported Agent image capture URI {uri}"))?;
        if arguments.get("page").is_some() {
            let page = agent_mcp_capture_page(arguments)?;
            if request.page != page {
                return Err("capture page differs from the selected URI".to_owned());
            }
        }
        request.capture_time_seconds =
            agent_mcp_capture_time_seconds(arguments, report, "arcweft.capture")?;
        return Ok(request);
    }
    let page = agent_mcp_capture_page(arguments)?;
    let capture_time_seconds =
        agent_mcp_capture_time_seconds(arguments, report, "arcweft.capture")?;
    let image_kind = text("format")?
        .map(agent_mcp_capture_image_kind)
        .transpose()?
        .unwrap_or(AgentObserveImageKind::Png);
    let capture_kind = text("capture")?
        .map(agent_mcp_capture_kind)
        .transpose()?
        .unwrap_or(AgentObserveCaptureKind::Color);
    let scope = agent_mcp_capture_scope(arguments).map_err(|error| error.to_string())?;
    let extension = image_kind.extension();
    let name = super::image_mapping::agent_capture_name(&scope, capture_kind.resource_name());
    let uri =
        agent_frame_capture_uri_for_page(&report.session_id, report.tick, &name, extension, page);
    Ok(AgentCaptureReadRequest {
        uri,
        image_kind,
        capture_kind,
        scope,
        page,
        capture_step: report.steps,
        capture_time_seconds,
    })
}

pub(super) fn agent_mcp_capture_page(arguments: &serde_json::Value) -> Result<usize, String> {
    agent_mcp_page_argument(arguments, "arcweft.capture")
}

pub(super) fn agent_mcp_capture_time_seconds(
    arguments: &serde_json::Value,
    report: &AgentObservationReport,
    tool: &str,
) -> Result<f32, String> {
    let step = positive_count(arguments, "capture_step")?;
    let explicit = agent_mcp_capture_time_argument(arguments, tool)?;
    Ok(explicit.unwrap_or_else(|| {
        step.map_or_else(
            || agent_report_capture_time_seconds(report),
            agent_capture_time_seconds_from_step,
        )
    }))
}

pub(super) fn agent_mcp_page_argument(
    arguments: &serde_json::Value,
    tool: &str,
) -> Result<usize, String> {
    let Some(value) = arguments.get("page") else {
        return Ok(0);
    };
    let page = value
        .as_u64()
        .ok_or_else(|| format!("{tool} argument page must be a non-negative integer"))?;
    usize::try_from(page)
        .map_err(|_| format!("{tool} argument page is too large for this platform"))
}

fn agent_mcp_capture_time_argument(
    arguments: &serde_json::Value,
    tool: &str,
) -> Result<Option<f32>, String> {
    let Some(value) = arguments.get("capture_time") else {
        return Ok(None);
    };
    let seconds = serde_json::from_value::<f32>(value.clone())
        .map_err(|_| format!("{tool} argument capture_time must be a number of seconds"))?;
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(format!(
            "{tool} argument capture_time must be a finite non-negative number of seconds"
        ));
    }
    Ok(Some(seconds))
}

pub(super) fn agent_mcp_capture_image_kind(value: &str) -> Result<AgentObserveImageKind, String> {
    match value {
        "png" => Ok(AgentObserveImageKind::Png),
        "raw-rgba" => Ok(AgentObserveImageKind::RawRgba),
        _ => Err(format!("unsupported capture format `{value}`")),
    }
}

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
enum ObservationArgumentError {
    #[error("argument {0} requires a non-empty string")]
    InvalidText(&'static str),
    #[error("observation requires an exact entry.* ID with source")]
    DirectEntry,
    #[error("a profile owns both the source and its entry")]
    ConflictingLaunch,
    #[error("argument {0} requires a launch target")]
    MissingLaunch(&'static str),
    #[error("observation does not accept {0}")]
    Unsupported(&'static str),
}

fn observation_text<'a>(
    arguments: &'a serde_json::Value,
    key: &'static str,
) -> Result<Option<&'a str>, ObservationArgumentError> {
    arguments
        .get(key)
        .map(|value| {
            value
                .as_str()
                .filter(|text| !text.is_empty())
                .ok_or(ObservationArgumentError::InvalidText(key))
        })
        .transpose()
}

#[derive(Debug, Eq, PartialEq)]
enum ObservationLaunch<'a> {
    Current,
    Direct {
        source: &'a str,
        entry: &'a str,
    },
    Profile {
        id: &'a str,
        manifest: Option<&'a str>,
    },
}

impl<'a> TryFrom<&'a serde_json::Value> for ObservationLaunch<'a> {
    type Error = ObservationArgumentError;

    fn try_from(arguments: &'a serde_json::Value) -> Result<Self, Self::Error> {
        for key in ["flow", "renderer"] {
            if arguments.get(key).is_some() {
                return Err(Self::Error::Unsupported(key));
            }
        }
        let source = observation_text(arguments, "source")?;
        let entry = observation_text(arguments, "entry")?;
        let profile = observation_text(arguments, "profile")?;
        let manifest = observation_text(arguments, "manifest")?;
        match (source, profile, entry, manifest) {
            (None, None, None, None) => Ok(Self::Current),
            (None, Some(id), None, manifest) => Ok(Self::Profile { id, manifest }),
            (_, Some(_), _, _) => Err(Self::Error::ConflictingLaunch),
            (_, None, _, Some(_)) => Err(Self::Error::MissingLaunch("manifest")),
            (Some(source), None, Some(entry), None)
                if entry
                    .strip_prefix("entry.")
                    .is_some_and(|body| !body.is_empty()) =>
            {
                Ok(Self::Direct { source, entry })
            }
            _ => Err(Self::Error::DirectEntry),
        }
    }
}

fn positive_count(arguments: &serde_json::Value, name: &str) -> Result<Option<usize>, String> {
    let value = agent_mcp_usize_argument(arguments, name)?;
    if value == Some(0) {
        return Err(format!("{name} must be positive"));
    }
    Ok(value)
}

fn observation_options(
    arguments: &serde_json::Value,
) -> Result<Option<AgentObserveOptions>, String> {
    let (path, entry, profile, manifest) = match ObservationLaunch::try_from(arguments)
        .map_err(|error| error.to_string())?
    {
        ObservationLaunch::Current => return Ok(None),
        ObservationLaunch::Direct { source, entry } => (
            Some(PathBuf::from(source)),
            Some(entry.to_owned()),
            None,
            None,
        ),
        ObservationLaunch::Profile { id, manifest } => (None, None, Some(id.to_owned()), manifest),
    };
    Ok(Some(AgentObserveOptions {
        path,
        entry,
        profile: ProfileOptions {
            profile,
            manifest: manifest.unwrap_or("arcw.toml").into(),
        },
        steps: positive_count(arguments, "steps")?.unwrap_or(8),
        capture_step: positive_count(arguments, "capture_step")?,
        mode: CliRuntimeStepMode::Drain,
        max_ops: positive_count(arguments, "max_ops")?.unwrap_or(64),
        view_values: Vec::new(),
        viewport_width: agent_mcp_u32_argument(arguments, "viewport_width", "arcweft.observe")?
            .unwrap_or(AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH),
        viewport_height: agent_mcp_u32_argument(arguments, "viewport_height", "arcweft.observe")?
            .unwrap_or(AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT),
        image: None,
        capture: None,
        scope: agent_mcp_capture_scope(arguments).map_err(|error| error.to_string())?,
        page: None,
        capture_time_seconds: agent_mcp_capture_time_argument(arguments, "arcweft.observe")?,
        resource: None,
        read_uri: None,
        mcp: false,
        mcp_format: AgentObserveMcpFormat::Read,
        content_policy_mode: AgentContentPolicyMode::Strict,
        out: None,
        json: false,
    }))
}

pub(super) fn agent_mcp_observe_options(
    arguments: &serde_json::Value,
) -> Result<AgentObserveOptions, String> {
    let mut options = observation_options(arguments)?
        .ok_or_else(|| "arcweft.observe requires a source or profile".to_owned())?;
    let text = |name| observation_text(arguments, name).map_err(|error| error.to_string());
    options.image = text("image")?.map(agent_mcp_image_kind).transpose()?;
    options.capture = text("capture")?.map(agent_mcp_capture_kind).transpose()?;
    options.page = arguments
        .get("page")
        .map(|_| agent_mcp_page_argument(arguments, "arcweft.observe"))
        .transpose()?;
    Ok(options)
}

pub(super) fn agent_mcp_usize_argument(
    arguments: &serde_json::Value,
    name: &str,
) -> Result<Option<usize>, String> {
    arguments
        .get(name)
        .map(|value| {
            value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| format!("{name} must be a non-negative platform integer"))
        })
        .transpose()
}

pub(super) fn agent_mcp_u64_argument(
    arguments: &serde_json::Value,
    name: &str,
    tool: &str,
) -> Result<Option<u64>, String> {
    let Some(value) = arguments.get(name) else {
        return Ok(None);
    };
    value
        .as_u64()
        .ok_or_else(|| format!("{tool} argument {name} must be a non-negative integer"))
        .map(Some)
}

pub(super) fn agent_mcp_u32_argument(
    arguments: &serde_json::Value,
    name: &str,
    tool: &str,
) -> Result<Option<u32>, String> {
    let Some(value) = arguments.get(name) else {
        return Ok(None);
    };
    let value = value
        .as_u64()
        .ok_or_else(|| format!("{tool} argument {name} must be a non-negative integer"))?;
    u32::try_from(value)
        .map(Some)
        .map_err(|_| format!("{tool} argument {name} is too large"))
}

pub(super) fn agent_mcp_image_kind(value: &str) -> Result<AgentObserveImageKind, String> {
    match value {
        "overlay" => Ok(AgentObserveImageKind::Overlay),
        "png" => Ok(AgentObserveImageKind::Png),
        "raw-rgba" => Ok(AgentObserveImageKind::RawRgba),
        _ => Err(format!("unsupported image kind `{value}`")),
    }
}

pub(super) fn agent_mcp_capture_kind(value: &str) -> Result<AgentObserveCaptureKind, String> {
    match value {
        "color" => Ok(AgentObserveCaptureKind::Color),
        "object-id" => Ok(AgentObserveCaptureKind::ObjectId),
        "mask" => Ok(AgentObserveCaptureKind::Mask),
        _ => Err(format!("unsupported capture kind `{value}`")),
    }
}

#[cfg(test)]
mod capture_scope_tests {
    use super::{CaptureScopeArgumentError, agent_mcp_capture_scope};
    use serde_json::json;

    #[test]
    fn observation_target_preserves_launch_ownership_and_rejects_bad_types() {
        use super::{ObservationArgumentError as Error, ObservationLaunch as Launch};
        assert_eq!(Launch::try_from(&json!({})), Ok(Launch::Current));
        assert_eq!(
            Launch::try_from(&json!({"source":"story.arcw", "entry":"entry.main"})),
            Ok(Launch::Direct {
                source: "story.arcw",
                entry: "entry.main"
            })
        );
        assert_eq!(
            Launch::try_from(&json!({"profile":"dev", "manifest":"story.toml"})),
            Ok(Launch::Profile {
                id: "dev",
                manifest: Some("story.toml")
            })
        );
        for (args, error) in [
            (
                json!({"profile":"dev", "entry":"entry.main"}),
                Error::ConflictingLaunch,
            ),
            (
                json!({"source":"story.arcw", "profile":"dev"}),
                Error::ConflictingLaunch,
            ),
            (json!({"source":"story.arcw"}), Error::DirectEntry),
            (
                json!({"manifest":"story.toml"}),
                Error::MissingLaunch("manifest"),
            ),
            (
                json!({"source":"story.arcw", "entry":false}),
                Error::InvalidText("entry"),
            ),
            (json!({"source":1}), Error::InvalidText("source")),
            (json!({"profile":""}), Error::InvalidText("profile")),
        ] {
            assert_eq!(Launch::try_from(&args), Err(error));
        }
    }

    #[test]
    fn capture_and_observe_reject_ambiguous_or_malformed_scope() {
        for keys in [["view", "layer"], ["layer", "object"], ["object", "view"]] {
            let arguments = json!({(keys[0]): "one", (keys[1]): "two"});
            assert_eq!(
                agent_mcp_capture_scope(&arguments),
                Err(CaptureScopeArgumentError::ConflictingTargets)
            );
        }
        for key in ["view", "layer", "object"] {
            for invalid in [json!(null), json!(false), json!("")] {
                let arguments = json!({(key): invalid});
                assert_eq!(
                    agent_mcp_capture_scope(&arguments),
                    Err(CaptureScopeArgumentError::InvalidId(key))
                );
            }
        }
    }
}
