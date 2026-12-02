use super::repl_project_binding::agent_repl_reconcile_project_bound_bindings;
use super::*;

#[derive(Default)]
pub(super) struct AgentReplState {
    pub(super) command_session: Option<arcweft_agent_repl::ReplSession>,
    pub(super) command_agent_session: Option<CliAgentSession>,
    pub(super) native_session: Option<NativeAgentScriptSession>,
    pub(super) command_tier_handler: arcweft_agent_repl::ReplTierCommandHandler,
    pub(super) command_project_path: Option<String>,
    pub(super) report: Option<AgentObservationReport>,
    pub(super) history: Vec<AgentReplHistoryEntry>,
    pub(super) bindings: BTreeMap<String, AgentReplBinding>,
    pub(super) connection: Option<AgentReplConnection>,
    pub(super) remote_session: Option<McpAgentSession<StdioMcpTransport>>,
    pub(super) remote_program_hash: Option<String>,
    pub(super) debug_store: Option<DebugStore>,
    pub(super) trace_path: Option<String>,
    pub(super) trace_records: usize,
    pub(super) trace_resources: Vec<AgentResource>,
    pub(super) read_only: bool,
    pub(super) persisted_cells: u64,
    pub(super) debug_db_path: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum AgentReplConnection {
    Source { path: String },
    Profile { id: String, manifest: String },
    StdioMcp { program: String, args: Vec<String> },
}

#[derive(Debug, serde::Serialize)]
pub(super) struct AgentReplHistoryEntry {
    pub(super) index: usize,
    pub(super) input: String,
    pub(super) kind: String,
    pub(super) status: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub(super) struct AgentReplBinding {
    pub(super) name: String,
    pub(super) binding_kind: String,
    pub(super) source: String,
    pub(super) status: String,
    pub(super) final_status: Option<String>,
    pub(super) host_calls: usize,
    pub(super) responses: usize,
    pub(super) serializable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) serialized_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) snapshot_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) non_serializable_reason: Option<String>,
}

#[derive(Debug)]
struct AgentReplRemoteConnection {
    session: Option<McpAgentSession<StdioMcpTransport>>,
    program_hash: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct AgentReplRunReport {
    pub(super) ok: bool,
    pub(super) cells: Vec<AgentReplCellReport>,
    pub(super) final_tick: Option<usize>,
    pub(super) connection: Option<AgentReplConnection>,
    pub(super) remote_program_hash: Option<String>,
    pub(super) debug_db: Option<String>,
    pub(super) trace_path: Option<String>,
    pub(super) trace_records: usize,
    pub(super) read_only: bool,
    pub(super) persisted_cells: u64,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct AgentReplCellReport {
    pub(super) index: usize,
    pub(super) input: String,
    pub(super) kind: String,
    pub(super) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) value: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) quit: bool,
}

pub(super) fn agent_repl_command(
    options: &AgentReplOptions,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), ExitCode> {
    let mut state = agent_repl_initial_state(options)?;
    #[cfg(feature = "agent-repl")]
    {
        if agent_repl_uses_interactive_editor(options) {
            return agent_repl_interactive_command(options, state, adapter_registrars);
        }
    }
    let source = agent_repl_input(options)?;
    agent_repl_scripted_command(options, &mut state, adapter_registrars, &source)
}

pub(super) fn agent_repl_initial_state(
    options: &AgentReplOptions,
) -> Result<AgentReplState, ExitCode> {
    let (debug_store, debug_db_path) = agent_repl_debug_store(options)?;
    let trace = agent_repl_trace_resources(options)?;
    let connection = agent_repl_initial_connection(options)?;
    let mut command_surface = agent_repl_initial_command_surface(options);
    let remote_connection =
        agent_repl_connect_remote_session(connection.as_ref()).map_err(|message| {
            eprintln!("error: {message}");
            ExitCode::from(2)
        })?;
    if let Some(program_hash) = &remote_connection.program_hash {
        command_surface
            .repl_session
            .replace_base_snapshot(agent_repl_remote_base(program_hash));
    }
    Ok(AgentReplState {
        command_session: Some(command_surface.repl_session),
        command_agent_session: Some(command_surface.agent_session),
        command_tier_handler: arcweft_agent_repl::ReplTierCommandHandler::default(),
        command_project_path: command_surface.project_path,
        connection,
        remote_session: remote_connection.session,
        remote_program_hash: remote_connection.program_hash,
        debug_store,
        debug_db_path,
        trace_path: trace.path,
        trace_records: trace.record_count,
        trace_resources: trace.resources,
        read_only: options.read_only,
        ..AgentReplState::default()
    })
}

fn agent_repl_remote_base(program_hash: &str) -> arcweft_agent_repl::ReplBaseSnapshot {
    arcweft_agent_repl::ReplBaseSnapshot::new(
        "connected Agent project",
        &ProgramHash::new(program_hash),
        std::sync::Arc::new(arcweft_lang_sema::env::TypeCheckEnv::standard()),
        [],
    )
}

struct AgentReplCommandSurface {
    repl_session: arcweft_agent_repl::ReplSession,
    agent_session: CliAgentSession,
    project_path: Option<String>,
}

fn agent_repl_initial_command_surface(options: &AgentReplOptions) -> AgentReplCommandSurface {
    let program_hash = "cli-agent-repl".to_owned();
    let project_entities = Vec::new();
    let project_graph = arcweft_agent_protocol::protocol::AgentProjectGraph::default();
    let repl_session = arcweft_agent_repl::ReplSession::new(
        arcweft_agent_repl::ReplBaseSnapshot::new(
            "cli-agent-repl",
            &ProgramHash::new(&program_hash),
            std::sync::Arc::new(arcweft_lang_sema::env::TypeCheckEnv::standard()),
            [],
        ),
        arcweft_agent_repl::ReplSessionOptions::default(),
    );
    let agent_session = CliAgentSession::new(
        Vec::new(),
        Vec::new(),
        program_hash,
        project_entities,
        project_graph,
    );
    AgentReplCommandSurface {
        repl_session,
        agent_session,
        project_path: options.path.as_ref().map(|path| path.display().to_string()),
    }
}

