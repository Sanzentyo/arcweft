fn agent_script_native_advance_text_game_path() -> PathBuf {
    workspace_path("samples/agent-script/native-advance-text-game.awfagent")
}

fn agent_script_native_flow_wait_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/native-flow-wait-smoke.awfagent")
}

fn agent_script_native_choice_dispatch_path() -> PathBuf {
    workspace_path("samples/agent-script/native-choice-dispatch.awfagent")
}

fn agent_script_native_choice_dispatch_source_path() -> PathBuf {
    workspace_path("samples/agent-script/native-choice-dispatch.arcw")
}

fn agent_script_native_invoke_action_path() -> PathBuf {
    workspace_path("samples/agent-script/native-invoke-action.awfagent")
}

fn agent_repl_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/repl-smoke.txt")
}

fn agent_repl_live_binding_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/repl-live-binding-smoke.txt")
}

fn agent_repl_inspection_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/repl-inspection-smoke.txt")
}

fn agent_repl_trace_readonly_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/repl-trace-readonly-smoke.txt")
}

fn agent_script_native_project_index_path() -> PathBuf {
    workspace_path("samples/agent-script/native-project-index.arcw")
}

fn rich_text_showcase_path() -> PathBuf {
    workspace_path("samples/rich-text-showcase/src/main.arcw")
}

fn image_animation_sample_path() -> PathBuf {
    workspace_path("samples/image-animation.arcw")
}

#[test]
#[ignore = "tier 2 native Agent Script E2E: requires native-capture feature subprocess"]
fn agent_script_run_native_source_captures_native_resource() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("native-capture-trace.arcwx");
    let blob_dir = scratch.path().join("native-capture-blobs");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_cli_capture_smoke_path())
        .arg("--native-source")
        .arg(rich_text_showcase_path())
        .args(["--entry", "entry.main"])
        .args(["--native-steps", "8"])
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .arg("--blob-dir")
        .arg(&blob_dir)
        .output()
        .expect("arcw agent script run captures native source");
    assert!(
        output.status.success(),
        "native agent script capture should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let run_json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("native run output is JSON");
    let capture = &run_json["responses"][0]["response"];
    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["responses"][0]["kind"], "capture");
    assert_eq!(capture["uri"], "arcweft://session/cli/frame/7/color.png");
    assert_eq!(capture["media_type"], "image/png");
    assert!(capture["byte_len"].as_u64().unwrap_or(0) > 0);
    assert_ne!(capture["content_hash"], "cli-capture-0000000000000001");
    assert_eq!(run_json["blobs_written"], 1);
    let content_hash = capture["content_hash"].as_str().expect("content hash");
    let blob_path = agent_test_blob_path(&blob_dir, content_hash);
    assert!(
        blob_path.exists(),
        "native capture blob should be stored at {}",
        blob_path.display()
    );

    let trace: serde_json::Value = serde_json::from_slice(
        &fs::read(&trace_path).expect("native agent script run writes .arcwx trace"),
    )
    .expect("native trace is JSON");
    let trace_capture = trace
        .as_array()
        .expect("trace is array")
        .iter()
        .find(|record| record["kind"] == "capture_stored")
        .expect("trace records native capture event");
    assert_eq!(trace_capture["blob_refs"][0], capture["content_hash"]);

    let trace_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("trace")
        .arg(&trace_path)
        .arg("--blob-dir")
        .arg(&blob_dir)
        .arg("--json")
        .output()
        .expect("arcw agent script trace validates native capture blob bytes");
    assert!(
        trace_output.status.success(),
        "native trace blob validation should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&trace_output.stdout),
        String::from_utf8_lossy(&trace_output.stderr)
    );
    let trace_report: serde_json::Value =
        serde_json::from_slice(&trace_output.stdout).expect("native trace report is JSON");
    assert_eq!(trace_report["blobs_validated"], 1);
}

#[test]
#[ignore = "tier 2 native Agent Script E2E: requires native-capture feature subprocess"]
fn agent_script_run_native_source_resolves_project_entities() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("native-flow-wait-trace.arcwx");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_native_flow_wait_smoke_path())
        .arg("--native-source")
        .arg(agent_script_native_project_index_path())
        .arg("--entry")
        .arg("entry.main")
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .output()
        .expect("arcw agent script run resolves native source entities");
    assert!(
        output.status.success(),
        "native agent script project entity run should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let run_json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("native entity run output is JSON");

    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["responses"][0]["kind"], "observation");
    assert_eq!(
        run_json["responses"][0]["response"]["signals"]["signal.current_flow"]["kind"],
        "entity"
    );
    assert_eq!(
        run_json["responses"][0]["response"]["signals"]["signal.current_flow"]["value"],
        "flow.opening"
    );
    assert!(
        trace_path.exists(),
        "native entity run should write trace at {}",
        trace_path.display()
    );
}

