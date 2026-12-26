#[test]
fn toolchain_profile_json_plans_path_free_workspace_commands() {
    let output = toolchain_profile_dry_run_output();

    assert!(
        output.status.success(),
        "toolchain profile dry-run should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = portable_report(&output, &workspace_root());
    assert_eq!(json["status"], "ok");
    assert!(json["host_system"]["physical_cores"].as_u64().unwrap_or(0) > 0);
    assert!(json["host_system"]["logical_threads"].as_u64().unwrap_or(0) > 0);
    assert!(
        json["host_system"]["available_parallelism"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert_eq!(json["commands"].as_array().unwrap().len(), 43);
    assert_eq!(json["commands"][0]["status"], "planned");
    assert_eq!(json["commands"][0]["repeat"], 2);
    assert_eq!(json["commands"][0]["warmup"], 1);
    assert_eq!(json["commands"][0]["elapsed_ns"], 0);
    assert_eq!(json["commands"][0]["timing"]["median"], 0);
    assert_eq!(
        json["commands"][0]["arcweft_bench"],
        serde_json::Value::Null
    );
    assert_eq!(
        json["commands"][0]["warmup_samples"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(json["commands"][0]["samples"].as_array().unwrap().len(), 2);
    assert_toolchain_profile_workspace_commands(&json);
    assert_toolchain_profile_bench_commands(&json);
    assert_toolchain_profile_math_commands(&json);
    assert_toolchain_profile_object_commands(&json);
    assert_toolchain_profile_width_commands(&json);
    assert_toolchain_profile_flow_math_commands(&json);
    assert_eq!(
        json["commands"][6]["arcweft_bench"],
        serde_json::Value::Null
    );
    assert_eq!(
        json["commands"][6]["samples"][0]["arcweft_bench"],
        serde_json::Value::Null
    );
    assert_eq!(json["commands"][8]["math_bench"], serde_json::Value::Null);
    assert_eq!(
        json["commands"][8]["samples"][0]["math_bench"],
        serde_json::Value::Null
    );
}

#[test]
fn agent_script_run_json_executes_cli_session_smoke() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("trace.arcwx");
    let bundle_trace_path = scratch.path().join("bundle-trace.arcwx");
    let bundle_path = scratch.path().join("agent.awfb");

    assert_agent_script_build(&bundle_path);
    assert_agent_script_bundle_run(&bundle_path, &bundle_trace_path);
    assert_agent_script_source_run_trace(&trace_path);
    assert_agent_script_trace_report(&trace_path);
    assert_agent_script_replay_matches(&trace_path, &bundle_trace_path);
    assert_agent_rag_query_trace(&trace_path);
    assert_agent_rag_query_trace_respects_privacy(&trace_path);
}

#[test]
fn agent_script_run_admits_infallible_host_result() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("infallible.awfagent");
    fs::write(
        &path,
        r#"
fn run() -> Result<Unit, AgentError> effects { debug.record } {
    checkpoint("complete")
    return Ok(())
}
entry agent @entry.agent.main { controller = run }
"#,
    )
    .expect("write infallible host call source");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["agent", "script", "run"])
        .arg(&path)
        .arg("--json")
        .output()
        .expect("execute infallible host call");
    assert!(
        output.status.success(),
        "infallible host call should complete\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("run report");
    assert_eq!(report["ok"], true);
    assert_eq!(report["host_calls"], 1);
    assert_eq!(report["responses"], serde_json::json!([{ "kind": "unit" }]));
}

#[test]
fn agent_script_run_persists_debug_session_and_script_run() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("debug-db-trace.arcwx");
    let second_trace_path = scratch.path().join("debug-db-trace-second.arcwx");
    let debug_db_path = scratch.path().join("script-run.sqlite3");
    let run_id = "run.debug.first";
    let second_run_id = "run.debug.second";
    let expected_project = arcweft_compiler::source::compile_source(
        &fs::read_to_string(agent_script_cli_run_smoke_path()).expect("read Agent fixture"),
    )
    .expect("compile accepted Agent project inventory");
    let expected_index = expected_project.analysis.semantic_index();
    let expected_entities =
        arcweft_compiler::agent_project::agent_required_entities_from_project(expected_index)
            .expect("accepted Agent entities");
    let expected_graph =
        arcweft_compiler::agent_project::agent_project_graph_from_project(expected_index)
            .expect("accepted Agent project graph");
    let stale_session_id = seed_stale_script_session(&debug_db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_run_smoke_path())
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .arg("--debug-db")
        .arg(&debug_db_path)
        .arg("--run-id")
        .arg(run_id)
        .output()
        .expect("arcw agent script run persists debug DB");
    assert!(
        output.status.success(),
        "agent script debug DB run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("script run output is JSON");
    assert_eq!(report["ok"], true);
    assert_eq!(report["debug_db"], debug_db_path.display().to_string());
    let second_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_run_smoke_path())
        .arg("--json")
        .arg("--trace-out")
        .arg(&second_trace_path)
        .arg("--debug-db")
        .arg(&debug_db_path)
        .arg("--run-id")
        .arg(second_run_id)
        .output()
        .expect("arcw agent script run persists second debug DB run");
    assert!(
        second_output.status.success(),
        "second agent script debug DB run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&second_output.stdout),
        String::from_utf8_lossy(&second_output.stderr)
    );

    let store = DebugStore::open(&debug_db_path).expect("open Agent Script debug database");
    let session_id = SessionId::new("session.cli").expect("session id");
    let session = store
        .session(&session_id)
        .expect("load script session")
        .expect("script session persisted");
    assert_eq!(session.status, DebugSessionStatus::Finished);
    assert_eq!(session.metadata["last_run_id"], second_run_id);
    assert_agent_script_project_metadata(&session.metadata, &expected_entities, &expected_graph);
    assert_stale_script_session_abandoned(&store, &stale_session_id);
    let expected_trace_path = trace_path.display().to_string();
    let persisted_run = store
        .script_run(&arcweft_agent_protocol::ids::AgentRunId::new(run_id).expect("run id"))
        .expect("load script run")
        .expect("script run persisted");
    let second_persisted_run = store
        .script_run(
            &arcweft_agent_protocol::ids::AgentRunId::new(second_run_id).expect("second run id"),
        )
        .expect("load second script run")
        .expect("second script run persisted");
    assert_eq!(persisted_run.outcome, DebugScriptRunOutcome::Done);
    assert_eq!(second_persisted_run.outcome, DebugScriptRunOutcome::Done);
    assert_eq!(
        persisted_run.trace_uri.as_deref(),
        Some(expected_trace_path.as_str())
    );
    assert!(
        second_persisted_run.started_sequence > persisted_run.finished_sequence.unwrap(),
        "second run should be appended after the first run sequence range"
    );
    assert_eq!(persisted_run.metadata["steps"], report["steps"]);
    assert_agent_script_project_metadata(
        &persisted_run.metadata,
        &expected_entities,
        &expected_graph,
    );
    assert_agent_script_project_metadata(
        &second_persisted_run.metadata,
        &expected_entities,
        &expected_graph,
    );
    assert_eq!(store.stats().expect("stats").script_runs, 2);
    assert!(store.stats().expect("stats").debug_events > 0);

    assert_debug_db_runs_report(
        &debug_db_path,
        second_run_id,
        &expected_entities,
        &expected_graph,
    );
}

fn assert_agent_script_project_metadata(
    metadata: &BTreeMap<String, serde_json::Value>,
    expected_entities: &[arcweft_agent_protocol::artifact::RequiredEntity],
    expected_graph: &arcweft_agent_protocol::protocol::AgentProjectGraph,
) {
    assert_eq!(expected_entities.len(), 1);
    assert_eq!(expected_entities[0].kind, "entry");
    let mut expected_entity_kinds = BTreeMap::<&str, usize>::new();
    for entity in expected_entities {
        *expected_entity_kinds
            .entry(entity.kind.as_str())
            .or_default() += 1;
    }
    let entities = &metadata["project_entities"];
    assert_eq!(entities["count"], expected_entities.len());
    assert_eq!(
        entities["kind_counts"],
        serde_json::json!(expected_entity_kinds)
    );

    let mut expected_symbol_kinds = BTreeMap::<&str, usize>::new();
    for symbol in &expected_graph.symbols {
        *expected_symbol_kinds
            .entry(symbol.kind.as_str())
            .or_default() += 1;
    }
    let mut expected_edge_kinds = BTreeMap::<&str, usize>::new();
    for edge in &expected_graph.edges {
        *expected_edge_kinds
            .entry(edge.edge_kind.as_str())
            .or_default() += 1;
    }
    let expected_summary = expected_graph
        .symbols
        .iter()
        .find_map(|symbol| symbol.project_summary.as_ref())
        .expect("accepted project summary");
    let graph = &metadata["project_graph"];
    assert_eq!(graph["summary_symbol_id"], "project:summary");
    assert_eq!(graph["symbol_count"], expected_graph.symbols.len());
    assert_eq!(graph["edge_count"], expected_graph.edges.len());
    assert_eq!(
        graph["symbol_kind_counts"],
        serde_json::json!(expected_symbol_kinds)
    );
    assert_eq!(
        graph["edge_kind_counts"],
        serde_json::json!(expected_edge_kinds)
    );
    assert_eq!(
        graph["project_summary"],
        serde_json::json!(expected_summary)
    );
    assert_eq!(graph["project_summary"]["entity_count"], 1);
    assert_eq!(graph["project_summary"]["project_callable_count"], 1);
}

fn seed_stale_script_session(debug_db_path: &Path) -> SessionId {
    let stale_session_id = SessionId::new("session.script.stale").expect("stale session id");
    let stale_started_unix_ms = current_unix_millis_for_test() - (2 * 86_400_000);
    DebugStore::open(debug_db_path)
        .expect("seed debug DB")
        .start_session(
            &stale_session_id,
            None,
            "script",
            "cli",
            stale_started_unix_ms,
        )
        .expect("seed stale running session");
    stale_session_id
}

fn assert_stale_script_session_abandoned(store: &DebugStore, stale_session_id: &SessionId) {
    let stale_session = store
        .session(stale_session_id)
        .expect("load stale script session")
        .expect("stale script session persists");
    assert_eq!(stale_session.status, DebugSessionStatus::Abandoned);
    assert_eq!(
        stale_session.metadata["lifecycle_policy"]["reason"],
        "runtime_session_start"
    );
    assert_eq!(
        stale_session.metadata["lifecycle_policy"]["operation"],
        "abandon_stale_running_sessions"
    );
}

fn assert_debug_db_runs_report(
    debug_db_path: &Path,
    second_run_id: &str,
    expected_entities: &[arcweft_agent_protocol::artifact::RequiredEntity],
    expected_graph: &arcweft_agent_protocol::protocol::AgentProjectGraph,
) {
    let runs_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("runs")
        .arg("--path")
        .arg(debug_db_path)
        .arg("--session-id")
        .arg("session.cli")
        .arg("--json")
        .output()
        .expect("arcw debug db runs reads script runs");
    assert!(
        runs_output.status.success(),
        "debug db runs should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&runs_output.stdout),
        String::from_utf8_lossy(&runs_output.stderr)
    );
    let runs_report: serde_json::Value =
        serde_json::from_slice(&runs_output.stdout).expect("debug db runs output is JSON");
    assert_eq!(runs_report["max_privacy"], "project");
    let runs = runs_report["runs"].as_array().expect("runs array");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["run_id"], second_run_id);
    assert_eq!(runs[0]["outcome"], "done");
    assert_eq!(runs[0]["session_id"], "session.cli");
    assert_eq!(
        runs[0]["metadata"]["project_graph"]["summary_symbol_id"],
        "project:summary"
    );
    assert_eq!(runs[0]["project"]["entity_count"], expected_entities.len());
    assert_eq!(
        runs[0]["project"]["graph_symbol_count"],
        expected_graph.symbols.len(),
    );
    assert_eq!(
        runs[0]["project"]["graph_edge_count"],
        expected_graph.edges.len(),
    );
    let expected_summary = expected_graph
        .symbols
        .iter()
        .find_map(|symbol| symbol.project_summary.as_ref())
        .expect("accepted source project summary");
    assert_eq!(
        runs[0]["project"]["project_summary"],
        serde_json::json!(expected_summary),
    );
    assert_eq!(
        runs[0]["project"]["graph_summary_symbol_id"],
        "project:summary"
    );
    assert_eq!(
        runs[0]["project"]["project_summary"]["dynamic_control_flow_count"],
        0
    );
    assert!(
        runs[0]["started_sequence"].as_u64().expect("sequence")
            > runs[1]["finished_sequence"].as_u64().expect("sequence")
    );

    let public_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("runs")
        .arg("--path")
        .arg(debug_db_path)
        .arg("--session-id")
        .arg("session.cli")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw debug db runs reads public script runs");
    assert!(
        public_output.status.success(),
        "debug db runs public should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&public_output.stdout),
        String::from_utf8_lossy(&public_output.stderr)
    );
    let public_report: serde_json::Value =
        serde_json::from_slice(&public_output.stdout).expect("debug db runs public output is JSON");
    assert_eq!(public_report["max_privacy"], "public");
    let public_runs = public_report["runs"].as_array().expect("public runs array");
    assert_eq!(public_runs.len(), 2);
    assert_eq!(public_runs[0]["run_id"], second_run_id);
    assert!(public_runs[0]["project"].is_null());
    assert_eq!(
        public_runs[0]["metadata"]
            .as_object()
            .map(serde_json::Map::len),
        Some(0),
        "project-private lifecycle metadata should be omitted at public ceiling"
    );
}

#[test]
fn agent_script_run_trace_records_capture_blob_refs() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("capture-trace.arcwx");
    let invalid_trace_path = scratch.path().join("capture-trace-missing-blob.arcwx");
    let blob_dir = scratch.path().join("capture-blobs");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_capture_smoke_path())
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .arg("--blob-dir")
        .arg(&blob_dir)
        .output()
        .expect("arcw agent script run writes capture trace");
    assert!(
        output.status.success(),
        "agent script capture run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let run_json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("capture run output is JSON");
    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["host_calls"], 1);
    assert_eq!(run_json["responses"][0]["kind"], "capture");
    assert_eq!(run_json["trace_records"], 5);
    assert_eq!(run_json["blobs_written"], 1);
    assert!(run_json["blob_bytes"].as_u64().expect("blob_bytes is u64") > 0);

    use arcweft_agent_protocol::trace::{AgentTraceKind, AgentTraceRecord};

    let records: Vec<AgentTraceRecord> =
        serde_json::from_slice(&fs::read(&trace_path).unwrap()).unwrap();
    let index = records
        .iter()
        .position(|record| record.kind == AgentTraceKind::CaptureStored)
        .unwrap();
    let capture = &records[index];
    let hash = capture.payload["content_hash"].as_str().unwrap();
    assert_eq!(capture.blob_refs.len(), 1);
    assert_eq!(capture.blob_refs[0].as_str(), hash);
    let blob_path = agent_test_blob_path(&blob_dir, hash);
    let mut bytes = fs::read(&blob_path).unwrap();
    assert_eq!(capture.payload["byte_len"], bytes.len());

    let verify = |path: &Path, accepted: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["agent", "script", "trace"])
            .arg(path)
            .arg("--blob-dir")
            .arg(&blob_dir)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(i32::from(!accepted)),
            "{output:?}"
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ok"], accepted, "{report}");
        if !accepted {
            assert_eq!(report["records"], 0);
            assert_eq!(report["blobs_validated"], 0);
            assert_eq!(report["blob_bytes"], 0);
            assert!(report["failure"].is_object());
        }
        report
    };
    let report = verify(&trace_path, true);
    assert_eq!(report["records"], records.len());
    assert_eq!(report["blob_refs"], 1);
    assert_eq!(report["blobs_validated"], run_json["blobs_written"]);
    assert_eq!(report["blob_bytes"], bytes.len());
    assert_eq!(report["kinds"]["capture_stored"], 1);
    let replace_capture = |replacement| {
        let mut altered = records.clone();
        altered[index] = replacement;
        fs::write(&invalid_trace_path, serde_json::to_vec(&altered).unwrap()).unwrap();
        verify(&invalid_trace_path, false)["failure"].clone()
    };
    let mut unlinked = capture.clone();
    unlinked.blob_refs.clear();
    let failure = replace_capture(unlinked);
    assert_eq!(failure["kind"], "invalid_trace");
    assert_eq!(failure["reason"]["kind"], "missing_blob_reference");
    assert_eq!(failure["reason"]["sequence"], capture.sequence);
    assert_eq!(failure["reason"]["content_hash"], hash);

    let mut payload = capture.payload.clone();
    payload.as_object_mut().unwrap().remove("byte_len");
    let unsized_capture = AgentTraceRecord::try_new(
        capture.run_id.clone(),
        capture.session_id.clone(),
        capture.sequence,
        capture.tick,
        capture.kind,
        payload,
    )
    .unwrap();
    let failure = replace_capture(unsized_capture);
    assert_eq!(failure["kind"], "invalid_blob_length");
    assert_eq!(failure["sequence"], capture.sequence);

    fs::write(&blob_path, &bytes[1..]).unwrap();
    let short = verify(&trace_path, false);
    assert_eq!(short["failure"]["kind"], "blob_length");
    assert_eq!(short["failure"]["expected"], bytes.len());
    assert_eq!(short["failure"]["actual"], bytes.len() - 1);

    bytes[0] ^= 1;
    fs::write(&blob_path, &bytes).unwrap();
    let changed = verify(&trace_path, false);
    assert_eq!(changed["failure"]["kind"], "blob_hash");
    assert_eq!(changed["failure"]["expected"], hash);
    assert_ne!(changed["failure"]["actual"], hash);

    bytes[0] ^= 1;
    fs::write(&blob_path, bytes).unwrap();
    assert_eq!(verify(&trace_path, true), report);
}

