use super::repl::{
    AgentReplBinding, AgentReplCellReport, AgentReplConnection, AgentReplState, agent_repl_error,
    agent_repl_ok, agent_repl_prepare_local_session, agent_repl_rag_context,
};
use super::repl_cli_command::{
    AgentReplParsedInput, CliReplCommand, CliReplCommandContext, CliReplCommandFormattedOutput,
    CliReplCommandResult, CliReplLocalCommandFormatter, dispatch_cli_repl_command,
    parse_agent_repl_input,
};
use super::repl_command_format::{
    CliReplCommandFormatter, ReplCommandFormatMode, ReplCommandFormatOptions,
    ReplCommandFormattedOutput, ReplCommandResultFormatter,
};
use super::{
    AgentControllerRunConfig, AgentReplOptions, AgentRunnerConfig, CollectingDebugSink,
    NativeAdapterRegistrar, PathBuf, agent_cli_session_id,
};
use arcweft_agent_protocol::ids::StableHash;
use arcweft_agent_repl::command::{
    AgentSessionReplCommandHost, LoadCommand, ReloadCommand, ReplCommand, ReplCommandContext,
    ReplCommandDiagnostic, ReplCommandDiagnosticCode, ReplCommandEvidence, ReplCommandHost,
    ReplCommandHostError, ReplCommandId, ReplCommandResult, ReplCommandStatus, ReplInput,
    ReplProjectLoader, ReplTracePolicy, repl_transaction_error_json,
};
use arcweft_agent_repl::{
    ReplBaseSnapshot, ReplCellExecutionStatus, ReplCellInput, ReplEvaluateOutcome,
    ReplEvaluationRuntime, ReplSession,
};
use arcweft_agent_runner::session::{AgentSession, RagService};
use arcweft_debug_model::repl::DebugReplCell;

pub(super) fn agent_repl_eval_line(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
) -> AgentReplCellReport {
    match parse_agent_repl_input(input) {
        Ok(AgentReplParsedInput::Shared(ReplInput::Empty)) => {
            agent_repl_ok(index, input, "empty", serde_json::json!({ "empty": true }))
        }
        Ok(AgentReplParsedInput::Shared(ReplInput::Cell(cell))) => {
            agent_repl_eval_typed_cell(index, input, options, state, adapter_registrars, &cell)
        }
        Ok(AgentReplParsedInput::Shared(ReplInput::Command(command))) => {
            agent_repl_eval_typed_meta(index, input, options, state, adapter_registrars, command)
        }
        Ok(AgentReplParsedInput::Cli(command)) => {
            agent_repl_eval_cli_meta(index, input, options, state, adapter_registrars, command)
        }
        Err(error) => agent_repl_typed_cell_report(
            index,
            input,
            options,
            &ReplCommandResult::error(
                agent_repl_command_id(index),
                ReplCommandEvidence::Empty,
                error.into_diagnostic(),
            ),
        ),
    }
}

