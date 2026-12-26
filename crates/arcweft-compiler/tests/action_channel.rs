//! Source Action effects retain typed message custody in their real sessions.

use arcweft_compiler::source::compile_source;
use arcweft_core::{
    awbc::{
        product_step::{AwbcProductExecutorSaveSnapshot, AwbcProductStepExecutor},
        schema::{AwbcEntryId, AwbcProgram},
    },
    engine::{Engine, FlowExit, FlowFiberStatus},
    step::{RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions},
};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;

#[path = "support/program_recovery.rs"]
mod program_recovery;

fn options() -> RuntimeStepOptions {
    RuntimeStepOptions {
        mode: RuntimeStepMode::OneOp,
        ..Default::default()
    }
}

fn compile(body: &str) -> (arcweft_compiler::types::CompiledSource, AwbcProgram) {
    let source = format!(
        "pub action @action:.feedback.submit submit(value: i64)\n{body}\nentry cli @entry.main {{ goto @flow.main }}\n"
    );
    let compiled = compile_source(&source).unwrap_or_else(|error| panic!("{error:?}"));
    let program = AwbcLowerer::new(
        &compiled.plan,
        &compiled.dialogue_content,
        "action_channel.arcw",
    )
    .lower()
    .unwrap()
    .program;
    (compiled, program)
}

fn assert_source_emission(body: &str) {
    let (compiled, program) = compile(body);
    let encoded = program.encode_canonical().unwrap();
    let decoded = AwbcProgram::decode_canonical(&encoded, Default::default()).unwrap();
    let [flow] = compiled.plan.flows() else {
        panic!("one source Flow");
    };
    let flow = flow.id.clone();
    let mut native = Engine::for_flow(compiled.plan, &flow).unwrap();
    for _ in 0..64 {
        let result = native.step(RuntimeStepInput::default(), options());
        assert!(
            result.output.diagnostics.is_empty(),
            "{:?}",
            result.output.diagnostics
        );
        assert!(result.output.effects.line.is_empty());
        assert!(result.output.requests.tasks.is_empty());
        if matches!(native.fiber().frame.status, FlowFiberStatus::Done(_)) {
            break;
        }
    }
    assert_eq!(
        native.fiber().frame.status,
        FlowFiberStatus::Done(FlowExit::Return("42".into()))
    );

    let mut product = AwbcProductStepExecutor::for_entry(decoded, AwbcEntryId(0), 64).unwrap();
    let mut finished = false;
    let mut messages = 0;
    for _ in 0..64 {
        let result = product.step(RuntimeStepInput::default(), options());
        assert!(
            result.output.diagnostics.is_empty(),
            "{:?}",
            result.output.diagnostics
        );
        assert!(result.output.effects.line.is_empty());
        assert!(result.output.requests.tasks.is_empty());
        let image = product.snapshot().unwrap();
        let saved =
            AwbcProductExecutorSaveSnapshot::from_live(&image, product.admitted_program()).unwrap();
        assert!(saved.actions.len() >= messages);
        messages = saved.actions.len();
        assert!(messages <= 1, "one authored emission must not replay");
        for (key, declaration, payload) in &saved.actions {
            let arcweft_core::value::AwbcRuntimeValueSnapshot::NominalRecord(record) = payload
            else {
                panic!("original nominal payload");
            };
            assert_eq!(*key, record.semantic_identity);
            let program = product.program();
            let row = &program.runtime_types[program.semantic_type_id(*key).unwrap().index()];
            assert_eq!(Some(declaration), row.nominal_declaration());
            assert_eq!(
                row.nominal_declaration()
                    .unwrap()
                    .action()
                    .unwrap()
                    .as_str(),
                "action.feedback.submit"
            );
            assert_eq!(record.fields.len(), 1);
            assert_eq!(
                record.fields[0].value,
                arcweft_core::value::AwbcRuntimeValueSnapshot::Int(
                    arcweft_core::value::RuntimeInt::I64(42)
                )
            );
        }
        let saved = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        finished = matches!(result.fiber_status, FlowFiberStatus::Done(_));
        product = product
            .restore_inert_snapshot_owned(saved)
            .unwrap_or_else(|(_, error)| panic!("Action save restore: {error}"));
        if finished {
            assert_eq!(
                result.fiber_status,
                FlowFiberStatus::Done(FlowExit::Return("42".into()))
            );
            break;
        }
    }
    assert!(finished, "bounded Product execution finishes");
    assert_eq!(
        messages, 1,
        "the emitted payload remains in the actual session save"
    );
}