pub(super) fn agent_repl_scripted_command(
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
    source: &str,
) -> Result<(), ExitCode> {
    let mut cells = Vec::new();
    let mut ok = true;

    for (index, line) in source.lines().enumerate() {
        let input = line.trim();
        if agent_repl_input_line_is_trivia(input) {
            continue;
        }
        let report = agent_repl_eval_line(index, input, options, &mut *state, adapter_registrars);
        let quit = report.quit;
        ok &= report.status != "error";
        state.history.push(AgentReplHistoryEntry {
            index: report.index,
            input: report.input.clone(),
            kind: report.kind.clone(),
            status: report.status.clone(),
        });
        if options.json {
            cells.push(report);
        } else {
            agent_repl_print_cell(&report);
        }
        if quit {
            break;
        }
    }

    agent_repl_finish_debug_session(state, ok)?;

    if options.json {
        print_json(&AgentReplRunReport {
            ok,
            cells,
            final_tick: state.report.as_ref().map(|report| report.tick),
            connection: state.connection.clone(),
            remote_program_hash: state.remote_program_hash.clone(),
            debug_db: state.debug_db_path.clone(),
            trace_path: state.trace_path.clone(),
            trace_records: state.trace_records,
            read_only: state.read_only,
            persisted_cells: state.persisted_cells,
        })?;
    }
    if ok { Ok(()) } else { Err(ExitCode::from(2)) }
}

#[cfg(feature = "agent-repl")]
pub(super) fn agent_repl_uses_interactive_editor(options: &AgentReplOptions) -> bool {
    options.input.is_none() && !options.json && std::io::stdin().is_terminal()
}

#[cfg(feature = "agent-repl")]
pub(super) fn agent_repl_interactive_command(
    options: &AgentReplOptions,
    mut state: AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), ExitCode> {
    let mut editor = agent_repl_line_editor(&state)?;
    let prompt = reedline::DefaultPrompt::new(
        reedline::DefaultPromptSegment::Basic("arcw".to_owned()),
        reedline::DefaultPromptSegment::Basic("agent".to_owned()),
    );
    let mut ok = true;
    let mut index = 0usize;
    loop {
        match editor.read_line(&prompt) {
            Ok(reedline::Signal::Success(buffer)) => {
                let input = buffer.trim();
                if agent_repl_input_line_is_trivia(input) {
                    continue;
                }
                let report =
                    agent_repl_eval_line(index, input, options, &mut state, adapter_registrars);
                let quit = report.quit;
                ok &= report.status != "error";
                state.history.push(AgentReplHistoryEntry {
                    index: report.index,
                    input: report.input.clone(),
                    kind: report.kind.clone(),
                    status: report.status.clone(),
                });
                agent_repl_print_cell(&report);
                index = index.saturating_add(1);
                editor = agent_repl_line_editor(&state)?;
                if quit {
                    break;
                }
            }
            Ok(reedline::Signal::CtrlD) => break,
            Ok(reedline::Signal::CtrlC) => {
                eprintln!("^C");
                break;
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("error: Agent REPL editor failed: {error}");
                ok = false;
                break;
            }
        }
    }
    agent_repl_finish_debug_session(&mut state, ok)?;
    if ok { Ok(()) } else { Err(ExitCode::from(2)) }
}

#[cfg(feature = "agent-repl")]
pub(super) fn agent_repl_line_editor(
    state: &AgentReplState,
) -> Result<reedline::Reedline, ExitCode> {
    let mut editor = reedline::Reedline::create()
        .with_validator(Box::new(AgentReplReedlineValidator))
        .with_completer(Box::new(AgentReplReedlineCompleter {
            context: agent_repl_completion_context(state),
        }));
    let history_path = agent_repl_history_path().map_err(|error| {
        eprintln!("error: failed to create Agent REPL history directory: {error}");
        ExitCode::FAILURE
    })?;
    if let Some(path) = history_path {
        let history = reedline::FileBackedHistory::with_file(512, path).map_err(|error| {
            eprintln!("error: failed to open Agent REPL history: {error}");
            ExitCode::FAILURE
        })?;
        editor = editor.with_history(Box::new(history));
    }
    Ok(editor)
}

#[cfg(feature = "agent-repl")]
pub(super) fn agent_repl_history_path() -> std::io::Result<Option<PathBuf>> {
    let Some(home) = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    else {
        return Ok(None);
    };
    let dir = home.join(".arcweft");
    std::fs::create_dir_all(&dir)?;
    Ok(Some(dir.join("agent-repl-history.txt")))
}

#[cfg(feature = "agent-repl")]
pub(super) struct AgentReplReedlineValidator;

#[cfg(feature = "agent-repl")]
impl reedline::Validator for AgentReplReedlineValidator {
    fn validate(&self, line: &str) -> reedline::ValidationResult {
        match agent_repl_classify_cell(line).completion.kind {
            AgentReplCellCompletionKind::Incomplete => reedline::ValidationResult::Incomplete,
            _ => reedline::ValidationResult::Complete,
        }
    }
}

#[cfg(feature = "agent-repl")]
pub(super) struct AgentReplReedlineCompleter {
    pub(super) context: AgentReplCompletionContext,
}

#[cfg(feature = "agent-repl")]
impl reedline::Completer for AgentReplReedlineCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> Vec<reedline::Suggestion> {
        let prefix = &line[..pos.min(line.len())];
        let replacement_start = agent_repl_completion_replacement_start(prefix);
        agent_repl_completions(prefix, &self.context)
            .into_iter()
            .map(|item| reedline::Suggestion {
                value: item.insert_text.unwrap_or(item.label.clone()),
                display_override: Some(item.label),
                description: item.detail,
                span: reedline::Span::new(replacement_start, pos.min(line.len())),
                ..reedline::Suggestion::default()
            })
            .collect()
    }
}

#[cfg(feature = "agent-repl")]
pub(super) fn agent_repl_completion_replacement_start(source_before_cursor: &str) -> usize {
    source_before_cursor
        .char_indices()
        .rev()
        .find_map(|(index, character)| {
            (!(character.is_alphanumeric()
                || matches!(character, '_' | '.' | ':' | '@' | '-' | '/')))
            .then_some(index + character.len_utf8())
        })
        .unwrap_or(0)
}

