//! Logical Duration waits execute without host clocks or repeated operand evaluation.

use arcweft_compiler::source::compile_source;
use arcweft_core::{
    awbc::{
        product_step::{AwbcProductExecutorSaveSnapshot, AwbcProductProgram},
        schema::{AwbcEntryId, AwbcProgram},
    },
    effect::RuntimeArtifactFingerprint,
    engine::{Engine, FlowExit, FlowFiberStatus},
    executor::{
        ArcweftExecutionTier, ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot,
        ArcweftRuntimeExecutorSnapshotError, RuntimeExecutor,
    },
    plan::{EntryRuntimeId, RuntimePlan},
    step::{
        RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions,
        RuntimeStepResult, RuntimeStepStopReason,
    },
    time::LogicalDuration,
};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
use std::sync::Arc;

#[path = "support/program_recovery.rs"]
mod program_recovery;

fn native(body: &str) -> Engine {
    let source = format!("{body}\nentry cli @entry.main {{ goto @flow.main }}\n");
    let compiled = compile_source(&source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
    native_plan(compiled.plan)
}

fn native_plan(plan: RuntimePlan) -> Engine {
    let flow = plan
        .flows()
        .iter()
        .find(|flow| flow.id.public_label().as_str() == "flow.main")
        .unwrap()
        .id
        .clone();
    Engine::for_flow(plan, &flow).unwrap()
}

fn step(engine: &mut Engine, nanos: u64) -> arcweft_core::step::RuntimeStepResult {
    let result = engine.step(
        RuntimeStepInput {
            dt: LogicalDuration::from_nanos(nanos),
            ..Default::default()
        },
        RuntimeStepOptions {
            mode: RuntimeStepMode::Drain,
            budget: RuntimeStepBudget { max_ops: 64 },
            ..Default::default()
        },
    );
    assert!(
        result.output.diagnostics.is_empty(),
        "{:?}",
        result.output.diagnostics
    );
    assert!(result.stats.executed_ops <= 64);
    result
}

fn remaining(engine: &Engine) -> u64 {
    let FlowFiberStatus::DurationWaiting(wait) = &engine.fiber().frame.status else {
        panic!(
            "expected a suspended Duration wait: {:?}",
            engine.fiber().frame.status
        )
    };
    wait.remaining().as_nanos()
}

fn finish(engine: &mut Engine) {
    for _ in 0..128 {
        if matches!(engine.fiber().frame.status, FlowFiberStatus::Done(_)) {
            assert_eq!(
                engine.fiber().frame.status,
                FlowFiberStatus::Done(FlowExit::Return("42".into()))
            );
            return;
        }
        step(engine, 0);
    }
    panic!(
        "execution did not finish: {:?}",
        engine.fiber().frame.status
    );
}

#[test]
fn native_computed_wait_consumes_only_later_step_durations() {
    for expression in ["0.1s", "delay()", "if true { delay() } else { 0.35s }"] {
        let mut engine = native(&format!(
            "fn delay() -> Duration {{ 0.1s }}\nflow main() -> i64 {{ wait({expression}); return 42i64 }}"
        ));
        step(&mut engine, u64::MAX);
        assert_eq!(remaining(&engine), 100_000_000);
        step(&mut engine, 0);
        assert_eq!(remaining(&engine), 100_000_000);
        step(&mut engine, 99_999_999);
        assert_eq!(remaining(&engine), 1);
        step(&mut engine, 1);
        finish(&mut engine);
    }
}

#[test]
fn native_wait_overshoot_does_not_age_a_later_wait() {
    let mut engine = native("flow main() -> i64 { wait(0.1s); wait(0.35s); return 42i64 }");
    step(&mut engine, 0);
    assert_eq!(remaining(&engine), 100_000_000);
    step(&mut engine, u64::MAX);
    assert_eq!(remaining(&engine), 350_000_000);
    step(&mut engine, 349_999_999);
    assert_eq!(remaining(&engine), 1);
    step(&mut engine, 2);
    finish(&mut engine);
}

#[test]
fn native_zero_wait_never_requires_elapsed_time() {
    let mut engine = native("flow main() -> i64 { wait(0s); return 42i64 }");
    finish(&mut engine);
}

#[test]
fn native_wait_ages_at_ingress_without_spending_a_zero_operation_budget() {
    let mut engine = native("flow main() -> i64 { wait(0.1s); return 42i64 }");
    for _ in 0..128 {
        if matches!(
            engine.fiber().frame.status,
            FlowFiberStatus::DurationWaiting(_)
        ) {
            break;
        }
        let result = engine.step(Default::default(), Default::default());
        assert!(result.output.diagnostics.is_empty());
        assert!(result.stats.executed_ops <= 1);
    }
    assert_eq!(remaining(&engine), 100_000_000);
    let result = engine.step(
        RuntimeStepInput {
            dt: LogicalDuration::from_nanos(99_999_999),
            ..Default::default()
        },
        RuntimeStepOptions {
            budget: RuntimeStepBudget { max_ops: 0 },
            ..Default::default()
        },
    );
    assert_eq!(result.stats.executed_ops, 0);
    assert_eq!(remaining(&engine), 1);
    let result = engine.step(
        RuntimeStepInput {
            dt: LogicalDuration::from_nanos(1),
            ..Default::default()
        },
        RuntimeStepOptions {
            budget: RuntimeStepBudget { max_ops: 0 },
            ..Default::default()
        },
    );
    assert_eq!(result.stats.executed_ops, 0);
    assert_eq!(engine.fiber().frame.status, FlowFiberStatus::Running);
    finish(&mut engine);
}

#[test]
fn native_child_wait_progresses_while_its_parent_has_a_longer_wait() {
    let mut engine = native(
        "flow main() -> i64 {\n thread worker { wait(0.035s); log.info(\"child\") }\n wait(0.1s)\n return 42i64\n}",
    );
    step(&mut engine, 0);
    assert_eq!(remaining(&engine), 100_000_000);
    let result = step(&mut engine, 35_000_000);
    assert_eq!(remaining(&engine), 65_000_000);
    assert_eq!(result.output.effects.line.iter().filter(|effect| matches!(effect, arcweft_core::effect::LineEffectRequest::Log(log) if log.message == "child")).count(), 1);
    step(&mut engine, 65_000_000);
    finish(&mut engine);
}

#[test]
fn native_executor_save_resumes_the_original_launch_in_either_native_tier() {
    let plan = Arc::new(
        compile_source(
            "flow main() -> i64 { wait(0.1s); return 42i64 }
             flow other() -> i64 { wait(0.1s); return 7i64 }
             entry cli @entry.main { goto @flow.main }
             entry cli @entry.alias { goto @flow.main }",
        )
        .unwrap()
        .plan,
    );
    let main = EntryRuntimeId::canonical("main").unwrap();
    let alias = EntryRuntimeId::canonical("alias").unwrap();
    let start_entry = |tier, entry: &EntryRuntimeId| {
        let mut runtime =
            ArcweftRuntimeExecutor::from_runtime_plan(Arc::clone(&plan), tier).unwrap();
        runtime.start_structured_entry(entry).unwrap();
        runtime
    };
    let invoke = |label| {
        let flow = plan
            .flows()
            .iter()
            .find(|flow| flow.id.public_label().as_str() == label)
            .unwrap()
            .id
            .clone();
        let invocation = plan
            .as_ref()
            .clone()
            .seal_flow_invocation(flow, [])
            .unwrap();
        ArcweftRuntimeExecutor::from_runtime_flow_invocation(
            invocation,
            ArcweftExecutionTier::RuntimePlanVm,
        )
        .unwrap()
    };
    let step_native = |runtime: &mut ArcweftRuntimeExecutor, nanos| {
        let result = runtime.step(
            RuntimeStepInput {
                dt: LogicalDuration::from_nanos(nanos),
                ..Default::default()
            },
            RuntimeStepOptions {
                mode: RuntimeStepMode::Drain,
                budget: RuntimeStepBudget { max_ops: 64 },
                ..Default::default()
            },
        );
        assert!(result.output.diagnostics.is_empty(), "{result:?}");
        assert!(result.stats.executed_ops <= 64);
    };
    let mut runtime = start_entry(ArcweftExecutionTier::RuntimePlanVm, &main);
    step_native(&mut runtime, 0);
    step_native(&mut runtime, 99_999_999);
    let expected_entry = runtime.active_entry_snapshot_identity().unwrap().unwrap();
    let ArcweftRuntimeExecutorSnapshot::Native(snapshot) = runtime.snapshot().unwrap() else {
        panic!("Native executor produces a Native snapshot");
    };
    let bytes = serde_json::to_vec(snapshot.as_ref()).unwrap();
    drop(runtime);
    let load = || ArcweftRuntimeExecutorSnapshot::Native(serde_json::from_slice(&bytes).unwrap());
    let alias_executor = start_entry(ArcweftExecutionTier::StructuredAot, &alias);
    let alias_before = alias_executor.snapshot().unwrap();
    let (alias_executor, error) = alias_executor
        .restore_snapshot(load())
        .unwrap_err()
        .into_parts();
    assert!(matches!(
        error,
        ArcweftRuntimeExecutorSnapshotError::Native { .. }
    ));
    assert_eq!(alias_executor.snapshot().unwrap(), alias_before);

    let mut restored = start_entry(ArcweftExecutionTier::StructuredAot, &main)
        .restore_entry_snapshot(load(), &expected_entry)
        .unwrap();
    let FlowFiberStatus::DurationWaiting(wait) = &restored.fiber().frame.status else {
        panic!("restored executor is still suspended");
    };
    assert_eq!(wait.remaining().as_nanos(), 1);
    step_native(&mut restored, 1);
    assert_eq!(
        restored.fiber().frame.status,
        FlowFiberStatus::Done(FlowExit::Return("42".into()))
    );

    let first = invoke("flow.main");
    let other = invoke("flow.other");
    let other_before = other.snapshot().unwrap();
    let (other, error) = other
        .restore_snapshot(first.snapshot().unwrap())
        .unwrap_err()
        .into_parts();
    assert!(matches!(
        error,
        ArcweftRuntimeExecutorSnapshotError::Native { .. }
    ));
    assert_eq!(other.snapshot().unwrap(), other_before);
}

fn product(body: &str, selected: bool) -> ArcweftRuntimeExecutor {
    let source = format!("{body}\nentry cli @entry.main {{ goto @flow.main }}\n");
    let compiled = compile_source(&source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
    let [entry] = compiled.plan.entries() else {
        panic!("one entry")
    };
    let arcweft_core::plan::RuntimeEntryTarget::Flow(flow) = &entry.target else {
        panic!("Flow entry")
    };
    let flow = flow.clone();
    let lowerer = if selected {
        AwbcLowerer::for_entry(
            &compiled.plan,
            &compiled.dialogue_content,
            "wait.arcw",
            &entry.id,
        )
    } else {
        AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, "wait.arcw")
    };
    let program = lowerer.lower().unwrap().program;
    let invocation = compiled.plan.seal_flow_invocation(flow, []).unwrap();
    let bytes = program.encode_canonical().unwrap();
    let decoded = AwbcProgram::decode_canonical(&bytes, Default::default()).unwrap();
    let admitted = AwbcProductProgram::admit(
        Arc::new(decoded),
        Default::default(),
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    ArcweftRuntimeExecutor::from_admitted_awbc_product_flow_invocation(admitted, invocation)
        .unwrap()
}

fn saved(runtime: &ArcweftRuntimeExecutor) -> AwbcProductExecutorSaveSnapshot {
    let snapshot = runtime.snapshot_product_for_save().unwrap();
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &snapshot,
        runtime.admitted_product_awbc_program().unwrap(),
    )
    .unwrap();
    let bytes = serde_json::to_vec(&saved).unwrap();
    let decoded = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved, decoded);
    decoded
}