fn agent_repl_eval_typed_cell(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
    cell: &ReplCellInput,
) -> AgentReplCellReport {
    let trace_policy = agent_repl_trace_policy(state);
    let Some(command_session) = state.command_session.as_mut() else {
        return agent_repl_command_surface_unavailable(index, input, options);
    };
    let mut context = ReplCommandContext::new(command_session)
        .with_next_command_id(agent_repl_command_id(index))
        .with_trace_policy(trace_policy);
    if let Some(result) = context.reject_cell_submission_if_read_only(cell) {
        let mut report = agent_repl_typed_cell_report(index, input, options, &result);
        "cell".clone_into(&mut report.kind);
        return report;
    }
    if let Err(error) = agent_repl_prepare_local_session(options, state, adapter_registrars) {
        return agent_repl_error(index, input, "cell", error);
    }
    let command_session = state
        .command_session
        .as_mut()
        .expect("validated REPL session");
    let mut rag = ReplRagService {
        report: state.report.as_ref(),
        trace_resources: &state.trace_resources,
    };
    let evaluation = if let Some(session) = state.native_session.as_mut() {
        agent_repl_evaluate_cell(command_session, session, cell, &mut rag)
    } else if let Some(session) = state.remote_session.as_mut() {
        agent_repl_evaluate_cell(command_session, session, cell, &mut rag)
    } else if let Some(session) = state.command_agent_session.as_mut() {
        agent_repl_evaluate_cell(command_session, session, cell, &mut rag)
    } else {
        return agent_repl_command_surface_unavailable(index, input, options);
    };
    if let Some(session) = &state.native_session {
        state.report = session.observed.as_ref().map(|frame| frame.report.clone());
    }
    let (mut report, source_hash, partially_effectful) = match evaluation {
        Ok(outcome) => {
            let hash = StableHash::new(outcome.record.source_hash.clone())
                .expect("committed REPL cell has a stable source hash");
            let partially_effectful = outcome.record.execution.host_effects.partially_effectful;
            (
                agent_repl_typed_cell_outcome(index, input, state, outcome),
                hash,
                partially_effectful,
            )
        }
        Err(error) => (
            agent_repl_transaction_error_report(index, input, &error),
            StableHash::from_blake3_bytes(blake3::hash(input.as_bytes()).into()),
            false,
        ),
    };
    agent_repl_persist_cell(state, &mut report, source_hash, partially_effectful);
    report
}

fn agent_repl_persist_cell(
    state: &mut AgentReplState,
    report: &mut AgentReplCellReport,
    source_hash: StableHash,
    partially_effectful: bool,
) {
    let Some(store) = &state.debug_store else {
        return;
    };
    let session_id = agent_cli_session_id();
    let cell = DebugReplCell {
        cell_id: format!("repl:{}:{}", session_id.as_str(), report.index),
        session_id,
        run_id: None,
        ordinal: i64::try_from(report.index).expect("REPL input ordinal fits SQLite"),
        source: report.input.clone(),
        source_hash,
        status: report.status.clone(),
        inferred_type: None,
        display: report.value.clone(),
        partially_effectful,
        diagnostic_ids: Vec::new(),
        created_unix_ms: 0,
    };
    match store.upsert_repl_cell(&cell) {
        Ok(()) => {
            state.persisted_cells = state.persisted_cells.saturating_add(1);
            if let Some(serde_json::Value::Object(value)) = &mut report.value {
                value.insert("persisted".to_owned(), true.into());
            }
        }
        Err(error) => {
            report.status = "error".to_owned();
            report.message = Some(format!("failed to persist REPL cell: {error}"));
        }
    }
}

struct ReplRagService<'a> {
    report: Option<&'a arcweft_agent_protocol::observation::AgentObservationReport>,
    trace_resources: &'a [arcweft_agent_protocol::resource::AgentResource],
}

impl RagService for ReplRagService<'_> {
    type Error = std::io::Error;

    fn query(
        &mut self,
        request: arcweft_agent_protocol::protocol::RagRequest,
    ) -> Result<arcweft_debug_model::rag::RagContextPack, Self::Error> {
        agent_repl_rag_context(self.report, self.trace_resources, request)
            .map_err(std::io::Error::other)
    }
}

fn agent_repl_evaluate_cell<S: AgentSession>(
    command_session: &mut ReplSession,
    session: &mut S,
    cell: &ReplCellInput,
    rag: &mut ReplRagService<'_>,
) -> Result<ReplEvaluateOutcome, arcweft_agent_repl::ReplTransactionError> {
    let mut debug = CollectingDebugSink::default();
    let runtime = ReplEvaluationRuntime::new(
        session,
        &mut debug,
        rag,
        AgentRunnerConfig::new(agent_cli_session_id()),
    )
    .with_run_config(AgentControllerRunConfig {
        max_steps: 16,
        max_ops_per_step: 128,
    });

    command_session.evaluate_cell(cell, runtime)
}

