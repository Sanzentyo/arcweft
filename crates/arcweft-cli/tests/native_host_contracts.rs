use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

struct NativeHostFixture {
    root: PathBuf,
}

impl NativeHostFixture {
    fn new(source: &str, adapter: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "arcweft-native-host-contract-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".arcweft/save")).unwrap();
        fs::write(root.join("src/main.arcw"), source).unwrap();
        fs::write(
            root.join("arcw.toml"),
            format!(
                r#"schema = 1
[package]
id = "org.arcweft.test.native-host-contract"
version = "0.1.0"
[profiles.fixture]
kind = "cli"
source = "src/main.arcw"
entry = "@entry.main"
adapter = "{adapter}"
"#,
            ),
        )
        .unwrap();
        Self { root }
    }

    fn command(&self, verb: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command
            .arg(verb)
            .arg("--manifest-path")
            .arg(self.root.join("arcw.toml"))
            .arg("--profile")
            .arg("fixture");
        command
    }
}

impl Drop for NativeHostFixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).expect("remove disposable host fixture");
    }
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

const FILE_SOURCE: &str = r#"
extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { fs.read, fs.write } {
    let text = match (await fs.read_text(path.save("input.txt"))) {
        .Ok(text) => text
        .Err(_) => "read-failed"
    }
    let result = match (await fs.write_text(path.save("output.txt"), text)) {
        .Ok(_) => text
        .Err(_) => "write-failed"
    }
    return result
}
"#;