fn product_step(
    runtime: ArcweftRuntimeExecutor,
    nanos: u64,
) -> (
    ArcweftRuntimeExecutor,
    arcweft_core::step::RuntimeStepResult,
) {
    product_step_with_options(
        runtime,
        nanos,
        RuntimeStepOptions {
            mode: RuntimeStepMode::Drain,
            budget: RuntimeStepBudget { max_ops: 64 },
            ..Default::default()
        },
    )
}

fn product_step_with_options(
    mut runtime: ArcweftRuntimeExecutor,
    nanos: u64,
    options: RuntimeStepOptions,
) -> (
    ArcweftRuntimeExecutor,
    arcweft_core::step::RuntimeStepResult,
) {
    let result = runtime.step(
        RuntimeStepInput {
            dt: LogicalDuration::from_nanos(nanos),
            ..Default::default()
        },
        options,
    );
    assert!(
        result.output.diagnostics.is_empty(),
        "{:?}",
        result.output.diagnostics
    );
    assert!(result.stats.executed_ops <= options.budget.max_ops);
    let snapshot = saved(&runtime);
    let bound = runtime.bind_product_save_snapshot(snapshot).unwrap();
    (
        runtime
            .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
            .unwrap(),
        result,
    )
}

fn product_remaining(runtime: &ArcweftRuntimeExecutor) -> u64 {
    let FlowFiberStatus::DurationWaiting(wait) = &runtime.fiber().frame.status else {
        panic!("expected Duration wait: {:?}", runtime.fiber().frame.status)
    };
    wait.remaining().as_nanos()
}

