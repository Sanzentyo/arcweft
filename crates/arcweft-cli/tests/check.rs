#[path = "support/diagnostics.rs"]
mod project_diagnostics;

#[path = "support/source.rs"]
mod fixture_source;

use fixture_source::{temp_arcw, temp_file};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use arcweft_agent_protocol::ids::{PublicId, SessionId, StableHash};
use arcweft_debug_model::chunk::{ChunkId, ChunkSourceKind, DebugChunk, PrivacyClass};
use arcweft_debug_model::diagnostic::DebugDiagnostic;
use arcweft_debug_model::embedding::{EmbeddingModelDescriptor, StoredEmbedding};
use arcweft_debug_model::event::{DebugEvent, DebugEventKind};
use arcweft_debug_model::graph::{DebugGraphEdge, DebugGraphSymbol};
use arcweft_debug_model::history::DebugHistoryEntry;
use arcweft_debug_model::repl::DebugReplCell;
use arcweft_debug_model::script::DebugScriptRunOutcome;
use arcweft_debug_model::session::{DebugSession, DebugSessionStatus};
use arcweft_debug_model::sink::DebugEventSink;
use arcweft_debug_model::test_result::DebugTestResult;
use arcweft_debug_sqlite::store::DebugStore;

fn workspace_path(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

include!("check/agent_script_debug.rs");

fn current_unix_millis_for_test() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after unix epoch")
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

fn stable_hash(value: &str) -> StableHash {
    StableHash::new(value).expect("stable hash")
}

fn agent_script_cli_run_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-run-smoke.awfagent")
}

fn agent_script_cli_capture_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-capture-smoke.awfagent")
}

fn agent_script_cli_advance_text_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-advance-text-smoke.awfagent")
}

fn agent_script_cli_pointer_click_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-pointer-click-smoke.awfagent")
}

fn agent_script_cli_read_resource_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-read-resource-smoke.awfagent")
}

fn agent_script_cli_read_resource_metadata_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-read-resource-metadata-smoke.awfagent")
}

fn agent_script_cli_attach_resource_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-attach-resource-smoke.awfagent")
}

fn agent_script_cli_attach_capture_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-attach-capture-smoke.awfagent")
}

fn agent_script_cli_read_resource_value_smoke_path() -> PathBuf {
    workspace_path("samples/agent-script/cli-read-resource-value-smoke.awfagent")
}

include!("check/toolchain_jit.rs");

#[cfg(feature = "native-capture")]
include!("check/agent_script_native.rs");

#[cfg(feature = "native-capture")]
#[path = "check/agent_observe_native.rs"]
mod agent_observe_native;

include!("check/cli_runtime_bench.rs");

mod structural_proof {
    include!("check/structural_proof.rs");
}
include!("check/registry_write_lowering.rs");
include!("check/numeric_map_packet.rs");
include!("check/numeric_map_control.rs");
include!("check/bench_completion.rs");
include!("check/control_local_admission.rs");
include!("check/profile_entry_selection.rs");

fn temp_dir(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(name)
        .tempdir()
        .expect("create fixture directory")
}

fn temp_project(name: &str) -> tempfile::TempDir {
    let dir = temp_dir(name);
    fs::create_dir(dir.path().join("src")).expect("create project source directory");
    dir
}

fn assert_sample_summary_is_ordered(samples: &serde_json::Value) {
    let min = samples["min"].as_u64().expect("sample min is an integer");
    let median = samples["median"]
        .as_u64()
        .expect("sample median is an integer");
    let max = samples["max"].as_u64().expect("sample max is an integer");
    assert!(
        min <= median && median <= max,
        "sample summary should satisfy min <= median <= max: {samples}"
    );
}

fn cli_report(output: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|err| panic!("invalid CLI report ({err}): {output:?}"))
}

// JSON escaping can hide a Windows path in raw output. Check decoded strings
// and object keys, including paths embedded in diagnostics and nested arrays.
fn assert_path_absent(report: &serde_json::Value, private: &Path) {
    fn visit(value: &serde_json::Value, check: &impl Fn(&str)) {
        match value {
            serde_json::Value::Object(fields) => {
                for (key, child) in fields {
                    check(key);
                    visit(child, check);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    visit(item, check);
                }
            }
            serde_json::Value::String(text) => check(text),
            _ => {}
        }
    }

    fn normalized(path: &str) -> std::borrow::Cow<'_, str> {
        if cfg!(windows) {
            std::borrow::Cow::Owned(path.replace('\\', "/").to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(path)
        }
    }

    let private = private.to_string_lossy();
    let root = normalized(&private);
    visit(report, &|text| {
        assert!(
            !normalized(text).contains(root.as_ref()),
            "exposed path {private} in {text}"
        );
    });
}

fn portable_report(output: &std::process::Output, private: &Path) -> serde_json::Value {
    let report = cli_report(output);
    assert_path_absent(&report, private);
    report
}