fn agent_repl_transaction_error_report(
    index: usize,
    input: &str,
    error: &arcweft_agent_repl::ReplTransactionError,
) -> AgentReplCellReport {
    let message = error
        .attached_parse_diagnostics()
        .zip(error.parse_coordinate_space())
        .map_or_else(
            || error.to_string(),
            |(diagnostics, coordinate_space)| {
                diagnostics
                    .iter()
                    .map(|diagnostic| {
                        let mut lines = vec![format!(
                            "error[{}] {} {}..{}: {}",
                            diagnostic.code(),
                            coordinate_space.as_str(),
                            diagnostic.primary().range().start(),
                            diagnostic.primary().range().end(),
                            diagnostic.message(),
                        )];
                        lines.extend(diagnostic.related().into_iter().map(|related| {
                            let start = related.range().start();
                            let end = related.range().end();
                            format!(
                                "related {} {start}..{end}: related syntax recovery",
                                coordinate_space.as_str()
                            )
                        }));
                        lines.join("\n")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            },
        );
    let value = serde_json::json!({
        "transaction_error": repl_transaction_error_json(error),
    });
    AgentReplCellReport {
        index,
        input: input.to_owned(),
        kind: "cell".to_owned(),
        status: "error".to_owned(),
        message: Some(message),
        value: Some(value),
        quit: false,
    }
}

fn agent_repl_eval_typed_meta(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
    command: ReplCommand,
) -> AgentReplCellReport {
    let trace_policy = agent_repl_trace_policy(state);
    if trace_policy.permits_command(command.effect())
        && matches!(
            command,
            ReplCommand::Observe(_)
                | ReplCommand::Step(_)
                | ReplCommand::Tasks(_)
                | ReplCommand::Cancel(_)
        )
        && let Err(error) = agent_repl_prepare_local_session(options, state, adapter_registrars)
    {
        return agent_repl_error(index, input, "meta", error);
    }
    let mut loader = CliReplProjectLoader {
        project_path: &mut state.command_project_path,
        profile: &options.profile,
    };

    let result = if let Some(native_session) = state.native_session.as_mut() {
        let mut host =
            AgentSessionReplCommandHost::with_runtime_task_owner(native_session, |native| {
                &mut native.runtime.session
            });
        let result = agent_repl_handle_typed_command(
            ReplCommandDispatch {
                index,
                command_session: &mut state.command_session,
                tier_handler: &mut state.command_tier_handler,
                loader: &mut loader,
                trace_policy,
                command,
            },
            Some(&mut host),
        );
        state.report = native_session
            .observed
            .as_ref()
            .map(|frame| frame.report.clone());
        result
    } else if let Some(remote_session) = state.remote_session.as_mut() {
        let mut host = AgentSessionReplCommandHost::new(remote_session);
        agent_repl_handle_typed_command(
            ReplCommandDispatch {
                index,
                command_session: &mut state.command_session,
                tier_handler: &mut state.command_tier_handler,
                loader: &mut loader,
                trace_policy,
                command,
            },
            Some(&mut host),
        )
    } else {
        let Some(command_agent_session) = state.command_agent_session.as_mut() else {
            return agent_repl_command_surface_unavailable(index, input, options);
        };
        let mut host = AgentSessionReplCommandHost::new(command_agent_session);
        agent_repl_handle_typed_command(
            ReplCommandDispatch {
                index,
                command_session: &mut state.command_session,
                tier_handler: &mut state.command_tier_handler,
                loader: &mut loader,
                trace_policy,
                command,
            },
            Some(&mut host),
        )
    };

    if let ReplCommandEvidence::Load(_) | ReplCommandEvidence::Reload(_) = result.evidence {
        state.connection = state
            .command_project_path
            .clone()
            .map(|path| AgentReplConnection::Source { path });
        state.native_session = None;
        state.remote_session = None;
        state.remote_program_hash = None;
        state.report = None;
    }
    agent_repl_typed_cell_report(index, input, options, &result)
}

fn agent_repl_eval_cli_meta(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
    state: &mut AgentReplState,
    adapter_registrars: &[NativeAdapterRegistrar],
    command: CliReplCommand,
) -> AgentReplCellReport {
    let trace_policy = agent_repl_trace_policy(state);
    let result = dispatch_cli_repl_command(
        CliReplCommandContext {
            command_id: agent_repl_command_id(index),
            index,
            input,
            options,
            state,
            adapter_registrars,
            trace_policy,
        },
        command,
    );
    agent_repl_cli_typed_cell_report(index, input, options, &result)
}

fn agent_repl_cli_typed_cell_report(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
    result: &CliReplCommandResult,
) -> AgentReplCellReport {
    let output = CliReplLocalCommandFormatter::format_result(result);
    let status = match result.status {
        ReplCommandStatus::Ok | ReplCommandStatus::ExitRequested => "ok",
        ReplCommandStatus::Queued => "queued",
        ReplCommandStatus::Rejected | ReplCommandStatus::Error => "error",
    };
    let text = output.text.clone();
    AgentReplCellReport {
        index,
        input: input.to_owned(),
        kind: "meta".to_owned(),
        status: status.to_owned(),
        message: matches!(
            result.status,
            ReplCommandStatus::Rejected | ReplCommandStatus::Error
        )
        .then_some(text.clone()),
        value: Some(if options.json {
            output.json
        } else {
            agent_repl_cli_formatted_output_value(output)
        }),
        quit: false,
    }
}

fn agent_repl_cli_formatted_output_value(
    output: CliReplCommandFormattedOutput,
) -> serde_json::Value {
    match output.json {
        serde_json::Value::Object(mut value) => {
            value.insert(
                "formatted_text".to_owned(),
                serde_json::Value::String(output.text),
            );
            serde_json::Value::Object(value)
        }
        other => serde_json::json!({ "formatted_text": output.text, "value": other }),
    }
}

struct ReplCommandDispatch<'a> {
    index: usize,
    command_session: &'a mut Option<ReplSession>,
    tier_handler: &'a mut arcweft_agent_repl::ReplTierCommandHandler,
    loader: &'a mut dyn ReplProjectLoader,
    trace_policy: ReplTracePolicy,
    command: ReplCommand,
}

fn agent_repl_handle_typed_command(
    dispatch: ReplCommandDispatch<'_>,
    host: Option<&mut dyn ReplCommandHost>,
) -> ReplCommandResult {
    let Some(command_session) = dispatch.command_session.as_mut() else {
        return ReplCommandResult::error(
            agent_repl_command_id(dispatch.index),
            ReplCommandEvidence::Empty,
            ReplCommandDiagnostic::error(
                ReplCommandDiagnosticCode::HostUnavailable,
                "typed Agent REPL command session is not initialized",
            ),
        );
    };
    let mut context = ReplCommandContext::new(command_session)
        .with_next_command_id(agent_repl_command_id(dispatch.index))
        .with_loader(dispatch.loader)
        .with_trace_policy(dispatch.trace_policy);
    if let Some(host) = host {
        context = context.with_host(host);
    }
    arcweft_agent_repl::command::ReplCommandHandler::handle(
        dispatch.tier_handler,
        &mut context,
        dispatch.command,
    )
}

fn agent_repl_typed_cell_report(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
    result: &ReplCommandResult,
) -> AgentReplCellReport {
    let format_options = ReplCommandFormatOptions {
        mode: if options.json {
            ReplCommandFormatMode::Json
        } else {
            ReplCommandFormatMode::Human
        },
        ..ReplCommandFormatOptions::default()
    };
    let output = CliReplCommandFormatter.format_result(result, &format_options);
    let status = match result.status {
        ReplCommandStatus::Ok | ReplCommandStatus::ExitRequested => "ok",
        ReplCommandStatus::Queued => "queued",
        ReplCommandStatus::Rejected | ReplCommandStatus::Error => "error",
    };
    let text = output.text.clone();
    AgentReplCellReport {
        index,
        input: input.to_owned(),
        kind: "meta".to_owned(),
        status: status.to_owned(),
        message: matches!(
            result.status,
            ReplCommandStatus::Rejected | ReplCommandStatus::Error
        )
        .then_some(text.clone()),
        value: Some(if options.json {
            output.json
        } else {
            agent_repl_formatted_output_value(output)
        }),
        quit: matches!(result.status, ReplCommandStatus::ExitRequested),
    }
}

fn agent_repl_typed_cell_outcome(
    index: usize,
    input: &str,
    state: &mut AgentReplState,
    outcome: ReplEvaluateOutcome,
) -> AgentReplCellReport {
    let record = outcome.record;
    let execution = &record.execution;
    let binding_name = record.id.label();
    let status = if execution.status == ReplCellExecutionStatus::Executed {
        "ok"
    } else {
        "error"
    };
    state.bindings.insert(
        binding_name.clone(),
        AgentReplBinding {
            name: binding_name.clone(),
            binding_kind: "cell".to_owned(),
            source: record.source.clone(),
            status: status.to_owned(),
            final_status: execution.final_status.clone(),
            host_calls: execution.host_calls,
            responses: execution.responses.len(),
            serializable: false,
            serialized_source: None,
            snapshot_kind: None,
            non_serializable_reason: Some(
                "cell artifact is represented by typed REPL evidence".to_owned(),
            ),
        },
    );
    for binding in &record.bindings {
        state.bindings.insert(
            binding.name.clone(),
            AgentReplBinding {
                name: binding.name.clone(),
                binding_kind: "local".to_owned(),
                source: binding.source.clone(),
                status: status.to_owned(),
                final_status: execution.final_status.clone(),
                host_calls: execution.host_calls,
                responses: execution.responses.len(),
                serializable: true,
                serialized_source: Some(binding.source.clone()),
                snapshot_kind: Some(binding.snapshot_kind.as_str().to_owned()),
                non_serializable_reason: None,
            },
        );
    }

    AgentReplCellReport {
        index,
        input: input.to_owned(),
        kind: "cell".to_owned(),
        status: status.to_owned(),
        message: execution.error.clone(),
        value: Some(serde_json::json!({
            "binding": binding_name,
            "compiled": true,
            "committed": outcome.committed,
            "cell": {
                "id": record.id.as_u64(),
                "kind": record.kind.as_str(),
                "generation": record.generation.as_u64(),
                "overlay_hash": record.overlay_hash,
                "commit_hash": record.commit_hash,
                "entry": record.entry,
                "program_stats": {
                    "flows": record.program_stats.flows,
                    "instructions": record.program_stats.instructions,
                    "line_task_groups": record.program_stats.line_task_groups,
                    "stream_plans": record.program_stats.stream_plans,
                },
                "verified_effects": record.verified_effects,
                "bindings": record.bindings.iter().map(|binding| serde_json::json!({
                    "name": binding.name,
                    "snapshot_kind": binding.snapshot_kind.as_str(),
                    "project_bound": binding.project_bound,
                })).collect::<Vec<_>>(),
            },
            "execution": {
                "status": format!("{:?}", execution.status),
                "steps": execution.steps,
                "host_calls": execution.host_calls,
                "responses": execution.responses,
                "events_emitted": execution.events_emitted,
                "final_status": execution.final_status,
                "error": execution.error,
                "partially_effectful": execution.host_effects.partially_effectful,
            }
        })),
        quit: false,
    }
}

fn agent_repl_formatted_output_value(output: ReplCommandFormattedOutput) -> serde_json::Value {
    match output.json {
        serde_json::Value::Object(mut value) => {
            value.insert(
                "formatted_text".to_owned(),
                serde_json::Value::String(output.text),
            );
            serde_json::Value::Object(value)
        }
        other => serde_json::json!({ "formatted_text": output.text, "value": other }),
    }
}

fn agent_repl_command_surface_unavailable(
    index: usize,
    input: &str,
    options: &AgentReplOptions,
) -> AgentReplCellReport {
    agent_repl_typed_cell_report(
        index,
        input,
        options,
        &ReplCommandResult::error(
            agent_repl_command_id(index),
            ReplCommandEvidence::Empty,
            ReplCommandDiagnostic::error(
                ReplCommandDiagnosticCode::HostUnavailable,
                "typed Agent REPL command surface is not initialized",
            ),
        ),
    )
}

fn agent_repl_trace_policy(state: &AgentReplState) -> ReplTracePolicy {
    if state.read_only {
        ReplTracePolicy::ReadOnlyTrace
    } else {
        ReplTracePolicy::ReadWrite
    }
}

fn agent_repl_command_id(index: usize) -> ReplCommandId {
    ReplCommandId::new(u64::try_from(index).unwrap_or(u64::MAX).saturating_add(1))
}

struct CliReplProjectLoader<'a> {
    project_path: &'a mut Option<String>,
    profile: &'a super::ProfileOptions,
}

