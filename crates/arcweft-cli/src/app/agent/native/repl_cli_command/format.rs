use serde_json::Value;

use super::super::repl_command_format::human_diagnostic;
use super::types::{CliReplCommandEvidence, CliReplCommandResult};

pub(in crate::app::agent::native) fn human_cli_command(result: &CliReplCommandResult) -> String {
    let mut lines = vec![human_evidence(
        result.status.as_str(),
        result.command_name,
        &result.evidence,
    )];
    lines.extend(result.diagnostics.iter().map(human_diagnostic));
    lines.join("\n")
}

fn human_evidence(
    status: &'static str,
    command_name: &'static str,
    evidence: &CliReplCommandEvidence,
) -> String {
    match evidence {
        CliReplCommandEvidence::Empty => format!("{status}: {command_name} no evidence"),
        CliReplCommandEvidence::Trace { value } => format!(
            "{status}: {command_name} loaded={} path={} records={} resources={} read_only={}",
            json_bool(value, "loaded"),
            json_string(value, "path").unwrap_or("<none>"),
            json_usize(value, "record_count"),
            json_usize(value, "resource_count"),
            json_bool(value, "read_only"),
        ),
        CliReplCommandEvidence::Actions { value } => format!(
            "{status}: {command_name} tick={} actions={}",
            json_usize(value, "tick"),
            value
                .get("actions")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        ),
        CliReplCommandEvidence::Inspection { kind, source, .. } => {
            format!("{status}: {} source_bytes={}", kind.name(), source.len())
        }
        CliReplCommandEvidence::Capture { target, value } => format!(
            "{status}: {command_name} target={target} frame={} images={}",
            json_string(value, "frame_id").unwrap_or("<none>"),
            value
                .get("images")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        ),
        CliReplCommandEvidence::Query { text, .. } => {
            format!("{status}: {command_name} query_bytes={}", text.len())
        }
        CliReplCommandEvidence::Drop { name, value } => format!(
            "{status}: {command_name} name={} kind={}",
            name,
            json_string(value, "binding_kind").unwrap_or("<unknown>"),
        ),
        CliReplCommandEvidence::Save { path, value } => format!(
            "{status}: {command_name} path={} bytes={}",
            path,
            json_usize(value, "bytes"),
        ),
        CliReplCommandEvidence::Connect { target, value } => format!(
            "{status}: {command_name} target={} program_hash={}",
            target.label(),
            json_string(value, "program_hash").unwrap_or("<none>"),
        ),
        CliReplCommandEvidence::Parse { kind, source, .. } => {
            format!("{status}: {} source_bytes={}", kind.name(), source.len())
        }
        CliReplCommandEvidence::Complete {
            source_before_cursor,
            value,
        } => format!(
            "{status}: {command_name} source_bytes={} items={}",
            source_before_cursor.len(),
            value
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        ),
        CliReplCommandEvidence::Highlight { source, value } => format!(
            "{status}: {command_name} source_bytes={} tokens={}",
            source.len(),
            value
                .get("tokens")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        ),
        CliReplCommandEvidence::History { value } => format!(
            "{status}: {command_name} cells={}",
            value
                .get("cells")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        ),
        CliReplCommandEvidence::Bindings { value } => format!(
            "{status}: {command_name} bindings={}",
            value
                .get("bindings")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        ),
    }
}

fn json_bool(value: &Value, field: &str) -> bool {
    value.get(field).and_then(Value::as_bool).unwrap_or(false)
}

fn json_usize(value: &Value, field: &str) -> usize {
    value
        .get(field)
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or_default()
}

fn json_string<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}
