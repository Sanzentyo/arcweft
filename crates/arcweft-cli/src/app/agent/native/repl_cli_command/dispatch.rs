use std::path::Path;

use arcweft_agent_repl::command::{
    ReplCommandDiagnostic, ReplCommandDiagnosticCode, ReplCommandId, ReplTracePolicy,
};
use serde_json::{Value, json};

use super::super::repl::{AgentReplCellReport, AgentReplConnection, AgentReplState};
use super::super::{AgentReplOptions, NativeAdapterRegistrar};
use super::parse::CliConnectError;
use super::types::{
    CliCaptureCommand, CliCompleteCommand, CliConnectCommand, CliConnectTarget, CliDropCommand,
    CliHighlightCommand, CliParseCommand, CliQueryCommand, CliReplCommand, CliReplCommandEvidence,
    CliReplCommandKind, CliReplCommandResult, CliSaveCommand,
};

pub(in crate::app::agent::native) struct CliReplCommandContext<'a> {
    pub(in crate::app::agent::native) command_id: ReplCommandId,
    pub(in crate::app::agent::native) index: usize,
    pub(in crate::app::agent::native) input: &'a str,
    pub(in crate::app::agent::native) options: &'a AgentReplOptions,
    pub(in crate::app::agent::native) state: &'a mut AgentReplState,
    pub(in crate::app::agent::native) adapter_registrars: &'a [NativeAdapterRegistrar],
    pub(in crate::app::agent::native) trace_policy: ReplTracePolicy,
}

pub(in crate::app::agent::native) fn dispatch_cli_repl_command(
    context: CliReplCommandContext<'_>,
    command: CliReplCommand,
) -> CliReplCommandResult {
    if let Some(rejected) = command.trace_rejection(context.command_id, context.trace_policy) {
        return rejected;
    }
    let command_name = command.name();
    let mut context = context;
    match command.kind {
        CliReplCommandKind::Trace => dispatch_trace(&mut context, command_name),
        CliReplCommandKind::Actions => dispatch_actions(&mut context, command_name),
        CliReplCommandKind::Inspection(command) => {
            command.inspect(context.command_id, context.state.command_session.as_ref())
        }
        CliReplCommandKind::Capture(command) => {
            dispatch_capture(&mut context, command_name, command)
        }
        CliReplCommandKind::Query(command) => dispatch_query(&mut context, command_name, command),
        CliReplCommandKind::Drop(command) => dispatch_drop(&mut context, command_name, command),
        CliReplCommandKind::Save(command) => dispatch_save(&mut context, command_name, command),
        CliReplCommandKind::Connect(command) => {
            dispatch_connect(&mut context, command_name, command)
        }
        CliReplCommandKind::Parse(command) => dispatch_parse(&mut context, command_name, command),
        CliReplCommandKind::Complete(command) => {
            dispatch_complete(&mut context, command_name, command)
        }
        CliReplCommandKind::Highlight(command) => {
            dispatch_highlight(&mut context, command_name, command)
        }
        CliReplCommandKind::History => dispatch_history(&mut context, command_name),
        CliReplCommandKind::Bindings => dispatch_bindings(&mut context, command_name),
    }
}

fn dispatch_trace(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
) -> CliReplCommandResult {
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Trace { value },
        super::super::repl::agent_repl_trace(context.index, context.input, context.state),
    )
}

fn dispatch_actions(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
) -> CliReplCommandResult {
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Actions { value },
        super::super::repl::agent_repl_actions(context.index, context.input, context.state),
    )
}

fn dispatch_capture(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliCaptureCommand,
) -> CliReplCommandResult {
    let report = super::super::repl::agent_repl_capture(
        context.index,
        context.input,
        &command.target,
        context.options,
        context.state,
        context.adapter_registrars,
    );
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Capture {
            target: command.target,
            value,
        },
        report,
    )
}

fn dispatch_query(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliQueryCommand,
) -> CliReplCommandResult {
    let report = super::super::repl::agent_repl_query(
        context.index,
        context.input,
        &command.text,
        context.state,
    );
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Query {
            text: command.text,
            value,
        },
        report,
    )
}

fn dispatch_drop(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliDropCommand,
) -> CliReplCommandResult {
    let report = super::super::repl::agent_repl_drop(
        context.index,
        context.input,
        &command.name,
        context.state,
    );
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Drop {
            name: command.name,
            value,
        },
        report,
    )
}

fn dispatch_save(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliSaveCommand,
) -> CliReplCommandResult {
    let report = super::super::repl::agent_repl_save(
        context.index,
        context.input,
        &command.path,
        context.state,
    );
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Save {
            path: command.path,
            value,
        },
        report,
    )
}

fn dispatch_connect(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliConnectCommand,
) -> CliReplCommandResult {
    let connection = match command
        .target
        .clone()
        .into_agent_repl_connection(context.options)
    {
        Ok(connection) => connection,
        Err(error) => {
            return CliReplCommandResult::error(
                context.command_id,
                command_name,
                CliReplCommandEvidence::Empty,
                ReplCommandDiagnostic::error(error.code(), error.to_string())
                    .with_field(command_name),
            );
        }
    };
    let report = super::super::repl::agent_repl_apply_connection(
        context.index,
        context.input,
        connection,
        context.state,
    );
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Connect {
            target: command.target,
            value,
        },
        report,
    )
}

fn dispatch_parse(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliParseCommand,
) -> CliReplCommandResult {
    let value =
        super::inspection::classify(&command.source, context.state.command_session.as_ref());
    CliReplCommandResult::ok(
        context.command_id,
        command_name,
        CliReplCommandEvidence::Parse {
            kind: command.kind,
            source: command.source,
            value,
        },
    )
}

