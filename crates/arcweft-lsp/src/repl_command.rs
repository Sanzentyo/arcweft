//! LSP-facing typed Agent REPL command-result adapter.
//!
//! The stdio LSP session remains document-only. A native runtime/debug host can
//! provide an executor that borrows an existing `ReplSession`, command host, and
//! optional runtime task owner for a single `arcweft/replCommand` request.

use arcweft_agent_repl::command::{
    ReplCommandDiagnostic, ReplCommandDiagnosticCode, ReplCommandEndpoint,
    ReplCommandEndpointRequest, ReplCommandEvidence, ReplCommandJsonOptions, ReplCommandResult,
    repl_command_result_json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Stable LSP custom request method for Agent REPL meta-command execution.
pub const LSP_REPL_COMMAND_METHOD: &str = "arcweft/replCommand";

/// Response result for `arcweft/replCommand`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LspReplCommandResponse {
    /// Shared structured `ReplCommandResult` JSON projection.
    pub result: Value,
    /// Mirrors the visible command diagnostics.
    pub diagnostics: Vec<ReplCommandDiagnostic>,
    /// True when the underlying command status is rejected or error.
    pub is_error: bool,
}

/// Executor borrowed by `ArcweftLspSession` for a single REPL command request.
pub trait LspReplCommandExecutor {
    fn execute_repl_command(
        &mut self,
        request: ReplCommandEndpointRequest,
    ) -> LspReplCommandResponse;
}

/// LSP wrapper around the shared borrowed REPL command endpoint.
pub struct LspReplCommandEndpoint<'a> {
    endpoint: ReplCommandEndpoint<'a>,
}

impl LspReplCommandResponse {
    #[must_use]
    pub fn from_result(result: &ReplCommandResult, options: &ReplCommandJsonOptions) -> Self {
        Self {
            result: repl_command_result_json(result, options),
            diagnostics: options.diagnostics(&result.diagnostics).to_vec(),
            is_error: result.status.is_error(),
        }
    }

    #[must_use]
    pub fn host_unavailable(request: &ReplCommandEndpointRequest) -> Self {
        let result = ReplCommandResult::error(
            request.command_id,
            ReplCommandEvidence::Empty,
            ReplCommandDiagnostic::error(
                ReplCommandDiagnosticCode::HostUnavailable,
                "arcweft/replCommand requires a native runtime/debug host that borrows a ReplSession; the document-only stdio LSP session does not own REPL state",
            ),
        );
        Self::from_result(&result, &request.options)
    }
}

impl<'a> LspReplCommandEndpoint<'a> {
    #[must_use]
    pub fn new(endpoint: ReplCommandEndpoint<'a>) -> Self {
        Self {
            endpoint: endpoint.with_cell_execution_message(
                "LSP REPL command endpoint accepts meta-commands; cell execution requires an Agent REPL evaluation runtime",
            ),
        }
    }
}

impl LspReplCommandExecutor for LspReplCommandEndpoint<'_> {
    fn execute_repl_command(
        &mut self,
        request: ReplCommandEndpointRequest,
    ) -> LspReplCommandResponse {
        let result = self.endpoint.result(&request);
        LspReplCommandResponse::from_result(&result, &request.options)
    }
}
