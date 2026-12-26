//! Scripted MCP peer for CLI transport and REPL integration tests.

use super::mcp_stdio::StdioMcpEndpoint;
use arcweft_agent_mcp::rpc::InitializeResult;
use arcweft_agent_protocol::protocol::AgentSessionInfo;
use serde::Serialize;
use serde_json::{Value, json};

impl StdioMcpEndpoint {
    pub(super) fn session_fixture(
        info: &AgentSessionInfo,
        replies: impl IntoIterator<Item = Value>,
    ) -> Self {
        let mut responses = vec![
            Some(rpc_result(1, &json!(InitializeResult::arcweft()))),
            None, // The client's initialized notification has no response.
            Some(rpc_result(2, &json!({ "tools": required_tools() }))),
            Some(format!(
                "{}\n{}",
                json!({"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","data":{}}}),
                rpc_result(3, &tool_result(info)),
            )),
        ];
        responses.extend(
            (4..)
                .zip(replies)
                .map(|(id, result)| Some(rpc_result(id, &result))),
        );
        fake_child_endpoint(responses)
    }
}

fn required_tools() -> Vec<serde_json::Value> {
    [
        "arcweft.session.info",
        "arcweft.observe",
        "arcweft.action",
        "arcweft.capture",
        "arcweft.resource.read",
        "arcweft.session.step_frames",
    ]
    .into_iter()
    .map(|name| {
        serde_json::json!({
            "name": name,
            "title": null,
            "description": "",
            "inputSchema": { "type": "object" }
        })
    })
    .collect()
}

pub(super) fn tool_result(value: &impl Serialize) -> serde_json::Value {
    serde_json::json!({
        "content": [{
            "type": "text",
            "text": serde_json::to_string(value).expect("serializes")
        }],
        "isError": false
    })
}

fn rpc_result(id: u64, result: &serde_json::Value) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
    .to_string()
}

#[cfg(windows)]
fn fake_child_endpoint(responses: Vec<Option<String>>) -> StdioMcpEndpoint {
    let cases = responses
        .into_iter()
        .enumerate()
        .map(|(index, response)| {
            let Some(response) = response else {
                return format!("{} {{ }}", index + 1);
            };
            format!(
                "{} {{ [Console]::Out.WriteLine('{}') }}",
                index + 1,
                response.replace('\'', "''")
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    StdioMcpEndpoint {
        program: "powershell".to_owned(),
        args: vec![
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            format!(
                "$i=0; while (($line=[Console]::In.ReadLine()) -ne $null) {{ $i++; switch ($i) {{ {cases} default {{ exit 0 }} }} [Console]::Out.Flush() }}"
            ),
        ],
    }
}

#[cfg(not(windows))]
fn fake_child_endpoint(responses: Vec<Option<String>>) -> StdioMcpEndpoint {
    let cases = responses
        .into_iter()
        .enumerate()
        .map(|(index, response)| {
            let Some(response) = response else {
                return format!("{}) : ;;", index + 1);
            };
            format!("{}) printf '%s\\n' '{}' ;;", index + 1, sh_quote(&response))
        })
        .collect::<Vec<_>>()
        .join(" ");
    StdioMcpEndpoint {
        program: "/bin/sh".to_owned(),
        args: vec![
            "-c".to_owned(),
            format!(
                "i=0; while IFS= read -r line; do i=$((i+1)); case $i in {cases} *) exit 0 ;; esac; done"
            ),
        ],
    }
}

#[cfg(not(windows))]
pub(super) fn sh_quote(value: &str) -> String {
    value.replace('\'', "'\\''")
}