#[test]
fn source_action_emission_reaches_native_and_decoded_product_without_host_effects() {
    assert_source_emission("flow main() -> i64 { emit(submit(value = 42i64)); return 42i64 }");
}

#[test]
fn external_typed_action_ingress_uses_the_original_fifo_in_every_executor_tier() {
    use arcweft_core::executor::{ArcweftExecutionTier, ArcweftRuntimeExecutor, RuntimeExecutor};
    use arcweft_core::value::{RuntimeInt, RuntimeValue};
    let (compiled, program) = compile(
        "flow main() -> i64 { let a = await receive(submit); let b = await receive(submit); return a.value * 1000i64 + b.value }",
    );
    let row = program
        .runtime_types
        .iter()
        .find(|row| {
            row.nominal_declaration()
                .and_then(|declaration| declaration.action())
                .is_some()
        })
        .unwrap();
    let payload_type = row.semantic_identity();
    let plan = std::sync::Arc::new(compiled.plan);
    let mut executors = [
        ArcweftRuntimeExecutor::from_runtime_plan(
            plan.clone(),
            ArcweftExecutionTier::RuntimePlanVm,
        )
        .unwrap(),
        ArcweftRuntimeExecutor::from_runtime_plan(plan, ArcweftExecutionTier::StructuredAot)
            .unwrap(),
        ArcweftRuntimeExecutor::from_awbc_product(program.clone(), AwbcEntryId(0)).unwrap(),
    ];
    for executor in &mut executors {
        if executor.tier() != ArcweftExecutionTier::AwbcProduct {
            executor
                .start_structured_entry(
                    &arcweft_core::plan::EntryRuntimeId::from_source_entity_body("entry.main")
                        .unwrap(),
                )
                .unwrap();
        }
        let payload = |value| {
            executor
                .program_owner()
                .types()
                .try_record_value(
                    payload_type,
                    vec![RuntimeValue::Int(RuntimeInt::I64(value))],
                    arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                )
                .unwrap()
        };
        let first = payload(1);
        let second = payload(2);
        executor.emit_action(payload_type, first).unwrap();
        assert!(
            executor
                .emit_action(payload_type, RuntimeValue::Bool(false))
                .is_err()
        );
        executor.emit_action(payload_type, second).unwrap();
        let mut finished = false;
        for _ in 0..64 {
            let step = executor.step(RuntimeStepInput::default(), options());
            assert!(
                step.output.diagnostics.is_empty(),
                "{:?}",
                step.output.diagnostics
            );
            assert!(step.output.requests.host_calls.is_empty());
            if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
                assert_eq!(
                    step.fiber_status,
                    FlowFiberStatus::Done(FlowExit::Return("1002".into()))
                );
                finished = true;
                break;
            }
        }
        assert!(finished, "{:?}", executor.tier());
    }
}

#[test]
fn source_action_emission_in_an_effectful_function_keeps_its_original_payload() {
    assert_source_emission(
        "fn send(value: submit) -> Unit effects { action.emit } { emit(value) }\nflow main() -> i64 { send(submit(value = 42i64)); return 42i64 }",
    );
}

