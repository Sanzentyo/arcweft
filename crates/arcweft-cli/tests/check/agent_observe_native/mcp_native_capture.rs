#[test]
#[ignore = "tier 2 MCP stdio E2E: slow subprocess/native-capture coverage"]
fn agent_mcp_stdio_lists_resource_templates_before_observe() {
    let mut session = NativeMcpSession::start(&[]);
    let result = session.rpc("resources/templates/list", serde_json::json!({}));
    session.close();
    let received: arcweft_agent_mcp::model::McpListResourceTemplatesResult =
        serde_json::from_value(result).expect("MCP resource templates");
    assert_eq!(
        received,
        arcweft_agent_mcp::resources::list_resource_templates_result()
    );
}

#[test]
#[ignore = "tier 2 MCP stdio E2E: requires native-capture feature subprocess"]
fn agent_mcp_stdio_debug_script_runs_reads_persisted_runs() {
    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("open debug script runs db");
    let session_id = SessionId::new("session.mcp.script").expect("session id");
    store
        .start_session(&session_id, None, "script", "mcp", 0)
        .expect("seed session");
    let project_metadata = project_shape_metadata(1, 2, 1, 0);
    for (run_id, started_sequence) in [("run.mcp.first", 1), ("run.mcp.second", 3)] {
        let mut metadata = project_metadata.clone();
        metadata.insert("steps".to_owned(), serde_json::json!(2));
        store
            .upsert_script_run(&DebugScriptRun {
                run_id: AgentRunId::new(run_id).expect("run id"),
                session_id: session_id.clone(),
                agent_id: Some(PublicId::new("agent.mcp").expect("agent id")),
                artifact_hash: None,
                source_hash: Some(stable_hash("blake3:mcp-script-source")),
                project_binding_mode: "strict".to_owned(),
                started_sequence,
                finished_sequence: Some(started_sequence + 1),
                outcome: DebugScriptRunOutcome::Done,
                partially_effectful: started_sequence > 1,
                trace_uri: Some(format!("target/{run_id}.arcwx")),
                error: None,
                metadata,
            })
            .expect("seed script run");
    }
    drop(store);
    let mut session = NativeMcpSession::start(&[]);
    session.assert_tool_available("arcweft.debug.script.runs");
    let result = session.tool(
        "arcweft.debug.script.runs",
        serde_json::json!({
            "path": db_path, "session_id": "session.mcp.script", "limit": 2,
        }),
    );
    session.close();
    let report = mcp_content_metadata(
        &result["content"][0],
        "MCP debug script runs result is JSON",
    );
    assert_eq!(report["session_id"], "session.mcp.script");
    assert_eq!(report["max_privacy"], "project");
    let runs = report["runs"].as_array().expect("runs array");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["run_id"], "run.mcp.second");
    assert_eq!(runs[0]["outcome"], "done");
    assert_eq!(runs[0]["partially_effectful"], true);
    assert_eq!(runs[0]["project"]["entity_count"], 1);
    assert_eq!(runs[0]["project"]["graph_symbol_count"], 2);
    assert_eq!(
        runs[0]["project"]["graph_summary_symbol_id"],
        "project:summary"
    );
    assert_eq!(runs[1]["run_id"], "run.mcp.first");
}

#[test]
#[ignore = "tier 2 MCP stdio E2E: requires native-capture feature subprocess"]
fn agent_mcp_stdio_debug_search_filters_chunks_by_privacy() {
    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);
    let mut session = NativeMcpSession::start(&[]);
    let query = "arcweft.debug.search";
    session.assert_tool_available(query);
    assert_mcp_debug_search_lexical_response(&session.tool(
        query,
        serde_json::json!({
            "path": db_path, "query":"opening", "limit":4, "max_privacy":"public"
        }),
    ));
    assert_mcp_debug_search_graph_response(&session.tool(query, serde_json::json!({
        "path": db_path, "graph_query":"opening", "graph_depth":2, "limit":10, "max_privacy":"project"
    })));
    assert_mcp_debug_search_history_response(&session.tool(
        query,
        serde_json::json!({
            "path": db_path, "history_query":"opening", "limit":4, "max_privacy":"project"
        }),
    ));
    assert_mcp_debug_search_vector_response(&session.tool(
        query,
        serde_json::json!({
            "path": db_path, "query_vector":[1.0,0.0], "model_id":"fixture", "model_revision":"1",
            "limit":4, "max_privacy":"secret"
        }),
    ));
    session.close();
}