#[test]
fn agent_script_run_json_executes_advance_text_smoke() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_advance_text_smoke_path())
        .arg("--json")
        .output()
        .expect("arcw agent script run executes advance_text smoke");

    assert!(
        output.status.success(),
        "agent script advance_text run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("advance_text run output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["host_calls"], 1);
    assert_eq!(json["responses"][0]["kind"], "action");
    assert_eq!(json["responses"][0]["response"]["accepted"], true);
}

#[test]
fn agent_script_run_json_executes_pointer_click_smoke() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_pointer_click_smoke_path())
        .arg("--json")
        .output()
        .expect("arcw agent script run executes pointer.click smoke");

    assert!(
        output.status.success(),
        "agent script pointer.click run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("pointer.click run output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["host_calls"], 2);
    assert_eq!(json["responses"][0]["kind"], "action");
    assert_eq!(json["responses"][0]["response"]["accepted"], true);
    assert_eq!(json["responses"][1]["kind"], "unit");
}

#[test]
fn agent_script_run_json_executes_read_resource_smoke() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("read-resource-trace.arcwx");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_read_resource_smoke_path())
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .output()
        .expect("arcw agent script run executes read_resource smoke");

    assert!(
        output.status.success(),
        "agent script read_resource run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("read_resource run output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["host_calls"], 4);
    assert_eq!(json["responses"][0]["kind"], "resource");
    assert_eq!(
        json["responses"][0]["response"]["uri"],
        "arcweft://session/cli/observation/latest.json"
    );
    assert_eq!(
        json["responses"][0]["response"]["kind"],
        "observation_latest"
    );
    assert_eq!(
        json["responses"][0]["response"]["body"],
        serde_json::json!({
            "body_kind": "json",
            "body": {
                "source": "arcw agent script run",
                "uri": "arcweft://session/cli/observation/latest.json"
            }
        })
    );
    assert_eq!(
        json["responses"].as_array().expect("host responses").len(),
        4
    );
    for response in json["responses"].as_array().unwrap().iter().skip(1) {
        assert_eq!(response["kind"], "unit");
    }
    assert_eq!(json["trace_records"], 14);
    let trace: serde_json::Value = serde_json::from_slice(
        &fs::read(&trace_path).expect("agent script run writes read_resource .arcwx trace"),
    )
    .expect("read_resource trace is JSON");
    let assertions = trace
        .as_array()
        .expect("trace is array")
        .iter()
        .filter(|record| record["kind"] == "assertion_evaluated")
        .collect::<Vec<_>>();
    assert_eq!(assertions.len(), 2);
    for assertion in assertions {
        assert_eq!(assertion["payload"]["kind"], "expect");
        assert_eq!(assertion["payload"]["passed"], true);
    }
    let resource_record = trace
        .as_array()
        .expect("trace is array")
        .iter()
        .find(|record| record["kind"] == "resource_read_completed")
        .expect("trace records resource read event");
    assert_eq!(
        resource_record["payload"]["uri"],
        "arcweft://session/cli/observation/latest.json"
    );
    assert_eq!(json["return_value"], ".Ok(...)");
}

#[test]
fn agent_script_run_executes_read_resource_metadata_projection_smoke() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_read_resource_metadata_smoke_path())
        .arg("--json")
        .output()
        .expect("arcw agent script run executes read_resource metadata smoke");

    assert!(
        output.status.success(),
        "agent script read_resource metadata run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("read_resource metadata output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["responses"][0]["kind"], "resource");
    assert_eq!(
        json["responses"][0]["response"]["uri"],
        "arcweft://session/cli/observation/latest.json"
    );
    assert_eq!(
        json["responses"][0]["response"]["kind"],
        "observation_latest"
    );
    assert_eq!(
        json["responses"][0]["response"]["mime_type"],
        "application/json"
    );
    assert_eq!(json["responses"][0]["response"]["hash"], "cli-resource");
    assert_eq!(json["return_value"], ".Ok(...)");
}

#[test]
fn agent_script_run_persists_attach_resource_debug_record() {
    let scratch = tempfile::tempdir().unwrap();
    let debug_db_path = scratch.path().join("attach-resource.sqlite3");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_attach_resource_smoke_path())
        .arg("--json")
        .arg("--debug-db")
        .arg(&debug_db_path)
        .output()
        .expect("arcw agent script run persists attach debug record");

    assert!(
        output.status.success(),
        "agent script attach resource run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("attach resource run output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["host_calls"], 3);
    assert_eq!(json["responses"][0]["kind"], "resource");
    assert_eq!(json["responses"][1]["kind"], "unit");
    assert_eq!(json["responses"][2]["kind"], "unit");

    let timeline_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("timeline")
        .arg("--path")
        .arg(&debug_db_path)
        .arg("--session-id")
        .arg("session.cli")
        .arg("--run-id")
        .arg("run.cli")
        .arg("--limit")
        .arg("32")
        .arg("--json")
        .output()
        .expect("arcw debug db timeline reads attach debug record");
    assert!(
        timeline_output.status.success(),
        "debug db timeline should expose attach record\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&timeline_output.stdout),
        String::from_utf8_lossy(&timeline_output.stderr)
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&timeline_output.stdout).expect("timeline output is JSON");
    let events = timeline["events"]
        .as_array()
        .expect("timeline events array");
    assert!(
        events.iter().any(|event| {
            event["kind"] == "diagnostic"
                && event["payload"]["attachment"]["uri"]
                    == "arcweft://session/cli/observation/latest.json"
                && event["payload"]["attachment"]["kind"] == "observation_latest"
        }),
        "timeline should contain attached AgentResource payload: {timeline}"
    );
    assert!(
        events.iter().any(|event| {
            event["kind"] == "diagnostic"
                && event["payload"]["checkpoint"] == "after-attach-resource"
        }),
        "timeline should contain checkpoint after attach: {timeline}"
    );
}

#[test]
fn agent_script_run_persists_attach_capture_debug_record() {
    let scratch = tempfile::tempdir().unwrap();
    let debug_db_path = scratch.path().join("attach-capture.sqlite3");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_attach_capture_smoke_path())
        .arg("--json")
        .arg("--debug-db")
        .arg(&debug_db_path)
        .output()
        .expect("arcw agent script run persists attached capture debug record");

    assert!(
        output.status.success(),
        "agent script attach capture run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("attach capture run output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["host_calls"], 3);
    assert_eq!(json["responses"][0]["kind"], "capture");
    assert_eq!(json["responses"][1]["kind"], "unit");
    assert_eq!(json["responses"][2]["kind"], "unit");

    let timeline_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("timeline")
        .arg("--path")
        .arg(&debug_db_path)
        .arg("--session-id")
        .arg("session.cli")
        .arg("--run-id")
        .arg("run.cli")
        .arg("--limit")
        .arg("32")
        .arg("--json")
        .output()
        .expect("arcw debug db timeline reads attached capture debug record");
    assert!(
        timeline_output.status.success(),
        "debug db timeline should expose attached capture record\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&timeline_output.stdout),
        String::from_utf8_lossy(&timeline_output.stderr)
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&timeline_output.stdout).expect("timeline output is JSON");
    let events = timeline["events"]
        .as_array()
        .expect("timeline events array");
    let capture = events
        .iter()
        .find(|event| event["kind"] == "capture")
        .expect("timeline records capture event");
    let capture_uri = capture["payload"]["uri"]
        .as_str()
        .expect("capture payload has uri");
    assert!(
        events.iter().any(|event| {
            event["kind"] == "diagnostic"
                && event["payload"]["attachment"]["uri"] == capture_uri
                && event["payload"]["attachment"]["media_type"] == "image/png"
                && event["payload"]["attachment"]["byte_len"]
                    .as_u64()
                    .is_some_and(|bytes| bytes > 0)
        }),
        "timeline should contain attached CaptureRef payload: {timeline}"
    );
    assert!(
        events.iter().any(|event| {
            event["kind"] == "diagnostic"
                && event["payload"]["checkpoint"] == "after-attach-capture"
        }),
        "timeline should contain checkpoint after capture attach: {timeline}"
    );
}