pub(super) fn agent_repl_finish_debug_session(
    state: &mut AgentReplState,
    ok: bool,
) -> Result<(), ExitCode> {
    let Some(store) = &state.debug_store else {
        return Ok(());
    };
    let mut metadata = BTreeMap::new();
    metadata.insert("cells".to_owned(), serde_json::json!(state.history.len()));
    metadata.insert(
        "persisted_cells".to_owned(),
        serde_json::json!(state.persisted_cells),
    );
    metadata.insert("read_only".to_owned(), serde_json::json!(state.read_only));
    if let Some(report) = &state.report {
        metadata.insert("final_tick".to_owned(), serde_json::json!(report.tick));
    }
    if let Some(connection) = &state.connection {
        metadata.insert(
            "connection".to_owned(),
            serde_json::to_value(connection).map_err(|error| {
                eprintln!("error: failed to serialize REPL session metadata: {error}");
                ExitCode::FAILURE
            })?,
        );
    }
    agent_debug_finish_runtime_session(
        store,
        &agent_cli_session_id(),
        if ok {
            DebugSessionStatus::Finished
        } else {
            DebugSessionStatus::Failed
        },
        &metadata,
        "REPL debug database session",
    )
    .map_err(|error| {
        eprintln!("error: {error}");
        ExitCode::FAILURE
    })
}

pub(super) fn agent_repl_start_debug_session(store: &DebugStore) -> Result<(), ExitCode> {
    agent_debug_start_runtime_session(
        store,
        agent_cli_session_id(),
        None,
        "repl",
        "cli",
        BTreeMap::new(),
        "REPL debug database session",
    )
    .map(|_| ())
    .map_err(|error| {
        eprintln!("error: {error}");
        ExitCode::FAILURE
    })
}

pub(super) fn agent_repl_initial_connection(
    options: &AgentReplOptions,
) -> Result<Option<AgentReplConnection>, ExitCode> {
    let Some(target) = options.connect.as_deref() else {
        return Ok(None);
    };
    if options.read_only {
        eprintln!("error: agent repl --connect is not available with --read-only");
        return Err(ExitCode::from(2));
    }
    agent_repl_parse_connection(target, options).map_err(|message| {
        eprintln!("error: {message}");
        ExitCode::from(2)
    })
}

pub(super) fn agent_repl_debug_store(
    options: &AgentReplOptions,
) -> Result<(Option<DebugStore>, Option<String>), ExitCode> {
    let Some(path) = &options.debug_db else {
        return Ok((None, None));
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            eprintln!("error: failed to create {}: {error}", parent.display());
            ExitCode::FAILURE
        })?;
    }
    let store = DebugStore::open(path).map_err(|error| {
        eprintln!(
            "error: failed to open REPL debug database {}: {error}",
            path.display()
        );
        ExitCode::FAILURE
    })?;
    agent_repl_start_debug_session(&store)?;
    Ok((Some(store), Some(path.display().to_string())))
}

pub(super) struct AgentReplTraceResources {
    pub(super) path: Option<String>,
    pub(super) record_count: usize,
    pub(super) resources: Vec<AgentResource>,
}

pub(super) fn agent_repl_trace_resources(
    options: &AgentReplOptions,
) -> Result<AgentReplTraceResources, ExitCode> {
    match (&options.trace, options.read_only) {
        (None, true) => {
            eprintln!("error: agent repl --read-only requires --trace <file.arcwx>");
            Err(ExitCode::FAILURE)
        }
        (None, false) => Ok(AgentReplTraceResources {
            path: None,
            record_count: 0,
            resources: Vec::new(),
        }),
        (Some(path), _) => {
            let records = super::read_and_validate_agent_trace_records(path).map_err(|error| {
                eprintln!("{}: {error}", path.display());
                ExitCode::FAILURE
            })?;
            let resource = agent_repl_trace_resource(&records).map_err(|error| {
                eprintln!("{}: {error}", path.display());
                ExitCode::FAILURE
            })?;
            Ok(AgentReplTraceResources {
                path: Some(path.display().to_string()),
                record_count: records.len(),
                resources: vec![resource],
            })
        }
    }
}

pub(super) fn agent_repl_trace_resource(
    records: &[AgentTraceRecord],
) -> Result<AgentResource, TraceResourceError> {
    trace_resource(records)
}

pub(super) fn agent_repl_input(options: &AgentReplOptions) -> Result<String, ExitCode> {
    if let Some(path) = &options.input {
        return fs::read_to_string(path).map_err(|error| {
            eprintln!("error: failed to read {}: {error}", path.display());
            ExitCode::FAILURE
        });
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| {
            eprintln!("error: failed to read REPL stdin: {error}");
            ExitCode::FAILURE
        })?;
    Ok(input)
}

fn agent_repl_input_line_is_trivia(input: &str) -> bool {
    input.is_empty() || input.starts_with("//")
}