#[test]
fn retained_variant_callable_resumes_after_a_wait_and_awbc_save() {
    let body = r#"
enum Packet<T> { Other, Payload { keep: T, drop: i64 } }
fn take<T>(.Payload { keep, .. }: Packet<T>) -> T { keep }
flow main() -> i64 {
    let offset = 1i64;
    let packet: Packet<(i64 -> i64 effects {})> = .Payload(
        drop = { log.info("drop"); 7i64 },
        keep = { log.info("keep"); |n: i64| n + offset }
    );
    let callback = take(packet);
    wait(0.1s);
    return callback(41i64)
}
"#;
    let options = RuntimeStepOptions {
        mode: RuntimeStepMode::OneOp,
        budget: RuntimeStepBudget { max_ops: 1 },
        ..Default::default()
    };
    let mut native = native(body);
    let mut awbc = product(body, true);
    let append_logs = |step: &arcweft_core::step::RuntimeStepResult, logs: &mut Vec<String>| {
        logs.extend(step.output.effects.line.iter().filter_map(|effect| {
            if let arcweft_core::effect::LineEffectRequest::Log(log) = effect {
                Some(log.message.clone())
            } else {
                None
            }
        }));
    };
    let mut native_logs = Vec::new();
    let mut awbc_logs = Vec::new();
    let mut native_step = |engine: &mut Engine, nanos| {
        let step = engine.step(
            RuntimeStepInput {
                dt: LogicalDuration::from_nanos(nanos),
                ..Default::default()
            },
            options,
        );
        assert!(
            step.output.diagnostics.is_empty(),
            "{:?}",
            step.output.diagnostics
        );
        assert!(step.stats.executed_ops <= 1);
        append_logs(&step, &mut native_logs);
    };
    let mut awbc_step = |runtime, nanos| {
        let (runtime, step) = product_step_with_options(runtime, nanos, options);
        append_logs(&step, &mut awbc_logs);
        runtime
    };
    for _ in 0..128 {
        if matches!(
            native.fiber().frame.status,
            FlowFiberStatus::DurationWaiting(_)
        ) {
            break;
        }
        native_step(&mut native, 0);
    }
    for _ in 0..128 {
        if matches!(
            awbc.fiber().frame.status,
            FlowFiberStatus::DurationWaiting(_)
        ) {
            break;
        }
        awbc = awbc_step(awbc, 0);
    }
    assert_eq!(remaining(&native), 100_000_000);
    assert_eq!(product_remaining(&awbc), 100_000_000);
    native_step(&mut native, 40_000_000);
    awbc = awbc_step(awbc, 40_000_000);
    assert_eq!(remaining(&native), 60_000_000);
    assert_eq!(product_remaining(&awbc), 60_000_000);
    native_step(&mut native, 60_000_000);
    awbc = awbc_step(awbc, 60_000_000);
    for _ in 0..128 {
        if matches!(native.fiber().frame.status, FlowFiberStatus::Done(_)) {
            break;
        }
        native_step(&mut native, 0);
    }
    for _ in 0..128 {
        if matches!(awbc.fiber().frame.status, FlowFiberStatus::Done(_)) {
            break;
        }
        awbc = awbc_step(awbc, 0);
    }
    let returned = FlowFiberStatus::Done(FlowExit::Return("42".into()));
    assert_eq!(native.fiber().frame.status, returned);
    assert_eq!(awbc.fiber().frame.status, returned);
    assert_eq!(native_logs, ["drop", "keep"]);
    assert_eq!(awbc_logs, ["drop", "keep"]);
}

#[test]
fn staged_attached_defaults_resume_cleanup_and_thread_await() {
    let body = r#"
fn stage<A, B>(prefix: A)(later: B, label: String, seed: DialogueContent, inspect: B -> String effects {})[body: DialogueContent = {
    let _ = prefix
    log.info(label)
    log.info(inspect(later))
    if label == "default-1" {
        defer {
            log.info("cleanup-enter")
            wait(0.1s)
            log.info("cleanup-resume")
        }
    } else {
        let child = thread {
            log.info("thread-enter")
            wait(0.1s)
            log.info("thread-resume")
            return 1i64
        }
        let joined = await child
        if joined == 1i64 { log.info("joined") }
    }
    seed
}] -> DialogueContent {
    log.info("body")
    body
}

flow main() -> i64 {
    let shared = stage({ log.info("prefix"); 7i64 })
    let _ = shared(
        label = { log.info("label-1"); "default-1" },
        later = { log.info("later-1"); "left" },
        seed = fmt("first"),
        inspect = |value: String| value
    )
    let _ = shared(
        label = { log.info("label-2"); "default-2" },
        later = { log.info("later-2"); 40i64 },
        seed = fmt("second"),
        inspect = |value: i64| if value == 40i64 { "right" } else { "unexpected" }
    )
    return 42i64
}
"#;
    let options = RuntimeStepOptions {
        mode: RuntimeStepMode::OneOp,
        budget: RuntimeStepBudget { max_ops: 1 },
        ..Default::default()
    };
    let (mut engine, executor) = artifact_bound_entry(body, "staged-default.arcw");
    assert_staged_default_waits(|nanos| {
        engine.step(
            RuntimeStepInput {
                dt: LogicalDuration::from_nanos(nanos),
                ..Default::default()
            },
            options,
        )
    });

    let mut product = Some(executor);
    assert_staged_default_waits(|nanos| {
        let mut runtime = product.take().unwrap();
        program_recovery::reensure_program_tasks(
            runtime.recoverable_dispatches(),
            |input, options| runtime.step(input, options),
        );
        let (restored, result) = product_step_with_options(runtime, nanos, options);
        product = Some(restored);
        result
    });
}

fn artifact_bound_entry(body: &str, name: &str) -> (Engine, ArcweftRuntimeExecutor) {
    let source = format!("{body}\nentry cli @entry.main {{ goto @flow.main }}\n");
    let mut compiled = compile_source(&source).unwrap();
    let [entry] = compiled.plan.entries() else {
        panic!("one Flow entry")
    };
    let program =
        AwbcLowerer::for_entry(&compiled.plan, &compiled.dialogue_content, name, &entry.id)
            .lower()
            .unwrap()
            .program;
    let bytes = program.encode_canonical().unwrap();
    let decoded = AwbcProgram::decode_canonical(&bytes, Default::default()).unwrap();
    assert_eq!(decoded, program);
    let artifact =
        RuntimeArtifactFingerprint::try_from_bytes(*blake3::hash(&bytes).as_bytes()).unwrap();
    compiled.plan.bind_artifact(artifact).unwrap();
    (
        native_plan(compiled.plan),
        ArcweftRuntimeExecutor::from_awbc_product(decoded, AwbcEntryId(0)).unwrap(),
    )
}