fn agent_test_blob_path(root: &Path, content_hash: &str) -> PathBuf {
    let hex = content_hash
        .strip_prefix("blake3:")
        .expect("test capture hash is blake3");
    root.join("blake3").join(hex)
}

#[test]
fn agent_script_run_json_executes_read_resource_value_smoke() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_read_resource_value_smoke_path())
        .arg("--json")
        .output()
        .expect("arcw agent script run executes read_resource value smoke");

    assert!(
        output.status.success(),
        "agent script read_resource value run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("read_resource value run output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["host_calls"], 3);
    assert_eq!(
        json["responses"].as_array().expect("host responses").len(),
        3
    );
    for response in json["responses"].as_array().unwrap().iter().skip(1) {
        assert_eq!(response["kind"], "unit");
    }
    assert_eq!(json["responses"][0]["kind"], "resource");
    assert_eq!(
        json["responses"][0]["response"]["body"]["body"]["source"],
        "arcw agent script run"
    );
    assert_eq!(
        json["responses"][0]["response"]["body"]["body"],
        serde_json::json!({
            "source": "arcw agent script run",
            "uri": "arcweft://session/cli/observation/latest.json"
        })
    );
    assert_eq!(json["return_value"], ".Ok(...)");
}

fn assert_agent_script_build(bundle_path: &Path) {
    let build_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("build")
        .arg(agent_script_cli_run_smoke_path())
        .arg("--output")
        .arg(bundle_path)
        .arg("--json")
        .output()
        .expect("arcw agent script build writes an agent bundle");
    assert!(
        build_output.status.success(),
        "agent script build should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build_output.stdout),
        String::from_utf8_lossy(&build_output.stderr)
    );
    let build_json: serde_json::Value =
        serde_json::from_slice(&build_output.stdout).expect("build output is JSON");
    assert_eq!(build_json["ok"], true);
    assert_eq!(build_json["bundle_kind"], "agent_controller");
    assert_eq!(build_json["entry_id"], "entry.agent.main");
    let bundle = arcweft_bundle::ArcweftBundle::from_product_path_slice(
        bundle_path,
        &fs::read(bundle_path).expect("build writes .awfb bundle"),
    )
    .expect("bundle passes typed codec admission");
    let agent = bundle.agent.expect("selected Agent manifest");
    assert_eq!(agent.entry_id.as_str(), "entry.agent.main");
    assert_eq!(
        build_json["controller_id"]
            .as_str()
            .expect("checked controller identity"),
        agent.controller_id.as_str()
    );
}

fn assert_agent_script_bundle_run(bundle_path: &Path, trace_path: &Path) {
    let bundle_run_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(bundle_path)
        .arg("--json")
        .arg("--trace-out")
        .arg(trace_path)
        .output()
        .expect("arcw agent script run executes built bundle");
    assert!(
        bundle_run_output.status.success(),
        "agent script run should execute built .awfb\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&bundle_run_output.stdout),
        String::from_utf8_lossy(&bundle_run_output.stderr)
    );
    let bundle_run_json: serde_json::Value =
        serde_json::from_slice(&bundle_run_output.stdout).expect("bundle run output is JSON");
    assert_eq!(bundle_run_json["ok"], true);
    assert_eq!(bundle_run_json["agent_entries"], 1);
    assert_eq!(bundle_run_json["host_calls"], 1);
    assert_eq!(bundle_run_json["trace_records"], 5);
    assert_eq!(bundle_run_json["responses"][0]["kind"], "observation");
    assert_eq!(
        bundle_run_json["responses"][0]["response"]["payload"]["objects"],
        serde_json::json!([])
    );
}

fn assert_agent_script_source_run_trace(trace_path: &Path) {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_run_smoke_path())
        .arg("--json")
        .arg("--trace-out")
        .arg(trace_path)
        .output()
        .expect("arcw agent script run executes");

    assert!(
        output.status.success(),
        "agent script run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("run output is JSON");
    assert_eq!(json["ok"], true);
    assert_eq!(json["host_calls"], 1);
    assert_eq!(json["trace_records"], 5);
    assert_eq!(json["responses"][0]["kind"], "observation");
    assert_eq!(
        json["responses"][0]["response"]["payload"]["objects"],
        serde_json::json!([])
    );
    let trace: serde_json::Value = serde_json::from_slice(
        &fs::read(trace_path).expect("agent script run writes .arcwx trace"),
    )
    .expect("trace is JSON");
    assert_eq!(trace.as_array().unwrap().len(), 5);
    assert_eq!(trace[0]["kind"], "run_started");
    assert_eq!(trace[2]["kind"], "observation_received");
    assert_eq!(trace[4]["kind"], "run_finished");
}

fn assert_agent_script_trace_report(trace_path: &Path) {
    let trace_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("trace")
        .arg(trace_path)
        .arg("--json")
        .output()
        .expect("arcw agent script trace validates run trace");
    assert!(
        trace_output.status.success(),
        "agent script trace should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&trace_output.stdout),
        String::from_utf8_lossy(&trace_output.stderr)
    );
    let trace_report: serde_json::Value =
        serde_json::from_slice(&trace_output.stdout).expect("trace output is JSON");
    assert_eq!(trace_report["ok"], true);
    assert_eq!(trace_report["records"], 5);
    assert_eq!(trace_report["run_id"], "run.cli");
    assert_eq!(trace_report["started"], true);
    assert_eq!(trace_report["finished"], true);
    assert_eq!(trace_report["kinds"]["vm_step"], 2);
}

fn assert_agent_script_replay_matches(trace_path: &Path, expected_path: &Path) {
    let replay_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("replay")
        .arg(trace_path)
        .arg("--expect")
        .arg(expected_path)
        .arg("--json")
        .output()
        .expect("arcw agent script replay compares traces");
    assert!(
        replay_output.status.success(),
        "agent script replay should match source and bundle traces\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&replay_output.stdout),
        String::from_utf8_lossy(&replay_output.stderr)
    );
    let replay_report: serde_json::Value =
        serde_json::from_slice(&replay_output.stdout).expect("replay output is JSON");
    assert_eq!(replay_report["ok"], true);
    assert_eq!(replay_report["events"], 5);
    assert_eq!(replay_report["matched_expected"], true);
    assert_eq!(
        replay_report["logical_sequence"][2]["kind"],
        "observation_received"
    );
}