fn assert_source_receive(body: &str, expected: &str, require_wait: bool) {
    use arcweft_core::awbc::fiber::FiberSuspensionReason;
    let (compiled, program) = compile(body);
    let decoded =
        AwbcProgram::decode_canonical(&program.encode_canonical().unwrap(), Default::default())
            .unwrap();
    let flow = compiled.plan.flows()[0].id.clone();
    let mut native = Engine::for_flow(compiled.plan, &flow).unwrap();
    let mut native_program_launches = 0;
    for _ in 0..512 {
        let result = native.step(RuntimeStepInput::default(), options());
        assert!(
            result.output.diagnostics.is_empty(),
            "Native: {:?}",
            result.output.diagnostics
        );
        native_program_launches += result.output.requests.tasks.len();
        assert!(result.output.requests.tasks.iter().all(|task| matches!(
            task.spec().request,
            arcweft_core::task::TaskRequest::Program(_)
        )));
        assert!(result.output.effects.line.is_empty());
        if matches!(native.fiber().frame.status, FlowFiberStatus::Done(_)) {
            break;
        }
    }
    assert_eq!(
        native.fiber().frame.status,
        FlowFiberStatus::Done(FlowExit::Return(expected.into()))
    );
    assert_eq!(native_program_launches, usize::from(require_wait));
    let mut product = AwbcProductStepExecutor::for_entry(decoded, AwbcEntryId(0), 64).unwrap();
    let mut waited = false;
    let mut finished = false;
    let mut product_program_launches = 0;
    for _ in 0..512 {
        program_recovery::reensure_program_tasks(
            product.recoverable_dispatches(),
            |input, options| product.step(input, options),
        );
        let result = product.step(RuntimeStepInput::default(), options());
        assert!(
            result.output.diagnostics.is_empty(),
            "Product: {:?}",
            result.output.diagnostics
        );
        product_program_launches += result.output.requests.tasks.len();
        assert!(result.output.requests.tasks.iter().all(|task| matches!(
            task.spec().request,
            arcweft_core::task::TaskRequest::Program(_)
        )));
        assert!(result.output.effects.line.is_empty());
        let image = product.snapshot().unwrap();
        waited |= image.child_fibers.iter().any(|child| {
            child.fiber.suspension.as_ref().is_some_and(|suspension| {
                matches!(
                    suspension.reason,
                    FiberSuspensionReason::ActionReceive { .. }
                )
            })
        });
        let saved =
            AwbcProductExecutorSaveSnapshot::from_live(&image, product.admitted_program()).unwrap();
        let saved = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        finished = matches!(result.fiber_status, FlowFiberStatus::Done(_));
        product = product
            .restore_inert_snapshot_owned(saved)
            .unwrap_or_else(|(_, error)| panic!("receive cold restore: {error}"));
        if finished {
            assert_eq!(
                result.fiber_status,
                FlowFiberStatus::Done(FlowExit::Return(expected.into()))
            );
            break;
        }
    }
    assert!(finished, "bounded Product receive finishes");
    assert_eq!(product_program_launches, usize::from(require_wait));
    assert!(
        !require_wait || waited,
        "an actual receiver must park before the sender publishes"
    );
}

#[test]
fn source_action_receive_consumes_the_exact_emitted_payload() {
    assert_source_receive(
        "flow main() -> i64 { emit(submit(value = 42i64)); let received = await receive(submit); return received.value }",
        "42",
        false,
    );
}

#[test]
fn source_action_receive_is_fifo_across_consecutive_needs() {
    assert_source_receive(
        "flow main() -> i64 { emit(submit(value = 20i64)); emit(submit(value = 22i64)); let a = await receive(submit); let b = await receive(submit); return a.value * 100i64 + b.value }",
        "2022",
        false,
    );
}

#[test]
fn source_action_receiver_waits_for_a_thread_sender_and_survives_cold_restore() {
    assert_source_receive(
        "flow main() -> i64 { let pending = receive(submit); thread sender { let a = 1i64; let b = 2i64; let c = a + b; emit(submit(value = 42i64)) }; let received = await pending; return received.value }",
        "42",
        true,
    );
}

#[test]
fn source_action_receive_captures_an_aliased_channel_in_a_function() {
    assert_source_receive(
        "fn next() -> Need<submit> effects { action.receive } { let channel = submit; receive(channel) }\nflow main() -> i64 { emit(submit(value = 42i64)); let received = await next(); return received.value }",
        "42",
        false,
    );
}