const FILE_ROUND_TRIP_SOURCE: &str = r#"
extern capability fs {
    type FsError
    fn read_text(path: VirtualPath) -> Need<Result<String, FsError>> effects { fs.read }
    fn read_bytes(path: VirtualPath) -> Need<Result<Vec<u8>, FsError>> effects { fs.read }
    fn write_text(path: VirtualPath, body: String) -> Need<Result<Unit, FsError>> effects { fs.write }
    fn write_bytes(path: VirtualPath, body: Vec<u8>) -> Need<Result<Unit, FsError>> effects { fs.write }
}
extern capability path { fn save(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { fs.read, fs.write } {
    let text = match (await fs.read_text(path.save("in.txt"))) {
        .Ok(text) => text
        .Err(_) => "unexpected read failure"
    }
    let data = match (await fs.read_bytes(path.save("in.bin"))) {
        .Ok(data) => data
        .Err(_) => []
    }
    let text_ok = match (await fs.write_text(path.save("out.txt"), text)) {
        .Ok(_) => true
        .Err(_) => false
    }
    let data_ok = match (await fs.write_bytes(path.save("out.bin"), data)) {
        .Ok(_) => true
        .Err(_) => false
    }
    let missing = match (await fs.read_bytes(path.save("missing.bin"))) {
        .Ok(_) => false
        .Err(_) => true
    }
    if text_ok && data_ok && missing {
        return "file tasks complete"
    }
    return "unexpected task outcome"
}
"#;

#[test]
fn typed_virtual_paths_read_and_write_through_native_and_awbc() {
    for executor in ["bytecode-vm", "awbc-product"] {
        let fixture = NativeHostFixture::new(FILE_SOURCE, "native-file");
        fs::write(
            fixture.root.join(".arcweft/save/input.txt"),
            "typed-native-path",
        )
        .unwrap();
        assert_success(&fixture.command("check").output().unwrap());
        let report = run_file_fixture(&fixture, executor);
        assert!(
            report["final_status"]
                .as_str()
                .is_some_and(|status| status.contains("typed-native-path")),
            "execution did not return the read text: {report}"
        );
        assert_eq!(
            fs::read_to_string(fixture.root.join(".arcweft/save/output.txt")).unwrap(),
            "typed-native-path"
        );
    }
}

#[test]
fn sequential_awaited_file_matches_share_the_following_flow() {
    let bytes = [0, 128, 255, 4];
    for executor in ["bytecode-vm", "awbc-product"] {
        let fixture = round_trip_file_fixture(bytes);
        assert_success(&fixture.command("check").output().unwrap());
        let report = run_file_fixture(&fixture, executor);
        assert!(
            report["final_status"]
                .as_str()
                .is_some_and(|status| status.contains("file tasks complete")),
            "execution did not reach the file outcome branch: {report}"
        );
        assert_eq!(
            fs::read_to_string(fixture.root.join(".arcweft/save/out.txt")).unwrap(),
            "typed-native-path"
        );
        assert_eq!(
            fs::read(fixture.root.join(".arcweft/save/out.bin")).unwrap(),
            bytes
        );
        assert_eq!(report["native_io"]["completed_host_calls"], 5);
        assert_eq!(report["native_io"]["completed_tasks"], 10);
        assert_eq!(report["native_io"]["failed_tasks"], 0);
    }
}

fn round_trip_file_fixture(bytes: [u8; 4]) -> NativeHostFixture {
    let fixture = NativeHostFixture::new(FILE_ROUND_TRIP_SOURCE, "native-file");
    fs::write(
        fixture.root.join(".arcweft/save/in.txt"),
        "typed-native-path",
    )
    .unwrap();
    fs::write(fixture.root.join(".arcweft/save/in.bin"), bytes).unwrap();
    fixture
}

#[test]
fn native_file_save_checks_the_original_opaque_request_and_resumes_once() {
    use arcweft_save::{SaveDecodeOptions, SaveEnvelope, encode_typed_json_save};

    let bytes = [0, 128, 255, 4];
    let fixture = round_trip_file_fixture(bytes);
    let save = fixture.root.join("saved.awfs");
    let forged = fixture.root.join("substituted.awfs");
    let saved = native_source_session(&fixture, "bytecode-vm", 11, "--session-save-out", &save);
    assert_success(&saved);
    let original = fs::read(&save).unwrap();
    let rejected = native_source_session(&fixture, "bytecode-vm", 10, "--session-save-out", &save);
    assert_eq!(rejected.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("task events and 0 host results"));
    assert_eq!(fs::read(&save).unwrap(), original);

    let envelope = SaveEnvelope::decode_bytes(&original, &SaveDecodeOptions::default()).unwrap();
    let mut payload: serde_json::Value = serde_json::from_slice(&envelope.payload).unwrap();
    let rows = payload["executor"]["state"]["need_producers"]["launches"]
        .as_array_mut()
        .unwrap();
    let request = rows
        .iter_mut()
        .filter_map(|row| row.pointer_mut("/origin/Need/task_spec/request/Host/Custom"))
        .find(|request| request["operation"] == "read_text")
        .unwrap();
    let path = &mut request["args"][0]["Opaque"]["payload"]["Tuple"][1]["String"];
    assert_eq!(*path, "in.txt");
    *path = serde_json::Value::String("substituted.txt".into());
    fs::write(
        &forged,
        encode_typed_json_save(&payload, envelope.schema_id, envelope.schema_version).unwrap(),
    )
    .unwrap();
    let rejected = native_source_session(&fixture, "aot", 169, "--session-load", &forged);
    assert_eq!(rejected.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("differs from its admitted original")
    );
    let output_bytes = fixture.root.join(".arcweft/save/out.bin");
    assert!(!output_bytes.exists());

    let output_text = fixture.root.join(".arcweft/save/out.txt");
    fs::write(&output_text, "completed before restore").unwrap();
    let resumed = native_source_session(&fixture, "aot", 169, "--session-load", &save);
    assert_success(&resumed);
    let report: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(report["steps"][0]["index"], 11);
    assert_eq!(report["native_io"]["completed_host_calls"], 2);
    assert_eq!(report["native_io"]["completed_tasks"], 4);
    assert_eq!(report["native_io"]["failed_tasks"], 0);
    assert_eq!(
        report["final_status"],
        "done Return(\"file tasks complete\")"
    );
    assert_eq!(
        fs::read_to_string(output_text).unwrap(),
        "completed before restore"
    );
    assert_eq!(fs::read(output_bytes).unwrap(), bytes);
}

fn native_source_session(
    fixture: &NativeHostFixture,
    executor: &str,
    steps: usize,
    option: &str,
    save_path: &Path,
) -> Output {
    fixture
        .command("run")
        .args([
            "--runner",
            "headless",
            "--executor",
            executor,
            "--mode",
            "one-op",
            "--max-ops",
            "1",
            "--json",
            "--steps",
        ])
        .arg(steps.to_string())
        .arg(option)
        .arg(save_path)
        .output()
        .unwrap()
}

#[test]
fn awbc_file_tasks_cold_restore_from_the_decoded_product() {
    use arcweft_adapter_context::standard;
    use arcweft_bundle::BundleArtifact;
    use arcweft_core::awbc::{product_step::AwbcProductExecutorSaveSnapshot, schema::AwbcEntryId};
    use arcweft_core::engine::{FlowFiberStatus, FlowStatusLabelStyle};
    use arcweft_core::executor::{
        ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot, RuntimeExecutor,
    };
    use arcweft_core::step::{
        RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions,
    };
    use arcweft_core::task::{GenerationId, LogicalEpoch};
    use arcweft_host_adapter::HostCallPolicy;
    use arcweft_runtime_driver::session::BundleSessionOptions;
    use arcweft_runtime_host::{
        NativeFileRoots, NativeTaskBridge, native_task::standard_cli_registry_builder,
    };

    let bytes = [0, 128, 255, 4];
    let fixture = round_trip_file_fixture(bytes);
    let bundle_path = fixture.root.join("file-tasks.awfb");
    assert_success(
        &fixture
            .command("bundle")
            .arg("--output")
            .arg(&bundle_path)
            .output()
            .unwrap(),
    );
    let awfb = fs::read(bundle_path).unwrap();
    let decode_product = || {
        let options = BundleSessionOptions::default();
        let artifact = BundleArtifact::from_awfb(&awfb, &options.engine_resource_types).unwrap();
        artifact.bundle().admit_runtime_program().unwrap()
    };
    let open = |program| {
        ArcweftRuntimeExecutor::from_admitted_awbc_product(
            program,
            AwbcEntryId(0),
            GenerationId::new(0),
        )
        .unwrap()
    };
    let file_roots = NativeFileRoots::for_source(&fixture.root.join("arcw.toml"));
    let start_host = || {
        let policy = HostCallPolicy::from_manifests([standard::native_file_manifest()]);
        let adapters = standard_cli_registry_builder(file_roots.clone(), &[])
            .unwrap()
            .build();
        NativeTaskBridge::try_with_registry(policy, adapters).unwrap()
    };
    let mut next_step = 0;
    let mut advance = |executor: &mut ArcweftRuntimeExecutor,
                       host: &mut NativeTaskBridge,
                       input: &mut RuntimeStepInput| {
        let result = executor.step(
            std::mem::take(input),
            RuntimeStepOptions {
                mode: RuntimeStepMode::OneOp,
                budget: RuntimeStepBudget { max_ops: 1 },
                ..RuntimeStepOptions::default()
            },
        );
        let epoch = LogicalEpoch(next_step);
        next_step += 1;
        let requests = result.output.requests;
        input.task_events = host
            .complete_tasks_with_generation(
                executor.program_owner(),
                executor.generation(),
                epoch,
                requests.tasks,
            )
            .unwrap();
        input.host_call_results =
            host.complete_host_calls(executor.program_owner(), epoch, requests.host_calls);
    };

    let product = decode_product();
    let mut executor = open(product.clone());
    let mut host = start_host();
    let mut input = RuntimeStepInput::default();
    for _ in 0..180 {
        advance(&mut executor, &mut host, &mut input);
        if host.stats().completed_tasks == 6
            && input.task_events.is_empty()
            && input.host_call_results.is_empty()
        {
            break;
        }
    }
    assert_eq!(host.stats().completed_tasks, 6);
    assert_eq!(host.stats().failed_tasks, 0);
    assert!(input.task_events.is_empty() && input.host_call_results.is_empty());
    let image = executor.snapshot_product_for_save().unwrap();
    let image = AwbcProductExecutorSaveSnapshot::from_live(&image, &product).unwrap();
    let journal = host
        .snapshot_dispatch_journal(&executor.restartable_dispatches())
        .unwrap();
    let saved = serde_json::to_vec(&(image, journal)).unwrap();
    let (image, journal) = serde_json::from_slice(&saved).unwrap();
    let cold = open(decode_product());
    let restored = cold.bind_product_save_snapshot(image).unwrap();
    let mut executor = cold
        .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(restored))
        .unwrap();
    let mut host = start_host();
    host.restore_dispatch_journal(journal, &executor.restartable_dispatches())
        .unwrap();

    let output_text = fixture.root.join(".arcweft/save/out.txt");
    fs::write(&output_text, "completed before restore").unwrap();
    for _ in 0..180 {
        advance(&mut executor, &mut host, &mut input);
        if matches!(executor.fiber().frame.status, FlowFiberStatus::Done(_)) {
            break;
        }
    }
    assert_eq!(
        executor
            .fiber()
            .frame
            .status
            .status_label(FlowStatusLabelStyle::Runtime),
        "done return file tasks complete"
    );
    assert_eq!(host.stats().completed_host_calls, 2);
    assert_eq!(host.stats().completed_tasks, 4);
    assert_eq!(host.stats().failed_tasks, 0);
    assert_eq!(
        fs::read_to_string(output_text).unwrap(),
        "completed before restore"
    );
    assert_eq!(
        fs::read(fixture.root.join(".arcweft/save/out.bin")).unwrap(),
        bytes
    );
}

fn run_file_fixture(fixture: &NativeHostFixture, executor: &str) -> serde_json::Value {
    let output = fixture
        .command("run")
        .args([
            "--executor",
            executor,
            "--mode",
            "drain",
            "--steps",
            "24",
            "--max-ops",
            "64",
            "--json",
        ])
        .output()
        .unwrap();
    assert_success(&output);
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn host_calls_require_the_selected_target_effects() {
    let fixture = NativeHostFixture::new(FILE_SOURCE, "sans-io");
    let output = fixture.command("check").output().unwrap();
    assert!(
        !output.status.success(),
        "Sans I/O must reject file effects"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("AWF-EFX-007"),
        "wrong target diagnostic: {stderr}"
    );
}

#[test]
fn pure_host_calls_require_membership_in_the_selected_manifest() {
    let source = r#"
extern capability path { fn save(path: String) -> VirtualPath }
entry cli @entry.main { goto @flow.main }
flow main() -> VirtualPath { return path.save("unused.txt") }
"#;
    for adapter in ["sans-io", "native-cli"] {
        let fixture = NativeHostFixture::new(source, adapter);
        let output = fixture.command("check").output().unwrap();
        assert!(
            !output.status.success(),
            "{adapter} must not provide path.save implicitly"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("AWF-EFX-007") && stderr.contains("does not provide this host call"),
            "wrong host membership diagnostic: {stderr}"
        );
    }
}

#[test]
fn selected_native_cli_preserves_cli_arguments() {
    let source = r"
extern capability cli { fn args() -> Vec<String> }
entry cli @entry.main { goto @flow.main }
flow main() -> Vec<String> { return cli.args() }
";
    let fixture = NativeHostFixture::new(source, "native-cli");
    let output = fixture
        .command("cli")
        .args(["--steps", "4", "--json", "--", "alice"])
        .output()
        .unwrap();
    assert_success(&output);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        report["final_status"]
            .as_str()
            .is_some_and(|status| status.contains("seq/values/1")),
        "selected CLI adapter lost the supplied argument: {report}"
    );
    let direct = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .arg("cli")
        .arg(fixture.root.join("src/main.arcw"))
        .args([
            "--entry",
            "entry.main",
            "--steps",
            "4",
            "--json",
            "--",
            "alice",
        ])
        .output()
        .unwrap();
    assert_success(&direct);
}

#[test]
fn authored_externs_cannot_change_manifest_types_or_omit_manifest_effects() {
    for source in [
        FILE_SOURCE.replace(
            "fn save(path: String) -> VirtualPath",
            "fn save(path: String) -> String",
        ),
        FILE_SOURCE.replace(" effects { fs.read }", ""),
    ] {
        let fixture = NativeHostFixture::new(&source, "native-file");
        let output = fixture.command("check").output().unwrap();
        assert!(
            !output.status.success(),
            "mismatched host contract was admitted"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("aw.callable.catalog.registration"),
            "wrong contract diagnostic: {stderr}"
        );
    }
}

const CLI_EXIT_SOURCE: &str = r#"
extern capability cli {
    fn stdout(text: String) effects { stdio.write }
    fn stderr(text: String) effects { stdio.write }
    fn exit(code: i32) -> Never effects { process.exit }
}
entry cli @entry.main { goto @flow.main }
flow main() -> Never effects { stdio.write, process.exit } {
    cli.stdout("hello")
    cli.stderr(text = "problem")
    return cli.exit(code = EXIT_CODE)
}
"#;

#[test]
fn selected_native_cli_writes_streams_and_exits_without_a_never_payload() {
    for executor in ["bytecode-vm", "awbc-product"] {
        for code in [0, 7] {
            let source = CLI_EXIT_SOURCE.replace("EXIT_CODE", &format!("{code}i32"));
            let fixture = NativeHostFixture::new(&source, "native-cli");
            assert_success(&fixture.command("check").output().unwrap());
            let output = fixture
                .command("run")
                .args([
                    "--executor",
                    executor,
                    "--mode",
                    "drain",
                    "--steps",
                    "8",
                    "--max-ops",
                    "64",
                ])
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(code),
                "{executor}: stdout={:?}, stderr={:?}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout, b"hello", "{executor}");
            assert_eq!(output.stderr, b"problem", "{executor}");
        }
    }
}

#[test]
fn implicit_native_policy_cannot_exit_the_embedding_process() {
    let source = r"
extern capability cli { fn exit(code: i32) -> Never effects { process.exit } }
entry cli @entry.main { goto @flow.main }
flow main() -> Never effects { process.exit } { return cli.exit(7i32) }
";
    let fixture = NativeHostFixture::new(source, "native-cli");
    for executor in ["bytecode-vm", "awbc-product"] {
        let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("run")
            .arg(fixture.root.join("src/main.arcw"))
            .args([
                "--executor",
                executor,
                "--entry",
                "entry.main",
                "--mode",
                "drain",
                "--steps",
                "8",
                "--json",
            ])
            .output()
            .unwrap();
        assert_ne!(
            output.status.code(),
            Some(7),
            "unselected adapter exited {executor}"
        );
        let diagnostic = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            diagnostic.contains("host call is not admitted by the active adapter manifests"),
            "wrong unselected host diagnostic for {executor}: {diagnostic}"
        );
    }
}

#[test]
fn cli_process_calls_require_matching_arguments_and_selected_manifest() {
    for source in [
        CLI_EXIT_SOURCE.replace("EXIT_CODE", "\"seven\""),
        CLI_EXIT_SOURCE
            .replace("EXIT_CODE", "7i32")
            .replace("cli.stdout(\"hello\")", "cli.stdout(7i32)"),
    ] {
        let fixture = NativeHostFixture::new(&source, "native-cli");
        let output = fixture.command("check").output().unwrap();
        assert!(
            !output.status.success(),
            "invalid CLI argument was accepted"
        );
    }
    let source = CLI_EXIT_SOURCE.replace("EXIT_CODE", "7i32");
    for adapter in ["sans-io", "native-file"] {
        let fixture = NativeHostFixture::new(&source, adapter);
        let output = fixture.command("check").output().unwrap();
        assert!(
            !output.status.success(),
            "{adapter} admitted CLI process calls"
        );
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(diagnostic.contains("AWF-EFX-007"), "{diagnostic}");
    }
}
