use super::player_observation::NativeFrameObservationRequest;
use super::repl_cli_command::{
    AgentReplParsedInput, cli_repl_command_result_json, cli_repl_protocol_unavailable_result,
    parse_agent_repl_input,
};
use super::*;
use arcweft_agent_mcp::rpc::{InitializeRequest, InitializeResult, Message, RequestId, RpcError};
use arcweft_agent_mcp::tools::{
    AgentScriptRunArgument, ScriptRunArgumentError, ScriptRunArguments, ScriptRunMode,
    ScriptRunScalar,
};
use arcweft_agent_protocol::protocol::WaitRequest;
use arcweft_agent_repl::command::{
    ReplCommandEndpointRequest, ReplCommandEvidence, ReplCommandResult,
};
use arcweft_agent_runner::wait::{WaitStatus, poll_until};
use arcweft_lang_sema::project_index::ProjectSemanticIndex;
use serde::Deserialize;
use std::num::NonZeroU32;
use std::sync::Arc;

pub(super) fn agent_mcp_command(
    options: &AgentMcpOptions,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), ExitCode> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut state = AgentMcpState {
        content_policy_mode: options.content_policy_mode,
        ..AgentMcpState::default()
    };
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| {
            eprintln!("error: failed to read MCP request: {error}");
            ExitCode::FAILURE
        })?;
        if line.trim().is_empty() {
            continue;
        }
        let response = agent_mcp_handle_message(&line, &mut state, adapter_registrars);
        if let Some(response) = response {
            serde_json::to_writer(&mut stdout, &response).map_err(|error| {
                eprintln!("error: failed to write MCP response: {error}");
                ExitCode::FAILURE
            })?;
            stdout.write_all(b"\n").map_err(|error| {
                eprintln!("error: failed to write MCP response newline: {error}");
                ExitCode::FAILURE
            })?;
            stdout.flush().map_err(|error| {
                eprintln!("error: failed to flush MCP response: {error}");
                ExitCode::FAILURE
            })?;
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct AgentMcpState {
    pub(super) content_policy_mode: AgentContentPolicyMode,
    pub(super) published_resources: AgentPublishedResourceCache,
    pub(super) report: Option<AgentObservationReport>,
    pub(super) image_output: Option<AgentImageOutput>,
    pub(super) image_frames: AgentImageFrameStore,
    pub(super) capture_resources: Vec<AgentResource>,
    pub(super) trace_resources: Vec<AgentResource>,
    pub(super) rag_context_packs: Vec<RagContextPack>,
    pub(super) project_context: Option<AgentMcpProjectContext>,
    pub(super) runtime: Option<NativeAgentRuntimeState>,
    pub(super) frame_request: Option<NativeFrameObservationRequest>,
    pub(super) repl_session: Option<arcweft_agent_repl::ReplSession>,
    pub(super) repl_tier_handler: arcweft_agent_repl::ReplTierCommandHandler,
}

#[derive(Clone, Debug)]
pub(super) struct CachedPublication {
    pub(super) published: arcweft_agent_policy::PublishedAgentResource,
    pub(super) privacy: PrivacyClass,
}

#[derive(Clone, Debug, Default)]
pub(super) struct AgentPublishedResourceCache {
    by_public_uri: BTreeMap<String, CachedPublication>,
    public_uri_by_source_uri: BTreeMap<String, String>,
}

impl AgentPublishedResourceCache {
    pub(super) fn clear(&mut self) {
        self.by_public_uri.clear();
        self.public_uri_by_source_uri.clear();
    }

    pub(super) fn get(&self, uri: &str) -> Option<&CachedPublication> {
        self.by_public_uri.get(uri)
    }

    pub(super) fn store(
        &mut self,
        source_uri: &AgentResourceUri,
        privacy: PrivacyClass,
        published: arcweft_agent_policy::PublishedAgentResource,
    ) -> arcweft_agent_policy::PublishedAgentResource {
        self.remove_source_uri(source_uri.as_str());
        let public_uri = published.resource().uri.as_str().to_owned();
        for key in agent_published_resource_source_keys(source_uri.as_str()) {
            self.public_uri_by_source_uri
                .insert(key, public_uri.clone());
        }
        // Redaction may replace a classified envelope with an unlabeled placeholder.
        // Re-reading the public URI must retain the source's access requirement.
        let privacy = self
            .by_public_uri
            .get(&public_uri)
            .map_or(privacy, |previous| privacy.join(previous.privacy));
        self.by_public_uri.insert(
            public_uri,
            CachedPublication {
                published: published.clone(),
                privacy,
            },
        );
        published
    }

    pub(super) fn get_by_source_uri(
        &self,
        source_uri: &AgentResourceUri,
    ) -> Option<&arcweft_agent_policy::PublishedAgentResource> {
        agent_published_resource_source_keys(source_uri.as_str())
            .into_iter()
            .find_map(|key| self.public_uri_by_source_uri.get(&key))
            .and_then(|public_uri| self.by_public_uri.get(public_uri))
            .map(|entry| &entry.published)
    }

    fn remove_source_uri(&mut self, source_uri: &str) {
        for key in agent_published_resource_source_keys(source_uri) {
            if let Some(public_uri) = self.public_uri_by_source_uri.remove(&key) {
                let still_referenced = self
                    .public_uri_by_source_uri
                    .values()
                    .any(|candidate| candidate == &public_uri);
                if !still_referenced {
                    self.by_public_uri.remove(&public_uri);
                }
            }
        }
    }
}

pub(super) fn agent_publish_resource_for_state(
    state: &mut AgentMcpState,
    resource: AgentResource,
) -> Result<arcweft_agent_policy::PublishedAgentResource, String> {
    let source_uri = resource.uri.clone();
    let privacy = agent_mcp_resource_privacy(&resource);
    let published = agent_publish_resource_with_mode(state.content_policy_mode, resource)?;
    Ok(state
        .published_resources
        .store(&source_uri, privacy, published))
}

pub(super) fn agent_publish_resources_for_state(
    state: &mut AgentMcpState,
    resources: Vec<AgentResource>,
) -> Result<Vec<arcweft_agent_policy::PublishedAgentResource>, String> {
    resources
        .into_iter()
        .map(|resource| agent_publish_resource_for_state(state, resource))
        .collect()
}

fn agent_published_resource_source_keys(source_uri: &str) -> Vec<String> {
    let mut keys = vec![source_uri.to_owned()];
    if let Some((base, _)) = source_uri.split_once('?')
        && base != source_uri
    {
        keys.push(base.to_owned());
    }
    keys
}

pub(super) struct AgentObservationState {
    pub(super) report: AgentObservationReport,
    pub(super) image_frames: AgentImageFrameStore,
}

pub(super) struct NativeAgentObservedSnapshot {
    pub(super) report: AgentObservationReport,
    pub(super) image_frames: AgentImageFrameStore,
}

pub(super) struct NativeAgentRuntimeState {
    pub(super) session: arcweft_runtime_driver::session::BundleSession,
    pub(super) images: arcweft_player_scene::images::BundleImageCatalog,
    pub(super) input: arcweft_player_scene::input::InputController,
    pub(super) prepared_frame: Option<arcweft_player_scene::frame::PlayerPreparedFrame>,
    pub(super) source_path: PathBuf,
    pub(super) semantic_index: Arc<ProjectSemanticIndex>,
    pub(super) project_context: AgentMcpProjectContext,
    pub(super) execution_diagnostics:
        Arc<arcweft_compiler::runtime_diagnostics::ExecutionDiagnosticContext>,
    pub(super) shared_capture: arcweft_render_wgpu::offscreen::SharedOffscreenCapture,
    pub(super) host: Option<NativeTaskBridge>,
    pub(super) task_events: Vec<arcweft_core::task::RuntimeTaskIngress>,
    pub(super) host_call_results: Vec<arcweft_core::step::RuntimeHostCallResult>,
    pub(super) next_clock_millis: u64,
}

#[derive(Clone, Debug)]
pub(super) struct AgentMcpProjectContext {
    pub(super) project_entities: serde_json::Value,
    pub(super) project_graph: serde_json::Value,
}

impl AgentMcpProjectContext {
    pub(super) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "project_entities": self.project_entities,
            "project_graph": self.project_graph,
        })
    }
}

