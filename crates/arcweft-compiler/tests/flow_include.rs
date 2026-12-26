//! Include invokes the original Flow function under both execution backends.

use std::sync::Arc;

use arcweft_compiler::source::compile_source;
use arcweft_core::{
    awbc::{
        codec::AwbcDecodeBudget,
        product_step::{AwbcProductExecutorSaveSnapshot, AwbcProductProgram},
        schema::AwbcProgram,
        verify::{AwbcVerifyBudget, AwbcVerifyContext},
    },
    engine::{FlowExit, FlowFiberStatus},
    executor::{
        ArcweftExecutionTier, ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot,
        RuntimeExecutor,
    },
    plan::{RuntimeEntryTarget, RuntimeTaskSourceArtifactLimits},
    step::{RuntimeStepInput, RuntimeStepOptions},
};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;

#[path = "support/program_recovery.rs"]
mod program_recovery;

#[derive(Clone, Copy, Debug)]
enum Backend {
    Native,
    Awbc,
    SelectedAwbc,
}

const BACKENDS: [Backend; 3] = [Backend::Native, Backend::Awbc, Backend::SelectedAwbc];

fn executor(source: &str, backend: Backend) -> ArcweftRuntimeExecutor {
    let compiled =
        compile_source(source).expect("Include source compiles through its checked target");
    let [entry] = compiled.plan.entries() else {
        panic!("fixture has one actual Entry")
    };
    let RuntimeEntryTarget::Flow(flow) = &entry.target else {
        panic!("fixture Entry owns a Flow")
    };
    let flow = flow.clone();
    if !matches!(backend, Backend::Native) {
        let lowerer = match backend {
            Backend::SelectedAwbc => AwbcLowerer::for_entry(
                &compiled.plan,
                &compiled.dialogue_content,
                "flow-include.arcw",
                &entry.id,
            ),
            Backend::Awbc => AwbcLowerer::new(
                &compiled.plan,
                &compiled.dialogue_content,
                "flow-include.arcw",
            ),
            Backend::Native => unreachable!(),
        };
        let lowered = lowerer.lower().expect("original Flow calls lower to AWBC");
        let decoded = AwbcProgram::decode_canonical(
            &lowered.program.encode_canonical().unwrap(),
            AwbcDecodeBudget::default(),
        )
        .unwrap();
        let program = AwbcProductProgram::admit(
            Arc::new(decoded),
            AwbcVerifyBudget::default(),
            AwbcVerifyContext::default(),
            RuntimeTaskSourceArtifactLimits::default(),
            None,
        )
        .unwrap();
        ArcweftRuntimeExecutor::from_admitted_awbc_product_flow_invocation(
            program,
            compiled.plan.seal_flow_invocation(flow, []).unwrap(),
        )
        .unwrap()
    } else {
        ArcweftRuntimeExecutor::from_runtime_flow_invocation(
            compiled.plan.seal_flow_invocation(flow, []).unwrap(),
            ArcweftExecutionTier::RuntimePlanVm,
        )
        .unwrap()
    }
}

fn returns(source: &str, expected: &str) {
    for backend in BACKENDS {
        let mut executor = executor(source, backend);
        let mut done = false;
        for step in 0..128 {
            let output = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
            assert!(output.stats.executed_ops <= 1);
            assert!(
                output.output.diagnostics.is_empty(),
                "backend={backend:?}, step={step}, output={:?}, fiber={:?}",
                output.output,
                executor.fiber()
            );
            if !matches!(backend, Backend::Native) {
                executor = restore_product(executor);
            }
            if matches!(
                executor.fiber().frame.status,
                FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
            ) {
                assert_eq!(
                    executor.fiber().frame.status,
                    FlowFiberStatus::Done(FlowExit::Return(expected.into()))
                );
                done = true;
                break;
            }
        }
        assert!(
            done,
            "Include did not resume its caller; backend={backend:?}"
        );
    }
}