#[test]
#[ignore = "tier 2 native Agent Script E2E: requires native-capture feature subprocess"]
fn agent_script_run_native_source_dispatches_semantic_choice_action() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("native-choice-dispatch-trace.arcwx");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_native_choice_dispatch_path())
        .arg("--native-source")
        .arg(agent_script_native_choice_dispatch_source_path())
        .args(["--entry", "entry.main"])
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .output()
        .expect("arcw agent script run dispatches native semantic choice action");
    assert!(
        output.status.success(),
        "native agent script semantic choice dispatch should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let run_json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("native choice dispatch output is JSON");

    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["responses"][0]["kind"], "observation");
    assert_eq!(run_json["responses"][1]["kind"], "action");
    assert_eq!(run_json["responses"][1]["response"]["accepted"], true);
    assert_eq!(run_json["responses"][2]["kind"], "observation");
    assert_eq!(
        run_json["responses"][2]["response"]["signals"]["signal.current_flow"]["value"],
        "flow.alice_intro"
    );
    assert!(
        trace_path.exists(),
        "native semantic choice dispatch should write trace at {}",
        trace_path.display()
    );
}

#[test]
#[ignore = "tier 2 native Agent Script E2E: requires native-capture feature subprocess"]
fn agent_script_run_native_source_dispatches_advance_text_in_game_mode() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("native-advance-text-game-trace.arcwx");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_native_advance_text_game_path())
        .arg("--native-source")
        .arg(rich_text_showcase_path())
        .args(["--entry", "entry.main"])
        .arg("--native-mode")
        .arg("game")
        .arg("--native-steps")
        .arg("1")
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .output()
        .expect("arcw agent script run dispatches native advance_text in game mode");
    assert!(
        output.status.success(),
        "native agent script advance_text game-mode dispatch should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let run_json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("native advance_text output is JSON");

    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["responses"][0]["kind"], "observation");
    assert_eq!(run_json["responses"][0]["response"]["tick"], 0);
    assert_eq!(run_json["responses"][1]["kind"], "action");
    assert_eq!(run_json["responses"][1]["response"]["accepted"], true);
    assert_eq!(run_json["responses"][1]["response"]["before_tick"], 0);
    assert_eq!(run_json["responses"][1]["response"]["after_tick"], 1);
    assert!(
        trace_path.exists(),
        "native advance_text game-mode dispatch should write trace at {}",
        trace_path.display()
    );
}

#[test]
#[ignore = "tier 2 native Agent Script E2E: requires native-capture feature subprocess"]
fn agent_script_run_native_source_dispatches_semantic_invoke_action() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("native-invoke-action-trace.arcwx");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("run")
        .arg(agent_script_native_invoke_action_path())
        .arg("--native-source")
        .arg(image_animation_sample_path())
        .arg("--entry")
        .arg("entry.image_clipped_object")
        .arg("--json")
        .arg("--trace-out")
        .arg(&trace_path)
        .output()
        .expect("arcw agent script run dispatches native semantic invoke action");
    assert!(
        output.status.success(),
        "native agent script semantic invoke dispatch should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let run_json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("native invoke dispatch output is JSON");

    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["responses"][0]["kind"], "observation");
    assert_eq!(run_json["responses"][1]["kind"], "action");
    assert_eq!(run_json["responses"][1]["response"]["accepted"], true);
    assert!(
        trace_path.exists(),
        "native semantic invoke dispatch should write trace at {}",
        trace_path.display()
    );
}