pub(super) fn agent_mcp_project_context_from_project(
    project: &ProjectSemanticIndex,
) -> Result<AgentMcpProjectContext, String> {
    let project_entities =
        arcweft_compiler::agent_project::agent_required_entities_from_project(project)
            .map_err(|error| error.to_string())?;
    let project_graph = arcweft_compiler::agent_project::agent_project_graph_from_project(project)
        .map_err(|error| error.to_string())?;
    Ok(AgentMcpProjectContext {
        project_entities: agent_script_project_entities_metadata(&project_entities),
        project_graph: agent_script_project_graph_metadata(&project_graph),
    })
}

pub(super) struct AgentMcpObservation {
    pub(super) report: AgentObservationReport,
    pub(super) image_output: Option<AgentImageOutput>,
    pub(super) image_frames: AgentImageFrameStore,
    pub(super) runtime: NativeAgentRuntimeState,
    pub(super) frame_request: NativeFrameObservationRequest,
}

pub(super) struct AgentMcpFrame {
    pub(super) report: AgentObservationReport,
    pub(super) image_output: Option<AgentImageOutput>,
    pub(super) image_frames: AgentImageFrameStore,
    pub(super) resources: Vec<AgentResource>,
}

fn error_response(id: Option<&RequestId>, error: &RpcError) -> serde_json::Value {
    serde_json::json!({"jsonrpc":"2.0", "id":id, "error":error})
}