fn assert_check_json_pipeline_summary(json: &serde_json::Value) {
    assert_eq!(json["status"], "ok");
    assert_eq!(json["flows"], 1);
    assert!(
        json["line_task_groups"].as_u64().is_some(),
        "line task group count should be numeric: {json}"
    );
    assert_eq!(json["emit"], "check");
    assert!(json["output"].is_null());
    for key in [
        "syntax_warnings",
        "verifier_diagnostics",
        "obligations",
        "unsafe_audits",
    ] {
        assert_eq!(json[key], 0, "successful check summary: {json}");
    }
    let semantic = &json["semantic"];
    for key in ["types", "expressions", "statements", "items"] {
        assert!(
            semantic[key].as_u64().is_some_and(|count| count > 0),
            "final semantic facts should be populated: {semantic}"
        );
    }
    for key in [
        "locals",
        "captures",
        "patterns",
        "calls",
        "call_diagnostics",
        "logical_argument_checks",
        "resolver_invocations",
        "candidate_argument_probes",
        "selected_replay_argument_visits",
        "retained_argument_fact_publications",
    ] {
        assert!(
            semantic[key].as_u64().is_some(),
            "final semantic counters should be numeric: {semantic}"
        );
    }
}

#[track_caller]
fn assert_jit_check_json(
    json: &serde_json::Value,
    expected_helper: &str,
    expected_helper_source: &str,
    expected_input_bindings: &[&str],
    expected_seed: u64,
) {
    assert_eq!(json["status"], "ok");
    assert_eq!(json["helper"], expected_helper);
    assert_eq!(json["helper_source"], expected_helper_source);
    assert_eq!(json["workload"]["case"], expected_helper);
    assert_eq!(json["workload"]["loop_kind"], "deterministic_input_series");
    assert_eq!(
        json["workload"]["inputs_per_iteration"],
        expected_input_bindings.len()
    );
    assert_eq!(json["vm_backend"], "vm");
    assert_eq!(json["aot_backend"], "aot");
    assert_eq!(json["jit_backend"], "jit");
    assert_eq!(json["matches_vm"], true);
    assert_eq!(json["dynamic_inputs"], true);
    assert_eq!(json["input_seed"], expected_seed);
    assert!(json["host_system"]["physical_cores"].as_u64().unwrap_or(0) > 0);
    assert!(json["host_system"]["logical_threads"].as_u64().unwrap_or(0) > 0);
    assert!(
        json["host_system"]["available_parallelism"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert_eq!(json["warmup"], 1);
    assert_eq!(json["iterations"], 4);
    assert_eq!(json["samples"], 2);
    assert_eq!(
        json["input_bindings"]
            .as_array()
            .expect("input bindings should be an array")
            .iter()
            .map(|binding| binding.as_str().expect("input binding should be text"))
            .collect::<Vec<_>>(),
        expected_input_bindings
    );
    let value = json["vm_value"].as_str().expect("VM result");
    for key in ["aot_value", "jit_value"] {
        assert_eq!(json[key], value, "{key}: {json}");
    }
    let totals = &json["deterministic"];
    let sum = totals["vm_accumulator"]
        .as_i64()
        .expect("VM accumulated work");
    for key in [
        "aot_accumulator",
        "jit_accumulator",
        "jit_batch_accumulator",
    ] {
        assert_eq!(totals[key], sum, "{key}: {json}");
    }
    assert_jit_timing_summary(&json["timings"]);
    assert_jit_batch_json(&json["jit_batch"]);
    assert_eq!(
        json["vm_stats"]["evaluated_binary_ops"],
        json["aot_stats"]["evaluated_binary_ops"]
    );
    assert!(
        json["vm_stats"]["evaluated_exprs"]
            .as_u64()
            .is_some_and(|value| value > 0)
            && json["jit_stats"]["evaluated_exprs"]
                .as_u64()
                .is_some_and(|value| value > 0)
            && json["jit_stats"]["evaluated_binary_ops"].as_u64()
                >= json["vm_stats"]["evaluated_binary_ops"].as_u64(),
        "VM/AOT/JIT eval counters should be populated: {json}"
    );

    if expected_helper_source == "source" {
        let source_compiler = &json["source_compiler"];
        assert_semantic_metrics(&source_compiler["semantic"]);
        assert_phase_timings_include(
            &source_compiler["phases"],
            &["read_source", "project_compile"],
        );
    } else {
        assert!(
            json.get("source_compiler").is_none(),
            "builtin helper should not report source compiler metrics: {json}"
        );
    }
}

fn sum_step_pure_counter(json: &serde_json::Value, key: &str) -> u64 {
    json["steps"]
        .as_array()
        .expect("run JSON steps should be an array")
        .iter()
        .map(|step| step["stats"]["pure"][key].as_u64().unwrap_or(0))
        .sum()
}

fn assert_jit_timing_summary(timings: &serde_json::Value) {
    assert_eq!(timings["aot_elapsed_ns"], timings["aot_samples"]["median"]);
    assert_eq!(timings["jit_elapsed_ns"], timings["jit_samples"]["median"]);
    assert_eq!(timings["vm_elapsed_ns"], timings["vm_samples"]["median"]);
    assert_sample_summary_is_ordered(&timings["aot_samples"]);
    assert_sample_summary_is_ordered(&timings["jit_samples"]);
    assert_sample_summary_is_ordered(&timings["vm_samples"]);
    assert!(
        timings["aot_compile_elapsed_ns"].as_u64().is_some()
            && timings["compile_elapsed_ns"].as_u64().is_some()
            && timings["aot_per_iteration_ns"]
                .as_u64()
                .is_some_and(|value| value > 0)
            && timings["jit_per_iteration_ns"]
                .as_u64()
                .is_some_and(|value| value > 0)
            && timings["vm_per_iteration_ns"]
                .as_u64()
                .is_some_and(|value| value > 0),
        "JIT timing counters should be populated: {timings}"
    );
    assert!(
        timings["aot_speedup_x"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .is_some()
            && timings["speedup_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some(),
        "JIT speedups should be numeric strings: {timings}"
    );
}

fn assert_jit_batch_json(batch: &serde_json::Value) {
    assert_eq!(batch["backend"], "jit_batch");
    assert_eq!(batch["matches_vm"], true);
    assert_sample_summary_is_ordered(&batch["samples"]);
    assert!(
        batch["compile_elapsed_ns"].as_u64().is_some()
            && batch["elapsed_ns"].as_u64().is_some()
            && batch["per_iteration_ns"].as_u64().is_some()
            && batch["speedup_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some()
            && batch["jit_call_speedup_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some(),
        "JIT batch should expose compile, elapsed, and speedup counters: {batch}"
    );
}

fn assert_julia_baseline_json(json: &serde_json::Value) {
    let julia = &json["julia"];
    assert_eq!(julia["backend"], "julia");
    assert_eq!(julia["matches_vm"], true);
    assert_eq!(
        julia["accumulator"],
        json["deterministic"]["vm_accumulator"]
    );
    assert!(
        julia["version"]
            .as_str()
            .is_some_and(|version| !version.is_empty())
            && julia["elapsed_ns"].as_u64().is_some()
            && julia["per_iteration_ns"].as_u64().is_some()
            && julia["jit_vs_julia_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some()
            && julia["julia_vs_jit_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some()
            && julia["jit_batch_vs_julia_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some()
            && julia["julia_vs_jit_batch_x"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .is_some(),
        "Julia baseline should report version, timings, and speed ratios: {julia}"
    );
    assert_sample_summary_is_ordered(&julia["samples"]);
}

#[track_caller]
fn source_report(output: &std::process::Output, path: &Path) -> serde_json::Value {
    let json = portable_report(output, path.parent().unwrap());
    assert_eq!(
        json["source"].as_str(),
        path.file_name().unwrap().to_str(),
        "{json}"
    );
    json
}

fn assert_verify_types_json_summary(json: &serde_json::Value) {
    assert_eq!(json["status"], "ok");
    assert!(
        json["line_task_groups"].as_u64().is_some(),
        "line task group count should be numeric: {json}"
    );
    assert_phase_timings_include(
        &json["phases"],
        &[
            "read_source",
            "project_compile",
            "product_awbc_lower",
            "aot_lower",
            "verify",
            "executor_prepare",
            "run",
        ],
    );
    assert_semantic_metrics(&json["semantic"]);
    assert!(
        json["verifier"]["diagnostics"].as_u64().is_some()
            && json["verifier"]["obligations"].as_u64().is_some()
            && json["verifier"]["unsafe_audits"].as_u64().is_some(),
        "verifier counters should be populated: {json}"
    );

    let runtime = &json["runtime"];
    assert_eq!(runtime["executor"], "aot");
    assert_eq!(runtime["failed"], false);
    assert_eq!(runtime["executor_stats"]["aot_fast_path_ops"], 2);
    assert!(
        runtime["steps_run"]
            .as_u64()
            .is_some_and(|value| value == 1)
            && runtime["steps"][0]["stats"]["executed_ops"]
                .as_u64()
                .is_some_and(|value| value == 2)
            && runtime["native_io"]["completed_tasks"].as_u64().is_some(),
        "verify-types runtime counters should be populated: {runtime}"
    );
}

fn assert_profile_json_summary(json: &serde_json::Value) {
    assert_phase_timings_include(
        &json["phases"],
        &[
            "read_source",
            "project_compile",
            "product_awbc_lower",
            "aot_lower",
            "executor_prepare",
            "run",
        ],
    );

    let compiler = &json["compiler"];
    assert_semantic_metrics(&compiler["semantic"]);
    assert_syntax_metrics(&compiler["syntax"]);
    assert!(
        compiler["awbc"]["flows"]
            .as_u64()
            .is_some_and(|value| value > 0)
            && compiler["awbc"]["instructions"]
                .as_u64()
                .is_some_and(|value| value > 0),
        "verified AWBC product counters should be populated: {compiler}"
    );
    assert!(
        compiler["aot"]["flows"]
            .as_u64()
            .is_some_and(|value| value > 0)
            && compiler["aot"]["ops"]
                .as_u64()
                .is_some_and(|value| value > 0)
            && compiler["aot"]["linear_dispatch_flows"].as_u64().is_some()
            && compiler["aot"]["mixed_dispatch_flows"].as_u64().is_some(),
        "AOT lowering counters should be populated: {compiler}"
    );

    let runtime = &json["runtime"];
    assert_eq!(runtime["executor"], "bytecode_vm");
    assert_eq!(runtime["return_value"], "done", "{runtime}");
    assert!(
        runtime["steps"]
            .as_array()
            .is_some_and(|steps| steps.len() == 1),
        "profile runtime should record one requested step: {runtime}"
    );
    assert!(
        runtime["steps"][0]["stats"]["executed_ops"]
            .as_u64()
            .is_some_and(|value| value == 2)
            && runtime["executor_stats"]["aot_fast_path_ops"]
                .as_u64()
                .is_some()
            && runtime["native_io"]["completed_tasks"].as_u64().is_some(),
        "runtime execution counters should be populated: {runtime}"
    );
    // The authored log and return are the two executed operations.
    let step = &runtime["steps"][0];
    assert_eq!(step["stop_reason"], "Done", "{runtime}");
    assert_eq!(step["line_effects"], serde_json::json!(["log.info"]));
    assert_eq!(
        step["flow_events"],
        serde_json::json!([{"kind":"return", "value":"done"}])
    );
    assert_eq!(
        step["observations"]["logs"],
        serde_json::json!([{ "level": "info", "message": "profile" }])
    );
}

fn assert_semantic_metrics(semantic: &serde_json::Value) {
    assert!(
        semantic["expressions"]
            .as_u64()
            .is_some_and(|value| value > 0)
            && semantic["types"].as_u64().is_some_and(|value| value > 0)
            && semantic["items"].as_u64().is_some_and(|value| value > 0),
        "accepted semantic type/expression/declaration facts should be populated: {semantic}"
    );
    for key in [
        "locals",
        "captures",
        "patterns",
        "statements",
        "calls",
        "logical_argument_checks",
        "resolver_invocations",
        "candidate_argument_probes",
        "selected_replay_argument_visits",
        "retained_argument_fact_publications",
    ] {
        assert!(
            semantic[key].as_u64().is_some(),
            "semantic fact/accounting counter `{key}` should be numeric: {semantic}"
        );
    }
    assert_eq!(semantic["call_diagnostics"], 0, "{semantic}");
}

fn assert_syntax_metrics(syntax: &serde_json::Value) {
    for key in [
        "accepted_source_bytes",
        "lexer_tokens",
        "grammar_events",
        "identity_bearing_nodes",
    ] {
        assert!(
            syntax[key].as_u64().is_some_and(|count| count > 0),
            "accepted syntax work counter `{key}` should be populated: {syntax}"
        );
    }
    assert_eq!(syntax["diagnostic_identities"], 0, "{syntax}");
}

fn assert_phase_timings_include(phases: &serde_json::Value, expected_names: &[&str]) {
    let phases = phases.as_array().expect("phases should be an array");
    for phase in phases {
        assert!(
            phase["name"].as_str().is_some_and(|name| !name.is_empty())
                && phase["elapsed_ns"].as_u64().is_some(),
            "each phase should include a name and elapsed_ns: {phase}"
        );
    }
    for expected in expected_names {
        assert!(
            phases
                .iter()
                .any(|phase| phase["name"].as_str() == Some(expected)),
            "missing compiler phase `{expected}` in {phases:?}"
        );
    }
}

fn assert_observational_bench_timings(measurement: &serde_json::Value) {
    assert!(
        measurement["per_executed_op_ns"].as_u64().is_some(),
        "bench JSON should expose observational per-op timing: {measurement}"
    );
    let elapsed = &measurement["elapsed_ns"];
    assert!(
        elapsed["min"].as_u64().is_some()
            && elapsed["median"].as_u64().is_some()
            && elapsed["max"].as_u64().is_some(),
        "bench JSON should expose observational elapsed timing: {measurement}"
    );
}

fn julia_is_available() -> bool {
    Command::new("julia")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the CLI crate is under crates/")
        .to_owned()
}