#[test]
fn agent_repl_inspection_uses_live_bindings_without_submitting_a_cell() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("inspection.txt");
    let expression = "/* 前 */ count + 1i64";
    let rejected = "/* 前 */ missing_value";
    fs::write(&input, format!(
        "let count = 41i64\n:type {expression}\n:ast {expression}\n:bytecode {expression}\n:classify fn helper() -> i64 {{ 1i64 }}\n:type {rejected}\n:cells\n"
    )).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["agent", "repl", "--json", "--input"])
        .arg(input)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let [binding, typed, syntax, bytecode, item, invalid, history] =
        report["cells"].as_array().unwrap().as_slice()
    else {
        panic!("expected all commands to produce a response: {report}");
    };
    assert_eq!(binding["status"], "ok");
    assert_eq!(repl_meta_value(typed)["type"], "i64", "{typed}");
    let nodes = repl_meta_value(syntax)["ast"].as_array().unwrap();
    let (sum, _) = nodes
        .iter()
        .enumerate()
        .find(|(_, node)| node["kind"] == "BinaryExpression")
        .unwrap();
    let literal = nodes
        .iter()
        .find(|node| node["kind"] == "LiteralExpression")
        .unwrap();
    let mut ancestor = literal["parent"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok());
    while let Some(index) = ancestor
        && index != sum
    {
        let parent = usize::try_from(nodes[index]["parent"].as_u64().unwrap()).unwrap();
        assert!(parent < index);
        ancestor = Some(parent);
    }
    assert_eq!(ancestor, Some(sum));
    let span: arcweft_source::SourceCoordinate =
        serde_json::from_value(literal["span"].clone()).unwrap();
    assert_eq!(&expression[span.range().as_range()], "1i64");
    assert!(
        repl_meta_value(bytecode)["stats"]["instructions"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(repl_meta_value(item)["fragment_kind"], "items");
    assert_eq!(invalid["status"], "error");
    let error = &repl_meta_value(invalid)["transaction_error"];
    assert_eq!(error["kind"], "project", "{invalid}");
    assert_eq!(error["coordinate_space"], "source_utf8_bytes");
    let issues = error["failure"]["diagnostics"].as_array().unwrap();
    let issue = issues
        .iter()
        .find(|row| row["diagnostic"]["code"] == "sema.value.unknown_symbol")
        .unwrap();
    let span: arcweft_source::SourceCoordinate =
        serde_json::from_value(issue["diagnostic"]["span"].clone()).unwrap();
    assert_eq!(&rejected[span.range().as_range()], "missing_value");
    assert_eq!(history["value"]["evidence"]["total_cells"], 1);
}

#[test]
fn agent_repl_reports_the_same_input_ranges_on_submission_and_history() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.arcw");
    let source = "   /* 前 */ assert.check(false)  ";
    fs::write(
        &path,
        format!("{source}\nassert.check(true);\n:cells\n:quit\n"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["agent", "repl", "--json", "--input"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let cells = report["cells"].as_array().unwrap();
    let live = &cells[0]["value"]["execution"];
    let history = &cells[2]["value"]["evidence"]["cells"];
    assert_eq!(live["status"], "executed");
    assert_eq!(live["assertion_failure_count"], 1);
    assert_eq!(
        live["assertion_diagnostics"],
        history[0]["execution"]["assertion_diagnostics"]
    );
    let issue = &live["assertion_diagnostics"][0];
    assert_eq!(issue["code"], "runtime.assertion_failed");
    assert_eq!(issue["primary"]["coordinate_space"], "source_utf8_bytes");
    let start = usize::try_from(issue["primary"]["start"].as_u64().unwrap()).unwrap();
    let end = usize::try_from(issue["primary"]["end"].as_u64().unwrap()).unwrap();
    assert_eq!(&source[start..end], "false");
    assert_eq!(history[1]["execution"]["assertion_failure_count"], 0);
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_observes_and_lists_actions_from_input_session() {
    let input_path = agent_repl_smoke_path();
    let scratch = tempfile::tempdir().unwrap();
    let debug_db_path = scratch.path().join("repl-cells.sqlite3");
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg(rich_text_showcase_path())
        .args(["--entry", "entry.main"])
        .arg("--input")
        .arg(&input_path)
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("64")
        .arg("--debug-db")
        .arg(&debug_db_path)
        .arg("--json")
        .output()
        .expect("arcw agent repl runs deterministic input session");
    assert!(
        output.status.success(),
        "agent repl deterministic input session should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");

    assert_eq!(report["ok"], true);
    assert_eq!(report["debug_db"], debug_db_path.display().to_string());
    assert_eq!(report["persisted_cells"], 1);
    let cells = report["cells"].as_array().expect("cells are present");
    let source = fs::read_to_string(input_path).unwrap();
    assert_scripted_repl_history(&source, cells);
    let observation = &agent_repl_meta_cell(cells, ":observe")["value"]["evidence"];
    assert_eq!(observation["kind"], "observation");
    let tasks = &agent_repl_meta_cell(cells, ":tasks --all")["value"]["evidence"];
    assert_eq!(tasks["kind"], "tasks");
    assert_eq!(tasks["include_completed"], true);
    assert_eq!(tasks["tasks"], serde_json::json!([]));
    let cancel = &agent_repl_meta_cell(cells, ":cancel all")["value"]["evidence"];
    assert_eq!(cancel["kind"], "cancel");
    let outcome = &cancel["outcome"];
    assert_eq!(outcome["target"]["kind"], "all");
    assert_eq!(outcome["cancelled"], 0);
    assert_eq!(outcome["pending_after"], 0);
    let actions = repl_meta_value(agent_repl_meta_cell(cells, ":actions"));
    let observed = actions["actions"].as_array().unwrap();
    assert_eq!(actions["tick"], observation["tick"]);
    assert_eq!(observation["action_count"], observed.len());
    assert!(
        observed
            .iter()
            .any(|action| action["action"] == "advance_text" && action["enabled"] == true)
    );
    let missing = repl_meta_value(agent_repl_meta_cell(cells, ":query opening"));
    let matched = repl_meta_value(agent_repl_meta_cell(cells, ":query advance"));
    assert_eq!(missing["query"]["text"], "opening");
    assert_eq!(missing["items"], serde_json::json!([]));
    assert_eq!(matched["query"]["text"], "advance");
    assert_eq!(
        matched["query"]["program_hash"],
        missing["query"]["program_hash"]
    );
    assert_ne!(matched["query"]["query_id"], missing["query"]["query_id"]);
    assert!(matched["items"].as_array().unwrap().iter().any(|item| {
        item["channels"]
            .as_array()
            .is_some_and(|channels| channels.iter().any(|channel| channel == "lexical"))
            && item["body"]
                .as_str()
                .and_then(|body| serde_json::from_str::<Vec<serde_json::Value>>(body).ok())
                .is_some_and(|actions| actions == *observed)
    }));
    let bindings = agent_repl_meta_cell(cells, ":bindings");
    let cell = cells
        .iter()
        .find(|cell| cell["input"] == "let observed = observe()")
        .expect("compiled cell is present");
    assert_eq!(cell["status"], "ok");
    assert_eq!(cell["kind"], "cell");
    assert_eq!(cell["value"]["compiled"], true);
    assert_eq!(cell["value"]["execution"]["host_calls"], 1);
    let response = &cell["value"]["execution"]["responses"][0];
    assert_eq!(response["kind"], "observation");
    assert_eq!(report["final_tick"], response["response"]["tick"]);
    assert_eq!(cell["value"]["persisted"], true);
    assert!(
        cell["value"]["cell"]["bindings"]
            .as_array()
            .is_some_and(|bindings| bindings.iter().any(|binding| binding["name"] == "observed")),
        "compiled cell should expose VM-local binding names: {cell}"
    );
    let binding_list = repl_meta_value(bindings)["bindings"]
        .as_array()
        .expect("bindings are listed");
    assert_agent_repl_observe_bindings(binding_list, bindings);
    assert_repl_debug_cell_persisted(&debug_db_path, cell);
}

fn assert_scripted_repl_history(source: &str, cells: &[serde_json::Value]) {
    let mut lines = source.lines().enumerate();
    for cell in cells {
        let (line, _) = lines
            .find(|(_, input)| cell["input"] == *input)
            .expect("reported inputs follow the source in order");
        assert_eq!(cell["index"], line, "input: {}", cell["input"]);
    }

    let history = agent_repl_meta_cell(cells, ":history");
    let entries = repl_meta_value(history)["cells"].as_array().unwrap();
    let prior = cells.iter().take_while(|cell| cell["input"] != ":history");
    assert_eq!(entries.len(), prior.clone().count());
    for (entry, cell) in entries.iter().zip(prior) {
        for field in ["index", "input", "kind", "status"] {
            assert_eq!(entry[field], cell[field], "history field {field}");
        }
    }
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_reuses_serialized_live_bindings_between_cells() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("repl-live-binding-trace.arcwx");
    write_repl_test_trace(&trace_path);
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg("--trace")
        .arg(&trace_path)
        .arg("--input")
        .arg(agent_repl_live_binding_smoke_path())
        .arg("--json")
        .output()
        .expect("arcw agent repl runs live binding input session");
    assert!(
        output.status.success(),
        "agent repl live binding session should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");

    assert_eq!(report["ok"], true);
    let cells = report["cells"].as_array().expect("cells are present");
    assert_agent_repl_live_binding_cells(cells);

    let bindings = cells
        .iter()
        .find(|cell| cell["input"] == ":bindings")
        .expect("bindings cell is present");
    let binding_list = repl_meta_value(bindings)["bindings"]
        .as_array()
        .expect("bindings are listed");
    assert_agent_repl_live_bindings(binding_list);
}

fn assert_agent_repl_live_binding_cells(cells: &[serde_json::Value]) {
    assert_agent_repl_cell_status(cells, "let answer = 42i64", false);
    assert_agent_repl_cell_status(cells, "answer", true);
    assert_agent_repl_cell_status(cells, "let frame = try observe()", false);
    assert_agent_repl_cell_status(cells, "frame.tick", true);
    assert_agent_repl_cell_status(
        cells,
        "let resource = try read_resource(\"arcweft://session/cli/observation/latest.json\")",
        false,
    );
    assert_agent_repl_cell_status(cells, "resource.uri", true);
    assert_agent_repl_cell_status(cells, "let context = rag.query(\"opening\")", false);
    assert_agent_repl_cell_status(
        cells,
        "match context { .Ok(pack) => pack.summary(), .Err(_) => \"\" }",
        true,
    );
}

fn assert_agent_repl_cell_status(
    cells: &[serde_json::Value],
    input: &str,
    expect_compiled_value: bool,
) {
    let cell = cells
        .iter()
        .find(|cell| cell["input"] == input)
        .unwrap_or_else(|| panic!("REPL cell `{input}` is present"));
    assert_eq!(cell["status"], "ok");
    if expect_compiled_value {
        assert_eq!(cell["value"]["compiled"], true);
    }
}

fn assert_agent_repl_live_bindings(bindings: &[serde_json::Value]) {
    assert_agent_repl_live_binding(bindings, "answer", "42i64", "literal");
    assert_agent_repl_live_binding(bindings, "frame", "try observe()", "observation");
    assert_agent_repl_live_binding(
        bindings,
        "resource",
        "try read_resource(\"arcweft://session/cli/observation/latest.json\")",
        "resource",
    );
    assert_agent_repl_live_binding(bindings, "context", "rag.query(\"opening\")", "rag_context");
}

fn assert_agent_repl_live_binding(
    bindings: &[serde_json::Value],
    name: &str,
    serialized_source: &str,
    snapshot_kind: &str,
) {
    let binding = bindings
        .iter()
        .find(|binding| binding["name"] == name)
        .unwrap_or_else(|| panic!("REPL binding `{name}` is present"));
    assert_eq!(binding["binding_kind"], "local");
    assert_eq!(binding["serializable"], true);
    assert_eq!(binding["serialized_source"], serialized_source);
    assert_eq!(binding["snapshot_kind"], snapshot_kind);
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_inspects_fragments_and_captures_from_input_session() {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg(rich_text_showcase_path())
        .args(["--entry", "entry.main"])
        .arg("--input")
        .arg(agent_repl_inspection_smoke_path())
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw agent repl runs inspection input session");
    assert!(
        output.status.success(),
        "agent repl inspection session should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");

    assert_eq!(report["ok"], true);
    let cells = report["cells"].as_array().expect("cells are present");
    agent_repl_meta_cell(cells, ":type 1u32");
    let complete = repl_meta_value(agent_repl_meta_cell(
        cells,
        ":classify let frame = try observe()",
    ));
    assert_eq!(complete["completion"]["kind"], "complete");
    assert_eq!(complete["fragment_kind"], "statements");
    for (input, expected) in [
        (":classify note(\"unterminated", "\""),
        (":classify let value =", "expression"),
        (":classify while true {", "}"),
        (":classify let s = r##\"text", "\"##"),
        (":classify let frame = /* open", "*/"),
    ] {
        let classified = repl_meta_value(agent_repl_meta_cell(cells, input));
        assert_eq!(classified["completion"]["kind"], "incomplete", "{input}");
        assert_eq!(
            classified["completion"]["expected"],
            serde_json::json!([expected]),
            "{input}"
        );
    }
    let state_completion = cells
        .iter()
        .find(|cell| cell["input"] == ":complete state_")
        .expect("state_path completion cell is present");
    assert_eq!(state_completion["status"], "ok");
    assert!(
        repl_meta_value(state_completion)["items"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["label"] == "state_path" && item["kind"] == "prelude_function")
            }),
        "completion should expose state_path: {state_completion}"
    );
    let read_resource_completion = cells
        .iter()
        .find(|cell| cell["input"] == ":complete read_resource(")
        .expect("read_resource completion cell is present");
    assert_eq!(read_resource_completion["status"], "ok");
    assert!(
        repl_meta_value(read_resource_completion)["items"]
            .as_array()
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item["label"] == "uri"
                        && item["kind"] == "named_parameter"
                        && item["insert_text"] == "uri = "
                })
            }),
        "completion should expose read_resource uri parameter: {read_resource_completion}"
    );
    agent_repl_meta_cell(cells, ":ast signal(\"ready\").eq(true)");
    agent_repl_meta_cell(cells, ":hir return Ok(())");
    agent_repl_meta_cell(cells, ":bytecode return Ok(())");
    let capture = cells
        .iter()
        .find(|cell| cell["input"] == ":capture viewport")
        .expect("capture cell is present");
    assert_eq!(capture["status"], "ok");
    assert!(
        repl_meta_value(capture)["images"]
            .as_array()
            .is_some_and(|images| !images.is_empty()),
        "capture cell should expose image resources: {capture}"
    );
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_connects_source_from_input_session() {
    let scratch = tempfile::tempdir().unwrap();
    let input_path = scratch.path().join("repl-connect.txt");
    fs::write(
        &input_path,
        ":help\n:observe\n:actions\n:complete :capture layer\n:highlight let frame = try observe(@flow.opening)\n:capture viewport\n:quit\n",
    )
    .expect("write REPL connect input");

    let connect_target = format!("source {}", rich_text_showcase_path().display());
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg("--connect")
        .arg(&connect_target)
        .args(["--entry", "entry.main"])
        .arg("--input")
        .arg(&input_path)
        .arg("--steps")
        .arg("1")
        .arg("--max-ops")
        .arg("64")
        .arg("--json")
        .output()
        .expect("arcw agent repl connects from input session");
    assert!(
        output.status.success(),
        "agent repl connect session should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");

    assert_eq!(report["ok"], true);
    assert_eq!(report["final_tick"], 0);
    assert_eq!(report["connection"]["kind"], "source");
    assert_eq!(
        report["connection"]["path"],
        rich_text_showcase_path().display().to_string()
    );
    let cells = report["cells"].as_array().expect("cells are present");
    agent_repl_meta_cell(cells, ":observe");
    agent_repl_meta_cell(cells, ":actions");
    let complete = cells
        .iter()
        .find(|cell| cell["input"] == ":complete :capture layer")
        .expect("completion cell is present");
    assert_eq!(complete["status"], "ok");
    assert!(
        repl_meta_value(complete)["items"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["kind"] == "layer_id" && item["label"] == "dialogue.rich_text")
            }),
        "completion cell should expose observed layer ids: {complete}"
    );
    let highlight = cells
        .iter()
        .find(|cell| cell["input"] == ":highlight let frame = try observe(@flow.opening)")
        .expect("highlight cell is present");
    assert_eq!(highlight["status"], "ok");
    assert!(
        repl_meta_value(highlight)["tokens"]
            .as_array()
            .is_some_and(|tokens| {
                tokens
                    .iter()
                    .any(|token| token["kind"] == "entity_id" && token["text"] == "@flow.opening")
            }),
        "highlight cell should expose structured entity-id tokens: {highlight}"
    );
    let capture = cells
        .iter()
        .find(|cell| cell["input"] == ":capture viewport")
        .expect("capture cell is present");
    assert_eq!(capture["status"], "ok");
    assert!(
        repl_meta_value(capture)["images"]
            .as_array()
            .is_some_and(|images| !images.is_empty()),
        "connected capture should expose image resources: {capture}"
    );
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_reads_trace_in_read_only_input_session() {
    let scratch = tempfile::tempdir().unwrap();
    let trace_path = scratch.path().join("repl-readonly-trace.arcwx");
    write_repl_test_trace(&trace_path);

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg("--trace")
        .arg(&trace_path)
        .arg("--read-only")
        .arg("--input")
        .arg(agent_repl_trace_readonly_smoke_path())
        .arg("--json")
        .output()
        .expect("arcw agent repl reads trace in read-only input session");
    assert!(
        output.status.success(),
        "agent repl read-only trace session should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");

    assert_eq!(report["ok"], true);
    assert_eq!(report["read_only"], true);
    assert_eq!(report["trace_path"], trace_path.display().to_string());
    assert!(
        report["trace_records"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "REPL report should expose loaded trace record count: {report}"
    );
    let cells = report["cells"].as_array().expect("cells are present");
    let trace = cells
        .iter()
        .find(|cell| cell["input"] == ":trace")
        .expect("trace cell is present");
    assert_eq!(trace["status"], "ok");
    assert_eq!(repl_meta_value(trace)["loaded"], true);
    assert_eq!(
        repl_meta_value(trace)["path"],
        trace_path.display().to_string()
    );
    assert!(
        repl_meta_value(trace)["resources"]
            .as_array()
            .is_some_and(
                |resources| resources.iter().any(|resource| resource["mimeType"]
                    == "application/vnd.arcweft.agent-trace+json"
                    && resource["uri"]
                        .as_str()
                        .is_some_and(|uri| uri.ends_with("/trace.arcwx")))
            ),
        "trace cell should expose loaded trace resource descriptor: {trace}"
    );
    let query = cells
        .iter()
        .find(|cell| cell["input"] == ":query observation_received")
        .expect("trace query cell is present");
    assert_eq!(query["status"], "ok");
    assert_eq!(
        repl_meta_value(query)["query"]["text"],
        "observation_received"
    );
    assert!(
        repl_meta_value(query)["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "read-only trace query should expose RAG context items: {query}"
    );
    agent_repl_meta_cell(cells, ":classify let frame = try observe()");
    agent_repl_meta_cell(cells, ":highlight :query observation_received");

    assert_agent_repl_rejects_trace_mutation(&trace_path);
}

fn assert_agent_repl_rejects_trace_mutation(trace_path: &Path) {
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("commands.txt");
    let saved = scratch.path().join("out.awfagent");
    let original_trace = fs::read(trace_path).unwrap();
    let source = "let frame = observe()";
    fs::write(
        &input,
        format!(":trace\n:save out.awfagent\n:drop answer\n:observe\n:step 2\n{source}\n:trace\n"),
    )
    .unwrap();
    let run = |read_only| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command
            .current_dir(scratch.path())
            .args(["agent", "repl", "--json", "--input"])
            .arg(&input);
        if read_only {
            command.args(["--read-only", "--trace"]).arg(trace_path);
        }
        let output = command.output().unwrap();
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        (output.status, report)
    };

    let (status, blocked) = run(true);
    assert!(!status.success());
    assert_eq!(blocked["ok"], false);
    let [before, save, drop_binding, observe, step, cell, after] =
        blocked["cells"].as_array().unwrap().as_slice()
    else {
        panic!("all commands should report their own outcome");
    };
    for trace in [before, after] {
        assert_eq!(trace["status"], "ok");
        assert_eq!(trace["value"]["command"], ":trace");
        assert_eq!(repl_meta_value(trace)["read_only"], true);
        assert!(trace["value"].get("formatted_text").is_none());
    }
    assert_eq!(repl_meta_value(before), repl_meta_value(after));
    for (row, kind, command) in [
        (save, "meta", Some(":save")),
        (drop_binding, "meta", Some(":drop")),
        (observe, "meta", None),
        (step, "meta", None),
        (cell, "cell", None),
    ] {
        assert_eq!(row["status"], "error");
        assert_eq!(row["kind"], kind);
        let result = &row["value"];
        assert_eq!(result["status"], "rejected");
        assert_eq!(result["command"].as_str(), command);
        let [cause] = result["diagnostics"].as_array().unwrap().as_slice() else {
            panic!("one policy rejection per command");
        };
        assert_eq!(cause["code"], "read_only_trace_rejected");
        assert_eq!(cause["severity"], "error");
        assert_eq!(cause["field"].as_str(), command);
        assert!(result.get("formatted_text").is_none());
    }
    assert_eq!(
        cell["value"]["evidence"]["kind"],
        "cell_submission_rejected"
    );
    assert_eq!(cell["value"]["evidence"]["policy"], "read_only_trace");
    assert_eq!(cell["value"]["evidence"]["source_len"], source.len());
    assert_eq!(fs::read(trace_path).unwrap(), original_trace);
    assert!(!saved.try_exists().unwrap());

    fs::write(&input, "let answer = 21u32\n:save out.awfagent\n").unwrap();
    let (status, writable) = run(false);
    assert!(status.success(), "{writable}");
    assert_eq!(writable["cells"][1]["value"]["status"], "ok");
    assert!(!fs::read(saved).unwrap().is_empty());
}

fn agent_repl_meta_cell<'a>(cells: &'a [serde_json::Value], input: &str) -> &'a serde_json::Value {
    let cell = cells
        .iter()
        .find(|cell| cell["input"] == input)
        .unwrap_or_else(|| panic!("{input} cell is present"));
    assert_eq!(cell["status"], "ok", "{input} should succeed: {cell}");
    assert_eq!(cell["kind"], "meta");
    cell
}

