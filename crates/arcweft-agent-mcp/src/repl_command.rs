//! MCP-facing typed Agent REPL command surface.
//!
//! The endpoint is Sans I/O: it borrows an existing REPL session, optional
//! command host, and optional runtime task owner supplied by the concrete MCP
//! host. It does not create task registries or parse formatted terminal text.

use arcweft_agent_repl::ReplSession;
use arcweft_agent_repl::command::{
    ReplBackgroundRequestSink, ReplCommandEndpoint, ReplCommandEndpointRequest, ReplCommandHandler,
    ReplCommandHost, ReplCommandJsonOptions, ReplCommandResult, ReplCommandStatus, ReplInput,
    ReplProjectLoader, repl_command_result_json,
};
use arcweft_runtime_driver::task::RuntimeTaskOwner;

use crate::model::{McpCallToolResult, McpContentBlock};

/// Stable MCP tool name for the typed REPL command endpoint.
pub const MCP_REPL_COMMAND_TOOL: &str = "arcweft.repl.command";

/// Borrowed execution surface used by a concrete MCP host.
pub struct McpReplCommandEndpoint<'a> {
    endpoint: ReplCommandEndpoint<'a>,
}

impl<'a> McpReplCommandEndpoint<'a> {
    #[must_use]
    pub fn new(session: &'a mut ReplSession, handler: &'a mut dyn ReplCommandHandler) -> Self {
        Self {
            endpoint: ReplCommandEndpoint::new(session, handler).with_cell_execution_message(
                "MCP REPL command endpoint accepts meta-commands; cell execution requires an Agent REPL evaluation runtime",
            ),
        }
    }

    #[must_use]
    pub fn with_host(mut self, host: &'a mut dyn ReplCommandHost) -> Self {
        self.endpoint = self.endpoint.with_host(host);
        self
    }

    #[must_use]
    pub fn with_runtime_tasks(mut self, runtime_tasks: &'a mut dyn RuntimeTaskOwner) -> Self {
        self.endpoint = self.endpoint.with_runtime_tasks(runtime_tasks);
        self
    }

    #[must_use]
    pub fn with_loader(mut self, loader: &'a mut dyn ReplProjectLoader) -> Self {
        self.endpoint = self.endpoint.with_loader(loader);
        self
    }

    #[must_use]
    pub fn with_background(mut self, background: &'a mut dyn ReplBackgroundRequestSink) -> Self {
        self.endpoint = self.endpoint.with_background(background);
        self
    }

    /// Execute an MCP request using the shared parser and result schema.
    #[must_use]
    pub fn execute(&mut self, request: &ReplCommandEndpointRequest) -> McpCallToolResult {
        let result = self.endpoint.result(request);
        McpCallToolResult::repl_command(&result, &request.options)
    }

    /// Execute an already classified shared command from a host with CLI extensions.
    #[must_use]
    pub fn dispatch(
        &mut self,
        request: &ReplCommandEndpointRequest,
        input: ReplInput,
    ) -> McpCallToolResult {
        let result = self
            .endpoint
            .dispatch(request.command_id, request.trace_policy, input);
        McpCallToolResult::repl_command(&result, &request.options)
    }
}

impl McpCallToolResult {
    /// Project a typed REPL failure or success using the requested visibility.
    #[must_use]
    pub fn repl_command(result: &ReplCommandResult, options: &ReplCommandJsonOptions) -> Self {
        Self::repl_evidence(result.status, &repl_command_result_json(result, options))
    }

    /// Send the structured result as one MCP text block, retaining the command status.
    #[must_use]
    pub fn repl_evidence(status: ReplCommandStatus, evidence: &serde_json::Value) -> Self {
        Self {
            content: vec![McpContentBlock::Text {
                text: evidence.to_string(),
            }],
            is_error: status.is_error(),
        }
    }
}