fn assert_staged_default_waits(mut step: impl FnMut(u64) -> RuntimeStepResult) {
    fn next_boundary(
        step: &mut impl FnMut(u64) -> RuntimeStepResult,
        elapsed: u64,
    ) -> (RuntimeStepResult, Vec<String>, usize) {
        let mut logs = Vec::new();
        let mut program_starts = 0;
        for tick in 0..256 {
            let result = step(if tick == 0 { elapsed } else { 0 });
            assert!(
                result.output.diagnostics.is_empty(),
                "{:?}",
                result.output.diagnostics
            );
            for submission in &result.output.requests.tasks {
                use arcweft_core::task::{TaskHandleType, TaskRequest};
                assert!(matches!(
                    &submission.spec().request,
                    TaskRequest::Program(_)
                ));
                assert!(matches!(
                    submission.spec().producer.handle_type(),
                    TaskHandleType::ThreadHandle { .. }
                ));
                program_starts += 1;
            }
            assert!(result.stats.executed_ops <= 1);
            logs.extend(result.output.effects.line.iter().filter_map(|effect| {
                let arcweft_core::effect::LineEffectRequest::Log(log) = effect else {
                    return None;
                };
                Some(log.message.clone())
            }));
            if matches!(
                result.stop_reason,
                RuntimeStepStopReason::Blocked | RuntimeStepStopReason::Done
            ) {
                return (result, logs, program_starts);
            }
        }
        panic!("default did not reach a wait or return: {logs:?}");
    }

    let mut blocked_after = |elapsed, expected: &[&str], expected_starts| {
        let (result, logs, program_starts) = next_boundary(&mut step, elapsed);
        assert_eq!(result.stop_reason, RuntimeStepStopReason::Blocked);
        assert_eq!(logs, expected);
        assert_eq!(program_starts, expected_starts);
        if elapsed == 40_000_000 {
            assert_eq!(result.stats.executed_ops, 0);
        }
    };
    blocked_after(
        0,
        &[
            "prefix",
            "label-1",
            "later-1",
            "default-1",
            "left",
            "cleanup-enter",
        ],
        0,
    );
    blocked_after(40_000_000, &[], 0);
    blocked_after(
        60_000_000,
        &[
            "cleanup-resume",
            "body",
            "label-2",
            "later-2",
            "default-2",
            "right",
            "thread-enter",
        ],
        1,
    );
    blocked_after(40_000_000, &[], 0);
    let (result, logs, program_starts) = next_boundary(&mut step, 60_000_000);
    assert_eq!(
        result.fiber_status,
        FlowFiberStatus::Done(FlowExit::Return("42".into()))
    );
    assert_eq!(logs, ["thread-resume", "joined", "body"]);
    assert_eq!(program_starts, 0);
}

#[test]
fn recursive_effectful_functions_resume_with_a_shared_generic_prefix() {
    let body = r#"
fn left<T>(value: T, count: i64) -> T {
    log.info("left")
    if count == 0i64 { value } else { right(value, count - 1i64) }
}
fn right<T>(value: T, count: i64) -> T {
    log.info("right")
    if count == 0i64 { value } else { left(value, count - 1i64) }
}
fn stage<A, B>(prefix: A)(value: B, count: i64) -> B {
    let _ = prefix
    left(value, count)
}
flow main() -> i64 {
    let callback: (i64, i64) -> i64 effects { log.write } = right
    let shared = stage({ log.info("prefix"); 7i64 })
    wait(0.1s)
    let text = shared("retained", 1i64)
    if text == "retained" {
        return callback(shared(42i64, 2i64), 1i64)
    }
    return 0i64
}
"#;
    assert_shared_prefix_wait_in_both_executors(
        native(body),
        product(body, true),
        &["left", "right", "left", "right", "left", "right", "left"],
    );
}

#[test]
fn shared_prefix_restores_independent_callback_effects_in_an_attached_default() {
    let body = r#"
fn repeat<T>(callback: T -> i64, value: T, remaining: i64) -> i64 {
    if remaining == 0i64 { callback(value) } else { repeat(callback, value, remaining - 1i64) }
}

fn staged<A, B>(prefix: A)(later: B, callback: B -> i64, remaining: i64)[body: DialogueContent = {
    let _ = prefix
    let value = repeat(callback, later, remaining)
    if value == 42i64 { log.info("default") }
    fmt("default")
}] -> DialogueContent { body }
flow main() -> i64 {
    let shared = staged({ log.info("prefix"); 7i64 })
    let message = "captured"
    let increment = 1i64
    wait(0.1s)
    let _ = shared("text", |value: String| {
        log.info(message)
        if value == "text" { 42i64 } else { 0i64 }
    }, 1i64)
    let _ = shared(41i64, |value: i64| value + increment, 1i64)
    return 42i64
}
"#;
    let (engine, executor) = artifact_bound_entry(body, "staged-callback-effects.arcw");
    assert_shared_prefix_wait_in_both_executors(
        engine,
        executor,
        &["captured", "default", "default"],
    );
}

#[test]
fn annotated_callbacks_returned_from_one_prefix_survive_a_wait() {
    let body = r#"
fn repeat<T>(callback: T -> i64, value: T, remaining: i64) -> i64 {
    if remaining == 0i64 { callback(value) } else { repeat(callback, value, remaining - 1i64) }
}

fn prepare<A, B>(prefix: A, later: B)[body: DialogueContent = {
    let _ = prefix
    let _ = later
    log.info("default")
    fmt("default")
}] -> DialogueContent { body }

fn deliver<A, B>(prefix: A)(later: B, callback: B -> i64) -> (B -> i64) {
    let _ = prepare(prefix, later)
    callback
}
flow main() -> i64 {
    let shared = deliver({ log.info("prefix"); 7i64 })
    let message = "captured"
    let increment = 1i64
    let text: String -> i64 = shared({ log.info("text argument"); "text" }, |value: String| {
        log.info(message)
        if value == "text" { 1i64 } else { 0i64 }
    })
    let number: i64 -> i64 = shared({ log.info("number argument"); 40i64 }, |value: i64| value + increment)
    wait(0.1s)
    return repeat(text, "text", 1i64) + repeat(number, 40i64, 1i64)
}
"#;
    let (engine, executor) = artifact_bound_entry(body, "annotated-callback-resume.arcw");
    assert_wait_in_both_executors(
        engine,
        executor,
        &[
            "prefix",
            "text argument",
            "default",
            "number argument",
            "default",
        ],
        &["captured"],
    );
}