#[test]
fn source_action_receive_keeps_equal_shaped_channels_separate() {
    assert_source_receive(
        "pub action @action:.feedback.other other(value: i64)\nflow main() -> i64 { emit(other(value = 99i64)); emit(submit(value = 42i64)); let received = await receive(submit); let unrelated = await receive(other); return received.value * 100i64 + unrelated.value }",
        "4299",
        false,
    );
}

fn parked_receiver() -> AwbcProductStepExecutor {
    use arcweft_core::awbc::fiber::FiberSuspensionReason;
    let (_, program) = compile(
        "flow main() -> i64 { let received = await receive(submit); return received.value }",
    );
    let program =
        AwbcProgram::decode_canonical(&program.encode_canonical().unwrap(), Default::default())
            .unwrap();
    let mut product = AwbcProductStepExecutor::for_entry(program, AwbcEntryId(0), 64).unwrap();
    for _ in 0..64 {
        let result = product.step(RuntimeStepInput::default(), options());
        assert!(
            result.output.diagnostics.is_empty(),
            "{:?}",
            result.output.diagnostics
        );
        let image = product.snapshot().unwrap();
        if matches!(result.fiber_status, FlowFiberStatus::NeedWaiting(_))
            && image.child_fibers.iter().any(|child| {
                child.fiber.suspension.as_ref().is_some_and(|suspension| {
                    matches!(
                        suspension.reason,
                        FiberSuspensionReason::ActionReceive { .. }
                    )
                })
            })
        {
            return product;
        }
    }
    panic!("the original receiver must park");
}

#[test]
fn empty_action_receive_stays_blocked_without_replaying_or_requesting_host_work() {
    use arcweft_core::step::RuntimeStepStopReason;
    let mut product = parked_receiver();
    for _ in 0..8 {
        let result = product.step(RuntimeStepInput::default(), options());
        assert_eq!(result.stop_reason, RuntimeStepStopReason::Blocked);
        assert_eq!(result.stats.executed_ops, 0);
        assert!(result.output.diagnostics.is_empty());
        assert!(result.output.requests.tasks.is_empty());
        let saved = AwbcProductExecutorSaveSnapshot::from_live(
            &product.snapshot().unwrap(),
            product.admitted_program(),
        )
        .unwrap();
        assert!(saved.actions.is_empty());
        let saved = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        product = product
            .restore_inert_snapshot_owned(saved)
            .unwrap_or_else(|(_, error)| panic!("parked receive restore: {error}"));
    }
}

