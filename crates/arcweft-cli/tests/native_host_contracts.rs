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

    fn bundle_bytes(&self, name: &str) -> Vec<u8> {
        let output_path = self.root.join(name);
        assert_success(
            &self
                .command("bundle")
                .arg("--output")
                .arg(&output_path)
                .output()
                .unwrap(),
        );
        fs::read(output_path).unwrap()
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
            .unwrap()
            .into_iter()
            .map(Into::into)
            .collect();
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
        .snapshot_dispatch_journal(&executor.recoverable_dispatches())
        .unwrap();
    let saved = serde_json::to_vec(&(image, journal)).unwrap();
    let (image, journal) = serde_json::from_slice(&saved).unwrap();
    let cold = open(decode_product());
    let restored = cold.bind_product_save_snapshot(image).unwrap();
    let mut executor = cold
        .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(restored))
        .unwrap();
    let mut host = start_host();
    host.restore_dispatch_journal(journal, &executor.recoverable_dispatches())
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

const TIMEOUT_SOURCE: &str = r#"
extern capability system {
    type SystemError
    fn core_count() -> Need<Result<String, SystemError>> effects { system.read }
}
entry cli @entry.main { goto @flow.main }
flow main() -> String effects { system.read } {
    let waiting = std.need.timeout(after = 5s, source = system.core_count())
    let outcome = await waiting
    return match outcome {
        .Ok(.Ok(_)) => "source ready"
        .Ok(.Err(_)) => "source domain error"
        .Err(problem) => {
            let limit = problem.limit
            "deadline expired"
        }
    }
}
"#;