#[test]
fn recursive_body_function_values_resume_with_a_shared_generic_prefix() {
    let body = r#"
fn left<T>(value: T, count: i64) -> T {
    log.info("left")
    if count == 0i64 { value } else {
        let recur = right
        recur(value, count - 1i64)
    }
}
fn right<T>(value: T, count: i64) -> T {
    log.info("right")
    if count == 0i64 { value } else {
        let recur = left
        recur(value, count - 1i64)
    }
}
fn stage<A, B>(prefix: A)(value: B, count: i64) -> B {
    let _ = prefix
    left(value, count)
}
flow main() -> i64 {
    let callback = right
    let shared = stage({ log.info("prefix"); 7i64 })
    wait(0.1s)
    let text = shared("retained", 1i64)
    if text == "retained" {
        return callback(shared(42i64, 2i64), 1i64)
    }
    return 0i64
}
"#;
    assert_shared_prefix_wait_in_both_executors(
        native(body),
        product(body, true),
        &["left", "right", "left", "right", "left", "right", "left"],
    );
}

#[test]
fn annotated_recursive_function_values_resume_after_wait() {
    let body = r#"
fn descend(value: i64, remaining: i64) -> i64 {
    log.info("visit")
    if remaining == 0i64 { value } else {
        let recur: (i64, i64) -> i64 effects { log.write } = descend
        recur(value, remaining - 1i64)
    }
}
flow main() -> i64 {
    let retained: (i64, i64) -> i64 effects { log.write } = descend
    let value = { log.info("prefix"); 42i64 }
    wait(0.1s)
    return retained(value, 2i64)
}
"#;
    let (engine, executor) = artifact_bound_entry(body, "annotated-recursive-function.arcw");
    assert_shared_prefix_wait_in_both_executors(engine, executor, &["visit", "visit", "visit"]);
}

#[test]
fn recursive_body_attached_prefix_restores_before_inferred_default_execution() {
    let body = r#"
fn fallback<T>(value: T)(seed: DialogueContent, depth: i64)[body: DialogueContent = {
    log.info("default")
    if depth == 0i64 { seed } else {
        let recur = fallback(value)
        recur(seed, depth - 1i64)
    }
}] -> DialogueContent { body }
flow main() -> i64 {
    let shared = fallback({ log.info("prefix"); "captured" })
    wait(0.1s)
    let _ = shared(fmt("first"), 1i64)
    let _ = shared(fmt("second"), 2i64)
    return 42i64
}
"#;
    let (engine, executor) = artifact_bound_entry(body, "recursive-attached-default.arcw");
    assert_shared_prefix_wait_in_both_executors(
        engine,
        executor,
        &["default", "default", "default", "default", "default"],
    );
}
#[test]
fn project_calls_accept_callbacks_with_fewer_effects_than_the_parameter() {
    let body = r#"
fn direct(handler: i64 -> i64 effects { log.write }) -> i64 { handler(41i64) }
fn repeat<T>(callback: T -> i64, value: T, remaining: i64) -> i64 {
    if remaining == 0i64 { callback(value) } else { repeat(callback, value, remaining - 1i64) }
}
fn staged<A, B>(prefix: A)(later: B, callback: B -> i64 effects { log.write })[body: DialogueContent = {
    let _ = prefix
    let value = repeat(callback, later, 1i64)
    if value == 42i64 { log.info("default") }
    fmt("default")
}] -> DialogueContent { body }
flow main() -> i64 {
    let shared = staged({ log.info("prefix"); 7i64 })
    let message = "captured"
    let increment = 1i64
    wait(0.1s)
    let _ = shared("text", |value: String| {
        log.info(message)
        if value == "text" { 42i64 } else { 0i64 }
    })
    let _ = shared(41i64, |value: i64| value + increment)
    let invoke = direct
    return invoke(|value: i64| value + increment)
}
"#;
    let (engine, executor) = artifact_bound_entry(body, "explicit-callback-effects.arcw");
    assert_shared_prefix_wait_in_both_executors(
        engine,
        executor,
        &["captured", "default", "default"],
    );
}

#[test]
fn same_group_partial_closure_resumes_with_its_capture_and_prefix() {
    let body = r#"
flow main() -> i64 {
    let offset = 1i64
    let add = |a: i64, b: i64| { log.info("body"); a + b + offset }
    let tail = add({ log.info("prefix"); 40i64 })
    wait(0.1s)
    return tail({ log.info("suffix"); 1i64 })
}
"#;
    assert_shared_prefix_wait_in_both_executors(
        native(body),
        product(body, true),
        &["suffix", "body"],
    );
}

#[test]
fn declared_positional_partial_resumes_with_its_prefix() {
    let body = r#"
fn add(a: i64, b: i64) -> i64 {
    log.info("body")
    a + b
}
flow main() -> i64 {
    let tail = add([{ log.info("prefix"); 40i64 }]...)
    wait(0.1s)
    let first = tail({ log.info("first"); 1i64 })
    return tail({ log.info("second"); 1i64 }) + first - 40i64
}
"#;
    assert_shared_prefix_wait_in_both_executors(
        native(body),
        product(body, true),
        &["first", "body", "second", "body"],
    );
}

#[test]
fn same_group_generic_prefix_resumes_with_independent_later_types() {
    let body = r#"
fn keep<T>(first: i64, second: T) -> i64 {
    log.info("body")
    first
}
flow main() -> i64 {
    let tail = keep({ log.info("prefix"); 40i64 })
    wait(0.1s)
    let first = tail({ log.info("first"); "later" })
    return tail({ log.info("second"); true }) + first - 38i64
}
"#;
    assert_shared_prefix_wait_in_both_executors(
        native(body),
        product(body, true),
        &["first", "body", "second", "body"],
    );
}

#[test]
fn function_value_generic_prefix_repeats_after_wait_and_public_restore() {
    let body = r#"
fn keep<T>(first: i64, second: i64, third: T) -> i64 {
    log.info("body")
    first + second
}
flow main() -> i64 {
    let function = keep
    let middle = function({ log.info("prefix"); 20i64 })
    wait(0.1s)
    let tail = middle({ log.info("middle"); 1i64 })
    let first = tail({ log.info("first"); "later" })
    return tail({ log.info("second"); true }) + first
}
"#;
    assert_shared_prefix_wait_in_both_executors(
        native(body),
        product(body, true),
        &["middle", "first", "body", "second", "body"],
    );
}

#[test]
fn function_value_effect_prefix_repeats_after_wait_and_public_restore() {
    for declaration in [
        "fn invoke(seed: i64, callback: i64 -> i64) -> i64 { callback(seed) }",
        "fn invoke(seed: i64)(callback: i64 -> i64) -> i64 { callback(seed) }",
    ] {
        let body = format!(
            r#"
{declaration}
flow main() -> i64 {{
    let function = invoke
    let tail = function({{ log.info("prefix"); 21i64 }})
    wait(0.1s)
    let first = tail(|value| {{ log.info("effectful"); value }})
    return tail(|value| value) + first
}}
"#
        );
        assert_shared_prefix_wait_in_both_executors(
            native(&body),
            product(&body, true),
            &["effectful"],
        );
    }
}