pub(super) fn agent_repl_eval_line(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> AgentReplCellReport {
    super::repl_command_bridge::agent_repl_eval_line(
        index,
        input,
        options,
        state,
        adapter_registrars,
    )
}

pub(super) fn agent_repl_trace(
    index: usize,
    input: &str,
    state: &AgentReplState,
) -> AgentReplCellReport {
    let descriptors = agent_publish_resources_with_mode(
        AgentContentPolicyMode::Strict,
        state.trace_resources.clone(),
    )
    .map(|resources| list_resources_result(&resources).resources)
    .unwrap_or_default();
    agent_repl_ok(
        index,
        input,
        "meta",
        serde_json::json!({
            "loaded": !state.trace_resources.is_empty(),
            "path": state.trace_path.clone(),
            "record_count": state.trace_records,
            "resource_count": descriptors.len(),
            "resources": descriptors,
            "read_only": state.read_only,
        }),
    )
}

pub(super) fn agent_repl_actions(
    index: usize,
    input: &str,
    state: &AgentReplState,
) -> AgentReplCellReport {
    match &state.report {
        Some(report) => agent_repl_ok(
            index,
            input,
            "meta",
            serde_json::json!({
                "tick": report.tick,
                "actions": report.actions,
            }),
        ),
        None => agent_repl_error(
            index,
            input,
            "meta",
            ":actions requires :observe first".to_owned(),
        ),
    }
}

pub(super) fn agent_repl_complete(
    index: usize,
    input: &str,
    source_before_cursor: &str,
    state: &AgentReplState,
) -> AgentReplCellReport {
    if source_before_cursor.is_empty() {
        return agent_repl_error(
            index,
            input,
            "meta",
            ":complete requires source text before the cursor".to_owned(),
        );
    }
    let context = agent_repl_completion_context(state);
    agent_repl_ok(
        index,
        input,
        "meta",
        serde_json::json!({
            "source": source_before_cursor,
            "items": agent_repl_completions(source_before_cursor, &context),
        }),
    )
}

pub(super) fn agent_repl_highlight(index: usize, input: &str, source: &str) -> AgentReplCellReport {
    if source.is_empty() {
        return agent_repl_error(
            index,
            input,
            "meta",
            ":highlight requires source text".to_owned(),
        );
    }
    agent_repl_ok(
        index,
        input,
        "meta",
        serde_json::json!({
            "source": source,
            "tokens": agent_repl_highlight_tokens(source),
        }),
    )
}

pub(super) fn agent_repl_completion_context(state: &AgentReplState) -> AgentReplCompletionContext {
    let mut context = AgentReplCompletionContext {
        live_bindings: state.bindings.keys().cloned().collect(),
        ..AgentReplCompletionContext::default()
    };
    let Some(report) = &state.report else {
        return context;
    };
    context.entities = agent_repl_completion_entities(report);
    context.action_targets = report
        .actions
        .iter()
        .map(|action| action.target.clone())
        .collect();
    context.layer_ids = report.layers.iter().map(|layer| layer.id.clone()).collect();
    context.object_ids = report
        .objects
        .iter()
        .map(|object| object.id.clone())
        .collect();
    context.effect_capabilities = report
        .presentation_tree
        .nodes
        .iter()
        .flat_map(|node| node.fx.iter().map(|fx| fx.id.clone()))
        .collect();
    context
}

pub(super) fn agent_repl_completion_entities(
    report: &AgentObservationReport,
) -> Vec<AgentReplCompletionEntity> {
    report
        .actions
        .iter()
        .filter_map(|action| match action.action {
            AgentActionKind::SelectChoice => Some(AgentReplCompletionEntity {
                id: action.target.clone(),
                kind: "choice_option".to_owned(),
            }),
            AgentActionKind::AdvanceText
            | AgentActionKind::Invoke
            | AgentActionKind::Scroll
            | AgentActionKind::PointerClick => None,
        })
        .collect()
}

pub(super) fn agent_repl_apply_connection(
    index: usize,
    input: &str,
    connection: Option<AgentReplConnection>,
    state: &mut AgentReplState,
) -> AgentReplCellReport {
    let remote_connection = match agent_repl_connect_remote_session(connection.as_ref()) {
        Ok(session) => session,
        Err(message) => return agent_repl_error(index, input, "meta", message),
    };
    let old_program_hash = state.remote_program_hash.clone();
    let new_program_hash = remote_connection.program_hash.clone();
    let binding_policy = agent_repl_reconcile_project_bound_bindings(
        state,
        old_program_hash.as_deref(),
        new_program_hash.as_deref(),
    );
    state.connection = connection;
    state.remote_session = remote_connection.session;
    state.remote_program_hash.clone_from(&new_program_hash);
    if let Some(session) = &mut state.command_session
        && let Some(program_hash) = &new_program_hash
        && session.generation_evidence().base_program_hash != *program_hash
    {
        session.replace_base_snapshot(agent_repl_remote_base(program_hash));
    }
    state.native_session = None;
    state.report = None;

    agent_repl_ok(
        index,
        input,
        "meta",
        serde_json::json!({
            "connected": true,
            "connection": state.connection,
            "program_hash": state.remote_program_hash,
            "binding_policy": {
                "old_program_hash": old_program_hash,
                "new_program_hash": new_program_hash,
                "program_hash_changed": matches!(
                    (
                        old_program_hash.as_deref(),
                        state.remote_program_hash.as_deref()
                    ),
                    (Some(old), Some(new)) if old != new
                ),
                "decisions": binding_policy,
            },
        }),
    )
}

pub(super) fn agent_repl_parse_connection(
    target: &str,
    options: &AgentReplOptions,
) -> Result<Option<AgentReplConnection>, String> {
    if target == "current" {
        if options.path.is_none() && options.profile.profile.is_none() {
            return Err(
                ":connect current requires the REPL to start with a source path or --profile"
                    .to_owned(),
            );
        }
        return Ok(None);
    }
    if let Some(endpoint) = target.strip_prefix("stdio:") {
        return agent_repl_parse_stdio_mcp_connection(endpoint);
    }
    if let Some(endpoint) = target.strip_prefix("mcp:") {
        return agent_repl_parse_stdio_mcp_connection(endpoint);
    }
    if let Some(endpoint) = target.strip_prefix("stdio ") {
        return agent_repl_parse_stdio_mcp_connection(endpoint);
    }
    if let Some(path) = target.strip_prefix("source ") {
        let path = path.trim();
        if path.is_empty() {
            return Err(":connect source requires a path".to_owned());
        }
        return Ok(Some(AgentReplConnection::Source {
            path: path.to_owned(),
        }));
    }
    if let Some(rest) = target.strip_prefix("profile ") {
        return agent_repl_parse_profile_connection(rest, options);
    }
    if Path::new(target)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("arcw"))
    {
        return Ok(Some(AgentReplConnection::Source {
            path: target.to_owned(),
        }));
    }
    Ok(Some(AgentReplConnection::Profile {
        id: target.to_owned(),
        manifest: options.profile.manifest.display().to_string(),
    }))
}

fn agent_repl_connect_remote_session(
    connection: Option<&AgentReplConnection>,
) -> Result<AgentReplRemoteConnection, String> {
    let Some(AgentReplConnection::StdioMcp { program, args }) = connection else {
        return Ok(AgentReplRemoteConnection {
            session: None,
            program_hash: None,
        });
    };
    let endpoint = StdioMcpEndpoint {
        program: program.clone(),
        args: args.clone(),
    };
    let transport = StdioMcpTransport::spawn(&endpoint)
        .map_err(|error| format!("failed to connect MCP stdio endpoint `{endpoint}`: {error}"))?;
    let mut session = McpAgentSession::connect(transport, ConnectOptions::default())
        .map_err(|error| format!("failed MCP stdio handshake for `{endpoint}`: {error}"))?;
    let info = session
        .info()
        .map_err(|error| format!("failed MCP stdio session info for `{endpoint}`: {error}"))?;
    Ok(AgentReplRemoteConnection {
        session: Some(session),
        program_hash: Some(info.program_hash),
    })
}