fn restore_product(executor: ArcweftRuntimeExecutor) -> ArcweftRuntimeExecutor {
    let snapshot = executor.snapshot_product_for_save().unwrap();
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &snapshot,
        executor.admitted_product_awbc_program().unwrap(),
    )
    .unwrap();
    let bytes = serde_json::to_vec(&saved).unwrap();
    let decoded: AwbcProductExecutorSaveSnapshot = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(decoded, saved);
    let bound = executor.bind_product_save_snapshot(decoded).unwrap();
    executor
        .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
        .unwrap()
}

#[test]
fn forward_include_implicitly_completes_and_resumes_native_and_decoded_awbc() {
    returns(
        concat!(
            "flow main() -> String { include @flow.snippet; return \"after\" }\n",
            "flow snippet() {}\n",
            "entry cli @entry.main { goto @flow.main }\n",
        ),
        "after",
    );
}

#[test]
fn include_explicit_unit_and_value_returns_resume_native_and_decoded_awbc() {
    for snippet in [
        "flow snippet() { return () }",
        "flow snippet() -> String { return \"callee\" }",
    ] {
        returns(
            &format!(
                "flow main() -> String {{ include @flow.snippet; return \"after\" }}\n{snippet}\nentry cli @entry.main {{ goto @flow.main }}\n"
            ),
            "after",
        );
    }
}

#[test]
fn repeated_and_nested_includes_share_original_functions_and_resume_their_callers() {
    returns(
        concat!(
            "flow main() -> String { include @flow.first; include @flow.first; return \"after\" }\n",
            "flow first() { include @flow.second }\n",
            "flow second() {}\n",
            "entry cli @entry.main { goto @flow.main }\n",
        ),
        "after",
    );
}

#[test]
fn flow_registry_keeps_caller_and_include_writes_separate_across_save() {
    let source = "\
fn write_flag(value: bool) -> Unit effects { state.write('flow.flags.seen) } {
    'flow.flags.seen <- value;
    return ()
}
flow main() -> String effects { state.write('flow) } {
    'flow.flags.seen <- true;
    include @flow.snippet;
    write_flag(false);
    return \"after\"
}
flow snippet() effects { state.write('flow) } {
    'flow.flags.seen <- false
}
entry cli @entry.main { goto @flow.main }
";
    for backend in BACKENDS {
        let mut executor = executor(source, backend);
        let mut saw_separate_writes = false;
        let mut rejected_forged_key = false;
        let mut saw_caller_overwrite = false;
        for _ in 0..64 {
            let step = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
            assert!(step.stats.executed_ops <= 1);
            assert!(step.output.diagnostics.is_empty(), "{backend:?}: {step:?}");
            let terminal = matches!(executor.fiber().frame.status, FlowFiberStatus::Done(_));
            if !matches!(backend, Backend::Native) {
                let snapshot = executor.snapshot_product_for_save().unwrap();
                let saved = AwbcProductExecutorSaveSnapshot::from_live(
                    &snapshot,
                    executor.admitted_product_awbc_program().unwrap(),
                )
                .unwrap();
                let wire = serde_json::to_value(&saved).unwrap();
                let frames = wire["fiber"]["frames"].as_array().unwrap();
                let caller = &frames[0]["flow_registry"][0]["row"]["value"]["Bool"];
                let callee = &frames.last().unwrap()["flow_registry"][0]["row"]["value"]["Bool"];
                if frames.len() == 2 && *callee == false {
                    assert_eq!(*caller, true);
                    saw_separate_writes = true;
                    if !rejected_forged_key {
                        let mut wrong_key = wire.clone();
                        wrong_key["fiber"]["frames"][1]["flow_registry"][0]["row"]["key"]["segments"]
                            [0] = serde_json::json!("forged");
                        let mut exchanged = wire.clone();
                        exchanged["fiber"]["frames"][0]["flow_registry"] =
                            frames[1]["flow_registry"].clone();
                        exchanged["fiber"]["frames"][1]["flow_registry"] =
                            frames[0]["flow_registry"].clone();
                        for forged in [wrong_key, exchanged] {
                            let forged = serde_json::from_value(forged).unwrap();
                            let bound = executor.bind_product_save_snapshot(forged).unwrap();
                            let rejected = executor
                                .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(
                                    bound,
                                ))
                                .expect_err(
                                    "registry data must belong to its original write and frame",
                                );
                            (executor, _) = rejected.into_parts();
                            assert_eq!(
                                executor.snapshot().unwrap(),
                                ArcweftRuntimeExecutorSnapshot::AwbcProduct(snapshot.clone())
                            );
                        }
                        rejected_forged_key = true;
                    }
                }
                if saw_separate_writes && *caller == false {
                    saw_caller_overwrite = true;
                }
                if terminal {
                    assert!(
                        frames
                            .iter()
                            .all(|frame| frame.get("flow_registry").is_none())
                    );
                }
                let decoded = serde_json::from_value(wire).unwrap();
                let bound = executor.bind_product_save_snapshot(decoded).unwrap();
                executor = executor
                    .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
                    .unwrap();
            }
            if terminal {
                break;
            }
        }
        assert_eq!(
            executor.fiber().frame.status,
            FlowFiberStatus::Done(FlowExit::Return("after".into()))
        );
        if !matches!(backend, Backend::Native) {
            assert!(saw_separate_writes && rejected_forged_key && saw_caller_overwrite);
        }
    }
}