#[test]
fn returned_partial_restores_its_inferred_latent_effect_after_wait() {
    for bind in ["add(seed)", "let function = add; function(seed)"] {
        let body = format!(
            r#"
fn add(first: i64, second: i64) -> i64 {{ log.info("body"); first + second }}
fn bind(seed: i64) -> i64 -> i64 {{ {bind} }}
flow main() -> i64 {{
    let tail = bind({{ log.info("prefix"); 40i64 }})
    wait(0.1s)
    return tail(2i64)
}}
"#
        );
        assert_shared_prefix_wait_in_both_executors(native(&body), product(&body, true), &["body"]);
    }
}

fn assert_shared_prefix_wait_in_both_executors(
    engine: Engine,
    executor: ArcweftRuntimeExecutor,
    after_wait: &[&str],
) {
    assert_wait_in_both_executors(engine, executor, &["prefix"], after_wait);
}

fn assert_wait_in_both_executors(
    mut engine: Engine,
    executor: ArcweftRuntimeExecutor,
    before_wait: &[&str],
    after_wait: &[&str],
) {
    let options = RuntimeStepOptions {
        mode: RuntimeStepMode::OneOp,
        budget: RuntimeStepBudget { max_ops: 1 },
        ..Default::default()
    };
    assert_prefix_resume(before_wait, after_wait, |nanos| {
        engine.step(
            RuntimeStepInput {
                dt: LogicalDuration::from_nanos(nanos),
                ..Default::default()
            },
            options,
        )
    });

    let mut executor = Some(executor);
    assert_prefix_resume(before_wait, after_wait, |nanos| {
        let (restored, result) =
            product_step_with_options(executor.take().unwrap(), nanos, options);
        executor = Some(restored);
        result
    });
}

fn assert_prefix_resume(
    before_wait: &[&str],
    after_wait: &[&str],
    mut step: impl FnMut(u64) -> RuntimeStepResult,
) {
    let mut next_boundary = |elapsed| {
        let mut logs = Vec::new();
        let mut waits = Vec::new();
        let mut executed = 0;
        for tick in 0..256 {
            let result = step(if tick == 0 { elapsed } else { 0 });
            assert!(
                result.output.diagnostics.is_empty(),
                "{:?}",
                result.output.diagnostics
            );
            assert!(result.stats.executed_ops <= 1);
            assert!(
                !matches!(result.fiber_status, FlowFiberStatus::Failed(_)),
                "{:?}",
                result.fiber_status
            );
            executed += result.stats.executed_ops;
            for effect in result.output.effects.line {
                use arcweft_core::effect::{LineEffectRequest, RuntimeWaitTarget};
                match effect {
                    LineEffectRequest::Log(log) => logs.push(log.message),
                    LineEffectRequest::Wait(RuntimeWaitTarget::Duration(duration)) => {
                        waits.push(duration);
                    }
                    other => panic!("unexpected recursive call effect: {other:?}"),
                }
            }
            if matches!(
                result.stop_reason,
                RuntimeStepStopReason::Blocked | RuntimeStepStopReason::Done
            ) {
                return (result.fiber_status, result.stats.executed_ops, logs, waits);
            }
        }
        panic!(
            "recursive call executed {executed} operations without reaching a wait or return: {logs:?}"
        );
    };
    let (status, _, logs, waits) = next_boundary(0);
    assert!(matches!(status, FlowFiberStatus::DurationWaiting(_)));
    assert_eq!(logs, before_wait);
    assert_eq!(waits, [LogicalDuration::from_nanos(100_000_000)]);
    let (status, ops, logs, waits) = next_boundary(40_000_000);
    assert!(matches!(status, FlowFiberStatus::DurationWaiting(_)));
    assert_eq!(ops, 0);
    assert!(logs.is_empty());
    assert!(waits.is_empty());
    let (status, _, logs, waits) = next_boundary(60_000_000);
    assert_eq!(status, FlowFiberStatus::Done(FlowExit::Return("42".into())));
    assert_eq!(logs, after_wait);
    assert!(waits.is_empty());
}

fn finish_product(runtime: ArcweftRuntimeExecutor) {
    finish_product_return(runtime, "42");
}

fn finish_product_return(mut runtime: ArcweftRuntimeExecutor, expected: &str) {
    for _ in 0..128 {
        if matches!(runtime.fiber().frame.status, FlowFiberStatus::Done(_)) {
            assert_eq!(
                runtime.fiber().frame.status,
                FlowFiberStatus::Done(FlowExit::Return(expected.into()))
            );
            return;
        }
        (runtime, _) = product_step(runtime, 0);
    }
    panic!(
        "Product wait did not resume: {:?}",
        runtime.fiber().frame.status
    );
}

#[test]
fn decoded_awbc_wait_preserves_remaining_time_through_each_step_public_save() {
    for selected in [false, true] {
        for expression in ["0.1s", "delay()", "if true { delay() } else { 0.35s }"] {
            let body = format!(
                "fn delay() -> Duration {{ 0.1s }}\nflow main() -> i64 {{ wait({expression}); return 42i64 }}"
            );
            let (mut runtime, _) = product_step(product(&body, selected), u64::MAX);
            assert_eq!(product_remaining(&runtime), 100_000_000);
            for (elapsed, expected) in [(0, 100_000_000), (99_999_999, 1)] {
                (runtime, _) = product_step(runtime, elapsed);
                assert_eq!(product_remaining(&runtime), expected);
            }
            (runtime, _) = product_step(runtime, 1);
            finish_product(runtime);
        }
    }
}

#[test]
fn decoded_awbc_zero_and_sequential_waits_keep_the_original_time_boundary() {
    for selected in [false, true] {
        finish_product(product(
            "flow main() -> i64 { wait(0s); return 42i64 }",
            selected,
        ));
        let (mut runtime, _) = product_step(
            product(
                "flow main() -> i64 { wait(0.1s); wait(0.35s); return 42i64 }",
                selected,
            ),
            0,
        );
        assert_eq!(product_remaining(&runtime), 100_000_000);
        (runtime, _) = product_step(runtime, u64::MAX);
        assert_eq!(product_remaining(&runtime), 350_000_000);
        (runtime, _) = product_step(runtime, 349_999_999);
        assert_eq!(product_remaining(&runtime), 1);
        (runtime, _) = product_step(runtime, 2);
        finish_product(runtime);
    }
}