fn assert_agent_rag_query_trace(trace_path: &Path) {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let rag_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--trace")
        .arg(trace_path)
        .arg("--debug-db")
        .arg(&db_path)
        .arg("--query")
        .arg("observation_received")
        .arg("--root")
        .arg("observation_received")
        .arg("--json")
        .output()
        .expect("arcw agent rag query reads trace");
    assert!(
        rag_output.status.success(),
        "agent rag query should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rag_output.stdout),
        String::from_utf8_lossy(&rag_output.stderr)
    );
    let pack: serde_json::Value =
        serde_json::from_slice(&rag_output.stdout).expect("RAG output is JSON");
    assert_eq!(pack["schema_version"], 1);
    assert_eq!(pack["query"]["text"], "observation_received");
    assert_eq!(
        pack["query"]["roots"],
        serde_json::json!(["observation_received"])
    );
    assert!(
        pack["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
    assert!(pack["items"].as_array().unwrap().iter().any(|item| {
        item["entity_ids"]
            .as_array()
            .is_some_and(|ids| ids.contains(&serde_json::json!("observation_received")))
            && item["channels"]
                .as_array()
                .is_some_and(|channels| channels.contains(&serde_json::json!("exact_entity")))
    }));
    let query_id = pack["query"]["query_id"]
        .as_str()
        .expect("RAG query id")
        .to_owned();
    assert_agent_rag_query_persisted_debug_store(&db_path, &query_id);
}

fn assert_agent_rag_query_persisted_debug_store(db_path: &Path, query_id: &str) {
    let status_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("status")
        .arg("--path")
        .arg(db_path)
        .arg("--json")
        .output()
        .expect("arcw debug db status reads RAG audit DB");
    assert!(
        status_output.status.success(),
        "debug db status should read RAG audit DB\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&status_output.stdout),
        String::from_utf8_lossy(&status_output.stderr)
    );
    let status: serde_json::Value =
        serde_json::from_slice(&status_output.stdout).expect("debug db status JSON");
    assert_eq!(status["stats"]["rag_queries"], 1);
    assert_eq!(status["stats"]["sessions"], 1);
    assert!(
        status["stats"]["chunks"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "agent rag query should index trace-derived chunks: {status}"
    );

    let search_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(db_path)
        .arg("--query")
        .arg("observation_received")
        .arg("--json")
        .output()
        .expect("arcw debug db search reads indexed RAG chunks");
    assert!(
        search_output.status.success(),
        "debug db search should find RAG chunks\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&search_output.stdout),
        String::from_utf8_lossy(&search_output.stderr)
    );
    let search: serde_json::Value =
        serde_json::from_slice(&search_output.stdout).expect("debug db search JSON");
    assert!(
        search["hits"]
            .as_array()
            .is_some_and(|hits| !hits.is_empty()),
        "agent rag query should create searchable RAG chunks: {search}"
    );

    let rag_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("rag")
        .arg("--path")
        .arg(db_path)
        .arg("--query-id")
        .arg(query_id)
        .arg("--json")
        .output()
        .expect("arcw debug db rag reads persisted RAG audit session");
    assert!(
        rag_output.status.success(),
        "debug db rag should find RAG session ownership\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rag_output.stdout),
        String::from_utf8_lossy(&rag_output.stderr)
    );
    let rag: serde_json::Value =
        serde_json::from_slice(&rag_output.stdout).expect("debug db rag JSON");
    let session_id = rag["session_id"].as_str().expect("RAG session id");
    assert_eq!(rag["run_id"], serde_json::Value::Null);

    let sessions_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("sessions")
        .arg("--path")
        .arg(db_path)
        .arg("--json")
        .output()
        .expect("arcw debug db sessions reads RAG query session");
    assert!(
        sessions_output.status.success(),
        "debug db sessions should list RAG query session\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&sessions_output.stdout),
        String::from_utf8_lossy(&sessions_output.stderr)
    );
    let sessions: serde_json::Value =
        serde_json::from_slice(&sessions_output.stdout).expect("debug db sessions JSON");
    assert_eq!(sessions["sessions"][0]["session_id"], session_id);
    assert_eq!(sessions["sessions"][0]["profile"], "rag");
    assert_eq!(sessions["sessions"][0]["transport"], "cli");
    assert_eq!(sessions["sessions"][0]["status"], "finished");
    assert_eq!(sessions["sessions"][0]["metadata"]["query_id"], query_id);
}

fn assert_agent_rag_query_trace_respects_privacy(trace_path: &Path) {
    let rag_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--trace")
        .arg(trace_path)
        .arg("--query")
        .arg("observation_received")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw agent rag query enforces privacy");
    assert!(
        rag_output.status.success(),
        "agent rag query with public privacy should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rag_output.stdout),
        String::from_utf8_lossy(&rag_output.stderr)
    );
    let pack: serde_json::Value =
        serde_json::from_slice(&rag_output.stdout).expect("RAG output is JSON");
    assert_eq!(pack["query"]["text"], "observation_received");
    assert_eq!(pack["items"].as_array().unwrap().len(), 0);
}

#[test]
fn graph_expansion_requires_a_matching_root_and_respects_depth() {
    use arcweft_debug_model::rag::{RagContextPack, SearchChannel};
    let source = workspace_path("samples/agent-script/native-choice-dispatch.arcw");
    let query = |text: &str, root: &str, depth: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["agent", "rag", "query", "--source"])
            .arg(&source)
            .args([
                "--query",
                text,
                "--root",
                root,
                "--graph-depth",
                depth,
                "--json",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<RagContextPack>(&output.stdout).unwrap()
    };
    let partial = query("choice.opening", "choice.opening.liste", "1");
    assert!(!partial.items.is_empty());
    for item in partial.items {
        assert!(item.channels.contains(&SearchChannel::Lexical));
        assert!(!item.channels.contains(&SearchChannel::ExactEntity));
        assert!(!item.channels.contains(&SearchChannel::Graph));
    }
    let absent = "absent_identifier_7835";
    assert!(query(absent, "choice.opening.liste", "1").items.is_empty());
    let exact = query(absent, "choice.opening.listen", "0");
    let [only] = exact.items.as_slice() else {
        panic!("one exact match at depth zero")
    };
    assert_eq!(
        only.channels,
        std::collections::BTreeSet::from([SearchChannel::ExactEntity])
    );
    let expanded = query(absent, "choice.opening.listen", "1");
    assert_eq!(expanded.items[0].chunk_id, only.chunk_id);
    assert!(
        expanded
            .items
            .iter()
            .skip(1)
            .any(|item| item.channels.contains(&SearchChannel::Graph))
    );
}

#[test]
fn indexing_identical_files_keeps_source_and_program_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("debug.sqlite3");
    let [a, b] = ["a.arcw", "b.arcw"].map(|name| {
        let file = dir.path().join(name);
        fs::write(
            &file,
            "pub fn common(x: i64) -> i64 { x }\nflow start() -> i64 { return common(1i64) }\n",
        )
        .unwrap();
        file
    });
    let index = |sources: &[&Path]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command
            .args(["agent", "rag", "index", "--changed", "--debug-db"])
            .arg(&db);
        for source in sources {
            command.arg("--source").arg(source);
        }
        let output = command.arg("--json").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let one = index(&[&a]);
    let other = index(&[&b]);
    let both = index(&[&a, &b]);
    for result in [&one, &other, &both] {
        assert_eq!(result["skipped_unchanged_chunks"], 0);
    }
    assert_ne!(one["program_hash"], other["program_hash"]);
    assert_ne!(one["program_hash"], both["program_hash"]);
    let repeated = index(&[&b, &a]);
    assert_eq!(repeated["program_hash"], both["program_hash"]);
    assert_eq!(repeated["indexed_chunks"], 0);
    assert_eq!(repeated["skipped_unchanged_chunks"], both["indexed_chunks"]);

    let store = DebugStore::open(&db).unwrap();
    for (result, count) in [(&one, 1), (&other, 1), (&both, 2)] {
        let hash = stable_hash(result["program_hash"].as_str().unwrap());
        let symbols = store.graph_symbols_for_program(&hash).unwrap();
        let edges = store.graph_edges_for_program(&hash).unwrap();
        let ids = symbols
            .iter()
            .map(|s| &s.symbol_id)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ids.len(), symbols.len());
        assert!(
            edges
                .iter()
                .all(|edge| ids.contains(&edge.from_symbol_id) && ids.contains(&edge.to_symbol_id))
        );
        let roots = edges
            .iter()
            .filter(|edge| edge.edge_kind == "contains_project_graph")
            .map(|edge| &edge.to_symbol_id)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(roots.len(), count);
        let callable_paths = symbols
            .iter()
            .filter(|s| s.qualified_name.as_deref() == Some("common"))
            .map(|s| s.source_path.as_ref().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(callable_paths.len(), count);
    }
}

#[test]
fn agent_rag_query_indexes_source_project_chunks() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let source_path = workspace_path("samples/agent-script/native-choice-dispatch.arcw");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--source")
        .arg(&source_path)
        .arg("--debug-db")
        .arg(&db_path)
        .arg("--query")
        .arg("choice.opening")
        .arg("--root")
        .arg("choice.opening.listen")
        .arg("--json")
        .output()
        .expect("arcw agent rag query indexes source");
    assert!(
        output.status.success(),
        "agent rag query should index source/project chunks\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let pack: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("source RAG output is JSON");
    assert_eq!(pack["query"]["text"], "choice.opening");
    let items = pack["items"].as_array().expect("items array");
    let selected = items
        .iter()
        .find(|item| {
            item["kind"] == "symbol"
                && item["entity_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&serde_json::json!("choice.opening.listen")))
        })
        .expect("rooted symbol");
    assert!(
        selected["channels"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("exact_entity"))
    );
    let search_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--query")
        .arg("choice.opening.listen")
        .arg("--json")
        .output()
        .expect("arcw debug db search reads source RAG chunks");
    assert!(
        search_output.status.success(),
        "debug db search should find source RAG chunks\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&search_output.stdout),
        String::from_utf8_lossy(&search_output.stderr)
    );
    let search: serde_json::Value =
        serde_json::from_slice(&search_output.stdout).expect("debug db search JSON");
    assert!(
        search["hits"].as_array().is_some_and(|hits| {
            hits.iter().any(|hit| {
                hit["source_kind"] == "symbol" && hit["chunk_id"] == selected["chunk_id"]
            })
        }),
        "debug db search should expose persisted project symbol chunks: {search}"
    );
    assert_debug_db_search_exposes_persisted_source_chunks(&db_path);

    assert_debug_db_rag_reads_source_project_chunks(&db_path, &pack);
}

fn assert_debug_db_search_exposes_persisted_source_chunks(db_path: &Path) {
    let search_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(db_path)
        .arg("--query")
        .arg("signal.set")
        .arg("--json")
        .output()
        .expect("arcw debug db search reads persisted source chunks");
    assert!(
        search_output.status.success(),
        "debug db search should find source RAG chunks\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&search_output.stdout),
        String::from_utf8_lossy(&search_output.stderr)
    );
    let search: serde_json::Value =
        serde_json::from_slice(&search_output.stdout).expect("debug db source search JSON");
    assert!(
        search["hits"].as_array().is_some_and(|hits| {
            hits.iter().any(|hit| {
                hit["source_kind"] == "source"
                    && hit["body"]
                        .as_str()
                        .is_some_and(|body| body.contains("signal.set"))
            })
        }),
        "debug db search should expose persisted source text chunks: {search}"
    );
}

fn assert_debug_db_rag_reads_source_project_chunks(db_path: &Path, pack: &serde_json::Value) {
    let rag_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("rag")
        .arg("--path")
        .arg(db_path)
        .arg("--query-id")
        .arg(
            pack["query"]["query_id"]
                .as_str()
                .expect("RAG pack has query id"),
        )
        .arg("--json")
        .output()
        .expect("arcw debug db rag reads persisted RAG audit");
    assert!(
        rag_output.status.success(),
        "debug db rag should read persisted RAG audit\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rag_output.stdout),
        String::from_utf8_lossy(&rag_output.stderr)
    );
    let rag: serde_json::Value =
        serde_json::from_slice(&rag_output.stdout).expect("debug db rag output is JSON");
    assert_eq!(rag["query_id"], pack["query"]["query_id"]);
    assert_eq!(rag["max_privacy"], "project");
    assert_eq!(rag["pack"]["query"]["text"], "choice.opening");
    assert!(
        rag["pack"]["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["kind"] == "symbol"
                    && item["entity_ids"].as_array().is_some_and(|ids| {
                        ids.contains(&serde_json::json!("choice.opening.listen"))
                    })
            })
        }),
        "debug db rag should reconstruct selected persisted RAG items: {rag}"
    );
    assert_agent_rag_explain_reads_source_project_chunks(db_path, pack);
    assert_agent_rag_context_read_reads_one_persisted_chunk(db_path, pack);
}

fn assert_agent_rag_explain_reads_source_project_chunks(db_path: &Path, pack: &serde_json::Value) {
    let explain_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("explain")
        .arg(
            pack["query"]["query_id"]
                .as_str()
                .expect("RAG pack has query id"),
        )
        .arg("--debug-db")
        .arg(db_path)
        .arg("--json")
        .output()
        .expect("arcw agent rag explain reads persisted RAG audit");
    assert!(
        explain_output.status.success(),
        "agent rag explain should read persisted audit\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&explain_output.stdout),
        String::from_utf8_lossy(&explain_output.stderr)
    );
    let explain: serde_json::Value =
        serde_json::from_slice(&explain_output.stdout).expect("agent rag explain output is JSON");

    assert_eq!(explain["query_id"], pack["query"]["query_id"]);
    assert_eq!(explain["query"]["text"], "choice.opening");
    assert_eq!(explain["max_privacy"], "project");
    assert_eq!(
        explain["item_count"].as_u64(),
        pack["items"].as_array().map(|items| items.len() as u64)
    );
    assert!(
        explain["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["kind"] == "symbol"
                    && item.get("body").is_none()
                    && item["entity_ids"].as_array().is_some_and(|ids| {
                        ids.contains(&serde_json::json!("choice.opening.listen"))
                    })
            })
        }),
        "agent rag explain should expose metadata without inlining bodies: {explain}"
    );
}

fn assert_agent_rag_context_read_reads_one_persisted_chunk(
    db_path: &Path,
    pack: &serde_json::Value,
) {
    let chunk_id = pack["items"]
        .as_array()
        .expect("RAG items")
        .iter()
        .find(|item| item["kind"] == "symbol")
        .and_then(|item| item["chunk_id"].as_str())
        .expect("symbol chunk id");
    let read_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("context-read")
        .arg(
            pack["query"]["query_id"]
                .as_str()
                .expect("RAG pack has query id"),
        )
        .arg(chunk_id)
        .arg("--debug-db")
        .arg(db_path)
        .arg("--max-bytes")
        .arg("48")
        .arg("--json")
        .output()
        .expect("arcw agent rag context-read reads one persisted chunk");
    assert!(
        read_output.status.success(),
        "agent rag context-read should read one persisted chunk\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&read_output.stdout),
        String::from_utf8_lossy(&read_output.stderr)
    );
    let read: serde_json::Value =
        serde_json::from_slice(&read_output.stdout).expect("agent rag context-read output is JSON");

    assert_eq!(read["query_id"], pack["query"]["query_id"]);
    assert_eq!(read["chunk_id"], chunk_id);
    assert_eq!(read["max_bytes"], 48);
    assert!(
        read["item"]["body"]
            .as_str()
            .is_some_and(|body| !body.is_empty() && body.len() <= 48),
        "agent rag context-read should return capped body: {read}"
    );
}

#[test]
fn agent_rag_query_indexes_multiple_sources() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let choice_source = workspace_path("samples/agent-script/native-choice-dispatch.arcw");
    let rich_text_source = workspace_path("samples/rich-text-showcase/src/main.arcw");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--source")
        .arg(&choice_source)
        .arg("--source")
        .arg(&rich_text_source)
        .arg("--debug-db")
        .arg(&db_path)
        .arg("--query")
        .arg("choice.opening rich_text")
        .arg("--limit")
        .arg("12")
        .arg("--json")
        .output()
        .expect("arcw agent rag query indexes multiple sources");
    assert!(
        output.status.success(),
        "agent rag query should index repeated --source inputs\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let pack: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("multi-source RAG output is JSON");
    assert_eq!(pack["query"]["text"], "choice.opening rich_text");
    assert!(
        pack["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["source_anchor"]["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("rich-text-showcase/src/main.arcw"))
            })
        }),
        "multi-source RAG should namespace source/project chunks by source input: {pack}"
    );
    assert_debug_db_graph_reports_multi_source_program_root(&db_path, &pack);
    assert_debug_db_rag_query_uses_program_summary(
        &db_path,
        pack["query"]["program_hash"].as_str().unwrap(),
    );

    for query in ["choice.opening.listen", "flow.rich_text_showcase"] {
        let search_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("debug")
            .arg("db")
            .arg("search")
            .arg("--path")
            .arg(&db_path)
            .arg("--query")
            .arg(query)
            .arg("--json")
            .output()
            .expect("arcw debug db search reads multi-source RAG chunks");
        assert!(
            search_output.status.success(),
            "debug db search should find multi-source RAG chunks for {query}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&search_output.stdout),
            String::from_utf8_lossy(&search_output.stderr)
        );
        let search: serde_json::Value =
            serde_json::from_slice(&search_output.stdout).expect("multi-source search JSON");
        assert!(
            search["hits"].as_array().is_some_and(|hits| {
                hits.iter().any(|hit| {
                    let Some(body) = hit["body"]
                        .as_str()
                        .and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok())
                    else {
                        return false;
                    };
                    hit["source_kind"] == "symbol"
                        && body["kind"] == "project_entity"
                        && body["public_id"] == query
                        && body["identity"].as_str().is_some_and(|id| !id.is_empty())
                        && hit["chunk_id"].as_str().is_some_and(|id| !id.is_empty())
                })
            }),
            "debug db search should expose persisted project symbol chunks for {query}: {search}"
        );
    }
}