#[test]
fn timeout_checkpoint_keeps_the_logical_deadline_and_original_parked_receiver() {
    use arcweft_core::awbc::fiber::FiberSuspensionReason;
    use arcweft_core::time::LogicalDuration;
    let (_, program) = compile(
        r#"
flow main() -> i64 {
    let outcome = await timeout(receive(submit), 5s)
    emit(submit(value = 42i64))
    return match outcome { .Ok(message) => message.value, .Err(_) => 17i64 }
}
"#,
    );
    let bytes = program.encode_canonical().unwrap();
    let open = || {
        let code = AwbcProgram::decode_canonical(&bytes, Default::default()).unwrap();
        AwbcProductStepExecutor::for_entry(code, AwbcEntryId(0), 64).unwrap()
    };
    let receiver_parked = |product: &AwbcProductStepExecutor| {
        product
            .snapshot()
            .unwrap()
            .child_fibers
            .iter()
            .any(|child| {
                child.fiber.suspension.as_ref().is_some_and(|suspension| {
                    matches!(
                        suspension.reason,
                        FiberSuspensionReason::ActionReceive { .. }
                    )
                })
            })
    };
    let mut product = open();
    for _ in 0..64 {
        let step = product.step(RuntimeStepInput::default(), options());
        assert!(
            step.output.diagnostics.is_empty(),
            "{:?}",
            step.output.diagnostics
        );
        assert!(step.output.requests.tasks.is_empty());
        if matches!(step.fiber_status, FlowFiberStatus::NeedWaiting(_)) && receiver_parked(&product)
        {
            break;
        }
    }
    assert!(receiver_parked(&product));
    let step = product.step(
        RuntimeStepInput {
            dt: LogicalDuration::from_nanos(4_000_000_000),
            ..RuntimeStepInput::default()
        },
        options(),
    );
    assert!(matches!(step.fiber_status, FlowFiberStatus::NeedWaiting(_)));
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &product.snapshot().unwrap(),
        product.admitted_program(),
    )
    .unwrap();
    let checkpoint = serde_json::to_vec(&saved).unwrap();
    let (_, without_timeout) = compile("flow main() -> i64 { return 41i64 }");
    let replacement = arcweft_core::awbc::product_step::AwbcProductProgram::admit(
        std::sync::Arc::new(without_timeout),
        Default::default(),
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    let original_snapshot = product.snapshot().unwrap();
    let error = product
        .replace_admitted_program_preserving_state(replacement)
        .unwrap_err();
    assert_eq!(
        error,
        arcweft_core::awbc::product_step::AwbcProductStepBuildError::TimeoutGeneration
    );
    assert_eq!(product.snapshot().unwrap(), original_snapshot);
    let saved = serde_json::from_slice(&checkpoint).unwrap();
    let mut product = open()
        .restore_inert_snapshot_owned(saved)
        .unwrap_or_else(|(_, error)| panic!("pending timeout cold restore: {error}"));
    let step = product.step(
        RuntimeStepInput {
            dt: LogicalDuration::from_nanos(999_999_999),
            ..RuntimeStepInput::default()
        },
        options(),
    );
    assert!(matches!(step.fiber_status, FlowFiberStatus::NeedWaiting(_)));
    let step = product.step(
        RuntimeStepInput {
            dt: LogicalDuration::from_nanos(1),
            ..RuntimeStepInput::default()
        },
        options(),
    );
    assert!(
        step.output
            .flow_events
            .iter()
            .any(|event| matches!(event, arcweft_core::plan::FlowEvent::AwaitReady { .. }))
    );
    assert!(
        receiver_parked(&product),
        "expiring the wrapper leaves its source alive"
    );
    for _ in 0..64 {
        let step = product.step(RuntimeStepInput::default(), options());
        assert!(
            step.output.diagnostics.is_empty(),
            "{:?}",
            step.output.diagnostics
        );
        assert!(step.output.requests.tasks.is_empty());
        if matches!(step.fiber_status, FlowFiberStatus::Done(_)) {
            assert_eq!(
                step.fiber_status,
                FlowFiberStatus::Done(FlowExit::Return("17".into()))
            );
            return;
        }
    }
    panic!("the original receiver and its enclosing Flow must finish");
}