#[test]
fn decoded_awbc_child_wait_can_finish_while_parent_waits_and_is_saved() {
    let body = "flow main() -> i64 {\n thread worker { wait(0.035s); log.info(\"child\") }\n wait(0.1s)\n return 42i64\n}";
    for selected in [false, true] {
        let (mut runtime, _) = product_step(product(body, selected), 0);
        assert_eq!(product_remaining(&runtime), 100_000_000);
        let result;
        (runtime, result) = product_step(runtime, 35_000_000);
        assert_eq!(product_remaining(&runtime), 65_000_000);
        assert_eq!(result.output.effects.line.iter().filter(|effect| matches!(effect, arcweft_core::effect::LineEffectRequest::Log(log) if log.message == "child")).count(), 1);
        (runtime, _) = product_step(runtime, 65_000_000);
        finish_product(runtime);
    }
}

#[test]
fn decoded_awbc_wait_cold_restore_uses_the_original_instruction_and_remainder() {
    let body = "flow main() -> i64 { wait(0.1s); return 42i64 }";
    for selected in [false, true] {
        let (mut runtime, _) = product_step(product(body, selected), 0);
        (runtime, _) = product_step(runtime, 40_000_000);
        let snapshot = saved(&runtime);
        drop(runtime);
        let fresh = product(body, selected);
        let bound = fresh.bind_product_save_snapshot(snapshot).unwrap();
        let restored = fresh
            .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
            .unwrap();
        assert_eq!(product_remaining(&restored), 60_000_000);
        let (runtime, _) = product_step(restored, 60_000_000);
        finish_product(runtime);
    }
}

#[test]
fn decoded_awbc_wait_rejects_forged_resume_status_and_source_without_mutation() {
    use arcweft_core::awbc::fiber::{FiberResumeTarget, FiberStatus, FiberSuspensionReason};
    let (mut runtime, _) = product_step(
        product("flow main() -> i64 { wait(0.1s); return 42i64 }", false),
        0,
    );
    let original = saved(&runtime);
    for case in 0..4 {
        let mut invalid = original.clone();
        match case {
            0 => {
                invalid.fiber.suspension.as_mut().unwrap().resume =
                    FiberResumeTarget::Exact(invalid.fiber.cursor)
            }
            1 => invalid.fiber.status = FiberStatus::Running,
            2 => {
                invalid.fiber.suspension.as_mut().unwrap().reason =
                    FiberSuspensionReason::BudgetYield
            }
            3 => invalid.fiber.cursor.instruction_offset += 1,
            _ => unreachable!(),
        }
        let bound = runtime.bind_product_save_snapshot(invalid).unwrap();
        let rejected = runtime
            .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
            .expect_err("forged Duration state must fail full restore admission");
        (runtime, _) = rejected.into_parts();
        assert_eq!(
            saved(&runtime),
            original,
            "rejection changed live state for forgery {case}"
        );
    }
    let (runtime, _) = product_step(runtime, 100_000_000);
    finish_product(runtime);
}

#[test]
fn decoded_awbc_wait_rejects_a_replaced_source_instruction_atomically() {
    use arcweft_core::awbc::schema::AwbcInstruction;
    let (mut runtime, _) = product_step(
        product("flow main() -> i64 { wait(0.1s); return 42i64 }", false),
        0,
    );
    let original = saved(&runtime);
    let mut replacement = runtime.product_awbc_program().unwrap().clone();
    let cursor = original.fiber.cursor;
    let instruction = (replacement.blocks[cursor.block.index()].instructions.start
        + cursor.instruction_offset) as usize;
    assert!(matches!(
        replacement.instructions[instruction],
        AwbcInstruction::EmitEffect { .. }
    ));
    replacement.instructions[instruction] = AwbcInstruction::Nop;
    replacement
        .verify(Default::default(), Default::default())
        .unwrap();
    assert!(runtime.replace_product_awbc_program(replacement).is_err());
    assert_eq!(saved(&runtime), original);
    let (runtime, _) = product_step(runtime, 100_000_000);
    finish_product(runtime);
}

#[test]
fn decoded_awbc_compatible_body_replacement_keeps_elapsed_wait_and_uses_new_tail() {
    for selected in [false, true] {
        let (mut runtime, _) = product_step(
            product("flow main() -> i64 { wait(0.1s); return 42i64 }", selected),
            0,
        );
        (runtime, _) = product_step(runtime, 40_000_000);
        let replacement = product("flow main() -> i64 { wait(0.2s); return 43i64 }", selected);
        runtime
            .replace_admitted_product_awbc_program(
                replacement.admitted_product_awbc_program().unwrap().clone(),
            )
            .unwrap();
        assert_eq!(product_remaining(&runtime), 60_000_000);
        (runtime, _) = product_step(runtime, 60_000_000);
        finish_product_return(runtime, "43");
    }
}

#[test]
fn decoded_awbc_wait_resumes_under_zero_budget_without_executing_its_tail() {
    for selected in [false, true] {
        let (mut runtime, _) = product_step(
            product("flow main() -> i64 { wait(0.1s); return 42i64 }", selected),
            0,
        );
        let result = runtime.step(
            RuntimeStepInput {
                dt: LogicalDuration::from_nanos(100_000_000),
                ..Default::default()
            },
            RuntimeStepOptions {
                budget: RuntimeStepBudget { max_ops: 0 },
                ..Default::default()
            },
        );
        assert!(result.output.diagnostics.is_empty());
        assert_eq!(result.stats.executed_ops, 0);
        assert_eq!(runtime.fiber().frame.status, FlowFiberStatus::Running);
        let bound = runtime.bind_product_save_snapshot(saved(&runtime)).unwrap();
        finish_product(
            runtime
                .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
                .unwrap(),
        );
    }
}

#[test]
fn effectful_duration_operand_is_evaluated_once_across_native_and_awbc_suspension() {
    let body = "fn delay() -> Duration effects { log.write } { log.info(\"operand\"); 0.1s }\nflow main() -> i64 { wait(delay()); return 42i64 }";
    let count = |result: &arcweft_core::step::RuntimeStepResult| {
        result.output.effects.line.iter().filter(|effect| matches!(effect, arcweft_core::effect::LineEffectRequest::Log(log) if log.message == "operand")).count()
    };
    let mut engine = native(body);
    assert_eq!(count(&step(&mut engine, 0)), 1);
    assert_eq!(count(&step(&mut engine, 50_000_000)), 0);
    assert_eq!(count(&step(&mut engine, 50_000_000)), 0);
    finish(&mut engine);
    for selected in [false, true] {
        let (mut runtime, result) = product_step(product(body, selected), 0);
        assert_eq!(count(&result), 1);
        for dt in [50_000_000, 50_000_000] {
            let result;
            (runtime, result) = product_step(runtime, dt);
            assert_eq!(count(&result), 0);
        }
        finish_product(runtime);
    }
}