fn assert_debug_db_graph_reports_multi_source_program_root(
    db_path: &Path,
    pack: &serde_json::Value,
) {
    let graph_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("graph")
        .arg("--path")
        .arg(db_path)
        .arg("--program-hash")
        .arg(
            pack["query"]["program_hash"]
                .as_str()
                .expect("program hash"),
        )
        .arg("--json")
        .output()
        .expect("arcw debug db graph reads multi-source graph");
    assert!(
        graph_output.status.success(),
        "debug db graph should read multi-source graph\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&graph_output.stdout),
        String::from_utf8_lossy(&graph_output.stderr)
    );
    let graph: serde_json::Value =
        serde_json::from_slice(&graph_output.stdout).expect("multi-source graph JSON");
    let symbols = graph["symbols"].as_array().expect("graph symbols");
    let edges = graph["edges"].as_array().expect("graph edges");

    let program = symbols
        .iter()
        .find(|symbol| symbol["kind"] == "program")
        .expect("multi-source graph should expose a combined program root");
    assert_eq!(program["metadata"]["source_count"], serde_json::json!(2));
    assert!(
        program["metadata"]["candidate_chunk_count"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "combined program root should summarize indexed RAG chunks: {graph}"
    );
    assert!(
        program["metadata"]["source_byte_count"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "combined program root should summarize indexed source bytes: {graph}"
    );
    assert!(
        program["metadata"]["source_graph_symbol_count"]
            .as_u64()
            .is_some_and(|count| count >= 2),
        "combined program root should summarize source graph symbols: {graph}"
    );
    assert!(
        program["metadata"]["source_graph_edge_count"]
            .as_u64()
            .is_some_and(|count| count >= 2),
        "combined program root should summarize source graph edges: {graph}"
    );
    assert_eq!(
        program["metadata"]["source_graph_symbol_kinds"]["source_file"],
        serde_json::json!(2),
        "combined program root should summarize graph symbol kinds: {graph}"
    );
    assert_eq!(
        program["metadata"]["source_graph_edge_kinds"]["contains_project_graph"],
        serde_json::json!(2),
        "combined program root should summarize graph edge kinds: {graph}"
    );
    assert_eq!(
        symbols
            .iter()
            .filter(|symbol| symbol["kind"] == "source_file")
            .count(),
        2,
        "multi-source graph should expose both source-file symbols: {graph}"
    );
    assert_eq!(
        edges
            .iter()
            .filter(|edge| edge["edge_kind"] == "contains_source_file")
            .count(),
        2,
        "multi-source graph should connect program root to both source files: {graph}"
    );
    assert_eq!(
        edges
            .iter()
            .filter(|edge| edge["edge_kind"] == "contains_project_graph")
            .count(),
        2,
        "multi-source graph should connect both source files to project graph slices: {graph}"
    );
}

fn assert_debug_db_rag_query_uses_program_summary(db_path: &Path, program_hash: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--debug-db")
        .arg(db_path)
        .arg("--query")
        .arg("program_rag_index")
        .arg("--limit")
        .arg("4")
        .arg("--json")
        .output()
        .expect("arcw agent rag query reads persisted program RAG summary");
    assert!(
        output.status.success(),
        "agent rag query should read persisted program RAG summary\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let pack: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("program summary RAG query JSON");
    let mut summaries = pack["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "graph_summary")
        .filter_map(|item| serde_json::from_str::<serde_json::Value>(item["body"].as_str()?).ok())
        .filter(|body| body["kind"] == "program_rag_index" && body["program_hash"] == program_hash);
    let summary = summaries.next().expect("persisted program graph summary");
    assert!(summaries.next().is_none());
    assert_eq!(summary["schema_version"], 1);
    assert_eq!(summary["kind"], "program_rag_index");
    assert_eq!(summary["program_hash"], program_hash);
    let sources = summary["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    let counts = &summary["counts"];
    assert_eq!(counts["sources"], sources.len());
    for (total, field) in [
        ("source_graph_symbol_kinds", "graph_symbol_kinds"),
        ("source_graph_edge_kinds", "graph_edge_kinds"),
    ] {
        let mut by_kind = std::collections::BTreeMap::<&str, u64>::new();
        for source in sources {
            for (kind, count) in source[field].as_object().unwrap() {
                *by_kind.entry(kind).or_default() += count.as_u64().unwrap();
            }
        }
        assert_eq!(counts[total], serde_json::to_value(by_kind).unwrap());
    }
    assert_eq!(counts["source_graph_symbol_kinds"]["source_file"], 2);
    assert_eq!(counts["source_graph_edge_kinds"]["choice_option_goto"], 2);
    assert_eq!(counts["dynamic_control_flows"], 1);
    for source in sources {
        let project = &source["project_summary"]["metadata"]["project_summary"];
        for (total, kinds) in [
            ("entity_count", "entity_kind_counts"),
            ("relation_count", "relation_kind_counts"),
            ("dependency_edge_count", "dependency_edge_kind_counts"),
        ] {
            let sum = project[kinds]
                .as_object()
                .unwrap()
                .values()
                .map(|value| value.as_u64().unwrap())
                .sum::<u64>();
            assert_eq!(project[total], sum);
        }
        let flows = source["flow_control_symbols"].as_array().unwrap();
        assert_eq!(source["flow_control_counts"]["symbol_count"], flows.len());
        assert_eq!(project["dynamic_control_flow_count"], flows.len());
        if source["path"]
            .as_str()
            .unwrap()
            .ends_with("native-choice-dispatch.arcw")
        {
            assert_eq!(flows.len(), 1);
            assert_eq!(flows[0]["public_id"], "flow.opening");
            assert_eq!(flows[0]["flow_control"]["branch_count"], 1);
            assert_eq!(project["entity_kind_counts"]["choice_option"], 2);
        } else {
            assert!(
                source["path"]
                    .as_str()
                    .unwrap()
                    .ends_with("rich-text-showcase/src/main.arcw")
            );
            assert!(flows.is_empty());
        }
    }
}

#[test]
fn agent_rag_query_indexes_source_directories() {
    let directory_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--source")
        .arg(workspace_path("samples/agent-script"))
        .arg("--query")
        .arg("signal.current_flow")
        .arg("--root")
        .arg("signal.current_flow")
        .arg("--json")
        .output()
        .expect("arcw agent rag query indexes a source directory");
    assert!(
        directory_output.status.success(),
        "agent rag query should index .arcw files under a source directory\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&directory_output.stdout),
        String::from_utf8_lossy(&directory_output.stderr)
    );
    let directory_pack: serde_json::Value =
        serde_json::from_slice(&directory_output.stdout).expect("directory RAG output is JSON");
    assert!(
        directory_pack["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["kind"] == "symbol"
                    && item["entity_ids"]
                        .as_array()
                        .is_some_and(|ids| ids.contains(&serde_json::json!("signal.current_flow")))
                    && item["source_anchor"]["path"]
                        .as_str()
                        .is_some_and(|path| path.ends_with("native-project-index.arcw"))
            })
        }),
        "directory source RAG should expand .arcw files and return rooted symbols: {directory_pack}"
    );
}

#[test]
fn debug_db_sessions_reports_persisted_product_sessions() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("open debug sessions database");
    let session_id = SessionId::new("session.product").expect("session id");
    let mut metadata = BTreeMap::new();
    metadata.insert("target".to_owned(), serde_json::json!("native-player"));
    metadata.extend(project_shape_metadata(2, 3, 2, 1));
    store
        .upsert_session(&DebugSession {
            session_id: session_id.clone(),
            program_hash: None,
            profile: "developer".to_owned(),
            transport: "native".to_owned(),
            started_unix_ms: 10,
            ended_unix_ms: None,
            status: DebugSessionStatus::Running,
            metadata,
        })
        .expect("seed session");
    let mut finished_metadata = BTreeMap::new();
    finished_metadata.insert("outcome".to_owned(), serde_json::json!("done"));
    finished_metadata.extend(project_shape_metadata(2, 3, 2, 1));
    store
        .finish_session(
            &session_id,
            DebugSessionStatus::Finished,
            25,
            &finished_metadata,
        )
        .expect("finish session");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("sessions")
        .arg("--path")
        .arg(&db_path)
        .arg("--limit")
        .arg("4")
        .arg("--json")
        .output()
        .expect("arcw debug db sessions runs");
    assert!(
        output.status.success(),
        "debug db sessions should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db sessions output is JSON");

    assert_eq!(report["limit"], 4);
    assert_eq!(report["max_privacy"], "project");
    assert_eq!(report["sessions"][0]["session_id"], "session.product");
    assert_eq!(report["sessions"][0]["profile"], "developer");
    assert_eq!(report["sessions"][0]["transport"], "native");
    assert_eq!(report["sessions"][0]["status"], "finished");
    assert_eq!(report["sessions"][0]["ended_unix_ms"], 25);
    assert_eq!(report["sessions"][0]["metadata"]["outcome"], "done");
    assert_eq!(report["sessions"][0]["project"]["entity_count"], 2);
    assert_eq!(
        report["sessions"][0]["project"]["entity_kind_counts"]["flow"],
        2
    );
    assert_eq!(report["sessions"][0]["project"]["graph_symbol_count"], 3);
    assert_eq!(report["sessions"][0]["project"]["graph_edge_count"], 2);
    assert_eq!(
        report["sessions"][0]["project"]["graph_summary_symbol_id"],
        "project:summary"
    );
    assert_eq!(
        report["sessions"][0]["project"]["project_summary"]["agent_action_count"],
        1
    );

    assert_debug_db_sessions_public_privacy(&db_path);
}

fn assert_debug_db_sessions_public_privacy(db_path: &Path) {
    let public_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("sessions")
        .arg("--path")
        .arg(db_path)
        .arg("--limit")
        .arg("4")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw debug db sessions public runs");
    assert!(
        public_output.status.success(),
        "debug db sessions public should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&public_output.stdout),
        String::from_utf8_lossy(&public_output.stderr)
    );
    let public_report: serde_json::Value = serde_json::from_slice(&public_output.stdout)
        .expect("debug db sessions public output is JSON");
    assert_eq!(public_report["max_privacy"], "public");
    assert_eq!(
        public_report["sessions"][0]["session_id"],
        "session.product"
    );
    assert!(public_report["sessions"][0]["project"].is_null());
    assert_eq!(
        public_report["sessions"][0]["metadata"]
            .as_object()
            .map(serde_json::Map::len),
        Some(0),
        "project-private session metadata should be omitted at public ceiling"
    );
}

fn project_shape_metadata(
    entity_count: u64,
    graph_symbol_count: u64,
    graph_edge_count: u64,
    agent_action_count: u64,
) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([
        (
            "project_entities".to_owned(),
            serde_json::json!({
                "count": entity_count,
                "kind_counts": { "flow": entity_count }
            }),
        ),
        (
            "project_graph".to_owned(),
            serde_json::json!({
                "symbol_count": graph_symbol_count,
                "edge_count": graph_edge_count,
                "summary_symbol_id": "project:summary",
                "symbol_kind_counts": {
                    "project_summary": 1,
                    "flow": graph_symbol_count.saturating_sub(1)
                },
                "edge_kind_counts": { "contains_entity": graph_edge_count },
                "project_summary": {
                    "entity_count": entity_count,
                    "relation_count": graph_edge_count,
                    "agent_action_count": agent_action_count,
                    "dynamic_control_flow_count": 0
                }
            }),
        ),
    ])
}