fn agent_repl_parse_stdio_mcp_connection(
    endpoint: &str,
) -> Result<Option<AgentReplConnection>, String> {
    let mut parts = endpoint.split_whitespace();
    let program = parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| ":connect stdio requires an executable name".to_owned())?;
    if program.contains(['|', '>', '<', '&', ';']) {
        return Err(
            ":connect stdio accepts an executable plus whitespace-separated args, not shell syntax"
                .to_owned(),
        );
    }
    let args = parts
        .map(|part| {
            if part.contains(['|', '>', '<', '&', ';']) {
                Err(format!(
                    "unsupported shell metacharacter in stdio arg `{part}`"
                ))
            } else {
                Ok(part.to_owned())
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(AgentReplConnection::StdioMcp {
        program: program.to_owned(),
        args,
    }))
}

pub(super) fn agent_repl_parse_profile_connection(
    rest: &str,
    options: &AgentReplOptions,
) -> Result<Option<AgentReplConnection>, String> {
    let mut parts = rest.split_whitespace();
    let id = parts
        .next()
        .ok_or_else(|| ":connect profile requires an id".to_owned())?;
    let mut manifest = options.profile.manifest.display().to_string();
    while let Some(flag) = parts.next() {
        match flag {
            "--manifest" => {
                parts
                    .next()
                    .ok_or_else(|| ":connect profile --manifest requires a path".to_owned())?
                    .clone_into(&mut manifest);
            }
            _ => return Err(format!("unsupported :connect profile option `{flag}`")),
        }
    }
    Ok(Some(AgentReplConnection::Profile {
        id: id.to_owned(),
        manifest,
    }))
}

pub(super) fn agent_repl_type(
    index: usize,
    input: &str,
    fragment_source: &str,
) -> AgentReplCellReport {
    let classification = agent_repl_classify_cell(fragment_source);
    let parse = agent_repl_classification_report(&classification);
    let compiled = match agent_repl_compile_classified_cell(index, fragment_source, &classification)
    {
        Ok(compiled) => compiled,
        Err(message) => return agent_repl_error(index, input, "meta", message),
    };
    let Some(ty) = agent_repl_display_type(&compiled.0, compiled.1) else {
        return agent_repl_error(
            index,
            input,
            "meta",
            "type-check succeeded, but no displayable expression type judgment was produced"
                .to_owned(),
        );
    };
    agent_repl_ok(
        index,
        input,
        "meta",
        serde_json::json!({
            "type": ty,
            "parse": parse,
        }),
    )
}

pub(super) fn agent_repl_ast(
    index: usize,
    input: &str,
    fragment_source: &str,
) -> AgentReplCellReport {
    let classification = agent_repl_classify_cell(fragment_source);
    let ast = (classification.completion.kind == AgentReplCellCompletionKind::Complete
        && classification.fragment_kind != AgentReplFragmentKind::Unknown)
        .then(|| format!("{:#?}", classification.fragment_kind));
    agent_repl_ok(
        index,
        input,
        "meta",
        serde_json::json!({
            "parse": agent_repl_classification_report(&classification),
            "ast": ast,
        }),
    )
}

pub(super) fn agent_repl_hir(
    index: usize,
    input: &str,
    fragment_source: &str,
) -> AgentReplCellReport {
    let classification = agent_repl_classify_cell(fragment_source);
    match agent_repl_compile_classified_cell(index, fragment_source, &classification) {
        Ok((compiled, _)) => agent_repl_ok(
            index,
            input,
            "meta",
            serde_json::json!({
                "parse": agent_repl_classification_report(&classification),
                "hir": agent_repl_format_hir_project(compiled.analysis.hir_project()),
            }),
        ),
        Err(error) => agent_repl_error(index, input, "meta", error.clone()),
    }
}

pub(super) fn agent_repl_awbc(
    index: usize,
    input: &str,
    fragment_source: &str,
) -> AgentReplCellReport {
    let classification = agent_repl_classify_cell(fragment_source);
    let compiled = match agent_repl_compile_classified_cell(index, fragment_source, &classification)
    {
        Ok((compiled, _)) => compiled,
        Err(message) => return agent_repl_error(index, input, "meta", message),
    };
    let product = compiled.bundle.product_awbc();
    let program = product.program();
    let stats = arcweft_runtime_plan::awbc_lower::AwbcLowerStats::from_program(program);
    agent_repl_ok(
        index,
        input,
        "meta",
        serde_json::json!({
            "parse": agent_repl_classification_report(&classification),
            "entry_id": compiled.manifest.entry_id.as_str(),
            "controller_id": compiled.manifest.controller_id.as_str(),
            "entries": &program.entries,
            "stats": {
                "flows": stats.flow_bindings,
                "instructions": stats.instructions,
                "line_task_groups": stats.line_task_groups,
                "stream_plans": stats.stream_plans,
            },
            "program": format!("{program:#?}"),
        }),
    )
}

pub(super) fn agent_repl_capture(
    index: usize,
    input: &str,
    target: &str,
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> AgentReplCellReport {
    if state.remote_session.is_some() {
        return agent_repl_remote_capture(index, input, target, state);
    }
    let mut observe_options = agent_repl_observe_options(options, state);
    observe_options.image = Some(AgentObserveImageKind::Png);
    observe_options.capture = Some(AgentObserveCaptureKind::Color);
    if let Err(message) = apply_agent_repl_capture_target(target, &mut observe_options) {
        return agent_repl_error(index, input, "meta", message);
    }
    if let Err(message) = agent_repl_prepare_local_session(options, state, adapter_registrars) {
        return agent_repl_error(index, input, "meta", message);
    }
    let Some(session) = state.native_session.as_mut() else {
        return agent_repl_error(
            index,
            input,
            "meta",
            ":capture requires a source or profile".to_owned(),
        );
    };
    let observed = match session.observed_frame() {
        Ok(frame) => frame,
        Err(error) => return agent_repl_error(index, input, "meta", error.to_string()),
    };
    let mut report = observed.report.clone();
    match agent_observe_image_output(&mut report, &observe_options, &observed.image_frames)
        .and_then(|image_output| agent_observe_image_resource(&report, image_output.as_ref()))
    {
        Ok(resource) => {
            let resource_summary = resource.as_ref().map(|resource| {
                serde_json::json!({
                    "uri": resource.uri,
                    "kind": resource.kind,
                    "mime_type": resource.mime_type,
                    "hash": resource.hash,
                })
            });
            agent_repl_ok(
                index,
                input,
                "meta",
                serde_json::json!({
                    "tick": report.tick,
                    "frame_id": report.frame_id,
                    "images": report.images,
                    "resource": resource_summary,
                }),
            )
        }
        Err(code) => agent_repl_error(
            index,
            input,
            "meta",
            format!("capture failed with exit code {code:?}"),
        ),
    }
}

fn agent_repl_remote_capture(
    index: usize,
    input: &str,
    target: &str,
    state: &mut AgentReplState,
) -> AgentReplCellReport {
    let request = match agent_repl_remote_capture_request(index, target) {
        Ok(request) => request,
        Err(message) => return agent_repl_error(index, input, "meta", message),
    };
    let Some(session) = state.remote_session.as_mut() else {
        return agent_repl_error(
            index,
            input,
            "meta",
            "remote MCP session is not connected".to_owned(),
        );
    };
    match session.capture(request) {
        Ok(capture) => agent_repl_ok(
            index,
            input,
            "meta",
            serde_json::json!({
                "remote": true,
                "uri": capture.uri,
                "content_hash": capture.content_hash,
                "media_type": capture.media_type,
                "byte_len": capture.byte_len,
            }),
        ),
        Err(error) => agent_repl_error(index, input, "meta", error.to_string()),
    }
}

fn agent_repl_remote_capture_request(index: usize, target: &str) -> Result<CaptureRequest, String> {
    let target = target.trim();
    let target = if target.is_empty() || target == "viewport" {
        CaptureTarget::Viewport
    } else {
        let mut parts = target.split_whitespace();
        let kind = parts.next().unwrap_or_default();
        let id = parts
            .next()
            .ok_or_else(|| format!(":capture {kind} requires an id"))?;
        if parts.next().is_some() {
            return Err(
                ":capture accepts only viewport, view ID, layer ID, or object ID".to_owned(),
            );
        }
        match kind {
            "view" => CaptureTarget::View {
                id: AgentPublicId::new(id.to_owned())
                    .map_err(|error| format!("invalid view id `{id}`: {error}"))?,
            },
            "layer" => CaptureTarget::Layer {
                id: AgentPublicId::new(id.to_owned())
                    .map_err(|error| format!("invalid layer id `{id}`: {error}"))?,
            },
            "object" => CaptureTarget::Object { id: id.to_owned() },
            _ => {
                return Err(
                    ":capture accepts only viewport, view ID, layer ID, or object ID".to_owned(),
                );
            }
        }
    };
    Ok(CaptureRequest {
        target,
        format: CaptureFormat::Png,
        capture_kind: "color".to_owned(),
        name: format!("repl.capture.{index}"),
    })
}

pub(super) fn agent_repl_query(
    index: usize,
    input: &str,
    query: &str,
    state: &AgentReplState,
) -> AgentReplCellReport {
    if state.report.is_none() && state.trace_resources.is_empty() {
        return agent_repl_error(
            index,
            input,
            "meta",
            ":query requires :observe or --trace first".to_owned(),
        );
    }
    let request = arcweft_agent_protocol::protocol::RagRequest {
        query: query.to_owned(),
        roots: Vec::new(),
        graph_depth: 1,
        limit: 8,
    };
    match agent_repl_rag_context(state.report.as_ref(), &state.trace_resources, request) {
        Ok(pack) => {
            let value = serde_json::to_value(pack)
                .unwrap_or_else(|error| serde_json::json!({ "error": error.to_string() }));
            agent_repl_ok(index, input, "meta", value)
        }
        Err(error) => agent_repl_error(index, input, "meta", error),
    }
}

pub(super) fn agent_repl_rag_context(
    report: Option<&AgentObservationReport>,
    trace_resources: &[AgentResource],
    request: arcweft_agent_protocol::protocol::RagRequest,
) -> Result<RagContextPack, String> {
    let mcp_state = AgentMcpState {
        content_policy_mode: AgentContentPolicyMode::Strict,
        published_resources: AgentPublishedResourceCache::default(),
        report: report.cloned(),
        image_output: None,
        image_frames: AgentImageFrameStore::default(),
        capture_resources: Vec::new(),
        trace_resources: trace_resources.to_vec(),
        rag_context_packs: Vec::new(),
        project_context: None,
        runtime: None,
        frame_request: None,
        repl_session: None,
        repl_tier_handler: arcweft_agent_repl::ReplTierCommandHandler::default(),
    };
    agent_mcp_rag_context_pack(
        &mcp_state,
        &request.query,
        request.roots,
        request.graph_depth,
        request.limit,
        32 * 1024,
        PrivacyClass::Project,
    )
}

pub(super) fn agent_repl_drop(
    index: usize,
    input: &str,
    name: &str,
    state: &mut AgentReplState,
) -> AgentReplCellReport {
    match state.bindings.remove(name) {
        Some(binding) => {
            if binding.binding_kind == "local"
                && let Some(session) = &mut state.command_session
            {
                session.drop_local_binding(name);
            }
            agent_repl_ok(
                index,
                input,
                "meta",
                serde_json::json!({
                    "dropped": binding.name,
                    "binding_kind": binding.binding_kind,
                }),
            )
        }
        None => agent_repl_error(
            index,
            input,
            "meta",
            format!("REPL binding `{name}` does not exist"),
        ),
    }
}

pub(super) fn agent_repl_save(
    index: usize,
    input: &str,
    raw_path: &str,
    state: &AgentReplState,
) -> AgentReplCellReport {
    let path = PathBuf::from(raw_path);
    let source = agent_repl_saved_source(state);
    let target = match agent_script_standalone_compile_target(&[]) {
        Ok(target) => target,
        Err(error) => return agent_repl_error(index, input, "meta", error),
    };
    if let Err(error) =
        compile_agent_script_source(&path, source.clone(), "entry.agent.main", &target)
    {
        return agent_repl_error(
            index,
            input,
            "meta",
            format!("refusing to save invalid Agent source: {error}"),
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(error) = fs::create_dir_all(parent)
    {
        return agent_repl_error(
            index,
            input,
            "meta",
            format!("failed to create {}: {error}", parent.display()),
        );
    }
    match fs::write(&path, source.as_bytes()) {
        Ok(()) => agent_repl_ok(
            index,
            input,
            "meta",
            serde_json::json!({
                "saved": path.display().to_string(),
                "bytes": source.len(),
            }),
        ),
        Err(error) => agent_repl_error(
            index,
            input,
            "meta",
            format!("failed to write {}: {error}", path.display()),
        ),
    }
}

pub(super) fn agent_repl_saved_source(state: &AgentReplState) -> String {
    use arcweft_agent_repl::{ReplCellExecutionStatus, ReplCellFilter, ReplCellKind};
    let mut items = String::new();
    let mut body = String::new();
    if let Some(session) = &state.command_session {
        for record in session.cells(ReplCellFilter::default()).cells {
            if record.execution.status != ReplCellExecutionStatus::Executed {
                continue;
            }
            match record.kind {
                ReplCellKind::Item => {
                    items.push_str(&record.source);
                    items.push_str("\n\n");
                }
                ReplCellKind::Expression => {
                    let source = format!("let _ = {}", record.source);
                    body.push_str(&indent_agent_repl_body(&source));
                    body.push('\n');
                }
                ReplCellKind::Statement => {
                    body.push_str(&indent_agent_repl_body(&record.source));
                    body.push('\n');
                }
            }
        }
    }
    if body.trim().is_empty() {
        "    Ok(())".clone_into(&mut body);
    } else if !body.contains("\n    return ") && !body.starts_with("    return ") {
        body.push_str("\n    Ok(())");
    }
    format!(
        "{items}fn repl_saved() -> Result<Unit, AgentError>\neffects {{ agent.observe, agent.act.semantic, agent.act.physical, agent.wait, agent.capture, agent.resource.read, debug.read, debug.record, rag.query }}\n{{\n{body}\n}}\n\nentry agent @entry.agent.main {{\n    controller = repl_saved\n}}\n"
    )
}

pub(super) fn agent_repl_observe_options(
    options: &AgentReplOptions,
    state: &AgentReplState,
) -> AgentObserveOptions {
    let mut observe_options = AgentObserveOptions {
        path: options.path.clone(),
        profile: options.profile.clone(),
        entry: options.entry.clone(),
        executor: options.executor,
        pure_backend: options.pure_backend,
        pure_workers: options.pure_workers,
        pure_batch_min_len: options.pure_batch_min_len,
        pure_object_artifacts: options.pure_object_artifacts,
        math_backend: options.math_backend,
        math_wgpu_min_elements: options.math_wgpu_min_elements,
        steps: options.steps,
        capture_step: options.capture_step,
        mode: options.mode,
        max_ops: options.max_ops,
        view_values: options.view_values.clone(),
        viewport_width: options.viewport_width,
        viewport_height: options.viewport_height,
        image: None,
        capture: None,
        layer: None,
        view: None,
        object: None,
        page: None,
        capture_time_seconds: options.capture_time_seconds,
        resource: None,
        read_uri: None,
        mcp: false,
        mcp_format: AgentObserveMcpFormat::Read,
        content_policy_mode: AgentContentPolicyMode::Strict,
        out: None,
        json: true,
    };
    match &state.connection {
        Some(AgentReplConnection::Source { path }) => {
            observe_options.path = Some(PathBuf::from(path));
            observe_options.profile.profile = None;
        }
        Some(AgentReplConnection::Profile { id, manifest }) => {
            observe_options.path = None;
            observe_options.profile.profile = Some(id.clone());
            observe_options.profile.manifest = PathBuf::from(manifest);
        }
        Some(AgentReplConnection::StdioMcp { .. }) | None => {}
    }
    observe_options
}

pub(super) fn agent_repl_prepare_local_session(
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> Result<(), String> {
    if state.remote_session.is_some() || state.native_session.is_some() {
        return Ok(());
    }
    let observe = agent_repl_observe_options(options, state);
    if observe.path.is_none() && observe.profile.profile.is_none() {
        return Ok(());
    }
    let runtime = native_player_runtime_state_for_options(&observe, adapter_registrars)
        .map_err(|code| format!("failed to prepare REPL source session: {code:?}"))?;
    let project = &runtime.semantic_index;
    let program_hash = project.program_hash().as_str().to_owned();
    let entities = arcweft_compiler::agent_project::agent_required_entities_from_project(project)
        .map_err(|error| error.to_string())?;
    let graph = arcweft_compiler::agent_project::agent_project_graph_from_project(project)
        .map_err(|error| error.to_string())?;
    if let Some(session) = &mut state.command_session
        && session.generation_evidence().base_program_hash != program_hash
    {
        session.replace_base_snapshot(arcweft_agent_repl::ReplBaseSnapshot::new(
            runtime.source_path.display().to_string(),
            project.program_hash(),
            std::sync::Arc::new(arcweft_lang_sema::env::TypeCheckEnv::standard()),
            project.entities().values().cloned(),
        ));
    }
    state.native_session = Some(NativeAgentScriptSession::from_prepared(
        observe,
        runtime,
        program_hash,
        entities,
        graph,
    ));
    Ok(())
}

pub(super) fn agent_repl_parse_cell(input: &str) -> serde_json::Value {
    serde_json::to_value(agent_repl_classify_cell(input))
        .unwrap_or_else(|error| serde_json::json!({ "error": error.to_string() }))
}

fn agent_repl_classification_report(
    classification: &AgentReplCellClassification,
) -> serde_json::Value {
    serde_json::to_value(classification)
        .unwrap_or_else(|error| serde_json::json!({ "error": error.to_string() }))
}

fn agent_repl_compile_classified_cell(
    index: usize,
    input: &str,
    classification: &AgentReplCellClassification,
) -> Result<
    (
        arcweft_compiler::types::CompiledAgentBundle,
        arcweft_source::SourceRange,
    ),
    String,
> {
    let (source, authored_source_range) =
        agent_repl_inspection_source(index, input, classification)?;
    let target = agent_script_standalone_compile_target(&[])?;
    compile_agent_script_source(
        Path::new("<agent-repl>"),
        source,
        &format!("entry.agent.repl.cell_{index}"),
        &target,
    )
    .map(|compiled| (compiled.artifact, authored_source_range))
}

fn agent_repl_inspection_document_source(
    index: usize,
    input: &str,
    is_expression: bool,
) -> (String, arcweft_source::SourceRange) {
    let mut source = format!(
        "fn repl_cell_{index}() -> Result<Unit, AgentError>\neffects {{ agent.observe, agent.act.semantic, agent.act.physical, agent.wait, agent.capture, agent.resource.read, debug.read, debug.record, rag.query }}\n{{\n"
    );
    if is_expression {
        source.push_str("    let _ = ");
    }
    let authored_source_start = source.len();
    source.push_str(&indent_agent_repl_body(input));
    let authored_source_end = source.len();
    if !input.starts_with("return ") && !input.contains("\nreturn ") {
        source.push_str("\n    Ok(())");
    }
    write!(
        source,
        "\n}}\n\nentry agent @entry.agent.repl.cell_{index} {{\n    controller = repl_cell_{index}\n}}\n"
    )
    .expect("writing to String cannot fail");
    (
        source,
        arcweft_source::SourceRange::new(authored_source_start, authored_source_end),
    )
}

fn agent_repl_inspection_source(
    index: usize,
    input: &str,
    classification: &AgentReplCellClassification,
) -> Result<(String, arcweft_source::SourceRange), String> {
    if classification.completion.kind != AgentReplCellCompletionKind::Complete {
        return Err(format!(
            "fragment is {:?}; expected a complete fragment",
            classification.completion.kind
        ));
    }
    if !classification.errors.is_empty() {
        return Err(classification
            .errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<_>>()
            .join("; "));
    }
    match classification.fragment_kind {
        AgentReplFragmentKind::Expression | AgentReplFragmentKind::Statements => {}
        AgentReplFragmentKind::Items => {
            return Err(
                "item inspection requires the whole attached synthetic-document owner".to_owned(),
            );
        }
        AgentReplFragmentKind::Unknown => {
            return Err(
                "source-free fragment grammar did not select a compilable family".to_owned(),
            );
        }
    }
    Ok(agent_repl_inspection_document_source(
        index,
        input,
        classification.fragment_kind == AgentReplFragmentKind::Expression,
    ))
}

fn agent_repl_display_type(
    compiled: &arcweft_compiler::types::CompiledAgentBundle,
    authored_source_range: arcweft_source::SourceRange,
) -> Option<String> {
    use arcweft_lang_hir::source_index::{
        HirExprSourceRole, HirSourcePresence, HirSourceQuery, HirSourceSite,
    };

    let mut selected = None;
    for (_, module) in compiled.analysis.hir_project().view().modules() {
        for (owner, _) in module.expressions() {
            let lookup = module
                .source_site(
                    module.provenance().source_identity(),
                    HirSourceQuery::Expr {
                        owner,
                        role: HirExprSourceRole::Whole,
                    },
                )
                .expect("published expression owner accepts its typed whole-source role");
            let HirSourcePresence::Present(HirSourceSite::Span(span)) = lookup.presence() else {
                continue;
            };
            let range = span.range();
            if range.start() < authored_source_range.start()
                || range.end() > authored_source_range.end()
            {
                continue;
            }
            let Some(expression) = compiled.analysis.final_analysis().expression(owner) else {
                continue;
            };
            let Some(ty) = expression.value_type() else {
                continue;
            };
            let candidate = (range.end(), range.end() - range.start(), format!("{ty:?}"));
            if selected
                .as_ref()
                .is_none_or(|current: &(usize, usize, String)| {
                    candidate.0 > current.0 || (candidate.0 == current.0 && candidate.1 > current.1)
                })
            {
                selected = Some(candidate);
            }
        }
    }
    selected.map(|(_, _, ty)| ty)
}

fn agent_repl_format_hir_project(project: &arcweft_lang_hir::project::HirProject) -> String {
    use std::fmt::Write as _;

    let mut output = String::new();
    writeln!(
        output,
        "package={:?} database={:?}",
        project.package(),
        project.database_id()
    )
    .expect("writing REPL HIR metadata to a String cannot fail");
    let view = project.view();
    for item in view.items() {
        writeln!(
            output,
            "\nmodule={} item={:?}\n{:#?}",
            item.module_path(),
            item.id(),
            item.item()
        )
        .expect("writing REPL HIR item to a String cannot fail");
    }
    output
}

pub(super) fn apply_agent_repl_capture_target(
    target: &str,
    options: &mut AgentObserveOptions,
) -> Result<(), String> {
    let target = target.trim();
    if target.is_empty() || target == "viewport" {
        return Ok(());
    }
    let mut parts = target.split_whitespace();
    let kind = parts.next().unwrap_or_default();
    let id = parts
        .next()
        .ok_or_else(|| format!(":capture {kind} requires an id"))?;
    if parts.next().is_some() {
        return Err(":capture accepts only viewport, layer ID, or object ID".to_owned());
    }
    match kind {
        "layer" => {
            options.layer = Some(id.to_owned());
            Ok(())
        }
        "object" => {
            options.object = Some(id.to_owned());
            Ok(())
        }
        _ => Err(":capture accepts only viewport, layer ID, or object ID".to_owned()),
    }
}

pub(super) fn indent_agent_repl_body(input: &str) -> String {
    input
        .lines()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn agent_repl_ok(
    index: usize,
    input: &str,
    kind: &str,
    value: serde_json::Value,
) -> AgentReplCellReport {
    AgentReplCellReport {
        index,
        input: input.to_owned(),
        kind: kind.to_owned(),
        status: "ok".to_owned(),
        message: None,
        value: Some(value),
        quit: false,
    }
}

pub(super) fn agent_repl_error(
    index: usize,
    input: &str,
    kind: &str,
    message: String,
) -> AgentReplCellReport {
    AgentReplCellReport {
        index,
        input: input.to_owned(),
        kind: kind.to_owned(),
        status: "error".to_owned(),
        message: Some(message),
        value: None,
        quit: false,
    }
}

pub(super) fn agent_repl_print_cell(report: &AgentReplCellReport) {
    if matches!(report.status.as_str(), "ok" | "queued")
        && let Some(value) = &report.value
        && let Some(text) = value
            .get("formatted_text")
            .and_then(serde_json::Value::as_str)
    {
        println!("{text}");
        return;
    }
    match report.status.as_str() {
        "ok" | "parsed" => {
            if let Some(value) = &report.value {
                println!("{}: {}", report.status, value);
            } else {
                println!("{}", report.status);
            }
        }
        _ => {
            eprintln!(
                "error: {}",
                report.message.as_deref().unwrap_or("REPL cell failed")
            );
        }
    }
}