fn dispatch_complete(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliCompleteCommand,
) -> CliReplCommandResult {
    let report = super::super::repl::agent_repl_complete(
        context.index,
        context.input,
        &command.source_before_cursor,
        context.state,
    );
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Complete {
            source_before_cursor: command.source_before_cursor,
            value,
        },
        report,
    )
}

fn dispatch_highlight(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
    command: CliHighlightCommand,
) -> CliReplCommandResult {
    let report =
        super::super::repl::agent_repl_highlight(context.index, context.input, &command.source);
    result_from_report(
        context.command_id,
        command_name,
        |value| CliReplCommandEvidence::Highlight {
            source: command.source,
            value,
        },
        report,
    )
}

fn dispatch_history(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
) -> CliReplCommandResult {
    let value = json!({ "cells": &context.state.history });
    CliReplCommandResult::ok(
        context.command_id,
        command_name,
        CliReplCommandEvidence::History { value },
    )
}

fn dispatch_bindings(
    context: &mut CliReplCommandContext<'_>,
    command_name: &'static str,
) -> CliReplCommandResult {
    let value = json!({
        "bindings": context.state.bindings.values().collect::<Vec<_>>(),
    });
    CliReplCommandResult::ok(
        context.command_id,
        command_name,
        CliReplCommandEvidence::Bindings { value },
    )
}

fn result_from_report(
    command_id: ReplCommandId,
    command_name: &'static str,
    evidence: impl FnOnce(Value) -> CliReplCommandEvidence,
    report: AgentReplCellReport,
) -> CliReplCommandResult {
    match report.status.as_str() {
        "ok" | "parsed" => match report.value {
            Some(value) => CliReplCommandResult::ok(command_id, command_name, evidence(value)),
            None => CliReplCommandResult::error(
                command_id,
                command_name,
                CliReplCommandEvidence::Empty,
                ReplCommandDiagnostic::error(
                    ReplCommandDiagnosticCode::MissingEvidence,
                    format!(
                        "CLI command `{command_name}` reported success without result evidence"
                    ),
                )
                .with_field(command_name),
            ),
        },
        _ => CliReplCommandResult::error(
            command_id,
            command_name,
            CliReplCommandEvidence::Empty,
            ReplCommandDiagnostic::error(
                ReplCommandDiagnosticCode::HostError,
                report
                    .message
                    .unwrap_or_else(|| format!("CLI command `{command_name}` failed")),
            )
            .with_field(command_name),
        ),
    }
}

impl CliConnectTarget {
    pub(super) fn into_agent_repl_connection(
        self,
        options: &AgentReplOptions,
    ) -> Result<Option<AgentReplConnection>, CliConnectError> {
        match self {
            Self::Current => {
                if options.path.is_none() && options.profile.profile.is_none() {
                    return Err(CliConnectError::NoCurrentSource);
                }
                Ok(None)
            }
            Self::Source { path } => Ok(Some(AgentReplConnection::Source { path })),
            Self::Profile { id, manifest } => Ok(Some(AgentReplConnection::Profile {
                id,
                manifest: manifest
                    .unwrap_or_else(|| options.profile.manifest.display().to_string()),
            })),
            Self::StdioMcp { program, args } => {
                Ok(Some(AgentReplConnection::StdioMcp { program, args }))
            }
            Self::Inferred { target } => {
                if Path::new(&target)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("arcw"))
                {
                    Ok(Some(AgentReplConnection::Source { path: target }))
                } else {
                    Ok(Some(AgentReplConnection::Profile {
                        id: target,
                        manifest: options.profile.manifest.display().to_string(),
                    }))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use arcweft_agent_repl::command::{
        ReplCommandDiagnosticCode, ReplCommandEffect, ReplCommandId, ReplCommandStatus,
        ReplTracePolicy,
    };

    use super::super::parse::parse_cli_repl_input;
    use super::{AgentReplCellReport, CliReplCommandEvidence, result_from_report};

    #[test]
    fn repl_cli_inspection_read_only_trace_rejects_mutating_cli_commands() {
        for source in [
            ":capture",
            ":connect current",
            ":drop cell.1",
            ":save out.awfagent",
        ] {
            let command = parse_cli_repl_input(source).expect("CLI command parses");
            assert!(
                !ReplTracePolicy::ReadOnlyTrace.permits_command(command.effect()),
                "{source}"
            );
        }
    }

    #[test]
    fn repl_cli_inspection_read_only_trace_permits_inspection_cli_commands() {
        for source in [
            ":trace",
            ":actions",
            ":type 1",
            ":parse return 1",
            ":highlight agent",
        ] {
            let command = parse_cli_repl_input(source).expect("CLI command parses");
            assert_eq!(command.effect(), ReplCommandEffect::ReadOnly);
            assert!(
                ReplTracePolicy::ReadOnlyTrace.permits_command(command.effect()),
                "{source}"
            );
        }
    }

    #[test]
    fn successful_cli_report_without_result_evidence_is_a_typed_error() {
        let result = result_from_report(
            ReplCommandId::default(),
            "trace",
            |value| CliReplCommandEvidence::Trace { value },
            AgentReplCellReport {
                index: 0,
                input: ":trace".to_owned(),
                kind: "trace".to_owned(),
                status: "ok".to_owned(),
                message: None,
                value: None,
                quit: false,
            },
        );

        assert_eq!(result.status, ReplCommandStatus::Error);
        assert_eq!(result.evidence, CliReplCommandEvidence::Empty);
        let [diagnostic] = result.diagnostics.as_slice() else {
            panic!("one missing result must produce one diagnostic")
        };
        assert_eq!(diagnostic.code, ReplCommandDiagnosticCode::MissingEvidence);
        assert_eq!(diagnostic.field.as_deref(), Some("trace"));
    }
}