pub(super) fn agent_mcp_handle_message(
    line: &str,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Option<serde_json::Value> {
    let (id, method, params) = match serde_json::from_str::<Message>(line) {
        Ok(Message::Request { id, method, params }) => (id, method, params),
        // This server issues no peer requests. Neither notifications nor
        // incoming replies may execute tools or provoke another response.
        Ok(Message::Notification { .. } | Message::Reply { .. }) => return None,
        Err(error) => {
            let code = if error.is_data() { -32600 } else { -32700 };
            return Some(error_response(
                None,
                &RpcError {
                    code,
                    message: error.to_string(),
                    data: None,
                },
            ));
        }
    };
    let result = match method.as_str() {
        "ping" => Ok(serde_json::json!({})),
        "initialize" => serde_json::from_value::<InitializeRequest>(params)
            .map_err(RpcError::invalid_params)
            .and_then(|_| {
                serde_json::to_value(InitializeResult::arcweft()).map_err(RpcError::internal)
            }),
        "tools/list" => Ok(serde_json::json!({
            "tools": agent_tool_descriptors()
        })),
        "resources/templates/list" => {
            serde_json::to_value(list_resource_templates_result()).map_err(RpcError::internal)
        }
        "resources/list" => agent_mcp_resource_list(state).map_err(RpcError::internal),
        "resources/read" => agent_mcp_resource_read(&params, state).map_err(|error| RpcError {
            data: error.blocked_details(),
            ..RpcError::internal(error)
        }),
        "tools/call" => agent_mcp_tool_call(params, state, adapter_registrars),
        _ => Err(RpcError {
            code: -32601,
            message: format!("unsupported MCP method `{method}`"),
            data: None,
        }),
    };
    Some(match result {
        Ok(result) => {
            let mut response = serde_json::json!({ "jsonrpc":"2.0", "id":id });
            // Large image and resource contents already belong to this request.
            response["result"] = result;
            response
        }
        Err(error) => error_response(Some(&id), &error),
    })
}

pub(super) fn agent_mcp_resource_list(
    state: &mut AgentMcpState,
) -> Result<serde_json::Value, String> {
    let resources = agent_mcp_current_resources(state)
        .map_err(|_| "failed to build Agent resource list".to_owned())?;
    let published = agent_publish_resources_for_state(state, resources)?;
    serde_json::to_value(list_resources_result(&published))
        .map_err(|error| format!("failed to serialize MCP resource list: {error}"))
}

pub(super) fn agent_mcp_resource_read(
    params: &serde_json::Value,
    state: &mut AgentMcpState,
) -> Result<serde_json::Value, ResourceReadError> {
    state.read_resource(params, "resources/read", None, |published| {
        serde_json::to_value(read_resource_result(published)?)
    })
}

fn agent_mcp_tool_call(
    params: serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<serde_json::Value, RpcError> {
    let call: arcweft_agent_mcp::model::McpCallToolParams =
        serde_json::from_value(params).map_err(RpcError::invalid_params)?;
    let arguments = serde_json::Value::Object(call.arguments);
    let result = match call.name.as_str() {
        "arcweft.observe" => agent_mcp_call_observe(&arguments, state, adapter_registrars),
        "arcweft.action" | "arcweft.act" => {
            agent_mcp_call_action(&arguments, state, adapter_registrars)
        }
        "arcweft.session.step_frames" => {
            let count = arguments
                .get("count")
                .map(NonZeroU32::deserialize)
                .transpose()
                .map_err(RpcError::invalid_params)?
                .unwrap_or_else(WaitRequest::default_frames);
            agent_mcp_call_step_frames(count, &arguments, state, adapter_registrars)
        }
        "arcweft.wait" => {
            let request = WaitRequest::deserialize(&arguments).map_err(RpcError::invalid_params)?;
            agent_mcp_call_wait(&request, &arguments, state, adapter_registrars)
        }
        "arcweft.script.run" => agent_mcp_call_script_run(&arguments, adapter_registrars),
        "arcweft.session.info" => agent_mcp_call_session_info(state),
        MCP_REPL_COMMAND_TOOL => {
            let request = serde_json::from_value(arguments).map_err(RpcError::invalid_params)?;
            Ok(agent_mcp_call_repl_command(&request, state))
        }
        "arcweft.resource.read" => agent_mcp_call_resource_read(&arguments, state),
        "arcweft.capture" => agent_mcp_call_capture(&arguments, state, adapter_registrars),
        "arcweft.hit_test" => agent_mcp_call_hit_test(&arguments, state, adapter_registrars),
        "arcweft.get_state" => agent_mcp_call_get_state(&arguments, state, adapter_registrars),
        "arcweft.signal_get" => agent_mcp_call_signal_get(&arguments, state, adapter_registrars),
        "arcweft.log_query" => agent_mcp_call_log_query(&arguments, state, adapter_registrars),
        "arcweft.debug.search" => agent_mcp_call_debug_search(&arguments),
        "arcweft.debug.script.runs" => agent_mcp_call_debug_script_runs(&arguments),
        "arcweft.debug.sessions.close_stale" => {
            agent_mcp_call_debug_close_stale_sessions(&arguments)
        }
        "arcweft.debug.session.timeline" => agent_mcp_call_debug_session_timeline(&arguments),
        "arcweft.debug.repl.cells" => agent_mcp_call_debug_repl_cells(&arguments),
        "arcweft.debug.source.files" => agent_mcp_call_debug_source_files(&arguments),
        "arcweft.debug.graph.inventory" => agent_mcp_call_debug_graph_inventory(&arguments),
        "arcweft.rag.query" => agent_mcp_call_rag_query(&arguments, state, adapter_registrars),
        "arcweft.rag.explain" => agent_mcp_call_rag_explain(&arguments, state),
        "arcweft.rag.context.read" => agent_mcp_call_rag_context_read(&arguments, state),
        "arcweft.trace.read" => agent_mcp_call_trace_read(&arguments, state),
        tool => {
            return Err(RpcError::invalid_params(format!(
                "unsupported Arcweft MCP tool `{tool}`"
            )));
        }
    }
    .map_err(RpcError::internal)?;
    serde_json::to_value(result).map_err(RpcError::internal)
}

fn agent_mcp_call_observe(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    let options = agent_mcp_observe_options(arguments)?;
    let observed = agent_mcp_run_observation(&options, adapter_registrars)?;
    agent_mcp_store_observation(state, observed);
    let resources = agent_mcp_current_resources(state)
        .map_err(|_| "failed to build Agent session resource list".to_owned())?;
    let published = agent_publish_resources_for_state(state, resources)?;
    Ok(tool_result_for_resources(&published))
}

pub(super) fn agent_mcp_store_observation(
    state: &mut AgentMcpState,
    observed: AgentMcpObservation,
) {
    state.report = Some(observed.report);
    state.image_output = observed.image_output;
    state.image_frames = observed.image_frames;
    state.project_context = Some(observed.runtime.project_context.clone());
    state.runtime = Some(observed.runtime);
    state.frame_request = Some(observed.frame_request);
    state.capture_resources.clear();
    state.published_resources.clear();
}

pub(super) fn agent_mcp_call_session_info(
    state: &mut AgentMcpState,
) -> Result<McpCallToolResult, String> {
    let capabilities = agent_mcp_session_capabilities();
    let info = if let Some(report) = state.report.clone() {
        let latest_capture_source_uri =
            agent_mcp_latest_capture_resource(state).map(|resource| resource.uri.clone());
        let resources = agent_mcp_current_resources(state)
            .map_err(|_| "failed to build Agent session resource list".to_owned())?;
        let published = agent_publish_resources_for_state(state, resources)?;
        let descriptors = list_resources_result(&published).resources;
        let latest_capture = latest_capture_source_uri
            .as_ref()
            .and_then(|uri| state.published_resources.get_by_source_uri(uri))
            .cloned();
        let latest_capture_descriptor = latest_capture.as_ref().map(resource_descriptor);
        serde_json::json!({
            "observed": true,
            "session_id": report.session_id,
            "program_hash": agent_mcp_program_hash_for_state(state),
            "profile": null,
            "capabilities": capabilities,
            "project_entities": [],
            "project_graph": {},
            "tick": report.tick,
            "frame_id": report.frame_id,
            "source": report.source,
            "final_status": report.final_status,
            "resource_count": descriptors.len(),
            "resources": descriptors,
            "resource_templates": list_resource_templates_result().resource_templates,
            "images": report.images,
            "layers": report.layers,
            "objects": report.objects,
            "capture_resource_count": state.capture_resources.len(),
            "shared_capture_session_active": state.runtime.is_some(),
            "project": state.project_context.as_ref().map(AgentMcpProjectContext::to_json),
            "latest_capture": latest_capture
                .as_ref()
                .and_then(|published| published.resource().image.as_ref()),
            "latest_capture_uri": latest_capture
                .as_ref()
                .map(|published| published.resource().uri.as_str()),
            "latest_capture_resource": latest_capture_descriptor,
            "trace_resource_count": state.trace_resources.len(),
        })
    } else {
        let published = agent_publish_resources_for_state(state, state.trace_resources.clone())?;
        let descriptors = list_resources_result(&published).resources;
        serde_json::json!({
            "observed": false,
            "session_id": "session.mcp.unobserved",
            "program_hash": "program.mcp.unobserved",
            "profile": null,
            "capabilities": capabilities,
            "project_entities": [],
            "project_graph": {},
            "resource_count": descriptors.len(),
            "resources": descriptors,
            "resource_templates": list_resource_templates_result().resource_templates,
            "images": [],
            "layers": [],
            "objects": [],
            "capture_resource_count": 0,
            "trace_resource_count": state.trace_resources.len(),
            "shared_capture_session_active": false,
            "project": state.project_context.as_ref().map(AgentMcpProjectContext::to_json),
            "latest_capture": null,
            "latest_capture_uri": null,
            "latest_capture_resource": null,
        })
    };
    let text = serde_json::to_string(&info)
        .map_err(|error| format!("failed to serialize Agent session info: {error}"))?;
    Ok(McpCallToolResult {
        content: vec![McpContentBlock::Text { text }],
        is_error: false,
    })
}

fn agent_mcp_session_capabilities() -> Vec<&'static str> {
    vec![
        "observe",
        "act",
        "capture",
        "resource_read",
        "step_frames",
        "repl_command",
        "hit_test",
        "rag",
    ]
}

fn agent_mcp_call_repl_command(
    request: &ReplCommandEndpointRequest,
    state: &mut AgentMcpState,
) -> McpCallToolResult {
    match parse_agent_repl_input(&request.input) {
        Err(error) => McpCallToolResult::repl_command(
            &ReplCommandResult::error(
                request.command_id,
                ReplCommandEvidence::Empty,
                error.into_diagnostic(),
            ),
            &request.options,
        ),
        Ok(AgentReplParsedInput::Shared(input)) => {
            let session = state.repl_session.get_or_insert_with(|| {
                arcweft_agent_repl::ReplSession::new(
                    arcweft_agent_repl::ReplBaseSnapshot::new(
                        "mcp-agent-repl",
                        &ProgramHash::new("mcp-agent-repl"),
                        std::sync::Arc::new(arcweft_lang_sema::env::TypeCheckEnv::standard()),
                        [],
                    ),
                    arcweft_agent_repl::ReplSessionOptions::default(),
                )
            });
            McpReplCommandEndpoint::new(session, &mut state.repl_tier_handler)
                .dispatch(request, input)
        }
        Ok(AgentReplParsedInput::Cli(command)) => {
            let result = cli_repl_protocol_unavailable_result(
                request.command_id,
                &command,
                request.trace_policy,
            );
            McpCallToolResult::repl_evidence(
                result.status,
                &cli_repl_command_result_json(&result, &request.options),
            )
        }
    }
}

fn agent_mcp_program_hash_for_state(state: &AgentMcpState) -> String {
    state.runtime.as_ref().map_or_else(
        || "program.mcp.unobserved".to_owned(),
        |runtime| format!("native-source:{}", runtime.source_path.display()),
    )
}

pub(super) fn agent_mcp_call_hit_test(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    let x = agent_mcp_u32_argument(arguments, "x", "arcweft.hit_test")?
        .ok_or_else(|| "arcweft.hit_test requires arguments.x".to_owned())?;
    let y = agent_mcp_u32_argument(arguments, "y", "arcweft.hit_test")?
        .ok_or_else(|| "arcweft.hit_test requires arguments.y".to_owned())?;
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let Some(report) = &state.report else {
        return Err(
            "arcweft.hit_test requires a prior arcweft.observe call, arguments.source, or arguments.profile"
                .to_owned(),
        );
    };
    let hit_test = agent_hit_test_report(report, x, y);
    let text = serde_json::to_string_pretty(&hit_test)
        .map_err(|error| format!("failed to serialize hit-test result: {error}"))?;
    Ok(McpCallToolResult {
        content: vec![McpContentBlock::Text { text }],
        is_error: false,
    })
}

pub(super) fn agent_mcp_call_action(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let before = state.report.clone().ok_or_else(|| {
        "arcweft.action requires a prior arcweft.observe call, arguments.source, or arguments.profile"
            .to_owned()
    })?;
    let action = agent_mcp_action_argument(arguments, &before)?;
    let options = state
        .frame_request
        .clone()
        .ok_or_else(|| "arcweft.action requires an active native observation session".to_owned())?;
    let frame = {
        let runtime = state
            .runtime
            .as_mut()
            .ok_or_else(|| "arcweft.action requires an active native runtime session".to_owned())?;
        let step_input = match &action {
            AgentAction::Scroll(scroll) => {
                native_agent_scroll_region(runtime, &before, scroll)
                    .map_err(|error| error.to_string())?;
                BundleStepInput::default()
            }
            _ => native_agent_action_step_input(
                &before,
                runtime.session.presentation(),
                action.clone(),
            )
            .map_err(|error| error.to_string())?,
        };
        agent_mcp_observe_runtime(runtime, &options, step_input, adapter_registrars)?
    };
    let result = NativeAgentScriptSession::action_result(&before, &frame.report);
    let value = serde_json::json!({
        "accepted": result.accepted,
        "before_tick": result.before_tick,
        "after_tick": result.after_tick,
        "before_state_hash": result.before_state_hash,
        "after_state_hash": result.after_state_hash,
        "action": action,
        "after": {
            "tick": frame.report.tick,
            "frame_id": frame.report.frame_id,
            "state_hash": frame.report.state_hash,
            "render_hash": frame.report.render_hash,
            "final_status": frame.report.final_status,
            "actions": frame.report.actions,
            "scroll_regions": frame.report.scroll_regions,
        },
        "resource_count": frame.resources.len(),
    });
    agent_mcp_store_frame(state, frame);
    agent_mcp_json_tool_result(&value, "action")
}

fn agent_mcp_advance(
    count: u32,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<AgentMcpFrame, String> {
    let options = state
        .frame_request
        .clone()
        .ok_or_else(|| "a native observation session is required".to_owned())?
        .with_step_count(usize::try_from(count).map_err(|_| "frame count exceeds the host range")?);
    let runtime = state
        .runtime
        .as_mut()
        .ok_or_else(|| "a native runtime session is required".to_owned())?;
    agent_mcp_observe_runtime(
        runtime,
        &options,
        BundleStepInput::default(),
        adapter_registrars,
    )
}

fn agent_mcp_call_step_frames(
    count: NonZeroU32,
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let frame = agent_mcp_advance(count.get(), state, adapter_registrars)?;
    let value = serde_json::json!({
        "count": count,
        "tick": frame.report.tick,
        "frame_id": frame.report.frame_id,
        "state_hash": frame.report.state_hash,
        "render_hash": frame.report.render_hash,
        "final_status": frame.report.final_status,
        "actions": frame.report.actions,
        "resource_count": frame.resources.len(),
    });
    agent_mcp_store_frame(state, frame);
    agent_mcp_json_tool_result(&value, "step_frames")
}

fn agent_mcp_call_wait(
    request: &WaitRequest,
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let waited = poll_until(request, |frames, predicate| {
        let frame = agent_mcp_advance(frames, state, adapter_registrars)?;
        let matched = agent_mcp_predicate_matches(predicate, &frame.report);
        let resource_count = frame.resources.len();
        agent_mcp_store_frame(state, frame);
        Ok::<_, String>((resource_count, matched))
    })?;
    let report = state
        .report
        .as_ref()
        .expect("every completed wait publishes a frame");
    let matched = waited.stable_seen > 0;
    let value = serde_json::json!({
        "matched": matched,
        "stable_seen": waited.stable_seen,
        "stable_required": request.stable_frames,
        "polls": waited.polls,
        "timeout_millis": request.timeout_millis,
        "poll_frames": request.poll_frames,
        "resource_count": waited.last,
        "observation": agent_mcp_wait_report_value(
            report, matched, waited.stable_seen_before, waited.polls
        ),
    });
    match waited.status {
        WaitStatus::Satisfied => agent_mcp_json_tool_result(&value, "wait result"),
        WaitStatus::TimedOut => agent_mcp_json_tool_error(&value, "wait timeout"),
    }
}

pub(super) fn agent_mcp_call_script_run(
    arguments: &serde_json::Value,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    let options = agent_mcp_script_run_options(arguments).map_err(|error| error.to_string())?;
    let report = agent_script_run_report(&options, adapter_registrars)
        .map_err(|code| format!("arcweft.script.run failed with exit code {code:?}"))?;
    let value = serde_json::to_value(&report)
        .map_err(|error| format!("failed to serialize Agent Script run report: {error}"))?;
    if report.ok {
        agent_mcp_json_tool_result(&value, "script run")
    } else {
        agent_mcp_json_tool_error(&value, "script run")
    }
}

pub(super) fn agent_mcp_script_run_options(
    arguments: &serde_json::Value,
) -> Result<AgentScriptRunOptions, ScriptRunArgumentError> {
    ScriptRunArguments::try_from(arguments)?.try_into()
}

impl TryFrom<ScriptRunArguments> for AgentScriptRunOptions {
    type Error = ScriptRunArgumentError;

    fn try_from(args: ScriptRunArguments) -> Result<Self, Self::Error> {
        use arcweft_core::value::{RuntimeBinding, RuntimeValue};
        use arcweft_lang_sema::types::TypeKind;
        let agent_value = |value| match value {
            ScriptRunScalar::Bool(value) => (AgentValue::Bool(value), TypeKind::Bool),
            ScriptRunScalar::String(value) => (AgentValue::String(value), TypeKind::String),
            ScriptRunScalar::Integer(value) => (AgentValue::I64(value), TypeKind::I64),
        };
        let signals = args
            .signals
            .unwrap_or_default()
            .into_iter()
            .map(|(id, scalar)| {
                let (value, ty) = agent_value(scalar);
                AgentScriptSignalArg { id, value, ty }
            })
            .collect();
        let states = args
            .state
            .unwrap_or_default()
            .into_iter()
            .map(|(path, scalar)| AgentScriptStateArg {
                path,
                value: agent_value(scalar).0,
            })
            .collect();
        let view_values = args
            .view_values
            .unwrap_or_default()
            .into_iter()
            .map(|(name, scalar)| {
                let value = match scalar {
                    ScriptRunScalar::Bool(value) => RuntimeValue::Bool(value),
                    ScriptRunScalar::Integer(value) => RuntimeValue::i64(value),
                    ScriptRunScalar::String(value) => {
                        crate::app::runtime::parse::parse_runtime_value(&value).map_err(|_| {
                            ScriptRunArgumentError::Binding {
                                field: AgentScriptRunArgument::ViewValues,
                                key: name.clone(),
                            }
                        })?
                    }
                };
                Ok(RuntimeBinding { name, value })
            })
            .collect::<Result<_, ScriptRunArgumentError>>()?;
        Ok(Self {
            path: args.path.into(),
            controller_entry: args.controller_entry,
            json: true,
            native_source: args.native_source.map(PathBuf::from),
            native_profile: ProfileOptions {
                profile: args.profile,
                manifest: args.manifest.into(),
            },
            entry: args.entry,
            native_steps: args.native_steps,
            native_mode: match args.native_mode {
                ScriptRunMode::OneOp => CliRuntimeStepMode::OneOp,
                ScriptRunMode::Drain => CliRuntimeStepMode::Drain,
                ScriptRunMode::Game => CliRuntimeStepMode::Game,
                ScriptRunMode::Server => CliRuntimeStepMode::Server,
            },
            native_max_ops: args.native_max_ops,
            view_values,
            viewport_width: args.viewport_width,
            viewport_height: args.viewport_height,
            capture_time_seconds: args.capture_time,
            max_steps: args.max_steps,
            max_ops: args.max_ops,
            signals,
            states,
            trace_out: args.trace_out.map(PathBuf::from),
            blob_dir: args.blob_dir.map(PathBuf::from),
            debug_db: args.debug_db.map(PathBuf::from),
            run_id: args.run_id,
        })
    }
}

pub(super) fn agent_mcp_bool_argument(
    arguments: &serde_json::Value,
    name: &str,
    tool: &str,
) -> Result<Option<bool>, String> {
    let Some(value) = arguments.get(name) else {
        return Ok(None);
    };
    value
        .as_bool()
        .ok_or_else(|| format!("{tool} argument {name} must be a boolean"))
        .map(Some)
}

pub(super) fn agent_mcp_store_frame(state: &mut AgentMcpState, frame: AgentMcpFrame) {
    state.report = Some(frame.report);
    state.image_output = frame.image_output;
    state.image_frames = frame.image_frames;
    state.capture_resources.clear();
    state.published_resources.clear();
}

pub(super) fn agent_mcp_action_argument(
    arguments: &serde_json::Value,
    report: &AgentObservationReport,
) -> Result<AgentAction, String> {
    if let Some(action_id) = arguments
        .get("action_id")
        .and_then(serde_json::Value::as_str)
    {
        let target = report
            .actions
            .iter()
            .find(|candidate| candidate.id == action_id)
            .ok_or_else(|| format!("arcweft.action action_id `{action_id}` is not observed"))?;
        return agent_mcp_action_from_target(arguments, target);
    }
    let kind = arguments
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            "arcweft.action requires arguments.action_id or arguments.kind".to_owned()
        })?;
    match kind {
        "advance_text" => Ok(AgentAction::AdvanceText),
        "select_choice" => {
            let target = agent_mcp_public_id_argument(arguments, "target", "arcweft.action")?;
            Ok(AgentAction::SelectChoice { choice: target })
        }
        "invoke" => {
            let target = agent_mcp_public_id_argument(arguments, "target", "arcweft.action")?;
            let action = arguments
                .get("action")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| "arcweft.action kind invoke requires arguments.action".to_owned())?
                .to_owned();
            let args = agent_mcp_action_args(arguments)?;
            Ok(AgentAction::Invoke(Box::new(AgentInvokeAction {
                target,
                action,
                args: Box::new(args),
            })))
        }
        "scroll" => {
            let region = arguments
                .get("region")
                .and_then(serde_json::Value::as_str)
                .filter(|region| !region.is_empty())
                .ok_or_else(|| "arcweft.action kind scroll requires arguments.region".to_owned())?;
            agent_mcp_scroll_action(arguments, region)
        }
        _ => Err(format!(
            "arcweft.action kind must be one of advance_text, select_choice, invoke, or scroll: `{kind}`"
        )),
    }
}