#[test]
fn mutually_recursive_includes_execute_under_the_original_one_operation_budget() {
    let source = concat!(
        "flow main() { include @flow.first }\n",
        "flow first() { include @flow.second }\n",
        "flow second() { include @flow.first }\n",
        "entry cli @entry.main { goto @flow.main }\n",
    );
    for backend in BACKENDS {
        let mut executor = executor(source, backend);
        for _ in 0..16 {
            let output = executor.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
            assert_eq!(output.stats.executed_ops, 1);
            assert!(
                output.output.diagnostics.is_empty(),
                "{:?}",
                output.output.diagnostics
            );
            assert!(!matches!(
                executor.fiber().frame.status,
                FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
            ));
            if !matches!(backend, Backend::Native) {
                executor = restore_product(executor);
            }
        }
    }
}

#[test]
fn goto_inside_an_include_replaces_the_actual_flow_without_returning_to_its_caller() {
    returns(
        concat!(
            "flow main() -> String { include @flow.snippet; return \"not-reached\" }\n",
            "flow snippet() -> Never { goto @flow.destination }\n",
            "flow destination() -> String { return \"destination\" }\n",
            "entry cli @entry.main { goto @flow.main }\n",
        ),
        "destination",
    );
}

#[test]
fn include_in_a_function_owned_thread_joins_before_its_flow_caller_returns() {
    returns(
        concat!(
            "fn reusable() -> ThreadHandle<Unit> effects { control.spawn } { thread { include @flow.snippet } }\n",
            "flow main() -> String { let child = reusable(); await child; return \"after-join\" }\n",
            "flow snippet() {}\n",
            "entry cli @entry.main { goto @flow.main }\n",
        ),
        "after-join",
    );
}

const NATIVE_THREAD_CAPTURE_SOURCE: &str = concat!(
    "fn launch(flag: bool) -> Unit effects { control.spawn } {\n",
    "    thread worker { if flag { include @flow.snippet } }\n",
    "    ()\n",
    "}\n",
    "flow main() -> String { launch(true); return \"after-thread\" }\n",
    "flow snippet() {}\n",
    "entry cli @entry.main { goto @flow.main }\n",
);

#[test]
fn native_returned_thread_handle_delivers_its_actual_non_unit_value() {
    for returned in [false, true] {
        let source = format!(
            "fn reusable() -> ThreadHandle<bool> effects {{ control.spawn }} {{ thread {{ return {returned} }} }}\n\
             flow main() -> bool {{ let child = reusable(); return await child }}\n\
             entry cli @entry.main {{ goto @flow.main }}\n"
        );
        thread_bool_result(&source, Backend::Native, returned);
    }
}