#[test]
fn logical_need_timeout_races_the_actual_selected_host_task_in_all_executors() {
    use arcweft_adapter_context::standard;
    use arcweft_bundle::BundleArtifact;
    use arcweft_core::awbc::schema::AwbcEntryId;
    use arcweft_core::engine::{FlowExit, FlowFiberStatus, FlowStatusLabelStyle};
    use arcweft_core::executor::{ArcweftExecutionTier, ArcweftRuntimeExecutor, RuntimeExecutor};
    use arcweft_core::plan::{EntryRuntimeId, FlowEvent, RuntimeTaskSourceArtifactLimits};
    use arcweft_core::step::{
        RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions,
    };
    use arcweft_core::task::{
        GenerationId, LogicalEpoch, Progress, RuntimeTaskCancelTarget, RuntimeTaskFailure,
        RuntimeTaskFailureKind, TaskEvent, TaskEventKind, TaskSequence,
    };
    use arcweft_core::time::LogicalDuration;
    use arcweft_host_adapter::HostCallPolicy;
    use arcweft_runtime_driver::session::BundleSessionOptions;
    use arcweft_runtime_host::{
        NativeFileRoots, NativeTaskBridge, native_task::standard_cli_registry_builder,
    };

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Race {
        Ready,
        Expired,
        CancelWrapper,
        CancelSource,
        FaultSource,
    }

    let fixture = NativeHostFixture::new(TIMEOUT_SOURCE, "system-info");
    assert_success(&fixture.command("check").output().unwrap());
    let bytes = fixture.bundle_bytes("timeout.awfb");
    let bundle = BundleArtifact::from_awfb(
        &bytes,
        &BundleSessionOptions::default().engine_resource_types,
    )
    .unwrap();
    let original = bundle
        .bundle()
        .product_awbc_program()
        .original_source
        .as_ref()
        .unwrap()
        .admit(RuntimeTaskSourceArtifactLimits::default(), None)
        .unwrap();
    let original = std::sync::Arc::new(original);
    let product = bundle.bundle().admit_runtime_program().unwrap();
    let entry = EntryRuntimeId::canonical("main").unwrap();
    for tier in [
        ArcweftExecutionTier::RuntimePlanVm,
        ArcweftExecutionTier::StructuredAot,
        ArcweftExecutionTier::AwbcProduct,
    ] {
        for race in [
            Race::Ready,
            Race::Expired,
            Race::CancelWrapper,
            Race::CancelSource,
            Race::FaultSource,
        ] {
            let mut executor = match tier {
                ArcweftExecutionTier::AwbcProduct => {
                    ArcweftRuntimeExecutor::from_admitted_awbc_product(
                        product.clone(),
                        AwbcEntryId(0),
                        GenerationId::new(0),
                    )
                    .unwrap()
                }
                _ => {
                    let mut executor =
                        ArcweftRuntimeExecutor::from_runtime_plan(original.clone(), tier).unwrap();
                    executor.start_structured_entry(&entry).unwrap();
                    executor
                }
            };
            let options = RuntimeStepOptions {
                mode: RuntimeStepMode::OneOp,
                budget: RuntimeStepBudget { max_ops: 1 },
                ..RuntimeStepOptions::default()
            };
            let mut requests = Vec::new();
            let mut wrapper_task = None;
            for _ in 0..40 {
                let step = executor.step(
                    RuntimeStepInput {
                        dt: LogicalDuration::from_nanos(9_000_000_000),
                        ..RuntimeStepInput::default()
                    },
                    options,
                );
                requests.extend(step.output.requests.tasks);
                for event in step.output.flow_events {
                    if let FlowEvent::AwaitStarted { task, .. } = event {
                        wrapper_task = task;
                    }
                }
                assert!(
                    !matches!(executor.fiber().frame.status, FlowFiberStatus::Failed(_)),
                    "{tier:?}: {:?}",
                    step.output.diagnostics
                );
                if matches!(
                    executor.fiber().frame.status,
                    FlowFiberStatus::NeedWaiting(_)
                ) {
                    break;
                }
            }
            assert_eq!(requests.len(), 1, "{tier:?} schedules only the source task");
            let wrapper_task = wrapper_task.expect("Await observes its exact local Task");
            assert_ne!(wrapper_task, requests[0].task_id());
            assert!(
                matches!(
                    executor.fiber().frame.status,
                    FlowFiberStatus::NeedWaiting(_)
                ),
                "{tier:?}"
            );
            let mut host = NativeTaskBridge::try_with_registry(
                HostCallPolicy::from_manifests([standard::system_info_manifest()]),
                standard_cli_registry_builder(
                    NativeFileRoots::for_source(&fixture.root.join("arcw.toml")),
                    &[],
                )
                .unwrap()
                .build(),
            )
            .unwrap();
            let mut completions = host
                .complete_tasks_with_generation(
                    executor.program_owner(),
                    executor.generation(),
                    LogicalEpoch(1),
                    requests,
                )
                .unwrap();
            assert_eq!(completions.len(), 1);
            let mut completion = completions.pop().unwrap();
            let publication = |sequence, kind| TaskEvent {
                correlation: completion.correlation,
                cursor: arcweft_core::task::TaskPublicationCursor {
                    logical_epoch: completion.cursor.logical_epoch,
                    sequence: TaskSequence(sequence),
                },
                kind,
            };
            let progress = Progress::new(0.25).unwrap();
            let before_deadline = executor.step(
                RuntimeStepInput {
                    dt: LogicalDuration::from_nanos(4_999_999_999),
                    task_events: vec![
                        publication(1, TaskEventKind::Progress(progress.clone())).into(),
                    ],
                    ..RuntimeStepInput::default()
                },
                options,
            );
            assert!(before_deadline.output.requests.tasks.is_empty());
            assert!(before_deadline.output.flow_events.iter().any(|event| matches!(event, FlowEvent::AwaitProgress { progress: observed, .. } if observed == &progress)), "{tier:?}: {race:?}");
            assert!(
                matches!(
                    executor.fiber().frame.status,
                    FlowFiberStatus::NeedWaiting(_)
                ),
                "{tier:?}"
            );
            if race == Race::CancelWrapper {
                let target = RuntimeTaskCancelTarget::Task(wrapper_task);
                assert_eq!(executor.cancel_local_need_timeouts(&target).cancelled, 1);
                assert_eq!(executor.cancel_local_need_timeouts(&target).cancelled, 0);
            }
            let mut at_deadline = vec![publication(
                2,
                TaskEventKind::Progress(Progress::new(0.75).unwrap()),
            )];
            let mut late = Vec::new();
            match race {
                Race::Expired => {
                    completion.cursor.sequence = TaskSequence(3);
                    late.push(completion);
                }
                Race::Ready | Race::CancelWrapper => {
                    completion.cursor.sequence = TaskSequence(3);
                    at_deadline.push(completion);
                }
                Race::CancelSource => at_deadline.push(publication(3, TaskEventKind::Cancelled)),
                Race::FaultSource => at_deadline.push(publication(
                    3,
                    TaskEventKind::InfrastructureFailure(RuntimeTaskFailure::new(
                        RuntimeTaskFailureKind::WorkerFailure,
                        "original timeout source fault",
                    )),
                )),
            }
            let mut ready_publications = 0;
            let deadline = executor.step(
                RuntimeStepInput {
                    dt: LogicalDuration::from_nanos(1),
                    task_events: at_deadline.into_iter().map(Into::into).collect(),
                    ..RuntimeStepInput::default()
                },
                options,
            );
            assert!(
                !deadline
                    .output
                    .flow_events
                    .iter()
                    .any(|event| matches!(event, FlowEvent::AwaitProgress { .. })),
                "{tier:?}: {race:?}"
            );
            ready_publications += deadline
                .output
                .flow_events
                .iter()
                .filter(|event| matches!(event, FlowEvent::AwaitReady { .. }))
                .count();
            for _ in 0..40 {
                let step = executor.step(
                    RuntimeStepInput {
                        task_events: late.drain(..).map(Into::into).collect(),
                        ..RuntimeStepInput::default()
                    },
                    options,
                );
                assert!(step.output.requests.tasks.is_empty());
                ready_publications += step
                    .output
                    .flow_events
                    .iter()
                    .filter(|event| matches!(event, FlowEvent::AwaitReady { .. }))
                    .count();
                if matches!(
                    executor.fiber().frame.status,
                    FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
                ) {
                    break;
                }
            }
            assert_eq!(
                ready_publications,
                usize::from(matches!(race, Race::Ready | Race::Expired)),
                "{tier:?}: {race:?}"
            );
            if race == Race::FaultSource {
                assert!(
                    matches!(&executor.fiber().frame.status, FlowFiberStatus::Failed(message) if message.contains("original timeout source fault")),
                    "{tier:?}: {:?}",
                    executor.fiber().frame.status
                );
                continue;
            }
            if matches!(race, Race::CancelWrapper | Race::CancelSource) {
                assert_eq!(
                    executor.fiber().frame.status,
                    FlowFiberStatus::Done(FlowExit::Done)
                );
                assert_eq!(
                    host.stats().completed_tasks,
                    1,
                    "the source completes independently"
                );
                continue;
            }
            let expected = if race == Race::Ready {
                "source ready"
            } else {
                "deadline expired"
            };
            assert_eq!(
                executor
                    .fiber()
                    .frame
                    .status
                    .status_label(FlowStatusLabelStyle::Runtime),
                format!("done return {expected}"),
                "{tier:?}"
            );
            if tier == ArcweftExecutionTier::AwbcProduct {
                check_terminal_timeout_checkpoint(&executor, &product, &bytes);
            }
        }
    }
}