fn agent_mcp_scroll_action(
    arguments: &serde_json::Value,
    observed_region: &str,
) -> Result<AgentAction, String> {
    if let Some(region) = arguments.get("region") {
        let region = region
            .as_str()
            .filter(|region| !region.is_empty())
            .ok_or_else(|| {
                "arcweft.action arguments.region must be a non-empty string".to_owned()
            })?;
        if region != observed_region {
            return Err(format!(
                "arcweft.action region `{region}` does not match observed action target `{observed_region}`"
            ));
        }
    }
    let action = AgentScrollAction {
        region: observed_region.to_owned(),
        delta_x_milli: agent_mcp_required_i32_argument(arguments, "delta_x_milli")?,
        delta_y_milli: agent_mcp_required_i32_argument(arguments, "delta_y_milli")?,
    };
    if action.delta_x_milli == 0 && action.delta_y_milli == 0 {
        return Err("arcweft.action scroll delta must not be zero on both axes".to_owned());
    }
    Ok(AgentAction::Scroll(action))
}

fn agent_mcp_required_i32_argument(
    arguments: &serde_json::Value,
    name: &str,
) -> Result<i32, String> {
    let value = arguments
        .get(name)
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| format!("arcweft.action scroll requires integer arguments.{name}"))?;
    i32::try_from(value).map_err(|_| {
        format!("arcweft.action arguments.{name} must be in the i32 milli-pixel range")
    })
}