#[test]
fn awbc_returned_thread_handle_preserves_capture_and_result_through_each_step_save() {
    for backend in [Backend::Awbc, Backend::SelectedAwbc] {
        for returned in [false, true] {
            let source = format!(
                "fn launch(flag: bool) -> ThreadHandle<bool> effects {{ control.spawn }} {{ thread {{ return flag }} }}\n\
                 flow main() -> bool {{ let child = launch({returned}); return await child }}\n\
                 entry cli @entry.main {{ goto @flow.main }}\n"
            );
            thread_bool_result(&source, backend, returned);
        }
    }
}

#[test]
fn generic_thread_capture_is_copied_under_its_original_binding_and_survives_save() {
    for backend in BACKENDS {
        for returned in [false, true] {
            let source = format!(
                "fn launch<T>(value: T) -> ThreadHandle<(T, T)> effects {{ control.spawn }} {{ thread {{ return (value, value) }} }}\n\
                 flow main() -> bool {{ let child = launch({returned}); let (left, right) = await child; return left && right }}\n\
                 entry cli @entry.main {{ goto @flow.main }}\n"
            );
            thread_bool_result(&source, backend, returned);
        }
    }
}

#[test]
fn returned_thread_result_waits_for_its_actual_nested_child_through_each_step_save() {
    use arcweft_core::effect::LineEffectRequest;

    for backend in BACKENDS {
        for returned in [false, true] {
            let source = format!(
                "fn launch(flag: bool) -> ThreadHandle<bool> effects {{ control.spawn, log.write }} {{\n\
                     thread {{\n\
                         thread descendant {{\n\
                             log.info(\"descendant-start\")\n\
                             log.info(\"descendant-1\")\n\
                             log.info(\"descendant-2\")\n\
                             log.info(\"descendant-3\")\n\
                             log.info(\"descendant-finish\")\n\
                         }}\n\
                         log.info(\"parent-returning\")\n\
                         return flag\n\
                     }}\n\
                 }}\n\
                 flow main() -> bool {{ let child = launch({returned}); return await child }}\n\
                 entry cli @entry.main {{ goto @flow.main }}\n"
            );
            let mut runtime = executor(&source, backend);
            let mut tasks = Vec::new();
            let mut completions = Vec::new();
            let mut logs = Vec::new();
            let mut done = false;
            for step in 0..128 {
                program_recovery::reensure_program_tasks(
                    runtime.recoverable_dispatches(),
                    |input, options| runtime.step(input, options),
                );
                let result =
                    runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
                assert!(result.stats.executed_ops <= 1);
                assert!(
                    result.output.diagnostics.is_empty(),
                    "backend={backend:?}, returned={returned}, step={step}: {:?}",
                    result.output.diagnostics
                );
                tasks.extend(result.output.requests.tasks.iter().map(|task| {
                    assert!(matches!(
                        task.spec().request,
                        arcweft_core::task::TaskRequest::Program(_)
                    ));
                    task.handle().correlation
                }));
                logs.extend(result.output.effects.line.into_iter().filter_map(|effect| {
                    if let LineEffectRequest::Log(log) = effect {
                        Some(log.message)
                    } else {
                        None
                    }
                }));
                for report in result.output.requests.program_task_completions {
                    assert_eq!(
                        report.terminal(),
                        &arcweft_core::task::ProgramTaskTerminal::Completed
                    );
                    if report.handle().correlation == tasks[0] {
                        assert!(logs.iter().any(|message| message == "descendant-finish"));
                    }
                    completions.push(report.handle().correlation);
                }
                if !matches!(backend, Backend::Native) {
                    runtime = restore_product(runtime);
                }
                if let FlowFiberStatus::Done(exit) = &runtime.fiber().frame.status {
                    assert_eq!(exit, &FlowExit::Return(returned.to_string()));
                    assert_eq!(tasks.len(), 2);
                    assert_eq!(completions, [tasks[1], tasks[0]]);
                    let returning = logs
                        .iter()
                        .position(|message| message == "parent-returning")
                        .unwrap();
                    let finished = logs
                        .iter()
                        .position(|message| message == "descendant-finish")
                        .unwrap();
                    assert!(returning < finished, "nested child ran inline: {logs:?}");
                    assert_eq!(result.stats.child_fibers, 0);
                    done = true;
                    break;
                }
            }
            assert!(
                done,
                "nested Thread join did not finish; backend={backend:?}"
            );
        }
    }
}