#[test]
fn debug_db_close_stale_sessions_abandons_old_running_sessions() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("open debug sessions database");
    let old = SessionId::new("session.old-running").expect("old session id");
    let fresh = SessionId::new("session.fresh-running").expect("fresh session id");
    store
        .start_session(&old, None, "developer", "cli", 0)
        .expect("seed old running session");
    store
        .start_session(&fresh, None, "developer", "cli", i64::MAX / 2)
        .expect("seed fresh running session");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("close-stale-sessions")
        .arg("--path")
        .arg(&db_path)
        .arg("--stale-after")
        .arg("1ms")
        .arg("--reason")
        .arg("test-stale-close")
        .arg("--json")
        .output()
        .expect("arcw debug db close-stale-sessions runs");
    assert!(
        output.status.success(),
        "debug db close-stale-sessions should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .expect("debug db close-stale-sessions output is JSON");
    assert_eq!(report["dry_run"], false);
    assert_eq!(report["matched_sessions"].as_array().map(Vec::len), Some(1));
    assert_eq!(report["closed_sessions"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        report["closed_sessions"][0]["session_id"],
        "session.old-running"
    );
    assert_eq!(report["closed_sessions"][0]["status"], "abandoned");
    assert_eq!(
        report["closed_sessions"][0]["metadata"]["lifecycle_policy"]["reason"],
        "test-stale-close"
    );

    let old_session = store
        .session(&old)
        .expect("read old session")
        .expect("old session exists");
    assert_eq!(old_session.status, DebugSessionStatus::Abandoned);
    let fresh_session = store
        .session(&fresh)
        .expect("read fresh session")
        .expect("fresh session exists");
    assert_eq!(fresh_session.status, DebugSessionStatus::Running);
}

#[test]
fn debug_db_timeline_reports_privacy_filtered_events() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let mut store = DebugStore::open(&db_path).expect("open debug timeline database");
    let session_id = SessionId::new("session.timeline.cli").expect("session id");
    store
        .start_session(&session_id, None, "developer", "cli", 0)
        .expect("seed timeline session");
    for (sequence, privacy, message) in [
        (1, "secret", "hidden event"),
        (2, "public", "visible event"),
    ] {
        store
            .append(&DebugEvent {
                schema_version: 1,
                session_id: session_id.clone(),
                run_id: None,
                sequence,
                tick: Some(sequence + 10),
                kind: DebugEventKind::Diagnostic,
                payload: serde_json::json!({
                    "privacy_class": privacy,
                    "message": message,
                }),
                created_unix_ms: i64::try_from(sequence).expect("sequence fits i64"),
            })
            .expect("seed timeline event");
    }

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("timeline")
        .arg("--path")
        .arg(&db_path)
        .arg("--session-id")
        .arg(session_id.as_str())
        .arg("--limit")
        .arg("1")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw debug db timeline runs");
    assert!(
        output.status.success(),
        "debug db timeline should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db timeline output is JSON");

    assert_eq!(report["session_id"], "session.timeline.cli");
    assert_eq!(report["limit"], 1);
    assert_eq!(report["max_privacy"], "public");
    let events = report["events"].as_array().expect("events array");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["sequence"], 2);
    assert_eq!(events[0]["kind"], "diagnostic");
    assert_eq!(events[0]["privacy"], "public");
    assert_eq!(events[0]["payload"]["message"], "visible event");
}

#[test]
fn debug_db_repl_cells_reports_persisted_cells() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("open debug repl cells database");
    let session_id = SessionId::new("session.repl.cli").expect("session id");
    store
        .start_session(&session_id, None, "repl", "cli", 0)
        .expect("seed REPL session");
    for (ordinal, source) in [(1, "let observed = observe()"), (2, ":bindings")] {
        store
            .upsert_repl_cell(&DebugReplCell {
                cell_id: format!("repl:{}:{ordinal}", session_id.as_str()),
                session_id: session_id.clone(),
                run_id: None,
                ordinal,
                source: source.to_owned(),
                source_hash: StableHash::new(format!("blake3:repl-cell-{ordinal}"))
                    .expect("source hash"),
                status: "ok".to_owned(),
                inferred_type: None,
                display: Some(serde_json::json!({ "ordinal": ordinal })),
                partially_effectful: ordinal == 1,
                diagnostic_ids: vec![format!("diag.{ordinal}")],
                created_unix_ms: ordinal,
            })
            .expect("seed REPL cell");
    }

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("repl-cells")
        .arg("--path")
        .arg(&db_path)
        .arg("--session-id")
        .arg(session_id.as_str())
        .arg("--limit")
        .arg("1")
        .arg("--json")
        .output()
        .expect("arcw debug db repl-cells runs");
    assert!(
        output.status.success(),
        "debug db repl-cells should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db repl-cells output is JSON");

    assert_eq!(report["session_id"], "session.repl.cli");
    assert_eq!(report["limit"], 1);
    let cells = report["cells"].as_array().expect("cells array");
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0]["cell_id"], "repl:session.repl.cli:1");
    assert_eq!(cells[0]["ordinal"], 1);
    assert_eq!(cells[0]["source"], "let observed = observe()");
    assert_eq!(cells[0]["status"], "ok");
    assert_eq!(cells[0]["display"]["ordinal"], 1);
    assert_eq!(cells[0]["partially_effectful"], true);
    assert_eq!(cells[0]["diagnostic_ids"][0], "diag.1");
}

#[test]
fn debug_db_vacuum_reports_page_counts() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("vacuum")
        .arg("--path")
        .arg(&db_path)
        .arg("--json")
        .output()
        .expect("arcw debug db vacuum runs");
    assert!(
        output.status.success(),
        "debug db vacuum should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db vacuum output is JSON");

    assert_eq!(report["path"], db_path.display().to_string());
    assert!(report["page_count_before"].as_u64().expect("page count") > 0);
    assert!(report["page_count_after"].as_u64().expect("page count") > 0);
    assert!(
        report["freelist_count_after"]
            .as_u64()
            .expect("freelist after")
            <= report["freelist_count_before"]
                .as_u64()
                .expect("freelist before")
    );
}

#[test]
fn debug_db_prune_removes_rows_older_than_duration() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_prune_db(&db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("prune")
        .arg("--path")
        .arg(&db_path)
        .arg("--older-than")
        .arg("1d")
        .arg("--json")
        .output()
        .expect("arcw debug db prune runs");
    assert!(
        output.status.success(),
        "debug db prune should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db prune output is JSON");

    assert_eq!(report["path"], db_path.display().to_string());
    assert_eq!(report["older_than_millis"], 86_400_000);
    assert_eq!(report["deleted"]["sessions"], 1);
    assert_eq!(report["deleted"]["chunks"], 1);
    assert_eq!(report["deleted"]["programs"], 1);
    assert_eq!(report["stats_after"]["sessions"], 1);
    assert_eq!(report["stats_after"]["chunks"], 1);
    assert_eq!(report["stats_after"]["programs"], 1);

    let store = DebugStore::open(&db_path).expect("open pruned debug db");
    let hits = store
        .lexical_search_with_max_privacy("retention", 10, PrivacyClass::Project)
        .expect("search pruned chunks");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].hit.chunk_id.as_str(), "chunk:new-retention");
}

#[test]
fn debug_db_search_filters_chunks_by_privacy() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--query")
        .arg("opening")
        .arg("--limit")
        .arg("4")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw debug db search runs");
    assert!(
        output.status.success(),
        "debug db search should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db search output is JSON");

    assert_eq!(report["query"], "opening");
    assert_eq!(report["max_privacy"], "public");
    let hits = report["hits"].as_array().expect("hits array");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["chunk_id"], "chunk:public-opening");
    assert_eq!(hits[0]["privacy"], "public");
    assert_eq!(hits[0]["channel"], "lexical");
}

#[test]
fn debug_db_search_vector_filters_chunks_by_privacy() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--query-vector")
        .arg("1.0,0.0")
        .arg("--model-id")
        .arg("fixture")
        .arg("--model-revision")
        .arg("1")
        .arg("--limit")
        .arg("1")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw debug db vector search runs");
    assert!(
        output.status.success(),
        "debug db vector search should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db vector search output is JSON");

    assert_eq!(report["query"], serde_json::Value::Null);
    assert_eq!(report["query_vector_dimensions"], 2);
    assert_eq!(report["model"]["model_id"], "fixture");
    assert_eq!(report["model"]["model_revision"], "1");
    assert_eq!(report["model"]["dimensions"], 2);
    assert_eq!(report["max_privacy"], "public");
    let hits = report["hits"].as_array().expect("hits array");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["chunk_id"], "chunk:public-opening");
    assert_eq!(hits[0]["privacy"], "public");
    assert_eq!(hits[0]["channel"], "vector");
}

#[test]
fn debug_db_embed_indexes_privacy_filtered_local_hash_embeddings() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_embed_db(&db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("embed")
        .arg("--path")
        .arg(&db_path)
        .arg("--model-id")
        .arg("fixture-local-hash")
        .arg("--model-revision")
        .arg("1")
        .arg("--dimensions")
        .arg("8")
        .arg("--max-privacy")
        .arg("sensitive")
        .arg("--json")
        .output()
        .expect("arcw debug db embed runs");
    assert!(
        output.status.success(),
        "debug db embed should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db embed output is JSON");

    assert_eq!(report["provider"], "local_hash");
    assert_eq!(report["scope"], "local");
    assert_eq!(report["model"]["model_id"], "fixture-local-hash");
    assert_eq!(report["model"]["model_revision"], "1");
    assert_eq!(report["model"]["dimensions"], 8);
    assert_eq!(report["max_privacy"], "sensitive");
    assert_eq!(report["input_chunks"], 3);
    assert_eq!(report["embedded_chunks"], 3);
    assert_eq!(report["skipped_chunks"], 1);
    assert_eq!(report["stats_after"]["embeddings"], 3);
    let embedded = report["embedded_chunk_ids"]
        .as_array()
        .expect("embedded chunk ids");
    assert_eq!(embedded.len(), 3);
    assert!(embedded.contains(&serde_json::json!("chunk:embed-public")));
    assert!(embedded.contains(&serde_json::json!("chunk:embed-project")));
    assert!(embedded.contains(&serde_json::json!("chunk:embed-sensitive")));
    assert!(!embedded.contains(&serde_json::json!("chunk:embed-secret")));

    let store = DebugStore::open(&db_path).expect("open embedded debug db");
    let embeddings = store
        .load_embeddings(&EmbeddingModelDescriptor {
            model_id: "fixture-local-hash".to_owned(),
            model_revision: "1".to_owned(),
            dimensions: 8,
        })
        .expect("load local hash embeddings");
    assert_eq!(embeddings.len(), 3);
    assert!(
        embeddings
            .iter()
            .all(|embedding| embedding.values.len() == 8
                && embedding.values.iter().all(|value| value.is_finite()))
    );
    assert!(
        embeddings
            .iter()
            .all(|embedding| embedding.chunk_id.as_str() != "chunk:embed-secret")
    );
}

#[test]
fn debug_db_embed_records_remote_provider_unavailable_diagnostic() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_embed_db(&db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("embed")
        .arg("--path")
        .arg(&db_path)
        .arg("--provider")
        .arg("remote")
        .arg("--model-id")
        .arg("fixture-remote")
        .arg("--model-revision")
        .arg("2026-06-20")
        .arg("--dimensions")
        .arg("8")
        .arg("--max-privacy")
        .arg("secret")
        .arg("--json")
        .output()
        .expect("arcw debug db remote embed runs");
    assert_eq!(output.status.code(), Some(1), "{output:?}");

    let diagnostic_report = debug_db_search_json(
        &db_path,
        "--diagnostic-query",
        "AGENT_DEBUG_EMBEDDING_PROVIDER_UNAVAILABLE",
        "project",
    );
    let hits = diagnostic_report["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["channel"], "diagnostics");
    assert_eq!(hits[0]["source_kind"], "diagnostic");
    let store = DebugStore::open(&db_path).expect("open remote embed debug db");
    let embeddings = store
        .load_embeddings(&EmbeddingModelDescriptor {
            model_id: "fixture-remote".to_owned(),
            model_revision: "2026-06-20".to_owned(),
            dimensions: 8,
        })
        .expect("load remote embeddings");
    assert!(
        embeddings.is_empty(),
        "remote provider failure must not synthesize stored embeddings"
    );
}

#[test]
fn debug_db_embed_remote_command_indexes_provider_vectors() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_embed_db(&db_path);
    let (remote_command, remote_args) = write_remote_embedding_fixture_provider(
        db_dir.path(),
        r#"{"embeddings":[{"chunk_id":"chunk:embed-public","values":[1.0,0.0,0.0,0.0]},{"chunk_id":"chunk:embed-project","values":[0.0,2.0,0.0,0.0]}]}"#,
    );

    let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
    command
        .arg("debug")
        .arg("db")
        .arg("embed")
        .arg("--path")
        .arg(&db_path)
        .arg("--provider")
        .arg("remote")
        .arg("--remote-command")
        .arg(remote_command)
        .arg("--model-id")
        .arg("fixture-remote")
        .arg("--model-revision")
        .arg("2026-06-20")
        .arg("--dimensions")
        .arg("4")
        .arg("--max-privacy")
        .arg("secret")
        .arg("--json");
    for remote_arg in remote_args {
        command.arg("--remote-arg").arg(remote_arg);
    }
    let output = command.output().expect("arcw debug db remote embed runs");
    assert!(
        output.status.success(),
        "remote command embed should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db remote embed output is JSON");

    assert_eq!(report["provider"], "remote");
    assert_eq!(report["scope"], "remote");
    assert_eq!(report["input_chunks"], 2);
    assert_eq!(report["embedded_chunks"], 2);
    assert_eq!(report["skipped_chunks"], 2);
    assert_eq!(report["stats_after"]["embeddings"], 2);
    let embedded = report["embedded_chunk_ids"]
        .as_array()
        .expect("embedded chunk ids");
    assert!(embedded.contains(&serde_json::json!("chunk:embed-public")));
    assert!(embedded.contains(&serde_json::json!("chunk:embed-project")));
    assert!(!embedded.contains(&serde_json::json!("chunk:embed-sensitive")));
    assert!(!embedded.contains(&serde_json::json!("chunk:embed-secret")));

    let store = DebugStore::open(&db_path).expect("open remote command debug db");
    let embeddings = store
        .load_embeddings(&EmbeddingModelDescriptor {
            model_id: "fixture-remote".to_owned(),
            model_revision: "2026-06-20".to_owned(),
            dimensions: 4,
        })
        .expect("load remote command embeddings");
    assert_eq!(embeddings.len(), 2);
    assert!(
        embeddings.iter().all(
            |embedding| embedding.chunk_id.as_str() != "chunk:embed-sensitive"
                && embedding.chunk_id.as_str() != "chunk:embed-secret"
        )
    );
}