impl ReplProjectLoader for CliReplProjectLoader<'_> {
    fn load(&mut self, command: &LoadCommand) -> Result<ReplBaseSnapshot, ReplCommandHostError> {
        let snapshot = cli_repl_base_snapshot(Some(command.path.as_str()), self.profile)?;
        *self.project_path = Some(command.path.clone());
        Ok(snapshot)
    }

    fn reload(
        &mut self,
        command: &ReloadCommand,
    ) -> Result<ReplBaseSnapshot, ReplCommandHostError> {
        let selected = command.path.as_deref().or(self.project_path.as_deref());
        let snapshot = cli_repl_base_snapshot(selected, self.profile)?;
        if let Some(path) = &command.path {
            *self.project_path = Some(path.clone());
        }
        Ok(snapshot)
    }
}

fn cli_repl_base_snapshot(
    path: Option<&str>,
    profile: &super::ProfileOptions,
) -> Result<ReplBaseSnapshot, ReplCommandHostError> {
    use crate::app::project::{
        ProjectDiagnosticOutput, load_and_check_selection, resolve_source_selection,
    };
    let path = path.map(PathBuf::from);
    let mut profile = profile.clone();
    if path.is_some() {
        profile.profile = None;
    }
    let loader_error = |status| {
        ReplCommandHostError::new(
            ReplCommandDiagnosticCode::ProjectLoaderError,
            format!("failed to load checked REPL project: {status:?}"),
        )
    };
    let selection = resolve_source_selection(path.as_ref(), &profile).map_err(loader_error)?;
    let source = load_and_check_selection(&selection, None, ProjectDiagnosticOutput::Human)
        .map_err(loader_error)?;
    let lease = source.compiled.analysis_lease();
    let index = lease.semantic_index();
    Ok(ReplBaseSnapshot::new(
        selection.path().display().to_string(),
        index.program_hash(),
        std::sync::Arc::new(arcweft_lang_sema::env::TypeCheckEnv::standard()),
        index.entities().values().cloned(),
    ))
}