fn thread_bool_result(source: &str, backend: Backend, returned: bool) {
    thread_bool_result_from(executor(source, backend), backend, returned, Vec::new());
}

fn thread_bool_result_from(
    mut runtime: ArcweftRuntimeExecutor,
    backend: Backend,
    returned: bool,
    mut tasks: Vec<arcweft_core::task::TaskCorrelation>,
) {
    let mut completions = Vec::new();
    let mut done = false;
    for step in 0..128 {
        program_recovery::reensure_program_tasks(
            runtime.recoverable_dispatches(),
            |input, options| runtime.step(input, options),
        );
        let result = runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
        assert!(result.stats.executed_ops <= 1);
        assert!(
            result.output.diagnostics.is_empty(),
            "backend={backend:?}, returned={returned}, step={step}: {:?}",
            result.output.diagnostics
        );
        for task in result.output.requests.tasks {
            assert!(matches!(
                task.spec().request,
                arcweft_core::task::TaskRequest::Program(_)
            ));
            tasks.push(task.handle().correlation);
        }
        completions.extend(result.output.requests.program_task_completions);
        if !matches!(backend, Backend::Native) {
            runtime = restore_product(runtime);
        }
        match &runtime.fiber().frame.status {
            FlowFiberStatus::Done(exit) => {
                assert_eq!(exit, &FlowExit::Return(returned.to_string()));
                assert_eq!(tasks.len(), 1);
                assert_eq!(completions.len(), 1);
                assert_eq!(completions[0].handle().correlation, tasks[0]);
                assert_eq!(
                    completions[0].terminal(),
                    &arcweft_core::task::ProgramTaskTerminal::Completed
                );
                done = true;
                break;
            }
            FlowFiberStatus::Failed(error) => panic!("the returned child failed: {error}"),
            _ => {}
        }
    }
    assert!(
        done,
        "the returned handle must yield its actual child value"
    );
}