#[test]
fn timeout_on_nested_program_source_prefers_a_local_terminal_on_the_same_step() {
    use arcweft_core::executor::{ArcweftExecutionTier, ArcweftRuntimeExecutor, RuntimeExecutor};
    use arcweft_core::plan::EntryRuntimeId;
    use arcweft_core::step::{RuntimeStepBudget, RuntimeStepStopReason};
    use arcweft_core::time::LogicalDuration;
    let (compiled, program) = compile(
        r#"
flow main() -> i64 {
    let emitter = thread {
        wait(5s)
        emit(submit(value = 42i64))
    }
    let waiter = thread {
        let outcome = await timeout(receive(submit), 5s)
        return match outcome { .Ok(message) => message.value, .Err(_) => 17i64 }
    }
    let result = await waiter
    let _ = await emitter
    return result
}
"#,
    );
    let plan = std::sync::Arc::new(compiled.plan);
    let bytes = program.encode_canonical().unwrap();
    for tier in [
        ArcweftExecutionTier::RuntimePlanVm,
        ArcweftExecutionTier::StructuredAot,
        ArcweftExecutionTier::AwbcProduct,
    ] {
        let mut executor = if tier == ArcweftExecutionTier::AwbcProduct {
            let decoded = AwbcProgram::decode_canonical(&bytes, Default::default()).unwrap();
            ArcweftRuntimeExecutor::from_awbc_product(decoded, AwbcEntryId(0)).unwrap()
        } else {
            let mut executor =
                ArcweftRuntimeExecutor::from_runtime_plan(plan.clone(), tier).unwrap();
            executor
                .start_structured_entry(&EntryRuntimeId::canonical("main").unwrap())
                .unwrap();
            executor
        };
        let options = RuntimeStepOptions {
            mode: RuntimeStepMode::Drain,
            budget: RuntimeStepBudget { max_ops: 256 },
            ..Default::default()
        };
        let mut parked = None;
        for _ in 0..16 {
            let step = executor.step(RuntimeStepInput::default(), options);
            assert!(
                step.output.diagnostics.is_empty(),
                "{tier:?}: {:?}",
                step.output.diagnostics
            );
            assert!(
                step.output.requests.tasks.iter().all(|task| task
                    .spec()
                    .request
                    .as_host()
                    .is_none())
            );
            parked = Some(step.stop_reason);
            if step.stop_reason == RuntimeStepStopReason::Blocked {
                break;
            }
        }
        assert_eq!(parked, Some(RuntimeStepStopReason::Blocked), "{tier:?}");
        let deadline = executor.step(
            RuntimeStepInput {
                dt: LogicalDuration::from_nanos(5_000_000_000),
                ..Default::default()
            },
            options,
        );
        assert!(
            deadline.output.diagnostics.is_empty(),
            "{tier:?}: {:?}",
            deadline.output.diagnostics
        );
        assert!(
            deadline.output.requests.tasks.iter().all(|task| task
                .spec()
                .request
                .as_host()
                .is_none())
        );
        assert_eq!(
            deadline.fiber_status,
            FlowFiberStatus::Done(FlowExit::Return("42".into())),
            "{tier:?}"
        );
    }
}

#[test]
fn generic_function_returns_the_typed_timeout_need_to_both_executors() {
    assert_source_receive(
        r#"
fn within<T>(source: Need<T>, after: Duration) -> Need<Result<T, Timeout>> {
    std.need.timeout(source, after)
}
flow main() -> i64 {
    emit(submit(value = 42i64))
    let outcome = await within(receive(submit), 5s)
    return match outcome { .Ok(message) => message.value, .Err(_) => 17i64 }
}
"#,
        "42",
        false,
    );
}

#[test]
fn timeout_instruction_rejects_a_different_genuine_source_and_swapped_operands() {
    use arcweft_core::awbc::schema::{AwbcInstruction, AwbcTaskPlanExecution};

    let (_, program) = compile(
        "flow main() -> i64 { let received = await timeout(receive(submit), 5s); return match received { .Ok(message) => message.value, .Err(_) => 0i64 } }",
    );
    let receiver = program
        .task_plans
        .iter()
        .find_map(|row| match &row.execution {
            AwbcTaskPlanExecution::Program(source) => Some(source.source),
            _ => None,
        })
        .expect("the original action receiver uses a genuine Program Source");
    for change_source in [true, false] {
        let mut changed = program.clone();
        let Some(AwbcInstruction::NeedTimeout {
            plan,
            source,
            after,
            ..
        }) = changed
            .instructions
            .iter_mut()
            .find(|instruction| matches!(instruction, AwbcInstruction::NeedTimeout { .. }))
        else {
            panic!("the actual checked timeout instruction was emitted");
        };
        if change_source {
            assert_ne!(*plan, receiver);
            *plan = receiver;
        } else {
            std::mem::swap(source, after);
        }
        let bytes = changed.encode_canonical().unwrap();
        let decoded = AwbcProgram::decode_canonical(&bytes, Default::default()).unwrap();
        assert!(AwbcProductStepExecutor::for_entry(decoded, AwbcEntryId(0), 64).is_err());
    }
}