#[cfg(test)]
mod parse_diagnostic_tests {
    use arcweft_agent_repl::{ReplParseCoordinateSpace, ReplTransactionError};
    use arcweft_lang_syntax::{
        incremental::{ParsedSource, SyntaxDatabase},
        parser::ParseOptions,
    };
    use arcweft_source::{
        SourceDocument, SourceDocumentId, SourceName, identity::SourceSnapshotId,
    };
    use std::sync::Arc;

    use super::agent_repl_transaction_error_report;

    fn attached(source: &str, name: &str) -> ParsedSource {
        let document = Arc::new(
            SourceDocument::try_new(
                SourceDocumentId::try_new(format!("arcweft-test://cli/agent-repl/{name}"))
                    .expect("fixture document ID"),
                SourceName::path(format!("{name}.arcw")),
                source,
            )
            .expect("fixture source document"),
        );
        let mut syntax = SyntaxDatabase::try_new().expect("fixture syntax database");
        syntax
            .parse_initial(
                SourceSnapshotId::initial(document.display_name().clone()),
                document,
                ParseOptions::default(),
            )
            .expect("fixture source attaches")
    }

    #[test]
    fn agent_repl_parse_failure_json_preserves_typed_diagnostics() {
        let parsed = attached(
            "pub view Card() {\n    export part タイトル heading\n    Panel()\n}\n",
            "parse-failure-json",
        );
        let source_diagnostic = parsed
            .diagnostics()
            .iter()
            .find(|diagnostic| {
                diagnostic.message() == "View part export needs `as` before its public name"
            })
            .expect("missing-as attached diagnostic")
            .clone();
        let range = source_diagnostic.primary().range();
        let code = source_diagnostic.code();
        let error = ReplTransactionError::AttachedParse {
            diagnostics: vec![source_diagnostic],
            coordinate_space: ReplParseCoordinateSpace::SyntheticSourceUtf8Bytes,
        };

        let report = agent_repl_transaction_error_report(3, "invalid cell", &error);
        let message = report.message.as_deref().expect("human parse diagnostics");
        assert!(message.contains(&format!(
            "error[{code}] synthetic_source {}..{}: View part export needs `as` before its public name",
            range.start(),
            range.end()
        )));
        let value = report.value.expect("typed parse error JSON");
        let diagnostic = &value["transaction_error"]["diagnostics"][0];
        assert_eq!(diagnostic["code"], code);
        assert_eq!(diagnostic["kind"], "attached_source");
        assert_eq!(diagnostic["range"]["coordinate_space"], "synthetic_source");
        assert_eq!(diagnostic["range"]["start"], range.start());
        assert_eq!(diagnostic["range"]["end"], range.end());
        assert_eq!(diagnostic["expected"], serde_json::json!([]));
        assert_eq!(diagnostic["found"], serde_json::Value::Null);
        assert_eq!(
            diagnostic["message"],
            "View part export needs `as` before its public name"
        );
        assert_eq!(diagnostic["recovery"], serde_json::json!([]));
    }
}