#[test]
fn forged_program_child_save_rejects_without_losing_the_original_handle_or_result() {
    use arcweft_core::awbc::product_step::AwbcProductChildFiberOwnerSnapshot;
    use arcweft_core::executor::ArcweftRuntimeExecutorSnapshotError;

    for backend in [Backend::Awbc, Backend::SelectedAwbc] {
        for returned in [false, true] {
            let source = format!(
                "fn launch(flag: bool) -> ThreadHandle<bool> effects {{ control.spawn }} {{ thread {{ return flag }} }}\n\
                 flow main() -> bool {{ let child = launch({returned}); return await child }}\n\
                 entry cli @entry.main {{ goto @flow.main }}\n"
            );
            let mut runtime = executor(&source, backend);
            let mut started = None;
            for step in 0..128 {
                let result =
                    runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
                assert!(result.stats.executed_ops <= 1);
                assert!(
                    result.output.diagnostics.is_empty(),
                    "step={step}: {result:?}"
                );
                if let [task] = result.output.requests.tasks.as_slice() {
                    assert!(result.output.requests.program_task_completions.is_empty());
                    started = Some(task.handle().correlation);
                    break;
                }
                assert!(result.output.requests.tasks.is_empty());
            }
            let started = started.expect("the actual accepted Program handle was published");
            let before = runtime.snapshot_product_for_save().unwrap();
            assert_eq!(before.child_fibers.len(), 1);
            use arcweft_core::presentation::RuntimePresentationError;
            use arcweft_core::value::AwbcRuntimeValueSnapshotError;
            let child = &before.child_fibers[0].fiber;
            let arcweft_core::awbc::fiber::AwbcFiberRoot::Task(task) = child.root else {
                panic!("queued job must start at its task");
            };
            for (case, expected) in [
                AwbcRuntimeValueSnapshotError::Presentation(RuntimePresentationError::Owner),
                AwbcRuntimeValueSnapshotError::MissingProgramOwner {
                    task,
                    child: child.instance,
                },
                AwbcRuntimeValueSnapshotError::Presentation(RuntimePresentationError::InvalidState),
            ]
            .into_iter()
            .enumerate()
            {
                let mut saved = AwbcProductExecutorSaveSnapshot::from_live(
                    &before,
                    runtime.admitted_product_awbc_program().unwrap(),
                )
                .unwrap();
                match case {
                    0 => {
                        let child = &mut saved.child_fibers[0];
                        let AwbcProductChildFiberOwnerSnapshot::Program { parent, .. } =
                            &mut child.owner
                        else {
                            panic!("the actual queued child retains its Program launch")
                        };
                        *parent = child.fiber.instance;
                    }
                    1 => {
                        saved.child_fibers[0].owner =
                            AwbcProductChildFiberOwnerSnapshot::Independent
                    }
                    _ => saved.child_fibers.push(saved.child_fibers[0].clone()),
                }
                let saved = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
                let reason = match runtime.bind_product_save_snapshot(saved) {
                    Err(reason) => reason,
                    Ok(bound) => {
                        let (original, reason) = runtime
                            .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
                            .expect_err("forged child custody must not acquire a runnable owner")
                            .into_parts();
                        runtime = original;
                        reason
                    }
                };
                let ArcweftRuntimeExecutorSnapshotError::RetainedValue(source) = reason else {
                    panic!("unexpected child admission failure for case {case}: {reason:?}")
                };
                assert_eq!(*source, expected, "case={case}, backend={backend:?}");
                let after = runtime.snapshot_product_for_save().unwrap();
                assert_eq!(after, before, "case={case}, backend={backend:?}");
            }
            thread_bool_result_from(runtime, backend, returned, vec![started]);
        }
    }
}

#[test]
fn native_thread_retires_its_actual_non_unit_source_result_contract() {
    let source = concat!(
        "flow main() -> String { thread worker { return true }; return \"after-value\" }\n",
        "entry cli @entry.main { goto @flow.main }\n",
    );
    let mut runtime = executor(source, Backend::Native);
    let expected = arcweft_lang_sema::types::TypeKind::Bool
        .semantic_identity_digest()
        .unwrap();
    let mut submissions = Vec::new();
    let mut reports = Vec::new();
    for step in 0..128 {
        let result = runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
        assert!(result.stats.executed_ops <= 1);
        assert!(
            result.output.diagnostics.is_empty(),
            "step={step}: {:?}",
            result.output.diagnostics
        );
        for task in result.output.requests.tasks {
            assert_eq!(
                task.spec().outcome.payload_semantic_identity().as_bytes(),
                expected.as_bytes()
            );
            submissions.push(task.handle().correlation);
        }
        reports.extend(result.output.requests.program_task_completions);
        match &runtime.fiber().frame.status {
            FlowFiberStatus::Done(FlowExit::Return(value)) => {
                assert_eq!(value, "after-value");
                assert_eq!(submissions.len(), 1);
                assert_eq!(reports.len(), 1);
                assert_eq!(reports[0].handle().correlation, submissions[0]);
                assert_eq!(
                    reports[0].terminal(),
                    &arcweft_core::task::ProgramTaskTerminal::Completed
                );
                return;
            }
            FlowFiberStatus::Failed(error) => panic!("the source child failed: {error}"),
            _ => {}
        }
    }
    panic!("the actual source child must retire within the original one-operation steps");
}