#[test]
fn timeout_bundle_replacement_preserves_its_clock_or_cancels_at_the_original_site() {
    use arcweft_bundle::BundleArtifact;
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::plan::FlowEvent;
    use arcweft_core::task::GenerationId;
    use arcweft_runtime_driver::{
        clock::RuntimeClockStep,
        session::{BundleSession, BundleSessionOptions, BundleStepInput},
        swap::SwapCompatibility,
    };

    let fixture = NativeHostFixture::new(TIMEOUT_SOURCE, "system-info");
    let options = BundleSessionOptions::default();
    let read = |name| {
        BundleArtifact::from_awfb(&fixture.bundle_bytes(name), &options.engine_resource_types)
            .unwrap()
    };
    let original = read("original.awfb");
    let mut content = original.bundle().clone();
    content.manifest.profile_id = Some("profile.replacement_content".to_owned());
    fs::write(
        fixture.root.join("src/main.arcw"),
        TIMEOUT_SOURCE.replace("deadline expired", "new deadline expired"),
    )
    .unwrap();
    let compatible = read("compatible.awfb");
    let (declarations, _) = TIMEOUT_SOURCE.split_once("\nflow main").unwrap();
    let without_timeout = [
        declarations,
        r#"
flow main() -> String effects { system.read } {
    return match await system.core_count() {
        .Ok(_) => "new source ready"
        .Err(_) => "new source domain error"
    }
}
"#,
    ]
    .concat();
    fs::write(fixture.root.join("src/main.arcw"), without_timeout).unwrap();
    let incompatible = read("incompatible.awfb");
    for (replacement, compatibility, cancelled) in [
        (&content, SwapCompatibility::ContentOnly, false),
        (
            compatible.bundle(),
            SwapCompatibility::CodeGenerational,
            false,
        ),
        (
            incompatible.bundle(),
            SwapCompatibility::CodeGenerational,
            true,
        ),
    ] {
        let mut session = BundleSession::new(original.bundle(), options.clone()).unwrap();
        let mut tick = 0;
        let mut step = |session: &mut BundleSession, dt| {
            tick += 1;
            session.step_with_clock(
                RuntimeClockStep::from_millis(tick, dt).unwrap(),
                BundleStepInput::default(),
            )
        };
        let mut dispatches = Vec::new();
        let mut wrapper = None;
        for _ in 0..40 {
            let result = step(&mut session, 1);
            dispatches.extend(result.requested_tasks);
            for event in result.flow_events {
                if let FlowEvent::AwaitStarted { task, .. } = event {
                    wrapper = task;
                }
            }
            if matches!(result.fiber_status, FlowFiberStatus::NeedWaiting(_)) {
                break;
            }
            assert!(!result.finished, "{:?}", result.diagnostics);
        }
        let wrapper = wrapper.expect("the original timeout is waiting");
        assert_eq!(dispatches.len(), 1);
        assert_ne!(wrapper, dispatches[0].task.task_id());
        let pending = step(&mut session, 4_000);
        assert!(matches!(
            pending.fiber_status,
            FlowFiberStatus::NeedWaiting(_)
        ));
        let report = session.hot_swap_bundle(replacement).unwrap();
        assert_eq!(report.compatibility, compatibility);
        assert_eq!(report.generation, GenerationId::new(1));
        assert_eq!(
            session.current_fiber_generation(),
            Some(GenerationId::new(0))
        );
        assert!(
            session
                .product_program_owner_for_dispatch(&dispatches[0])
                .is_some()
        );

        let before_deadline = step(&mut session, 999);
        if cancelled {
            assert_eq!(
                before_deadline.fiber_status,
                FlowFiberStatus::Done(FlowExit::Done)
            );
            assert!(
                before_deadline
                    .flow_events
                    .iter()
                    .all(|event| !matches!(event, FlowEvent::AwaitReady { .. }))
            );
        } else {
            assert!(matches!(
                before_deadline.fiber_status,
                FlowFiberStatus::NeedWaiting(_)
            ));
            let mut expired = step(&mut session, 1);
            for _ in 0..40 {
                if expired.finished {
                    break;
                }
                expired = step(&mut session, 1);
            }
            assert_eq!(expired.status_label, "done return deadline expired");
        }
        assert!(
            session
                .product_program_owner_for_dispatch(&dispatches[0])
                .is_some(),
            "the local timeout never cancels its original source"
        );
    }
}