fn repl_meta_value(cell: &serde_json::Value) -> &serde_json::Value {
    &cell["value"]["evidence"]["value"]
}

fn write_repl_test_trace(trace_path: &Path) {
    let run = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["agent", "script", "run"])
        .arg(agent_script_cli_run_smoke_path())
        .args(["--json", "--trace-out"])
        .arg(trace_path)
        .output()
        .expect("arcw agent script run writes actual REPL source trace");
    assert!(
        run.status.success(),
        "agent script run should write REPL trace\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

fn assert_agent_repl_observe_bindings(
    binding_list: &[serde_json::Value],
    bindings: &serde_json::Value,
) {
    assert!(
        binding_list
            .iter()
            .any(|binding| binding["name"] == "cell.0"
                && binding["binding_kind"] == "cell"
                && binding["source"] == "let observed = observe()"
                && binding["host_calls"] == 1),
        "bindings should include the compiled observe cell: {bindings}"
    );
    assert!(
        binding_list
            .iter()
            .any(|binding| binding["name"] == "observed"
                && binding["binding_kind"] == "local"
                && binding["source"] == "observe()"
                && binding["host_calls"] == 1),
        "bindings should include the extracted local observe binding: {bindings}"
    );
}

fn assert_repl_debug_cell_persisted(debug_db_path: &Path, cell: &serde_json::Value) {
    let store = DebugStore::open(debug_db_path).expect("open REPL debug database");
    let session = SessionId::new("session.cli").expect("CLI session id is valid");
    let persisted_session = store
        .session(&session)
        .expect("load persisted REPL session")
        .expect("REPL session is persisted");
    assert_eq!(persisted_session.status, DebugSessionStatus::Finished);
    assert!(persisted_session.started_unix_ms > 0);
    assert!(
        persisted_session
            .ended_unix_ms
            .is_some_and(|ended| ended >= persisted_session.started_unix_ms),
        "REPL debug session should record a real end timestamp: {persisted_session:?}"
    );
    assert_eq!(
        persisted_session.metadata["persisted_cells"].as_u64(),
        Some(1)
    );
    assert_eq!(persisted_session.metadata["read_only"], false);
    let repl_cells = store
        .repl_cells_for_session(&session)
        .expect("load persisted REPL cells");
    let [persisted] = repl_cells.as_slice() else {
        panic!("only the submitted source cell should be persisted");
    };
    assert_eq!(Some(persisted.ordinal), cell["index"].as_i64());
    assert_eq!(Some(persisted.source.as_str()), cell["input"].as_str());
    assert_eq!(Some(persisted.status.as_str()), cell["status"].as_str());
    assert!(persisted.partially_effectful);
    assert_eq!(
        persisted.display.as_ref().unwrap()["execution"],
        cell["value"]["execution"]
    );
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_marks_failed_cells_partially_effectful_from_host_events() {
    let scratch = tempfile::tempdir().unwrap();
    let input_path = scratch.path().join("repl-partial-effects.txt");
    let debug_db_path = scratch.path().join("repl-partial-effects.sqlite3");
    fs::write(
        &input_path,
        "while true {}\nexpect(false, message = \"boom\")\nlet shot = capture(viewport())\n:bindings\n",
    )
    .expect("write REPL partial-effects input");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg("--input")
        .arg(&input_path)
        .arg("--debug-db")
        .arg(&debug_db_path)
        .arg("--json")
        .output()
        .expect("arcw agent repl runs partial-effects input session");
    assert!(
        !output.status.success(),
        "partial-effects REPL session should fail while returning JSON\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");
    assert_eq!(report["ok"], false);
    let cells = report["cells"].as_array().expect("cells are present");
    assert_repl_failed_cell_effect_summary(cells, "while true {}", 0, false);
    assert_repl_failed_cell_effect_summary(cells, "expect(false, message = \"boom\")", 1, true);
    assert_repl_failed_cell_effect_summary(cells, "let shot = capture(viewport())", 1, true);
    let bindings = cells
        .iter()
        .find(|cell| cell["input"] == ":bindings")
        .and_then(|cell| repl_meta_value(cell)["bindings"].as_array());
    let bindings = bindings.expect(":bindings cell reports visible bindings");
    assert!(
        !bindings.iter().any(|binding| binding["name"] == "shot"),
        "failed snapshot escape must not commit `shot` binding: {cells:?}"
    );

    let store = DebugStore::open(&debug_db_path).expect("open REPL debug database");
    let session = SessionId::new("session.cli").expect("CLI session id is valid");
    let persisted_session = store
        .session(&session)
        .expect("load failed REPL session")
        .expect("REPL session is persisted");
    assert_eq!(persisted_session.status, DebugSessionStatus::Failed);
    assert_eq!(
        persisted_session.metadata["persisted_cells"].as_u64(),
        Some(3)
    );
    let repl_cells = store
        .repl_cells_for_session(&session)
        .expect("load persisted REPL cells");
    assert_eq!(repl_cells.len(), 3);
    assert_eq!(repl_cells[0].source, "while true {}");
    assert!(!repl_cells[0].partially_effectful);
    assert_eq!(
        repl_cells[0]
            .display
            .as_ref()
            .and_then(|display| display["execution"]["host_calls"].as_u64()),
        Some(0)
    );
    assert_eq!(repl_cells[1].source, "expect(false, message = \"boom\")");
    assert!(repl_cells[1].partially_effectful);
    assert_eq!(
        repl_cells[1]
            .display
            .as_ref()
            .and_then(|display| display["execution"]["host_calls"].as_u64()),
        Some(1)
    );
    assert_eq!(repl_cells[2].source, "let shot = capture(viewport())");
    assert!(repl_cells[2].partially_effectful);
    let failure = &repl_cells[2].display.as_ref().unwrap()["execution"]["failure"];
    assert_eq!(failure["kind"], "unsupported_bindings");
    assert_eq!(failure["bindings"], serde_json::json!(["shot"]));
    let assertion = &repl_cells[1].display.as_ref().unwrap()["execution"]["failure"];
    assert_eq!(assertion["kind"], "agent_assertion");
    assert_eq!(assertion["assertion"], "expect");
}

fn assert_repl_failed_cell_effect_summary(
    cells: &[serde_json::Value],
    input: &str,
    host_calls: u64,
    partially_effectful: bool,
) {
    let cell = cells
        .iter()
        .find(|cell| cell["input"] == input)
        .unwrap_or_else(|| panic!("{input} cell is present"));
    assert_eq!(cell["status"], "error", "{input} should fail: {cell}");
    assert_eq!(cell["value"]["execution"]["host_calls"], host_calls);
    assert_eq!(
        cell["value"]["execution"]["partially_effectful"],
        partially_effectful
    );
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_saves_loads_and_drops_bindings_from_input_session() {
    let scratch = tempfile::tempdir().unwrap();
    let input_path = scratch.path().join("repl-save-load.txt");
    let saved_path = scratch.path().join("repl-saved.awfagent");
    let project_path = agent_script_native_project_index_path();
    fs::write(
        &input_path,
        format!(
            ":help\nlet answer = 1u32\n:bindings\n:drop answer\n:bindings\n:save {}\n:load {}\n:quit\n",
            saved_path.display(),
            project_path.display()
        ),
    )
    .expect("write REPL save/load input");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg("--input")
        .arg(&input_path)
        .arg("--json")
        .output()
        .expect("arcw agent repl runs save/load input session");
    assert!(
        output.status.success(),
        "agent repl save/load session should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");
    assert_eq!(report["ok"], true);

    let cells = report["cells"].as_array().expect("cells are present");
    let drop_cell = cells
        .iter()
        .find(|cell| cell["input"] == ":drop answer")
        .expect("drop cell is present");
    assert_eq!(drop_cell["status"], "ok");
    assert_eq!(repl_meta_value(drop_cell)["dropped"], "answer");
    let saved_cell = cells
        .iter()
        .find(|cell| {
            cell["input"]
                .as_str()
                .is_some_and(|input| input.starts_with(":save "))
        })
        .expect("save cell is present");
    assert_eq!(saved_cell["status"], "ok");
    assert_eq!(
        repl_meta_value(saved_cell)["saved"],
        saved_path.display().to_string()
    );
    let load_cell = cells
        .iter()
        .find(|cell| {
            cell["input"]
                .as_str()
                .is_some_and(|input| input.starts_with(":load "))
        })
        .expect("load cell is present");
    assert_eq!(load_cell["status"], "ok");
    let load = &load_cell["value"]["evidence"];
    assert_eq!(load["kind"], "load");
    assert_eq!(load["path"], project_path.display().to_string());
    assert_eq!(load["outcome"]["dropped_cells"], 1);
    assert_eq!(load["outcome"]["evidence"]["active_generation"], 1);
    assert!(
        load["outcome"]["evidence"]["base_program_hash"]
            .as_str()
            .is_some_and(|hash| hash.len() == 64)
    );

    let check_output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("script")
        .arg("check")
        .arg(&saved_path)
        .arg("--json")
        .output()
        .expect("arcw agent script check validates saved REPL agent");
    assert!(
        check_output.status.success(),
        "saved REPL agent should pass script check\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&check_output.stdout),
        String::from_utf8_lossy(&check_output.stderr)
    );
    let check_json: serde_json::Value =
        serde_json::from_slice(&check_output.stdout).expect("script check output is JSON");
    assert_eq!(check_json["ok"], true);
    assert_eq!(check_json["agent_entries"], 1);
}

#[test]
#[ignore = "tier 2 native Agent REPL E2E: requires native-capture feature subprocess"]
fn agent_repl_executes_and_saves_physical_pointer_cell() {
    let directory = tempfile::tempdir().unwrap();
    let input_path = directory.path().join("pointer.txt");
    let saved_path = directory.path().join("saved.awfagent");
    fs::write(
        &input_path,
        format!(
            "try pointer.click(viewport_point(24u32, 48u32), button = .primary)\n:save {}\n:quit\n",
            saved_path.display()
        ),
    )
    .expect("write REPL pointer input");

    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("agent")
        .arg("repl")
        .arg("--input")
        .arg(&input_path)
        .arg("--json")
        .output()
        .expect("arcw agent repl runs physical pointer input session");
    assert!(
        output.status.success(),
        "agent repl physical pointer session should succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent repl output is JSON");
    assert_eq!(report["ok"], true);
    let cells = report["cells"].as_array().expect("cells are present");
    let action_cell = cells
        .iter()
        .find(|cell| {
            cell["input"] == "try pointer.click(viewport_point(24u32, 48u32), button = .primary)"
        })
        .expect("pointer action cell is present");
    assert_eq!(action_cell["status"], "ok");
    assert_eq!(action_cell["value"]["execution"]["host_calls"], 1);
    assert_eq!(
        action_cell["value"]["execution"]["responses"][0]["kind"],
        "action"
    );
    assert_eq!(
        action_cell["value"]["execution"]["responses"][0]["response"]["accepted"],
        true
    );

    let replay = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["agent", "script", "run"])
        .arg(&saved_path)
        .arg("--json")
        .output()
        .expect("execute the exported controller in the deterministic CLI session");
    assert!(replay.status.success(), "{replay:?}");
    let replay: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay["ok"], true);
    assert_eq!(replay["host_calls"], 1);
    assert_eq!(
        replay["responses"],
        action_cell["value"]["execution"]["responses"]
    );
}