#[test]
fn native_thread_capture_source_and_child_resume_under_one_operation_steps() {
    let mut runtime = executor(NATIVE_THREAD_CAPTURE_SOURCE, Backend::Native);
    let mut submissions = 0;
    let mut observed_child = false;
    for step in 0..128 {
        let result = runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
        assert!(result.stats.executed_ops <= 1);
        assert!(
            result.output.diagnostics.is_empty(),
            "step={step}: {:?}",
            result.output.diagnostics
        );
        for task in &result.output.requests.tasks {
            assert_eq!(task.spec().class, arcweft_core::task::TaskClass::Cpu);
            assert_eq!(task.spec().debug_label, "worker");
            assert_eq!(result.stats.child_fibers, 1);
            submissions += 1;
        }
        observed_child |= result.stats.child_fibers > 0;
        match &runtime.fiber().frame.status {
            FlowFiberStatus::Done(exit) => {
                assert_eq!(exit, &FlowExit::Return("after-thread".into()));
                assert_eq!(submissions, 1);
                assert!(observed_child);
                return;
            }
            FlowFiberStatus::Failed(message) => panic!("Thread failed: {message}"),
            _ => {}
        }
    }
    panic!("Thread capture execution did not complete");
}

#[test]
fn native_thread_quota_rejection_publishes_no_child_or_task() {
    let mut runtime = executor(NATIVE_THREAD_CAPTURE_SOURCE, Backend::Native);
    for step in 0..128 {
        let result = runtime.step(
            RuntimeStepInput::default(),
            RuntimeStepOptions {
                max_new_task_requests: 0,
                ..RuntimeStepOptions::default()
            },
        );
        assert!(result.stats.executed_ops <= 1);
        assert_eq!(result.stats.child_fibers, 0);
        assert!(result.output.requests.tasks.is_empty());
        if !result.output.diagnostics.is_empty() {
            let [failure] = result.output.diagnostics.as_slice() else {
                panic!(
                    "unexpected diagnostics on step {step}: {:?}",
                    result.output.diagnostics
                )
            };
            assert_eq!(
                failure.category,
                arcweft_core::step::RuntimeDiagnosticCategory::Budget
            );
            return;
        }
        assert!(!matches!(
            runtime.fiber().frame.status,
            FlowFiberStatus::Done(_)
        ));
    }
    panic!("zero Thread task quota was not enforced");
}

#[test]
fn native_sibling_thread_includes_return_to_their_callers_without_mutual_join() {
    let source = concat!(
        "flow main() -> String {\n",
        "    thread first { include @flow.child }\n",
        "    thread second { include @flow.child }\n",
        "    return \"joined\"\n",
        "}\n",
        "flow child() -> Unit { return () }\n",
        "entry cli @entry.main { goto @flow.main }\n",
    );
    let mut runtime = executor(source, Backend::Native);
    let mut submissions = 0;
    for step in 0..128 {
        let result = runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
        assert!(result.stats.executed_ops <= 1);
        assert!(
            result.output.diagnostics.is_empty(),
            "step={step}: {:?}",
            result.output.diagnostics
        );
        submissions += result.output.requests.tasks.len();
        if let FlowFiberStatus::Done(exit) = &runtime.fiber().frame.status {
            assert_eq!(exit, &FlowExit::Return("joined".into()));
            assert_eq!(submissions, 2);
            assert_eq!(result.stats.child_fibers, 0);
            return;
        }
    }
    panic!("sibling Include returns joined each other's tasks");
}