fn assert_mcp_debug_search_lexical_response(response: &serde_json::Value) {
    assert_eq!(response["isError"], false);
    let search = mcp_content_metadata(
        &response["content"][0],
        "MCP debug search lexical result is JSON",
    );
    assert_eq!(search["query"], "opening");
    assert_eq!(search["max_privacy"], "public");
    let hits = search["hits"].as_array().expect("hits array");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["chunk_id"], "chunk:public-opening");
    assert_eq!(hits[0]["privacy"], "public");
    assert_eq!(hits[0]["channel"], "lexical");
}

fn assert_mcp_debug_search_graph_response(response: &serde_json::Value) {
    assert_eq!(response["isError"], false);
    let search = mcp_content_metadata(
        &response["content"][0],
        "MCP debug search graph result is JSON",
    );
    assert_eq!(search["graph_query"], "opening");
    assert_eq!(search["graph_depth"], 2);
    assert_eq!(search["max_privacy"], "project");
    let hits = search["hits"].as_array().expect("graph hits array");
    let [direct, expanded] = hits.as_slice() else {
        panic!("two edges expected")
    };
    for (hit, distance, kind) in [(direct, 1, "offers_choice"), (expanded, 2, "uses_view")] {
        assert_eq!(hit["channel"], "graph");
        assert_eq!(hit["privacy"], "project");
        assert_eq!(hit["graph_edge"]["distance"], distance);
        assert_eq!(hit["graph_edge"]["edge_kind"], kind);
    }
    assert_eq!(
        direct["graph_edge"]["to_symbol_id"],
        expanded["graph_edge"]["from_symbol_id"]
    );
}

fn assert_mcp_debug_search_history_response(response: &serde_json::Value) {
    assert_eq!(response["isError"], false);
    let search = mcp_content_metadata(
        &response["content"][0],
        "MCP debug search history result is JSON",
    );
    assert_eq!(search["history_query"], "opening");
    let hits = search["hits"].as_array().expect("history hits array");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["chunk_id"], "history:history:opening-fix");
    assert_eq!(hits[0]["channel"], "history");
    assert_eq!(hits[0]["privacy"], "project");
}

fn assert_mcp_debug_search_vector_response(response: &serde_json::Value) {
    assert_eq!(response["isError"], false);
    let search = mcp_content_metadata(
        &response["content"][0],
        "MCP debug search vector result is JSON",
    );
    assert_eq!(search["query_vector_dimensions"], 2);
    let hits = search["hits"].as_array().expect("vector hits array");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0]["chunk_id"], "chunk:secret-opening");
    assert_eq!(hits[0]["channel"], "vector");
    assert_eq!(hits[0]["privacy"], "secret");
    assert_eq!(hits[1]["chunk_id"], "chunk:public-opening");
}

fn mcp_content_metadata(block: &serde_json::Value, parse_message: &str) -> serde_json::Value {
    serde_json::from_str(block["text"].as_str().unwrap()).expect(parse_message)
}

#[test]
#[ignore = "tier 2 MCP stdio E2E: requires native-capture feature subprocess"]
fn agent_mcp_stdio_reads_agent_trace_resource() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("mcp-trace.arcwx");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(super::agent_script_cli_run_smoke_path())
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .output()
        .expect("arcw agent script run writes trace for MCP");
    assert!(
        output.status.success(),
        "agent script run should write trace for MCP\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let trace_uri = "arcweft://run/run.cli/trace.arcwx";
    let mut session = NativeMcpSession::start(&[]);
    session.assert_tool_available("arcweft.trace.read");
    let tool = session.tool(
        "arcweft.trace.read",
        serde_json::json!({"path": trace_path}),
    );
    let list = session.rpc("resources/list", serde_json::json!({}));
    let read = session.rpc("resources/read", serde_json::json!({"uri":trace_uri}));
    session.close();
    assert_eq!(tool["content"][0]["type"], "text");
    let trace_metadata = mcp_content_metadata(&tool["content"][0], "trace tool metadata");
    assert_eq!(trace_metadata["content_policy"]["disposition"], "allow");
    assert_eq!(
        tool["content"][1]["resource"]["uri"], trace_uri,
        "allowed trace content must retain its canonical run URI: {}",
        tool
    );
    assert!(
        list["resources"]
            .as_array()
            .expect("resource list is array")
            .iter()
            .any(|resource| resource["uri"] == trace_uri
                && resource["mimeType"] == "application/vnd.arcweft.agent-trace+json")
    );
    let trace_text = read["contents"][0]["text"]
        .as_str()
        .expect("trace resource text");
    let trace_json: serde_json::Value =
        serde_json::from_str(trace_text).expect("trace resource text is JSON");
    assert_eq!(trace_json.as_array().unwrap().len(), 5);
    assert_eq!(trace_json[2]["kind"], "observation_received");
}