pub(super) fn agent_mcp_action_args(
    arguments: &serde_json::Value,
) -> Result<BTreeMap<String, AgentValue>, String> {
    let Some(args) = arguments.get("args") else {
        return Ok(BTreeMap::new());
    };
    let values = args
        .as_object()
        .ok_or_else(|| "arcweft.action arguments.args must be an object".to_owned())?;
    values
        .iter()
        .map(|(key, value)| Ok((key.clone(), agent_mcp_agent_value(value)?)))
        .collect()
}

pub(super) fn agent_mcp_agent_value(value: &serde_json::Value) -> Result<AgentValue, String> {
    match value {
        serde_json::Value::Null => Ok(AgentValue::Null),
        serde_json::Value::Bool(value) => Ok(AgentValue::Bool(*value)),
        serde_json::Value::Number(value) => value
            .as_i64()
            .map(AgentValue::I64)
            .or_else(|| value.as_u64().map(AgentValue::U64))
            .or_else(|| value.as_f64().map(AgentValue::F64))
            .ok_or_else(|| format!("arcweft.action arguments.args number is not finite: {value}")),
        serde_json::Value::String(value) => Ok(AgentValue::String(value.clone())),
        serde_json::Value::Array(values) => values
            .iter()
            .map(agent_mcp_agent_value)
            .collect::<Result<Vec<_>, _>>()
            .map(AgentValue::List),
        serde_json::Value::Object(values) => values
            .iter()
            .map(|(key, value)| Ok((key.clone(), agent_mcp_agent_value(value)?)))
            .collect::<Result<BTreeMap<_, _>, _>>()
            .map(AgentValue::Map),
    }
}

