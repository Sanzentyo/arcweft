use arcweft_agent_repl::command::{
    ReplCommandDiagnostic, ReplCommandDiagnosticCode, ReplCommandId, ReplCommandJsonOptions,
    ReplTracePolicy,
};
use serde_json::{Value, json};

use super::types::{CliReplCommand, CliReplCommandEvidence, CliReplCommandResult};

/// Converts one CLI-local command result into structured protocol JSON.
#[must_use]
pub(in crate::app::agent::native) fn cli_repl_command_result_json(
    result: &CliReplCommandResult,
    options: &ReplCommandJsonOptions,
) -> Value {
    let mut value = options.command(
        result.command_id,
        result.status,
        evidence_json(&result.evidence),
        &result.diagnostics,
    );
    value["command"] = Value::from(result.command_name);
    value
}

/// Builds a deterministic protocol result for CLI-local commands that cannot be
/// executed by a generic MCP/LSP REPL command endpoint.
#[must_use]
pub(in crate::app::agent::native) fn cli_repl_protocol_unavailable_result(
    command_id: ReplCommandId,
    command: &CliReplCommand,
    trace_policy: ReplTracePolicy,
) -> CliReplCommandResult {
    if let Some(rejected) = command.trace_rejection(command_id, trace_policy) {
        return rejected;
    }
    let command_name = command.name();
    CliReplCommandResult::error(
        command_id,
        command_name,
        CliReplCommandEvidence::Empty,
        ReplCommandDiagnostic::error(
            ReplCommandDiagnosticCode::UnhandledExtension,
            format!(
                "CLI-local command `{command_name}` is not executable through MCP/LSP REPL command-result adapters because it depends on CLI process state; use a dedicated protocol tool or the local CLI REPL"
            ),
        )
        .with_field(command_name),
    )
}

fn evidence_json(evidence: &CliReplCommandEvidence) -> Value {
    match evidence {
        CliReplCommandEvidence::Empty => json!({ "kind": "empty" }),
        CliReplCommandEvidence::Trace { value } => json!({
            "kind": "trace",
            "value": value,
        }),
        CliReplCommandEvidence::Actions { value } => json!({
            "kind": "actions",
            "value": value,
        }),
        CliReplCommandEvidence::Inspection {
            kind,
            source,
            value,
        } => json!({
            "kind": "inspection",
            "inspection": kind.as_str(),
            "source": source,
            "value": value,
        }),
        CliReplCommandEvidence::Capture { target, value } => json!({
            "kind": "capture",
            "target": target,
            "value": value,
        }),
        CliReplCommandEvidence::Query { text, value } => json!({
            "kind": "query",
            "text": text,
            "value": value,
        }),
        CliReplCommandEvidence::Drop { name, value } => json!({
            "kind": "drop",
            "name": name,
            "value": value,
        }),
        CliReplCommandEvidence::Save { path, value } => json!({
            "kind": "save",
            "path": path,
            "value": value,
        }),
        CliReplCommandEvidence::Connect { target, value } => json!({
            "kind": "connect",
            "target": target,
            "value": value,
        }),
        CliReplCommandEvidence::Parse {
            kind,
            source,
            value,
        } => json!({
            "kind": "parse",
            "parser": kind.as_str(),
            "source": source,
            "value": value,
        }),
        CliReplCommandEvidence::Complete {
            source_before_cursor,
            value,
        } => json!({
            "kind": "complete",
            "source_before_cursor": source_before_cursor,
            "value": value,
        }),
        CliReplCommandEvidence::Highlight { source, value } => json!({
            "kind": "highlight",
            "source": source,
            "value": value,
        }),
        CliReplCommandEvidence::History { value } => json!({
            "kind": "history",
            "value": value,
        }),
        CliReplCommandEvidence::Bindings { value } => json!({
            "kind": "bindings",
            "value": value,
        }),
    }
}