#[cfg(all(test, feature = "native-capture"))]
mod tests {
    use super::super::{
        AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT, AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH,
        CliRuntimeExecutorTier, CliRuntimeStepMode, ProfileOptions,
    };
    use super::{AgentReplOptions, agent_repl_eval_line};
    use crate::app::agent::native::repl::AgentReplState;

    fn test_options() -> AgentReplOptions {
        AgentReplOptions {
            path: None,
            profile: ProfileOptions::default(),
            entry: None,
            executor: CliRuntimeExecutorTier::BytecodeVm,
            pure_backend: None,
            pure_workers: None,
            pure_batch_min_len: None,
            pure_object_artifacts: false,
            math_backend: None,
            math_wgpu_min_elements: None,
            steps: 1,
            capture_step: None,
            mode: CliRuntimeStepMode::Drain,
            max_ops: 64,
            view_values: Vec::new(),
            viewport_width: AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH,
            viewport_height: AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT,
            capture_time_seconds: None,
            debug_db: None,
            trace: None,
            read_only: false,
            connect: None,
            input: None,
            json: true,
        }
    }

    #[test]
    fn repl_command_bridge_routes_cli_command_to_typed_json() {
        let options = test_options();
        let mut state = AgentReplState::default();
        let report = agent_repl_eval_line(0, ":trace", &options, &mut state, &[]);

        assert_eq!(report.status, "ok");
        let value = report.value.expect("typed CLI result JSON");
        assert_eq!(value["command"], ":trace");
        assert_eq!(value["evidence"]["kind"], "trace");
        assert!(value.get("formatted_text").is_none());
    }

    #[test]
    fn repl_command_bridge_reports_two_stage_unknown_command() {
        let options = test_options();
        let mut state = AgentReplState::default();
        let report =
            agent_repl_eval_line(0, ":definitely-not-a-command", &options, &mut state, &[]);

        assert_eq!(report.status, "error");
        let value = report.value.expect("typed parse error JSON");
        assert_eq!(value["diagnostics"][0]["code"], "unknown_command");
        assert!(
            value["diagnostics"][0]["message"]
                .as_str()
                .is_some_and(|message| message.contains("shared REPL and CLI inspection/debug"))
        );
    }
}