pub(super) fn agent_mcp_action_from_target(
    arguments: &serde_json::Value,
    target: &AgentActionTarget,
) -> Result<AgentAction, String> {
    match target.action {
        AgentActionKind::AdvanceText => {
            agent_mcp_reject_action_args_for_non_invoke(arguments)?;
            Ok(AgentAction::AdvanceText)
        }
        AgentActionKind::SelectChoice => {
            agent_mcp_reject_action_args_for_non_invoke(arguments)?;
            Ok(AgentAction::SelectChoice {
                choice: agent_mcp_public_id_from_str(&target.target)?,
            })
        }
        AgentActionKind::Invoke => Ok(AgentAction::Invoke(Box::new(AgentInvokeAction {
            target: agent_mcp_public_id_from_str(&target.target)?,
            action: target.id.clone(),
            args: Box::new(agent_mcp_action_args(arguments)?),
        }))),
        AgentActionKind::Scroll => agent_mcp_scroll_action(arguments, &target.target),
        AgentActionKind::PointerClick => {
            Err("arcweft.action does not synthesize physical pointer_click actions".to_owned())
        }
    }
}

pub(super) fn agent_mcp_reject_action_args_for_non_invoke(
    arguments: &serde_json::Value,
) -> Result<(), String> {
    if arguments.get("args").is_some() {
        return Err("arcweft.action arguments.args is only valid for invoke actions".to_owned());
    }
    Ok(())
}