#[test]
fn standalone_awbc_cancellation_retires_wait_without_executing_the_tail() {
    use arcweft_core::awbc::{
        fiber::{FiberState, FiberStatus, FiberSuspensionReason},
        schema::AwbcEntryId,
        vm::{self, VmExit, VmStepOptions},
    };
    let runtime = product(
        "flow main() -> i64 { wait(0.1s); log.info(\"tail\"); return 42i64 }",
        false,
    );
    let program = runtime.product_awbc_program().unwrap();
    let fingerprint = arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes(
        *blake3::hash(&program.encode_canonical().unwrap()).as_bytes(),
    )
    .unwrap();
    let context = vm::VmExecutionContext::for_program(
        fingerprint,
        runtime.admitted_product_awbc_program().unwrap().clone(),
    );
    let mut fiber = FiberState::for_entry(program, AwbcEntryId(0), 1, 65_536).unwrap();
    let mut host = vm::RejectingVmHost;
    for _ in 0..128 {
        if matches!(
            fiber
                .suspension
                .as_ref()
                .map(|suspension| &suspension.reason),
            Some(FiberSuspensionReason::DurationWait(_))
        ) {
            break;
        }
        let result = vm::step_with_host_context(
            program,
            &mut fiber,
            VmStepOptions::default(),
            &context,
            &mut host,
        )
        .unwrap();
        match result.exit {
            VmExit::Running => {}
            VmExit::Suspended(notice) => assert_eq!(
                notice.kind,
                arcweft_core::awbc::fiber::FiberSuspensionKind::DurationWait
            ),
            exit => panic!("unexpected pre-cancellation exit: {exit:?}"),
        }
    }
    assert!(matches!(
        fiber
            .suspension
            .as_ref()
            .map(|suspension| &suspension.reason),
        Some(FiberSuspensionReason::DurationWait(_))
    ));
    fiber
        .advance_duration_wait(program, LogicalDuration::from_nanos(40_000_000))
        .unwrap();
    let cancelled = vm::cancel_fiber(program, &mut fiber).unwrap();
    assert!(matches!(cancelled.exit, VmExit::Cancelled));
    assert_eq!(fiber.status, FiberStatus::Cancelled);
    assert!(fiber.suspension.is_none());
    assert!(cancelled.observations.is_empty());
    fiber
        .advance_duration_wait(program, LogicalDuration::from_nanos(u64::MAX))
        .unwrap();
    let result = vm::step_with_host_context(
        program,
        &mut fiber,
        VmStepOptions::default(),
        &context,
        &mut host,
    )
    .unwrap();
    assert!(matches!(result.exit, VmExit::Cancelled));
    assert!(result.observations.is_empty());
}

#[test]
fn generic_thread_wait_retains_its_duration_capture_and_return_value() {
    let body = "fn launch<T>(value: T, delay: Duration) -> ThreadHandle<T> effects { control.spawn } {\n thread { wait(delay); return value }\n}\nflow main() -> i64 { let child = launch(42i64, 0.1s); return await child }";
    let waits = |result: &arcweft_core::step::RuntimeStepResult| {
        result
            .output
            .effects
            .line
            .iter()
            .filter(|effect| matches!(effect, arcweft_core::effect::LineEffectRequest::Wait(_)))
            .count()
    };
    let mut engine = native(body);
    assert_eq!(waits(&step(&mut engine, 0)), 1);
    step(&mut engine, 99_999_999);
    assert!(!matches!(
        engine.fiber().frame.status,
        FlowFiberStatus::Done(_)
    ));
    step(&mut engine, 1);
    finish(&mut engine);
    for selected in [false, true] {
        let (mut runtime, result) = product_step(product(body, selected), 0);
        assert_eq!(waits(&result), 1);
        (runtime, _) = product_step(runtime, 99_999_999);
        assert!(!matches!(
            runtime.fiber().frame.status,
            FlowFiberStatus::Done(_)
        ));
        (runtime, _) = product_step(runtime, 1);
        finish_product(runtime);
    }
}

#[test]
fn loop_waits_preserve_the_owning_continuation_across_save_and_time_overshoot() {
    let body = "flow main() -> i64 { for delay in [0.1s, 0.2s] { wait(delay) }; return 42i64 }";
    let mut engine = native(body);
    step(&mut engine, 0);
    assert_eq!(remaining(&engine), 100_000_000);
    step(&mut engine, u64::MAX);
    assert_eq!(remaining(&engine), 200_000_000);
    step(&mut engine, 200_000_000);
    finish(&mut engine);
    for selected in [false, true] {
        let (mut runtime, _) = product_step(product(body, selected), 0);
        assert_eq!(product_remaining(&runtime), 100_000_000);
        (runtime, _) = product_step(runtime, u64::MAX);
        assert_eq!(product_remaining(&runtime), 200_000_000);
        (runtime, _) = product_step(runtime, 200_000_000);
        finish_product(runtime);
    }
}

#[test]
fn loop_return_unwinds_parked_work_in_defer_order_after_wait() {
    let body = r#"
fn retained() -> i64 {
    defer { log.info("function cleanup") }
    for _ in [1i64, 2i64] {
        defer { log.info("iteration cleanup") }
        loop { return 42i64 }
    }
    0i64
}
flow main() -> i64 {
    for _ in [1i64, 2i64] {
        wait(0.1s)
        let result = retained()
        return result
    }
    return 0i64
}
"#;
    let (engine, executor) = artifact_bound_entry(body, "loop-return-defer.arcw");
    assert_wait_in_both_executors(
        engine,
        executor,
        &[],
        &["iteration cleanup", "function cleanup"],
    );
}

#[test]
fn decoded_awbc_one_operation_steps_save_before_and_during_the_wait() {
    for selected in [false, true] {
        let mut runtime = product("flow main() -> i64 { wait(0.1s); return 42i64 }", selected);
        let mut wait_count = 0;
        for _ in 0..128 {
            if matches!(
                runtime.fiber().frame.status,
                FlowFiberStatus::DurationWaiting(_)
            ) {
                break;
            }
            let result = runtime.step(Default::default(), Default::default());
            assert!(result.output.diagnostics.is_empty());
            assert!(result.stats.executed_ops <= 1);
            wait_count += result
                .output
                .effects
                .line
                .iter()
                .filter(|effect| matches!(effect, arcweft_core::effect::LineEffectRequest::Wait(_)))
                .count();
            let bound = runtime.bind_product_save_snapshot(saved(&runtime)).unwrap();
            runtime = runtime
                .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
                .unwrap();
        }
        assert_eq!(wait_count, 1);
        assert_eq!(product_remaining(&runtime), 100_000_000);
        (runtime, _) = product_step(runtime, 100_000_000);
        finish_product(runtime);
    }
}