fn write_remote_embedding_fixture_provider(dir: &Path, response: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        let script = dir.join("provider.cmd");
        fs::write(
            &script,
            format!("@echo off\r\nmore >NUL\r\necho {response}\r\n"),
        )
        .expect("write remote embedding fixture provider cmd");
        (
            "cmd".to_owned(),
            vec!["/C".to_owned(), script.display().to_string()],
        )
    } else {
        let script = dir.join("provider.sh");
        fs::write(
            &script,
            format!("cat >/dev/null\nprintf '%s\\n' '{response}'\n"),
        )
        .expect("write remote embedding fixture provider shell");
        ("sh".to_owned(), vec![script.display().to_string()])
    }
}

#[test]
fn agent_rag_query_uses_local_embedding_debug_db_channel() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_embed_db(&db_path);

    let embed_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("embed")
        .arg("--path")
        .arg(&db_path)
        .arg("--model-id")
        .arg("fixture-local-hash")
        .arg("--model-revision")
        .arg("1")
        .arg("--dimensions")
        .arg("8")
        .arg("--max-privacy")
        .arg("sensitive")
        .arg("--json")
        .output()
        .expect("arcw debug db embed runs");
    assert!(
        embed_output.status.success(),
        "debug db embed should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&embed_output.stdout),
        String::from_utf8_lossy(&embed_output.stderr)
    );

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--debug-db")
        .arg(&db_path)
        .arg("--query")
        .arg("sensitive embedding body")
        .arg("--local-embedding")
        .arg("--local-embedding-model-id")
        .arg("fixture-local-hash")
        .arg("--local-embedding-model-revision")
        .arg("1")
        .arg("--local-embedding-dimensions")
        .arg("8")
        .arg("--max-privacy")
        .arg("sensitive")
        .arg("--limit")
        .arg("2")
        .arg("--json")
        .output()
        .expect("arcw agent rag query local embedding runs");
    assert!(
        output.status.success(),
        "agent rag query should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let pack: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent rag query output is JSON");
    let items = pack["items"].as_array().expect("rag items");
    assert!(
        items
            .iter()
            .any(|item| item["chunk_id"] == "chunk:embed-sensitive"
                && item["channels"]
                    .as_array()
                    .is_some_and(|channels| channels.contains(&serde_json::json!("vector")))),
        "expected sensitive chunk to include vector channel: {pack}"
    );
}

#[test]
fn agent_rag_query_records_local_embedding_fallback_diagnostic() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_embed_db(&db_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--debug-db")
        .arg(&db_path)
        .arg("--query")
        .arg("public embedding body")
        .arg("--local-embedding")
        .arg("--local-embedding-model-id")
        .arg("fixture-local-hash")
        .arg("--local-embedding-model-revision")
        .arg("1")
        .arg("--local-embedding-dimensions")
        .arg("8")
        .arg("--max-privacy")
        .arg("project")
        .arg("--limit")
        .arg("2")
        .arg("--json")
        .output()
        .expect("arcw agent rag query local embedding fallback runs");
    assert!(
        output.status.success(),
        "agent rag query should succeed with fallback\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let diagnostic_report = debug_db_search_json(
        &db_path,
        "--diagnostic-query",
        "AGENT_RAG_EMBEDDING_FALLBACK",
        "project",
    );
    let hits = diagnostic_report["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["channel"], "diagnostics");
    assert_eq!(hits[0]["source_kind"], "diagnostic");
    assert_eq!(hits[0]["diagnostic_code"], "AGENT_RAG_EMBEDDING_FALLBACK");
    let pack: arcweft_debug_model::rag::RagContextPack =
        serde_json::from_slice(&output.stdout).unwrap();
    let lexical = pack
        .items
        .iter()
        .find(|item| item.chunk_id.as_str() == "chunk:embed-public")
        .expect("the matching public chunk is still selected");
    assert!(
        lexical
            .channels
            .contains(&arcweft_debug_model::rag::SearchChannel::Lexical)
    );
    assert!(
        !lexical
            .channels
            .contains(&arcweft_debug_model::rag::SearchChannel::Vector)
    );
}

#[test]
fn debug_db_search_history_filters_chunks_by_privacy() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);

    let public_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--history-query")
        .arg("opening")
        .arg("--limit")
        .arg("1")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw debug db history search public runs");
    assert!(public_output.status.success());
    let public_report: serde_json::Value =
        serde_json::from_slice(&public_output.stdout).expect("history public output is JSON");
    assert_eq!(public_report["hits"].as_array().map(Vec::len), Some(0));

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--history-query")
        .arg("opening")
        .arg("--limit")
        .arg("1")
        .arg("--max-privacy")
        .arg("project")
        .arg("--json")
        .output()
        .expect("arcw debug db history search runs");
    assert!(
        output.status.success(),
        "debug db history search should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db history search output is JSON");

    assert_eq!(report["history_query"], "opening");
    assert_eq!(report["max_privacy"], "project");
    let hits = report["hits"].as_array().expect("hits array");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["chunk_id"], "history:history:opening-fix");
    assert_eq!(hits[0]["privacy"], "project");
    assert_eq!(hits[0]["channel"], "history");
}

#[test]
fn debug_db_search_diagnostics_and_tests_filter_by_privacy() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);

    assert_debug_db_search_empty(&db_path, "--diagnostic-query", "glyph_wobble", "public");
    let diagnostic_report =
        debug_db_search_json(&db_path, "--diagnostic-query", "glyph_wobble", "project");
    assert_eq!(diagnostic_report["diagnostic_query"], "glyph_wobble");
    assert_debug_db_search_single_hit(
        &diagnostic_report,
        "diagnostic:diag:missing-shader",
        "diagnostics",
        "diagnostic",
    );

    assert_debug_db_search_empty(
        &db_path,
        "--test-query",
        "rich-text-visual-regression",
        "public",
    );
    let test_report = debug_db_search_json(
        &db_path,
        "--test-query",
        "rich-text-visual-regression",
        "project",
    );
    assert_eq!(test_report["test_query"], "rich-text-visual-regression");
    assert_debug_db_search_single_hit(
        &test_report,
        "test_result:test:visual-regression",
        "diagnostics",
        "test_result",
    );
}

fn debug_db_search_json(
    db_path: &Path,
    selector: &str,
    query: &str,
    max_privacy: &str,
) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(db_path)
        .arg(selector)
        .arg(query)
        .arg("--limit")
        .arg("1")
        .arg("--max-privacy")
        .arg(max_privacy)
        .arg("--json")
        .output()
        .unwrap_or_else(|error| panic!("arcw debug db search runs: {error}"));
    assert!(
        output.status.success(),
        "debug db search should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("debug db search output is JSON")
}

fn assert_debug_db_search_empty(db_path: &Path, selector: &str, query: &str, max_privacy: &str) {
    let report = debug_db_search_json(db_path, selector, query, max_privacy);
    assert_eq!(report["hits"].as_array().map(Vec::len), Some(0));
}

fn assert_debug_db_search_single_hit(
    report: &serde_json::Value,
    chunk_id: &str,
    channel: &str,
    source_kind: &str,
) {
    let hits = report["hits"].as_array().expect("hits array");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["chunk_id"], chunk_id);
    assert_eq!(hits[0]["channel"], channel);
    assert_eq!(hits[0]["source_kind"], source_kind);
}

#[test]
fn debug_db_search_graph_filters_chunks_by_privacy() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);

    let public_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--graph-query")
        .arg("opening")
        .arg("--limit")
        .arg("1")
        .arg("--max-privacy")
        .arg("public")
        .arg("--json")
        .output()
        .expect("arcw debug db graph search public runs");
    assert!(public_output.status.success());
    let public_report: serde_json::Value =
        serde_json::from_slice(&public_output.stdout).expect("graph public output is JSON");
    assert_eq!(public_report["hits"].as_array().map(Vec::len), Some(0));

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--graph-query")
        .arg("opening")
        .arg("--limit")
        .arg("1")
        .arg("--max-privacy")
        .arg("project")
        .arg("--json")
        .output()
        .expect("arcw debug db graph search runs");
    assert!(
        output.status.success(),
        "debug db graph search should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("debug db graph search output is JSON");

    assert_eq!(report["graph_query"], "opening");
    assert_eq!(report["max_privacy"], "project");
    let hits = report["hits"].as_array().expect("hits array");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["graph_edge"]["edge_kind"], "offers_choice");
    assert_eq!(hits[0]["graph_edge"]["distance"], 1);
    assert_eq!(hits[0]["privacy"], "project");
    assert_eq!(hits[0]["channel"], "graph");
    assert_eq!(hits[0]["source_kind"], "graph_edge");

    let expanded_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("debug")
        .arg("db")
        .arg("search")
        .arg("--path")
        .arg(&db_path)
        .arg("--graph-query")
        .arg("opening")
        .arg("--graph-depth")
        .arg("2")
        .arg("--limit")
        .arg("10")
        .arg("--max-privacy")
        .arg("project")
        .arg("--json")
        .output()
        .expect("arcw debug db graph depth search runs");
    assert!(
        expanded_output.status.success(),
        "debug db graph depth search should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&expanded_output.stdout),
        String::from_utf8_lossy(&expanded_output.stderr)
    );
    let expanded_report: serde_json::Value =
        serde_json::from_slice(&expanded_output.stdout).expect("graph depth output is JSON");
    assert_eq!(expanded_report["graph_depth"], 2);
    let expanded_hits = expanded_report["hits"].as_array().expect("hits array");
    assert_eq!(expanded_hits.len(), 2);
    let next = expanded_hits
        .iter()
        .find(|hit| hit["graph_edge"]["distance"] == 2)
        .unwrap();
    assert_eq!(next["graph_edge"]["edge_kind"], "uses_view");
    assert_eq!(
        hits[0]["graph_edge"]["to_symbol_id"],
        next["graph_edge"]["from_symbol_id"]
    );
}

#[test]
fn agent_rag_query_uses_debug_db_graph_and_history_channels() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_debug_search_db(&db_path);
    let hits = DebugStore::open(&db_path)
        .unwrap()
        .graph_search_with_max_privacy("uses_view", 1, PrivacyClass::Project)
        .unwrap();
    let [edge] = hits.as_slice() else {
        panic!("matching graph edge")
    };

    assert_agent_rag_debug_store_item(
        &db_path,
        "uses_view",
        Some("2"),
        "graph_summary",
        edge.hit.chunk_id.as_str(),
        "graph",
    );
    assert_agent_rag_debug_store_item(
        &db_path,
        "change-opening-fix",
        None,
        "history",
        "history:history:opening-fix",
        "history",
    );
    assert_agent_rag_debug_store_item(
        &db_path,
        "glyph_wobble",
        None,
        "diagnostic",
        "diagnostic:diag:missing-shader",
        "diagnostics",
    );
    assert_agent_rag_debug_store_item(
        &db_path,
        "rich-text-visual-regression",
        None,
        "test_result",
        "test_result:test:visual-regression",
        "diagnostics",
    );
}