fn check_terminal_timeout_checkpoint(
    executor: &arcweft_core::executor::ArcweftRuntimeExecutor,
    program: &arcweft_core::awbc::product_step::AwbcProductProgram,
    bundle_bytes: &[u8],
) {
    use arcweft_bundle::BundleArtifact;
    use arcweft_core::awbc::{product_step::AwbcProductExecutorSaveSnapshot, schema::AwbcEntryId};
    use arcweft_core::executor::{
        ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot, RuntimeExecutor,
    };
    use arcweft_core::task::GenerationId;
    use arcweft_runtime_driver::session::BundleSessionOptions;

    let snapshot = executor.snapshot_product_for_save().unwrap();
    let snapshot = AwbcProductExecutorSaveSnapshot::from_live(&snapshot, program).unwrap();
    let mut saved = serde_json::to_value(&snapshot).unwrap();
    let decoded = BundleArtifact::from_awfb(
        bundle_bytes,
        &BundleSessionOptions::default().engine_resource_types,
    )
    .unwrap();
    let cold = ArcweftRuntimeExecutor::from_admitted_awbc_product(
        decoded.bundle().admit_runtime_program().unwrap(),
        AwbcEntryId(0),
        GenerationId::new(0),
    )
    .unwrap();
    let snapshot = serde_json::from_value(saved.clone()).unwrap();
    let admitted = cold.bind_product_save_snapshot(snapshot).unwrap();
    let timeout = saved["need_producers"]["launches"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find_map(|launch| launch["origin"].get_mut("Timeout"))
        .expect("the decoded product saved the actual timeout launch");
    timeout["clock"]["phase"] = serde_json::json!({"Waiting": {"remaining_nanos": 1}});
    let corrupted = serde_json::from_value(saved).unwrap();
    assert!(cold.bind_product_save_snapshot(corrupted).is_err());
    let restored = cold
        .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(admitted))
        .unwrap();
    assert_eq!(restored.fiber().frame.status, executor.fiber().frame.status);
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
