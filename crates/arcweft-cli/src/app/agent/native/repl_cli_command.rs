//! CLI-owned typed Agent REPL inspection/debug command adapter.
//!
//! The shared `arcweft-agent-repl` parser remains the first parser stage for
//! session, task, and tiering commands. This module owns the second typed stage
//! for CLI process-facing inspection/debug commands that need compiler tooling,
//! trace resources, capture, filesystem, or MCP transport access.

mod dispatch;
mod format;
mod inspection;
mod parse;
mod protocol;
mod types;

pub(super) use self::dispatch::{CliReplCommandContext, dispatch_cli_repl_command};
pub(super) use self::format::human_cli_command;
pub(super) use self::parse::{AgentReplParsedInput, parse_agent_repl_input};
pub(super) use self::protocol::{
    cli_repl_command_result_json, cli_repl_protocol_unavailable_result,
};
pub(super) use self::types::CliReplCommand;

pub(super) use parse::CliConnectError;

pub(super) fn parse_connection(
    target: &str,
    options: &super::AgentReplOptions,
) -> Result<Option<super::repl::AgentReplConnection>, CliConnectError> {
    target
        .parse::<types::CliConnectTarget>()?
        .into_agent_repl_connection(options)
}