fn assert_agent_rag_debug_store_item(
    db_path: &Path,
    query: &str,
    graph_depth: Option<&str>,
    kind: &str,
    chunk_id: &str,
    channel: &str,
) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
    command
        .arg("agent")
        .arg("rag")
        .arg("query")
        .arg("--debug-db")
        .arg(db_path)
        .arg("--query")
        .arg(query)
        .arg("--limit")
        .arg("3")
        .arg("--json");
    if let Some(graph_depth) = graph_depth {
        command.arg("--graph-depth").arg(graph_depth);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("arcw agent rag query `{query}` runs: {error}"));
    assert!(
        output.status.success(),
        "agent rag query should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let pack: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("RAG output is JSON");
    assert!(
        pack["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["kind"] == kind
                    && item["chunk_id"] == chunk_id
                    && item["channels"]
                        .as_array()
                        .is_some_and(|channels| channels.contains(&serde_json::json!(channel)))
            })
        }),
        "agent rag query should return {kind} debug-store context: {pack}"
    );
}

fn seed_debug_search_db(path: &Path) {
    let store = DebugStore::open(path).expect("open debug search db");
    let program_hash = stable_hash("b3:debug-search-program");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("upsert debug search program");
    let model = EmbeddingModelDescriptor {
        model_id: "fixture".to_owned(),
        model_revision: "1".to_owned(),
        dimensions: 2,
    };
    for chunk in [
        DebugChunk {
            id: ChunkId::new("chunk:secret-opening"),
            program_hash: None,
            source_kind: ChunkSourceKind::Documentation,
            source_key: "secret".to_owned(),
            title: "opening secret".to_owned(),
            body: "opening secret investigation note".to_owned(),
            content_hash: stable_hash("b3:secret-opening"),
            semantic_hash: None,
            source_anchor: None,
            entity_ids: Vec::new(),
            privacy: PrivacyClass::Secret,
            metadata: BTreeMap::default(),
            created_unix_ms: 0,
        },
        DebugChunk {
            id: ChunkId::new("chunk:public-opening"),
            program_hash: None,
            source_kind: ChunkSourceKind::Documentation,
            source_key: "public".to_owned(),
            title: "opening public".to_owned(),
            body: "opening public investigation note".to_owned(),
            content_hash: stable_hash("b3:public-opening"),
            semantic_hash: None,
            source_anchor: None,
            entity_ids: Vec::new(),
            privacy: PrivacyClass::Public,
            metadata: BTreeMap::default(),
            created_unix_ms: 0,
        },
    ] {
        let vector = if chunk.privacy == PrivacyClass::Secret {
            vec![1.0, 0.0]
        } else {
            vec![0.9, 0.1]
        };
        let embedding = StoredEmbedding::normalized(
            chunk.id.clone(),
            model.clone(),
            vector,
            chunk.content_hash.as_str(),
            0,
        )
        .expect("debug search embedding");
        store.upsert_chunk(&chunk).expect("upsert debug chunk");
        store
            .upsert_embedding(&embedding)
            .expect("upsert debug embedding");
    }
    store
        .upsert_history_entry(&DebugHistoryEntry {
            history_id: "history:opening-fix".to_owned(),
            program_hash: None,
            symbol_id: None,
            change_id: "change-opening-fix".to_owned(),
            operation_id: Some("op.1".to_owned()),
            ordinal: 7,
            semantic_hash_before: None,
            semantic_hash_after: None,
            summary: "Fixed opening choice dispatch regression".to_owned(),
            metadata: BTreeMap::new(),
            created_unix_ms: 0,
        })
        .expect("upsert debug history");
    seed_debug_search_diagnostics(&store, program_hash.clone());
    seed_debug_search_graph(&store, program_hash);
}

fn seed_debug_embed_db(path: &Path) {
    let store = DebugStore::open(path).expect("open debug embed db");
    for (name, privacy) in [
        ("public", PrivacyClass::Public),
        ("project", PrivacyClass::Project),
        ("sensitive", PrivacyClass::Sensitive),
        ("secret", PrivacyClass::Secret),
    ] {
        store
            .upsert_chunk(&DebugChunk {
                id: ChunkId::new(format!("chunk:embed-{name}")),
                program_hash: None,
                source_kind: ChunkSourceKind::Documentation,
                source_key: format!("embed-{name}"),
                title: format!("{name} embedding title"),
                body: format!("{name} embedding body"),
                content_hash: stable_hash(&format!("b3:embed-{name}")),
                semantic_hash: None,
                source_anchor: None,
                entity_ids: Vec::new(),
                privacy,
                metadata: BTreeMap::default(),
                created_unix_ms: 0,
            })
            .expect("upsert debug embed chunk");
    }
}

fn seed_debug_search_diagnostics(store: &DebugStore, program_hash: StableHash) {
    store
        .upsert_diagnostic(&DebugDiagnostic {
            diagnostic_id: "diag:missing-shader".to_owned(),
            program_hash: Some(program_hash.clone()),
            session_id: None,
            run_id: None,
            sequence: Some(11),
            code: Some("RT_SHADER_MISSING".to_owned()),
            severity: "error".to_owned(),
            phase: "render".to_owned(),
            message: "missing shader binding for glyph wobble".to_owned(),
            source_path: Some("samples/rich-text-effects-animation/src/main.arcw".to_owned()),
            start_byte: Some(120),
            end_byte: Some(180),
            related_ids: vec![PublicId::new("@effect.wobble").expect("public id")],
            payload: serde_json::json!({ "shader": "glyph_wobble" }),
            created_unix_ms: 0,
        })
        .expect("upsert debug diagnostic");
    store
        .upsert_test_result(&DebugTestResult {
            test_result_id: "test:visual-regression".to_owned(),
            program_hash: Some(program_hash),
            run_id: None,
            test_id: "rich-text-visual-regression".to_owned(),
            kind: "visual".to_owned(),
            outcome: "failed".to_owned(),
            duration_millis: Some(57),
            diagnostic_ids: vec!["diag:missing-shader".to_owned()],
            artifact_refs: vec!["blob:rich-text-visual-diff".to_owned()],
            summary: "visual regression detected missing shader output".to_owned(),
            created_unix_ms: 0,
        })
        .expect("upsert debug test result");
}

fn seed_debug_search_graph(store: &DebugStore, program_hash: StableHash) {
    store
        .upsert_graph_symbol(&DebugGraphSymbol {
            symbol_id: "symbol:flow.opening".to_owned(),
            program_hash: program_hash.clone(),
            public_id: Some(
                arcweft_agent_protocol::ids::PublicId::new("@flow.opening")
                    .expect("valid public id"),
            ),
            qualified_name: Some("flow.opening".to_owned()),
            kind: "flow".to_owned(),
            type_json: None,
            source_path: None,
            source_content_hash: None,
            start_byte: None,
            end_byte: None,
            semantic_hash: None,
            summary: "Opening flow exposes the first choice".to_owned(),
            metadata: BTreeMap::new(),
        })
        .expect("upsert graph source symbol");
    store
        .upsert_graph_symbol(&DebugGraphSymbol {
            symbol_id: "symbol:choice.alice".to_owned(),
            program_hash: program_hash.clone(),
            public_id: Some(
                arcweft_agent_protocol::ids::PublicId::new("@choice.alice")
                    .expect("valid public id"),
            ),
            qualified_name: Some("choice.alice".to_owned()),
            kind: "choice".to_owned(),
            type_json: None,
            source_path: None,
            source_content_hash: None,
            start_byte: None,
            end_byte: None,
            semantic_hash: None,
            summary: "Alice route choice".to_owned(),
            metadata: BTreeMap::new(),
        })
        .expect("upsert graph target symbol");
    store
        .upsert_graph_edge(&DebugGraphEdge {
            program_hash: program_hash.clone(),
            from_symbol_id: "symbol:flow.opening".to_owned(),
            to_symbol_id: "symbol:choice.alice".to_owned(),
            edge_kind: "offers_choice".to_owned(),
            weight: 1.25,
            metadata: BTreeMap::new(),
        })
        .expect("upsert graph edge");
    store
        .upsert_graph_symbol(&DebugGraphSymbol {
            symbol_id: "symbol:view.main".to_owned(),
            program_hash: program_hash.clone(),
            public_id: Some(
                arcweft_agent_protocol::ids::PublicId::new("@view.main").expect("valid public id"),
            ),
            qualified_name: Some("view.main".to_owned()),
            kind: "view".to_owned(),
            type_json: None,
            source_path: None,
            source_content_hash: None,
            start_byte: None,
            end_byte: None,
            semantic_hash: None,
            summary: "Main View reached through Alice choice".to_owned(),
            metadata: BTreeMap::new(),
        })
        .expect("upsert graph expanded symbol");
    store
        .upsert_graph_edge(&DebugGraphEdge {
            program_hash,
            from_symbol_id: "symbol:choice.alice".to_owned(),
            to_symbol_id: "symbol:view.main".to_owned(),
            edge_kind: "uses_view".to_owned(),
            weight: 1.0,
            metadata: BTreeMap::new(),
        })
        .expect("upsert graph expanded edge");
}

fn seed_debug_prune_db(path: &Path) {
    let store = DebugStore::open(path).expect("open debug prune db");
    let now = current_unix_millis_for_test();
    let old = now - 2 * 86_400_000;
    let old_program = stable_hash("b3:old-retention-program");
    let new_program = stable_hash("b3:new-retention-program");
    store
        .upsert_program(&old_program, None, Some("old"), old)
        .expect("old retention program");
    store
        .upsert_program(&new_program, None, Some("new"), now)
        .expect("new retention program");
    store
        .start_session(
            &SessionId::new("session.old.retention").expect("old session"),
            Some(&old_program),
            "test",
            "cli",
            old,
        )
        .expect("old retention session");
    store
        .start_session(
            &SessionId::new("session.new.retention").expect("new session"),
            Some(&new_program),
            "test",
            "cli",
            now,
        )
        .expect("new retention session");
    for (chunk_id, program_hash, created_unix_ms) in [
        ("chunk:old-retention", old_program, old),
        ("chunk:new-retention", new_program, now),
    ] {
        store
            .upsert_chunk(&DebugChunk {
                id: ChunkId::new(chunk_id),
                program_hash: Some(program_hash),
                source_kind: ChunkSourceKind::Documentation,
                source_key: chunk_id.to_owned(),
                title: chunk_id.to_owned(),
                body: "retention prune marker".to_owned(),
                content_hash: stable_hash(&format!("b3:{chunk_id}")),
                semantic_hash: None,
                source_anchor: None,
                entity_ids: Vec::new(),
                privacy: PrivacyClass::Project,
                metadata: BTreeMap::new(),
                created_unix_ms,
            })
            .expect("retention chunk");
    }
}

#[test]
fn agent_script_commands_expose_the_same_parse_failure_without_publishing_a_bundle() {
    let source = "/* 日本語 */ fn {\n";
    let path = temp_file("malformed-controller", "awfagent", source);
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("unpublished.awfb");
    let mut expected = None;
    for operation in ["check", "build", "run"] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command
            .args(["agent", "script", operation])
            .arg(&path)
            .arg("--json");
        if operation == "build" {
            command.arg("--output").arg(&bundle);
        }
        let output = command.output().expect("Agent Script command runs");
        assert_eq!(output.status.code(), Some(1), "{operation}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ok"], false);
        assert_eq!(report["agent_entries"], 0);
        let failure = &report["failure"];
        assert_eq!(failure["version"], 1);
        assert_eq!(failure["status"], "denied");
        let diagnostic = &failure["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|diagnostic| diagnostic["stage"] == "parse")
            .expect("parse diagnostic")["diagnostic"];
        assert_eq!(diagnostic["severity"], "error");
        assert!(
            diagnostic["code"]
                .as_str()
                .is_some_and(|code| !code.is_empty())
        );
        let span: arcweft_source::SourceCoordinate =
            serde_json::from_value(diagnostic["span"].clone()).unwrap();
        assert_eq!(
            span.source().revision(),
            arcweft_source::SourceRevision::for_utf8(source)
        );
        assert!(source.get(span.range().as_range()).is_some());
        let identity = (diagnostic["code"].clone(), span);
        assert_eq!(&identity, expected.get_or_insert_with(|| identity.clone()));
        assert!(!bundle.exists());
    }
}