pub(super) fn agent_mcp_public_id_argument(
    arguments: &serde_json::Value,
    name: &str,
    tool: &str,
) -> Result<PublicId, String> {
    let value = arguments
        .get(name)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("{tool} requires arguments.{name}"))?;
    agent_mcp_public_id_from_str(value)
}

pub(super) fn agent_mcp_public_id_from_str(value: &str) -> Result<PublicId, String> {
    PublicId::new(value.trim_start_matches('@').to_owned()).map_err(|error| error.to_string())
}

pub(super) fn agent_mcp_call_get_state(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let max_privacy = agent_mcp_max_privacy_argument(arguments, "arcweft.get_state")?;
    if let Some(error) =
        agent_mcp_observation_debug_read_privacy_error("state", PrivacyClass::Project, max_privacy)
    {
        return agent_mcp_json_tool_error(&error, "state privacy");
    }
    let report = state.report.as_ref().ok_or_else(|| {
        "arcweft.get_state requires a prior arcweft.observe call, arguments.source, or arguments.profile"
            .to_owned()
    })?;
    let summary = agent_mcp_observation_state_summary(report);
    let value = if let Some(path) = arguments.get("path").and_then(serde_json::Value::as_str) {
        let selected = agent_json_path(&summary, path).cloned();
        serde_json::json!({
            "path": path,
            "found": selected.is_some(),
            "value": selected,
            "tick": report.tick,
            "state_hash": report.state_hash,
        })
    } else {
        summary
    };
    agent_mcp_json_tool_result(&value, "state")
}