#[test]
fn native_spawn_function_returns_before_its_child_finishes() {
    use arcweft_core::effect::LineEffectRequest;

    let source = concat!(
        "fn launch() -> Unit effects { control.spawn, log.write } {\n",
        "    thread worker {\n",
        "        log.info(\"child-start\")\n",
        "        log.info(\"child-1\")\n",
        "        log.info(\"child-2\")\n",
        "        log.info(\"child-3\")\n",
        "        log.info(\"child-4\")\n",
        "        log.info(\"child-finished\")\n",
        "    }\n",
        "    ()\n",
        "}\n",
        "flow main() -> String { launch(); log.info(\"parent-resumed\"); return \"joined\" }\n",
        "entry cli @entry.main { goto @flow.main }\n",
    );
    let mut runtime = executor(source, Backend::Native);
    let mut logs = Vec::new();
    for step in 0..128 {
        let result = runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
        assert!(result.stats.executed_ops <= 1);
        assert!(
            result.output.diagnostics.is_empty(),
            "step={step}: {:?}",
            result.output.diagnostics
        );
        logs.extend(
            result
                .output
                .effects
                .line
                .into_iter()
                .filter_map(|effect| match effect {
                    LineEffectRequest::Log(log) => Some(log.message),
                    _ => None,
                }),
        );
        if let FlowFiberStatus::Done(exit) = &runtime.fiber().frame.status {
            assert_eq!(exit, &FlowExit::Return("joined".into()));
            assert_eq!(result.stats.child_fibers, 0);
            let resumed = logs
                .iter()
                .position(|message| message == "parent-resumed")
                .unwrap();
            let finished = logs
                .iter()
                .position(|message| message == "child-finished")
                .unwrap();
            assert!(
                resumed < finished,
                "ordinary return waited for its spawned child: {logs:?}"
            );
            return;
        }
    }
    panic!("parent task did not finish after its child");
}

#[test]
fn native_nested_thread_finishes_its_own_descendants_before_the_outer_flow() {
    use arcweft_core::effect::LineEffectRequest;

    let source = concat!(
        "flow main() -> String {\n",
        "    thread parent {\n",
        "        thread descendant {\n",
        "            log.info(\"descendant-start\")\n",
        "            log.info(\"descendant-middle\")\n",
        "            log.info(\"descendant-finish\")\n",
        "        }\n",
        "        include @flow.child\n",
        "    }\n",
        "    thread sibling { include @flow.child }\n",
        "    return \"joined\"\n",
        "}\n",
        "flow child() -> Unit { return () }\n",
        "entry cli @entry.main { goto @flow.main }\n",
    );
    let mut runtime = executor(source, Backend::Native);
    let mut submissions = 0;
    let mut descendant_finished = false;
    for step in 0..128 {
        let result = runtime.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
        assert!(result.stats.executed_ops <= 1);
        assert!(
            result.output.diagnostics.is_empty(),
            "step={step}: {:?}",
            result.output.diagnostics
        );
        submissions += result.output.requests.tasks.len();
        descendant_finished |= result.output.effects.line.iter().any(|effect| {
            matches!(effect, LineEffectRequest::Log(log) if log.message == "descendant-finish")
        });
        if let FlowFiberStatus::Done(exit) = &runtime.fiber().frame.status {
            assert_eq!(exit, &FlowExit::Return("joined".into()));
            assert_eq!(submissions, 3);
            assert!(descendant_finished);
            assert_eq!(result.stats.child_fibers, 0);
            return;
        }
    }
    panic!("nested Thread did not join its actual descendants");
}

#[test]
fn include_rejects_a_parameterized_flow_before_executable_publication() {
    use arcweft_compiler::project::ProjectCompileStage;

    let declaration = "flow snippet(value: String) {}\n";
    compile_source(&format!(
        "{declaration}flow main() {{}}\nentry cli @entry.main {{ goto @flow.main }}\n"
    ))
    .expect("the parameterized Flow itself is valid");
    let error = compile_source(&format!(
        "{declaration}flow main() {{ include @flow.snippet }}\nentry cli @entry.main {{ goto @flow.main }}\n"
    ))
    .expect_err("Include cannot fabricate the required input");
    assert_eq!(
        error.project().stage(),
        ProjectCompileStage::RuntimePlanLower
    );
    let [failure] = error.project().diagnostics() else {
        panic!("one include failure: {error:?}")
    };
    assert_eq!(failure.stage(), ProjectCompileStage::RuntimePlanLower);
    assert_eq!(
        failure.diagnostic().code().unwrap().as_str(),
        "compiler.flow.include_requires_inputs"
    );
}