#[test]
fn timeout_instruction_rejects_permuted_expected_keys_from_the_same_function() {
    use arcweft_core::awbc::schema::AwbcInstruction;
    let (_, mut program) = compile(
        r#"
flow main() -> i64 {
    let first = await timeout(receive(submit), 0s)
    let second = await timeout(receive(submit), 5s)
    return match (first, second) { (.Ok(message), _) => message.value, _ => 0i64 }
}
"#,
    );
    let keys = program
        .instructions
        .iter_mut()
        .filter_map(|instruction| match instruction {
            AwbcInstruction::NeedTimeout { plan, .. } => Some(plan),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [first, second]: [_; 2] = keys.try_into().expect("two original timeout instructions");
    assert_ne!(first, second);
    std::mem::swap(first, second);
    let changed =
        AwbcProgram::decode_canonical(&program.encode_canonical().unwrap(), Default::default())
            .unwrap();
    let Err(error) = AwbcProductStepExecutor::for_entry(changed, AwbcEntryId(0), 64) else {
        panic!("an expected-key assertion must select its original occurrence");
    };
    assert_eq!(
        error,
        arcweft_core::awbc::product_step::AwbcProductStepBuildError::TimeoutSource(Box::new(
            arcweft_core::plan::RuntimeAwbcTimeoutSourceError::Position {
                expected: 1,
                actual: 0
            }
        ))
    );
}

#[test]
fn altered_action_wait_key_or_source_is_rejected_without_replacing_the_session() {
    use arcweft_core::awbc::fiber::FiberSuspensionReason;
    let mut product = parked_receiver();
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &product.snapshot().unwrap(),
        product.admitted_program(),
    )
    .unwrap();
    for change_key in [true, false] {
        let mut forged = saved.clone();
        let child = forged
            .child_fibers
            .iter_mut()
            .find(|child| {
                child.fiber.suspension.as_ref().is_some_and(|suspension| {
                    matches!(
                        suspension.reason,
                        FiberSuspensionReason::ActionReceive { .. }
                    )
                })
            })
            .unwrap();
        if change_key {
            let FiberSuspensionReason::ActionReceive { payload } =
                &mut child.fiber.suspension.as_mut().unwrap().reason
            else {
                unreachable!()
            };
            *payload = arcweft_core::pattern::RuntimeSemanticTypeId::from_bytes([255; 32]);
        } else {
            child.fiber.cursor.instruction_offset += 1;
        }
        let (unchanged, _) = product
            .restore_inert_snapshot_owned(forged)
            .expect_err("the original instruction owns this wait");
        product = unchanged;
        let after = AwbcProductExecutorSaveSnapshot::from_live(
            &product.snapshot().unwrap(),
            product.admitted_program(),
        )
        .unwrap();
        assert_eq!(after, saved);
    }
}

#[test]
fn cancellation_of_a_source_parked_action_receiver_never_fabricates_a_payload() {
    use arcweft_core::{
        awbc::{
            fiber::{FiberStatus, FiberSuspensionReason, FiberTerminalValue},
            vm,
        },
        task::RuntimeProgramOwner,
    };
    let product = parked_receiver();
    let program = std::sync::Arc::new(product.program().clone());
    let saved = AwbcProductExecutorSaveSnapshot::from_live(
        &product.snapshot().unwrap(),
        product.admitted_program(),
    )
    .unwrap();
    drop(product);
    let child = saved
        .child_fibers
        .into_iter()
        .find(|child| {
            child.fiber.suspension.as_ref().is_some_and(|suspension| {
                matches!(
                    suspension.reason,
                    FiberSuspensionReason::ActionReceive { .. }
                )
            })
        })
        .unwrap();
    let mut fiber = child
        .fiber
        .into_live_for_program(&RuntimeProgramOwner::Awbc(std::sync::Arc::clone(&program)))
        .unwrap();
    let cancelled = vm::cancel_fiber(&program, &mut fiber).unwrap();
    assert_eq!(cancelled.executed, 0);
    assert!(cancelled.observations.is_empty());
    assert_eq!(fiber.status, FiberStatus::Cancelled);
    assert!(fiber.suspension.is_none());
    assert!(matches!(
        fiber.terminal,
        Some(FiberTerminalValue::Cancelled)
    ));
    assert!(
        vm::cancel_fiber(&program, &mut fiber)
            .unwrap()
            .observations
            .is_empty()
    );
}

#[test]
fn action_emission_without_session_authority_preserves_the_original_operand_register() {
    use arcweft_core::{
        awbc::{
            fiber::{AwbcFiberStateSnapshot, FiberState},
            product_step::AwbcProductProgram,
            vm::{self, VmExecutionContext, VmStepOptions},
        },
        effect::RuntimeArtifactFingerprint,
        entry::RuntimeSchemaLimits,
        task::RuntimeProgramOwner,
        value::RuntimeRetainedValueAdmission,
    };
    use std::sync::Arc;
    let (_, program) = compile("flow main() -> i64 { emit(submit(value = 42i64)); return 42i64 }");
    let artifact = RuntimeArtifactFingerprint::try_from_bytes(
        *blake3::hash(&program.encode_canonical().unwrap()).as_bytes(),
    )
    .unwrap();
    let program = Arc::new(program);
    let admitted = AwbcProductProgram::admit(
        Arc::clone(&program),
        Default::default(),
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    let context = VmExecutionContext::for_program(artifact, admitted);
    let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 1, 65536).unwrap();
    let mut refused = false;
    for _ in 0..64 {
        let mut admission = RuntimeRetainedValueAdmission::for_program(
            RuntimeProgramOwner::Awbc(Arc::clone(&program)),
            RuntimeSchemaLimits::engine_default(),
        );
        let before = AwbcFiberStateSnapshot::from_live(&fiber, &mut admission).unwrap();
        match vm::step_with_host_context(
            &program,
            &mut fiber,
            VmStepOptions {
                max_instructions: 1,
            },
            &context,
            &mut vm::RejectingVmHost,
        ) {
            Err(vm::VmError::ActionContextRequired) => {
                let mut admission = RuntimeRetainedValueAdmission::for_program(
                    RuntimeProgramOwner::Awbc(Arc::clone(&program)),
                    RuntimeSchemaLimits::engine_default(),
                );
                let after = AwbcFiberStateSnapshot::from_live(&fiber, &mut admission).unwrap();
                assert_eq!(before.cursor, after.cursor);
                assert_eq!(before.frames, after.frames);
                refused = true;
                break;
            }
            Err(error) => panic!("unexpected refusal: {error}"),
            Ok(_) => {}
        }
    }
    assert!(
        refused,
        "a program context alone cannot lend the session's mailbox"
    );
}

#[test]
fn changed_action_declaration_cannot_replace_a_session_holding_its_original_message() {
    let (_, program) = compile("flow main() -> i64 { emit(submit(value = 42i64)); return 42i64 }");
    let mut product = AwbcProductStepExecutor::for_entry(program, AwbcEntryId(0), 64).unwrap();
    let mut queued = false;
    for _ in 0..64 {
        let result = product.step(RuntimeStepInput::default(), options());
        assert!(
            result.output.diagnostics.is_empty(),
            "{:?}",
            result.output.diagnostics
        );
        let image = product.snapshot().unwrap();
        let saved =
            AwbcProductExecutorSaveSnapshot::from_live(&image, product.admitted_program()).unwrap();
        if saved.actions.len() == 1 {
            queued = true;
            break;
        }
    }
    assert!(queued);
    let before = product.snapshot().unwrap();
    let mut changed = product.program().clone();
    let index = changed
        .runtime_types
        .iter()
        .position(|row| {
            row.nominal_declaration()
                .is_some_and(|declaration| declaration.action().is_some())
        })
        .unwrap();
    let declaration = changed.runtime_types[index].nominal_declaration().unwrap();
    let changed_declaration = arcweft_core::entry::RuntimeNominalDeclarationId::try_action(
        *declaration.as_bytes(),
        arcweft_id::PublicId::try_new_engine_owned("action.feedback.other").unwrap(),
    )
    .unwrap();
    // Keep the same semantic type, producer digest, field shape and layout;
    // the original program proof must still reject the substituted Action.
    changed.runtime_types[index] = changed.runtime_types[index]
        .clone()
        .with_nominal_declaration(changed_declaration);
    assert!(product.replace_program_preserving_state(changed).is_err());
    assert_eq!(product.snapshot().unwrap(), before);
}