pub(super) fn agent_mcp_call_signal_get(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let max_privacy = agent_mcp_max_privacy_argument(arguments, "arcweft.signal_get")?;
    if let Some(error) =
        agent_mcp_observation_debug_read_privacy_error("signal", PrivacyClass::Project, max_privacy)
    {
        return agent_mcp_json_tool_error(&error, "signal privacy");
    }
    let name = arguments
        .get("name")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "arcweft.signal_get requires arguments.name".to_owned())?;
    let report = state.report.as_ref().ok_or_else(|| {
        "arcweft.signal_get requires a prior arcweft.observe call, arguments.source, or arguments.profile"
            .to_owned()
    })?;
    let signal = report.signals.iter().find(|signal| signal.name == name);
    let value = serde_json::json!({
        "name": name,
        "found": signal.is_some(),
        "value": signal.map(|signal| &signal.value),
        "tick": report.tick,
        "state_hash": report.state_hash,
    });
    agent_mcp_json_tool_result(&value, "signal")
}

pub(super) fn agent_mcp_call_log_query(
    arguments: &serde_json::Value,
    state: &mut AgentMcpState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<McpCallToolResult, String> {
    agent_mcp_observe_if_requested(arguments, state, adapter_registrars)?;
    let max_privacy = agent_mcp_max_privacy_argument(arguments, "arcweft.log_query")?;
    if let Some(error) =
        agent_mcp_observation_debug_read_privacy_error("logs", PrivacyClass::Project, max_privacy)
    {
        return agent_mcp_json_tool_error(&error, "logs privacy");
    }
    let report = state.report.as_ref().ok_or_else(|| {
        "arcweft.log_query requires a prior arcweft.observe call, arguments.source, or arguments.profile"
            .to_owned()
    })?;
    let level = arguments.get("level").and_then(serde_json::Value::as_str);
    let contains = arguments
        .get("contains")
        .and_then(serde_json::Value::as_str);
    let limit = agent_mcp_usize_argument(arguments, "limit")?.unwrap_or(50);
    let logs = report
        .logs
        .iter()
        .filter(|log| level.is_none_or(|level| log.level == level))
        .filter(|log| contains.is_none_or(|needle| log.message.contains(needle)))
        .take(limit)
        .collect::<Vec<_>>();
    let value = serde_json::json!({
        "tick": report.tick,
        "state_hash": report.state_hash,
        "level": level,
        "contains": contains,
        "limit": limit,
        "count": logs.len(),
        "logs": logs,
    });
    agent_mcp_json_tool_result(&value, "logs")
}

#[cfg(test)]
#[path = "mcp_protocol/latest_capture_tests.rs"]
mod latest_capture_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_repl_command_returns_cli_local_protocol_json() {
        let (json, is_error) = call_repl_command_json(&serde_json::json!({
            "input": ":trace",
            "command_id": 9,
            "trace_policy": "read_write",
        }));

        assert!(is_error);
        assert_eq!(json["command_id"], 9);
        assert_eq!(json["status"], "error");
        assert_eq!(json["command"], ":trace");
        assert_eq!(json["evidence"]["kind"], "empty");
        assert_eq!(json["diagnostics"][0]["code"], "unhandled_extension");
        assert!(json.get("formatted_text").is_none());
    }

    #[test]
    fn mcp_repl_command_omits_cli_local_diagnostics_when_requested() {
        let (json, is_error) = call_repl_command_json(&serde_json::json!({
            "input": ":trace",
            "command_id": 10,
            "include_diagnostics": false,
        }));

        assert!(is_error);
        assert_eq!(json["status"], "error");
        assert_eq!(json["diagnostics"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn mcp_repl_command_rejects_cli_local_mutation_in_read_only_trace() {
        let (json, is_error) = call_repl_command_json(&serde_json::json!({
            "input": ":save out.awfagent",
            "command_id": 11,
            "trace_policy": "read_only_trace",
        }));

        assert!(is_error);
        assert_eq!(json["status"], "rejected");
        assert_eq!(json["command"], ":save");
        assert_eq!(json["diagnostics"][0]["code"], "read_only_trace_rejected");
    }

    #[test]
    fn invalid_repl_arguments_never_start_a_session() {
        let mut state = AgentMcpState::default();
        for arguments in [
            serde_json::json!({"input": ":help", "command_id": 0}),
            serde_json::json!({"input": ":help", "max_items": 0}),
            serde_json::json!({"input": ":help", "max_string_bytes": 0}),
            serde_json::json!({"input": ":help", "trace_policy":"unknown"}),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            let message = serde_json::json!({
                "jsonrpc": "2.0", "id": "invalid-repl", "method": "tools/call",
                "params": { "name": MCP_REPL_COMMAND_TOOL, "arguments": arguments },
            });
            let response = agent_mcp_handle_message(&message.to_string(), &mut state, &[]).unwrap();
            assert_eq!(response["id"], "invalid-repl");
            assert_eq!(response["error"]["code"], -32602);
            assert!(response.get("result").is_none());
            assert!(state.repl_session.is_none());
        }
    }

    fn call_repl_command_json(arguments: &serde_json::Value) -> (serde_json::Value, bool) {
        let mut state = AgentMcpState::default();
        let result: McpCallToolResult = serde_json::from_value(
            agent_mcp_tool_call(
                serde_json::json!({"name": MCP_REPL_COMMAND_TOOL, "arguments": arguments}),
                &mut state,
                &[],
            )
            .unwrap(),
        )
        .unwrap();
        let McpContentBlock::Text { text } = &result.content[0] else {
            panic!("MCP REPL command must return JSON text content");
        };
        (
            serde_json::from_str(text).expect("MCP REPL command JSON parses"),
            result.is_error,
        )
    }
}
