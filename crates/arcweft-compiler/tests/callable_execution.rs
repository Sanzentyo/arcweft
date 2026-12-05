use arcweft_character::id::CharacterId;
use arcweft_compiler::source::compile_source;
use arcweft_core::{
    pattern::RuntimeBuiltinVariantCaseIdentity,
    task::RuntimeProgramOwner,
    value::{RuntimeEntityReference, RuntimeValue},
};
use arcweft_dialogue::{CharacterDialogueRuntimeSchema, CharacterDialogueType};
use arcweft_interaction_model::dialogue::CharacterDialogueOperation;
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
use std::sync::Arc;

#[path = "support/execution.rs"]
mod execution;
#[path = "callable_execution/rich_text_factories.rs"]
mod rich_text_factories;
#[path = "callable_execution/string_operations.rs"]
mod string_operations;
use execution::{
    assert_awbc_return, assert_native_return, bind_character_dialogue_schema,
    execute_decoded_awbc_character_dialogue_calls, execute_native_character_dialogue_calls,
};

#[test]
fn proved_assertions_allow_native_and_decoded_awbc_flow_and_generic_function_execution() {
    let source = r"
fn carry<T>(value: T, flag: bool) -> T {
    assert.prove(flag || !flag);
    value
}

flow main() -> i64 {
    let flag = true;
    assert.prove(flag => flag);
    return carry(42i64, flag);
}

entry cli @entry.main { goto @flow.main }
";
    assert_native_return(source, "42");
    assert_awbc_return(source, RuntimeValue::i64(42));
}

#[test]
fn source_dialogue_reveal_and_advance_keep_the_original_line_groups() {
    use arcweft_core::engine::{Engine, FlowExit, FlowFiberStatus};
    use arcweft_core::plan::FlowEvent;
    use arcweft_core::pure::VmRuntimePureCallBackend;
    use arcweft_core::step::{RuntimeStepInput, RuntimeStepOptions};
    use arcweft_dialogue::CharacterDialogueRuntimeExternalCallBackend;

    let compiled = compile_source(
        r#"
pub character alice { display = "Alice" }
flow main() -> String {
    alice[First line]
    alice[Second line]
    return "after-lines"
}
entry cli @entry.main { goto @flow.main }
"#,
    )
    .expect("actual dialogue source compiles");
    let [flow] = compiled.plan.flows() else {
        panic!("the source owns one original Flow");
    };
    let encoded = AwbcLowerer::new(
        &compiled.plan,
        &compiled.dialogue_content,
        "line-groups.arcw",
    )
    .lower()
    .unwrap()
    .program
    .encode_canonical()
    .unwrap();
    let mut plan = compiled.plan.clone();
    plan.bind_artifact(
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes(
            *blake3::hash(&encoded).as_bytes(),
        )
        .unwrap(),
    )
    .unwrap();
    let mut engine = Engine::for_flow(plan, &flow.id).unwrap();
    let plan = engine.program_plan();
    let expected_lines = plan
        .dialogue_content()
        .rows()
        .iter()
        .map(|content| content.line().clone())
        .collect::<Vec<_>>();
    assert_eq!(expected_lines.len(), 2);
    let groups = plan
        .dialogue_content()
        .rows()
        .iter()
        .map(|content| content.line_task_group().unwrap())
        .collect::<Vec<_>>();
    assert_ne!(groups[0], groups[1]);
    let schema =
        bind_character_dialogue_schema(&compiled, RuntimeProgramOwner::Plan(Arc::clone(&plan)));
    let mut backend = VmRuntimePureCallBackend::default()
        .with_external_calls(CharacterDialogueRuntimeExternalCallBackend::new(&schema));
    let mut input = RuntimeStepInput::default();
    let mut revealed = Vec::new();
    for _ in 0..256 {
        let result =
            engine.step_with_pure_backend(input, RuntimeStepOptions::default(), &mut backend);
        assert!(result.stats.executed_ops <= 1);
        assert!(result.output.diagnostics.is_empty(), "{:?}", result.output);
        assert!(
            result.output.requests.line_commands.is_empty(),
            "{:?}",
            result.output
        );
        assert!(Arc::ptr_eq(&engine.program_plan(), &plan));
        input = RuntimeStepInput::default();
        for event in result.output.flow_events {
            if let FlowEvent::DialogueLine {
                activation, line, ..
            } = event
            {
                revealed.push(line);
                input.dialogue_advances.push(activation);
            }
        }
        if let FlowFiberStatus::Done(exit) = result.fiber_status {
            assert_eq!(exit, FlowExit::Return("after-lines".to_owned()));
            assert_eq!(revealed, expected_lines);
            return;
        }
        assert!(
            !matches!(result.fiber_status, FlowFiberStatus::Failed(_)),
            "{:?}",
            result.fiber_status
        );
    }
    panic!("the original dialogue groups did not return to their Flow");
}

#[test]
fn action_payload_callable_constructor_uses_shared_mapping_in_native_and_decoded_awbc() {
    for construction in [
        "let message = submit(count = 42i64, value = \"hello\")",
        "let message = submit(\"hello\", 42i64)",
        "let make = submit; let message = make(count = 42i64, value = \"hello\")",
        "let make = submit; let build = || make(count = 42i64, value = \"hello\"); let message = build()",
    ] {
        let source = format!(
            r#"
entry cli @entry.main {{ goto @flow.main }}
pub action @action:.feedback.submit submit(value: String, count: i64)
fn identity<T>(value: T) -> T {{ value }}
fn result(message: submit) -> i64 {{
    if message.value == "hello" {{ message.count }} else {{ 0i64 }}
}}
flow main() -> i64 {{
    {construction}
    let retained = identity(message)
    let callback = || result(retained)
    return callback()
}}
"#
        );
        assert_native_return(&source, "42");
        assert_awbc_return(&source, RuntimeValue::i64(42));
    }
}

#[test]
fn qualified_action_channels_construct_direct_payloads() {
    assert_qualified_action_channel_construction(
        "let message = feedback.submit(count = 42i64, value = \"hello\")",
    );
}

#[test]
fn qualified_action_channels_keep_local_value_aliases() {
    assert_qualified_action_channel_construction(
        "let make = feedback.submit; let message = make(count = 42i64, value = \"hello\")",
    );
}

#[test]
fn qualified_action_channels_keep_captured_value_aliases() {
    assert_qualified_action_channel_construction(
        "let make = feedback.submit; let build = || make(count = 42i64, value = \"hello\"); let message = build()",
    );
}

fn assert_qualified_action_channel_construction(construction: &str) {
    let source = format!(
        r#"
entry cli @entry.main {{ goto @flow.main }}
pub action feedback.submit(value: String, count: i64)
fn identity<T>(value: T) -> T {{ value }}
fn result(message: feedback.submit) -> i64 {{
    if message.value == "hello" {{ message.count }} else {{ 0i64 }}
}}
flow main() -> i64 {{
    {construction}
    let retained = identity(message)
    let callback = || result(retained)
    return callback()
}}
"#
    );
    assert_native_return(&source, "42");
    assert_awbc_return(&source, RuntimeValue::i64(42));
}

#[test]
fn action_payload_type_retains_the_original_declaration_in_plan_and_decoded_awbc() {
    const SOURCE: &str = r#"
pub action @action:.feedback.submit feedback.send(value: i64)
flow main() -> i64 { let value = feedback.send(value = 42i64); return value.value }
entry cli @entry.main { goto @flow.main }
"#;
    let compiled = compile_source(SOURCE).expect("the renamed Action payload compiles");
    let original = compiled
        .plan
        .type_table()
        .declarations()
        .filter_map(|row| {
            row.nominal_declaration()
                .and_then(|declaration| declaration.action())
        })
        .collect::<Vec<_>>();
    assert_eq!(original.len(), 1);
    assert_eq!(original[0].as_str(), "action.feedback.submit");
    let program = AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, "action.arcw")
        .lower()
        .unwrap()
        .program;
    let bytes = program.encode_canonical().unwrap();
    let decoded = arcweft_core::awbc::schema::AwbcProgram::decode_canonical(
        &bytes,
        arcweft_core::awbc::codec::AwbcDecodeBudget::default(),
    )
    .unwrap();
    let retained = decoded
        .runtime_types
        .iter()
        .filter_map(|row| {
            row.nominal_declaration()
                .and_then(|declaration| declaration.action())
        })
        .collect::<Vec<_>>();
    assert_eq!(retained, original);
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn qualified_action_channels_construct_inside_specialized_functions() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
pub action feedback.submit(value: String, count: i64)
fn make<T>(value: T) -> feedback.submit {
    let constructor = feedback.submit
    constructor(value = "hello", count = 42i64)
}
flow main() -> i64 {
    let message = make(0i64)
    return message.count
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn qualified_action_channels_respect_lexical_shadowing_and_reject_extra_members() {
    for body in [
        "let feedback = 42i64; let message = feedback.submit(value = \"hello\", count = 42i64)",
        "let feedback = 42i64; let make = feedback.submit",
        "let make = feedback.submit; let message = make.bogus(value = \"hello\", count = 42i64)",
        "let message = submit(value = \"hello\", count = 42i64)",
    ] {
        let source = format!(
            "entry cli @entry.main {{ goto @flow.main }}\npub action feedback.submit(value: String, count: i64)\nflow main() -> i64 {{ {body}; return 0i64 }}\n"
        );
        let error = compile_source(&source)
            .expect_err("an unrelated receiver cannot select the Action declaration");
        assert!(
            error.project().diagnostics().iter().all(|diagnostic| {
                diagnostic.stage() == arcweft_compiler::project::ProjectCompileStage::TypeCheck
                    && diagnostic
                        .diagnostic()
                        .code()
                        .map(arcweft_source::DiagnosticCode::as_str)
                        != Some("sema.final_analysis")
            }),
            "{body}: {error:?}"
        );
    }
}

#[test]
fn ordinary_named_block_arguments_keep_their_source_order() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
struct Counter { value: i64 }
fn calculate(value: String, count: i64) -> i64 { count }
flow main() -> i64 {
    let counter = Counter { value = 0i64 }
    let result = calculate(
        count = { counter.value = counter.value + 1i64; 39i64 + counter.value },
        value = { counter.value = counter.value + 1i64; "hello" }
    )
    return result + counter.value
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn action_payload_callable_constructor_keeps_argument_evaluation_order() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
pub action submit(value: String, count: i64)
struct Counter { value: i64 }
flow main() -> i64 {
    let counter = Counter { value = 0i64 }
    let message = submit(
        count = { counter.value = counter.value + 1i64; 39i64 + counter.value },
        value = { counter.value = counter.value + 1i64; "hello" }
    )
    return message.count + counter.value
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn action_payload_callable_constructor_evaluates_its_callee_before_arguments() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
pub action submit(value: String, count: i64)
struct Counter { value: i64 }
flow main() -> i64 {
    let counter = Counter { value = 0i64 }
    let message = ({ counter.value = counter.value + 1i64; submit })(
        count = { counter.value = counter.value + 1i64; 37i64 + counter.value },
        value = { counter.value = counter.value + 1i64; "hello" }
    )
    return message.count + counter.value
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn action_payload_callable_constructor_accepts_empty_payloads() {
    const SOURCE: &str = r"
entry cli @entry.main { goto @flow.main }
pub action ping()
fn result(message: ping) -> i64 { 42i64 }
flow main() -> i64 {
    let channel = ping
    let message = channel()
    return result(message)
}
";
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn action_payload_callable_constructor_rejects_invalid_arguments_and_foreign_payloads() {
    use arcweft_compiler::project::ProjectCompileStage::{Readiness, TypeCheck};

    for (call, stage) in [
        ("submit()", TypeCheck),
        ("submit(count = 42i64)", TypeCheck),
        (
            "submit(value = \"hello\", count = 42i64, extra = 0i64)",
            TypeCheck,
        ),
        // Duplicate named arguments already require HIR recovery, before sema.
        (
            "submit(value = \"hello\", value = \"again\", count = 42i64)",
            Readiness,
        ),
        ("submit(\"hello\", 42i64, 0i64)", TypeCheck),
        ("submit(value = 0i64, count = 42i64)", TypeCheck),
        ("other(value = \"hello\", count = 42i64)", TypeCheck),
    ] {
        let source = format!(
            r"
entry cli @entry.main {{ goto @flow.main }}
pub action submit(value: String, count: i64)
pub action other(value: String, count: i64)
fn result(message: submit) -> i64 {{ message.count }}
flow main() -> i64 {{ return result({call}) }}
"
        );
        let error = compile_source(&source).expect_err("invalid Action call must be rejected");
        let diagnostics = error.project().diagnostics();
        assert!(!diagnostics.is_empty(), "{call}: {error:?}");
        assert!(
            diagnostics.iter().all(|diagnostic| {
                diagnostic.stage() == stage
                    && diagnostic
                        .diagnostic()
                        .code()
                        .map(arcweft_source::DiagnosticCode::as_str)
                        != Some("sema.final_analysis")
            }),
            "{call}: {error:?}"
        );
    }
}

#[test]
fn action_payload_record_survives_generic_calls_and_capture_in_native_and_decoded_awbc() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
pub action @action:.feedback.submit submit(value: String, count: i64)
fn identity<T>(value: T) -> T { value }
fn result(message: submit) -> i64 {
    if message.value == "hello" { message.count } else { 0i64 }
}
flow main() -> i64 {
    let message: submit = { count = 42i64, value = "hello" }
    let retained = identity(message)
    let callback = || result(retained)
    return callback()
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn record_field_reads_preserve_the_owner_in_native_and_decoded_awbc() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
struct Pair { first: i64, second: i64 }
fn sum(pair: Pair) -> i64 { pair.first + pair.second }
flow main() -> i64 {
    let pair = Pair { first: 20i64, second: 22i64 }
    return sum(pair)
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn copied_index_item_executes_in_native_and_decoded_awbc() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> i64 {
    let items: Vec<i64> = [4i64, 42i64]
    return items[1]
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn function_value_calls_do_not_merge_argument_groups() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
fn increment(value: i64) -> i64 { value + 1i64 }
flow main() -> i64 {
    let factory = |offset: i64| { |value: i64| increment(value) + offset }
    let handler = factory(1i64)
    return handler(40i64)
}
"#;
    compile_source(SOURCE).expect("separate applications of the two function groups compile");
    let merged = SOURCE.replace(
        "let handler = factory(1i64)\n    return handler(40i64)",
        "return factory(1i64, 40i64)",
    );
    let error = compile_source(&merged).expect_err("surplus arguments cannot enter the next group");
    let [diagnostic] = error.project().diagnostics() else {
        panic!("one source-backed call diagnostic: {error:?}");
    };
    assert_eq!(
        diagnostic.stage(),
        arcweft_compiler::project::ProjectCompileStage::TypeCheck
    );
    assert_eq!(
        diagnostic
            .diagnostic()
            .code()
            .map(arcweft_source::DiagnosticCode::as_str),
        Some("sema.call.no_viable_signature")
    );
    assert!(diagnostic.syntax_diagnostic().is_none());
    assert!(diagnostic.source().is_some());
    let span = diagnostic.diagnostic().span().unwrap();
    assert_eq!(&merged[span.range().as_range()], "factory(1i64, 40i64)");
}

#[test]
fn ordinary_closure_parameters_reject_trailing_input() {
    for pattern in [
        "_ trailing",
        "[value] trailing",
        "(value,) trailing",
        "42 trailing",
    ] {
        let source = format!(
            "flow main() -> Unit {{ let invalid = |{pattern}| 0; }}\nentry cli @entry.main {{ goto @flow.main }}\n",
        );
        let error = compile_source(&source).expect_err("malformed closure pattern cannot compile");
        let diagnostic = error
            .project()
            .diagnostics()
            .iter()
            .filter_map(|diagnostic| diagnostic.syntax_diagnostic())
            .find(|diagnostic| diagnostic.code() == "syntax.pattern.unexpected_trailing_input")
            .expect("compiler retains the exact Pattern grammar diagnostic");
        let range = diagnostic.primary().range();
        assert_eq!(&source[range.start()..range.end()], "trailing", "{pattern}");
    }
}

macro_rules! callable_case {
    ($name:ident, $source:literal, $expected:expr, $label:literal) => {
        mod $name {
            use super::*;

            const SOURCE: &str = concat!("entry cli @entry.main { goto @flow.main }\n", $source,);

            #[test]
            fn native() {
                assert_native_return(SOURCE, $label);
            }

            #[test]
            fn awbc() {
                assert_awbc_return(SOURCE, $expected);
            }
        }
    };
}

#[test]
fn callback_effect_inference_works_for_complete_and_partial_function_values() {
    let ordinary = "fn invoke(seed: i64, callback: i64 -> i64) -> i64 { callback(seed) }";
    let curried = "fn invoke(seed: i64)(callback: i64 -> i64) -> i64 { callback(seed) }";
    let explicit = "fn invoke(seed: i64, callback: i64 -> i64 effects { log.write }) -> i64 { callback(seed) }";
    let generic = "fn invoke<T>(seed: T, callback: T -> i64) -> i64 { callback(seed) }";
    let partial = "let tail = invoke(21i64); return tail(|value| { log.info(\"effectful\"); value }) + tail(|value| value)";
    let value_partial = "let function = invoke; let tail = function(21i64); return tail(|value| { log.info(\"effectful\"); value }) + tail(|value| value)";
    let cases = [
        (
            "direct-complete",
            ordinary,
            "return invoke(42i64, |value| { log.info(\"effectful\"); value })",
        ),
        (
            "value-complete",
            ordinary,
            "let function = invoke; return function(42i64, |value| { log.info(\"effectful\"); value })",
        ),
        ("direct-partial", ordinary, partial),
        ("value-partial", ordinary, value_partial),
        ("curried-value", curried, value_partial),
        ("explicit-value", explicit, value_partial),
        (
            "generic-value",
            generic,
            "let function = invoke; let tail = function(21i64); return tail(|value| { log.info(\"effectful\"); 21i64 }) + tail(|value| 21i64)",
        ),
    ];
    let failures = cases.into_iter().filter_map(|(label, declaration, body)| {
        let source = format!("entry cli @entry.main {{ goto @flow.main }}\n{declaration}\nflow main() -> i64 {{ {body} }}\n");
        arcweft_compiler::source::compile_source(&source).err().map(|error| {
            (label, error.project().stage().to_owned(), error.project().diagnostics().iter()
                .map(|diagnostic| diagnostic.diagnostic().message().to_owned()).collect::<Vec<_>>())
        })
    }).collect::<Vec<_>>();
    assert!(failures.is_empty(), "{failures:#?}");
}

callable_case!(
    inferred_callback_effect_in_a_tuple_parameter_reaches_the_instance,
    r#"
fn writer(value: i64) -> i64 effects { fs.write } { value }
fn ignore(unused: (i64 -> i64, i64), value: i64) -> i64 { value }
fn ignore_vec(unused: Vec<(i64 -> i64, i64)>, value: i64) -> i64 { value }
fn ignore_array(unused: Array<(i64 -> i64, i64), 1>, value: i64) -> i64 { value }
flow main() -> i64 {
    let first = ignore((|value| writer(value), 1i64), 14i64)
    let second = ignore_vec([(|value| writer(value), 1i64)], 14i64)
    let third = ignore_array([(|value| writer(value), 1i64)], 14i64)
    return first + second + third
}
"#,
    RuntimeValue::i64(42),
    "42"
);

fn assert_awbc_return_after_public_cold_restore(
    source: &str,
    filename: &str,
    expected: &str,
    expected_logs: &[&str],
) {
    use arcweft_core::{
        awbc::{
            codec::AwbcDecodeBudget, product_step::AwbcProductExecutorSaveSnapshot,
            schema::AwbcProgram,
        },
        effect::LineEffectRequest,
        engine::{FlowExit, FlowFiberStatus},
        executor::{ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot, RuntimeExecutor},
        plan::RuntimeEntryTarget,
        step::{RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions},
    };

    let compiled = compile_source(source).expect("callable program compiles");
    let [entry] = compiled.plan.entries() else {
        panic!("one original entry");
    };
    let RuntimeEntryTarget::Flow(flow) = &entry.target else {
        panic!("original Flow entry");
    };
    let bytes = AwbcLowerer::for_entry(
        &compiled.plan,
        &compiled.dialogue_content,
        filename,
        &entry.id,
    )
    .lower()
    .unwrap()
    .program
    .encode_canonical()
    .unwrap();
    let fresh = || {
        let decoded = AwbcProgram::decode_canonical(&bytes, AwbcDecodeBudget::default()).unwrap();
        ArcweftRuntimeExecutor::from_admitted_awbc_product_flow_invocation(
            execution::admit_standalone_awbc(&Arc::new(decoded)),
            compiled
                .plan
                .clone()
                .seal_flow_invocation(flow.clone(), [])
                .unwrap(),
        )
        .unwrap()
    };
    let mut runtime = fresh();
    let mut logs = Vec::new();
    for completed_steps in 1..=256 {
        let result = runtime.step(
            RuntimeStepInput::default(),
            RuntimeStepOptions {
                mode: RuntimeStepMode::OneOp,
                budget: RuntimeStepBudget { max_ops: 1 },
                ..Default::default()
            },
        );
        assert!(result.output.diagnostics.is_empty(), "{:?}", result.output);
        assert!(result.stats.executed_ops <= 1);
        logs.extend(result.output.effects.line.into_iter().filter_map(|effect| {
            if let LineEffectRequest::Log(log) = effect {
                Some(log.message)
            } else {
                None
            }
        }));
        let snapshot = runtime.snapshot_product_for_save().unwrap();
        let saved = AwbcProductExecutorSaveSnapshot::from_live(
            &snapshot,
            runtime.admitted_product_awbc_program().unwrap(),
        )
        .unwrap();
        let decoded = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(saved, decoded);
        drop(runtime);
        let cold = fresh();
        let bound = cold.bind_product_save_snapshot(decoded).unwrap();
        runtime = cold
            .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
            .unwrap();
        if let FlowFiberStatus::Done(exit) = &runtime.fiber().frame.status {
            assert_eq!(exit, &FlowExit::Return(expected.into()));
            assert_eq!(logs, expected_logs);
            assert!(completed_steps > 1, "execution must cross saved frontiers");
            return;
        }
    }
    panic!("cold-restored callable execution did not finish");
}

mod calls_an_effectful_captured_value_from_a_tuple_binding {
    use super::*;

    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
fn apply(items: (i64 -> i64, i64), value: i64) -> i64 {
    let (callback, offset) = items
    callback(value + offset)
}
flow main() -> i64 {
    let captured = 10i64
    return apply((|value| { log.info("tuple callback"); value + captured }, 2i64), 30i64)
}
"#;

    #[test]
    fn native() {
        assert_native_return(SOURCE, "42");
    }

    #[test]
    fn awbc() {
        assert_awbc_return_after_public_cold_restore(
            SOURCE,
            "tuple-callback.arcw",
            "42",
            &["tuple callback"],
        );
    }
}

callable_case!(
    named_function_values_replace_mutable_callables,
    r#"
struct Holder { callback: (i64 -> i64 effects {}) }
fn first(value: i64) -> i64 { value - 10i64 }
fn second(value: i64) -> i64 { value + 2i64 }
flow main() -> i64 {
    let mut callback: i64 -> i64 effects {} = first
    let previous = callback
    callback = second
    let mut holder = Holder { callback = first }
    holder.callback = second
    let stored = holder.callback
    return previous(10i64) + callback(19i64) + stored(19i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

#[test]
fn assigning_a_function_with_different_closed_effects_is_rejected() {
    let source = r#"
entry cli @entry.main { goto @flow.main }
fn pure(value: i64) -> i64 { value }
fn logging(value: i64) -> i64 { log.info("unexpected assignment"); value }
flow main() -> i64 {
    let mut callback: i64 -> i64 effects {} = pure
    callback = logging
    return 42i64
}
"#;
    let error =
        compile_source(source).expect_err("assignment must preserve the place's function type");
    let diagnostics = error.project().diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.diagnostic().code().map(|code| code.as_str())
                == Some("sema.statement.operand_type")
        }),
        "{diagnostics:?}"
    );
}

callable_case!(
    curried_function_value_retains_independent_callback_effects,
    r#"
fn invoke(seed: i64)(callback: i64 -> i64) -> i64 { callback(seed) }
flow main() -> i64 {
    let function = invoke
    let tail = function(21i64)
    let first = tail(|value| { log.info("effectful"); value })
    return tail(|value| value) + first
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    returned_callback_completes_its_annotated_runtime_type,
    r"
fn deliver(seed: i64)(callback: i64 -> i64) -> (i64 -> i64) { callback }
fn forward(seed: i64, callback: i64 -> i64) -> (i64 -> i64) { callback }
fn read_marker(value: i64) -> i64 effects { fs.read } { value + 1i64 }
fn write_marker(value: i64) -> i64 effects { fs.write } { value + 1i64 }
fn relay(seed: i64, first: i64 -> i64, second: i64 -> i64) -> i64 {
    let value = first(seed)
    let staged: i64 -> i64 = deliver(value)(second)
    let ordinary: i64 -> i64 = forward(value, staged)
    ordinary(value)
}
flow main() -> i64 { return relay(40i64, read_marker, write_marker) }
",
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    curried_function_value_retains_a_prefix_between_later_groups,
    r#"
fn invoke(seed: i64)(left: i64, right: i64)(callback: i64 -> i64) -> i64 {
    callback(seed + left + right)
}
flow main() -> i64 {
    let function = invoke
    let group = function(18i64)
    let middle = group(1i64)
    let tail = middle(2i64)
    let first = tail(|value| { log.info("effectful"); value })
    return tail(|value| value) + first
}
"#,
    RuntimeValue::i64(42),
    "42"
);

#[test]
fn inferred_return_rows_and_widened_local_callable_contracts_compile() {
    let cases = [
        (
            "widened-local-complete",
            "",
            "let add: (i64, i64) -> i64 effects { log.write } = |a: i64, b: i64| a + b; return add(40i64, 2i64)",
        ),
        (
            "widened-local-partial",
            "",
            "let add: (i64, i64) -> i64 effects { log.write } = |a: i64, b: i64| a + b; let tail = add(40i64); return tail(2i64)",
        ),
        (
            "direct-returned-omitted",
            "fn add(a: i64, b: i64) -> i64 { a + b }\nfn bind(a: i64) -> i64 -> i64 { add(a) }",
            "let tail = bind(40i64); return tail(2i64)",
        ),
        (
            "value-returned-omitted",
            "fn add(a: i64, b: i64) -> i64 { a + b }\nfn bind(a: i64) -> i64 -> i64 { let value = add; value(a) }",
            "let tail = bind(40i64); return tail(2i64)",
        ),
    ];
    let failures = cases.into_iter().filter_map(|(label, declaration, body)| {
        let source = format!("entry cli @entry.main {{ goto @flow.main }}\n{declaration}\nflow main() -> i64 {{ {body} }}\n");
        arcweft_compiler::source::compile_source(&source).err().map(|error| {
            (label, error.project().stage().to_owned(), error.project().diagnostics().iter()
                .map(|diagnostic| diagnostic.diagnostic().message().to_owned()).collect::<Vec<_>>())
        })
    }).collect::<Vec<_>>();
    assert!(failures.is_empty(), "{failures:#?}");
}

callable_case!(
    widened_local_callable_contract_applies_in_full_and_partial_calls,
    r#"
flow main() -> i64 {
    let add: (i64, i64) -> i64 effects { log.write } = |a: i64, b: i64| a + b
    let tail = add(40i64)
    return add(40i64, 2i64) + tail(2i64) - 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    returned_partial_infers_an_omitted_function_effect_row,
    r#"
fn add(a: i64, b: i64) -> i64 { a + b }
fn direct(a: i64) -> i64 -> i64 { add(a) }
fn indirect(a: i64) -> i64 -> i64 { let function = add; function(a) }
flow main() -> i64 {
    let first = direct(40i64)
    let second = indirect(40i64)
    return first(2i64) + second(2i64) - 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    returned_partial_infers_a_latent_effect_without_executing_its_body_early,
    r#"
fn add(a: i64, b: i64) -> i64 { log.info("body"); a + b }
fn direct(a: i64) -> i64 -> i64 { add(a) }
fn indirect(a: i64) -> i64 -> i64 { let function = add; function(a) }
flow main() -> i64 {
    let first = direct(40i64)
    let second = indirect(40i64)
    return first(2i64) + second(2i64) - 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

#[path = "callable_cases/control_results.rs"]
mod control_results;
#[path = "callable_cases/presentation_slot_refs.rs"]
mod presentation_slot_refs;

#[path = "callable_cases/presentation_commands.rs"]
mod presentation_commands;
#[path = "callable_cases/presentation_factories.rs"]
mod presentation_factories;
#[path = "callable_cases/presentation_frame.rs"]
mod presentation_frame;
#[path = "callable_cases/presentation_scalar_values.rs"]
mod presentation_scalar_values;
#[path = "callable_cases/presentation_view_values.rs"]
mod presentation_view_values;
#[path = "callable_cases/standard_map_control.rs"]
mod standard_map_control;
#[path = "callable_cases/standard_map_program.rs"]
mod standard_map_program;
#[path = "callable_cases/traversal.rs"]
mod traversal;

callable_case!(
    moved_local_reinitializes_and_accepts_rhs_self_transfer,
    r#"
fn identity(input: Vec<Content>) -> Vec<Content> { input }
flow main() -> i64 {
    let mut items = Vec<Content>::with_capacity(0usize)
    let moved = items
    let ignored = { let marker = 0i64; items = Vec<Content>::with_capacity(0usize); () }
    items = identity(items)
    let current = items
    return 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    maybe_moved_local_initializes_at_a_branch_join,
    r#"
fn run(enabled: bool) -> i64 {
    let mut items = Vec<Content>::with_capacity(0usize)
    let ignored = if enabled { let moved = items; () } else { () }
    items = Vec<Content>::with_capacity(0usize)
    let current = items
    21i64
}
flow main() -> i64 { return run(true) + run(false) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    closure_terminal_return_uses_its_own_frame,
    r#"
flow main() -> i64 {
    let callback = || -> i64 { return 42i64 }
    let value = callback()
    return value
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    conditional_rhs_consumption_preserves_static_cleanup_and_reinitializes,
    r#"
fn identity(input: Vec<Content>) -> Vec<Content> { input }
fn run(enabled: bool) -> i64 {
    let mut items = Vec<Content>::with_capacity(0usize)
    items = if enabled { identity(items) } else { Vec<Content>::with_capacity(0usize) }
    let current = items
    21i64
}
flow main() -> i64 { return run(true) + run(false) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    implicit_terminal_return_uses_its_own_frame,
    r#"
flow main() -> i64 {
    let callback: (i64) -> i64 effects {} = { return _ + 1i64; 0i64 }
    let value = callback(41i64)
    return value
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    affine_match_guard_borrows_copy_fields_and_moves_only_the_selected_arm,
    r#"
fn run(enabled: bool) -> i64 {
    let input = (Vec<Content>::with_capacity(0usize), enabled)
    let result = match input {
        (items, flag) when flag => { let moved = items; 21i64 }
        (items, _) => { let moved = items; 21i64 }
    }
    result
}
flow main() -> i64 { return run(true) + run(false) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    direct_call,
    r#"
fn increment(value: i64) -> i64 { value + 1i64 }
flow main() -> i64 { return increment(41i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    implicit_record_inputs_share_the_callable_frame,
    r#"
struct Pair { first: i64, middle: i64, last: i64 }
fn make(first: i64, last: i64) -> (i64 -> (i64, Pair) effects {}) {
    (_, Pair { first, middle = first + last, last })
}
flow main() -> i64 {
    let callback = make(10i64, 20i64)
    let (input, record) = callback(12i64)
    return input + record.first + record.middle + record.last
}
"#,
    RuntimeValue::i64(72),
    "72"
);

callable_case!(
    implicit_nominal_selection_captures_the_base_type,
    r#"
struct State { value: i64 }
fn make(state: State) -> (i64 -> i64 effects {}) { _ + state.value }
flow main() -> i64 {
    let callback = make(State { value = 30i64 })
    return callback(12i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    implicit_record_shorthand_closes_generic_inputs,
    r#"
struct State { value: i64 }
fn make<T>(sample: T, value: i64) -> (T -> (T, State) effects {}) { (_, State { value }) }
flow main() -> i64 {
    let callback = make(0i64, 30i64)
    let (input, record) = callback(12i64)
    let text = make("", 2i64)
    let (_, ignored) = text("same site, another closed frame")
    return input + record.value
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    implicit_generic_record_value_inputs_close_per_frame,
    r#"
struct Box<T> { value: T }
fn make<T>(value: T) -> (i64 -> (i64, Box<T>) effects {}) { (_, Box { value }) }
flow main() -> i64 {
    let callback = make(30i64)
    let (input, record) = callback(12i64)
    return input + record.value
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    callback_with_project_call_body,
    r#"
fn increment(value: i64) -> i64 { value + 1i64 }
fn apply(handler: i64 -> i64 effects {}, value: i64) -> i64 { handler(value) }
flow main() -> i64 {
    let handler = |value: i64| increment(value)
    return apply(handler, 41i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    curried_terminal_effect,
    r#"
fn staged(first: i64)(second: i64)(third: i64) -> i64 effects { fs.read } {
    first + second + third
}
flow main() -> i64 {
    let first = staged(1i64)
    let second = first(2i64)
    return second(39i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    callback_with_inferred_effects,
    r#"
fn increment(value: i64) -> i64 { value + 1i64 }
fn apply(handler: i64 -> i64, value: i64) -> i64 { handler(value) }
flow main() -> i64 {
    let handler = |value: i64| increment(value)
    return apply(handler, 41i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    uninvoked_callback_with_inferred_effects,
    r#"
fn writer(value: i64) -> i64 effects { fs.write } { value }
fn ignore(unused: i64 -> i64, value: i64) -> i64 { value }
flow main() -> i64 { return ignore(|value: i64| writer(value), 42i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    contextual_closure_in_a_block_argument,
    r#"
fn apply(callback: i64 -> i64 effects {}) -> i64 { callback(41i64) }
flow main() -> i64 {
    let answer = apply({ let offset = 1i64
        |value| value + offset })
    return answer
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    curried_prefix_as_callback,
    r#"
fn add(first: i64)(second: i64) -> i64 { first + second }
fn apply(handler: i64 -> i64 effects {}, value: i64) -> i64 { handler(value) }
flow main() -> i64 {
    let prefix = add(1i64)
    return apply(prefix, 41i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    named_curried_function_value,
    r#"
fn add(first: i64)(second: i64) -> i64 { first + second }
flow main() -> i64 {
    let factory = add
    let prefix = factory(1i64)
    return prefix(41i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    callable_origins_remain_distinct_across_a_branch,
    r#"
fn add(first: i64)(second: i64) -> i64 { first + second }
fn subtract(first: i64)(second: i64) -> i64 { second - first }
flow main() -> i64 {
    let left = if true { add } else { subtract }
    let right = if false { add } else { subtract }
    return left(1i64)(20i64) + right(1i64)(22i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    closure_retains_a_project_prefix,
    r#"
fn add(first: i64)(second: i64) -> i64 { first + second }
flow main() -> i64 {
    let prefix = add(1i64)
    let invoke = || prefix(41i64)
    return invoke()
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    nested_generic_calls,
    r#"
fn identity<T>(value: T) -> T { value }
fn twice<T>(value: T) -> T { identity(identity(value)) }
flow main() -> i64 { return twice(42i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    callback_returns_a_nonterminal_prefix,
    r#"
fn sum(first: i64)(second: i64)(third: i64) -> i64 { first + second + third }
fn advance(handler: i64 -> (i64 -> i64 effects {}) effects {}, value: i64) -> (i64 -> i64 effects {}) {
    handler(value)
}
flow main() -> i64 {
    let prefix = sum(1i64)
    let left = advance(prefix, 20i64)
    let right = advance(prefix, 30i64)
    return left(21i64) + right(11i64)
}
"#,
    RuntimeValue::i64(84),
    "84"
);

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one native/AWBC fixture checks branch selection, exact payload defaults, and patches together"
)]
fn character_factory_branches_preserve_values_through_native_and_decoded_awbc() {
    const SOURCE: &str = r#"
pub character alice {}
pub character bob {}
fn select_dialogue(condition: bool) -> CharacterDialogue {
    if condition { alice() } else { bob() }
}
flow main() -> Unit {
    let from_alice = select_dialogue(true)
    let from_bob = select_dialogue(false)
    let localized_alice = from_alice(source_locale = "ja-JP")
    let localized_bob = from_bob(source_locale = "en-US")
}
entry cli @entry.main { goto @flow.main }
"#;

    let compiled = compile_source(SOURCE).expect("both Character branches compile");
    let native = execute_native_character_dialogue_calls(&compiled);
    let awbc = execute_decoded_awbc_character_dialogue_calls(&compiled);
    assert_eq!(native, awbc, "native and decoded AWBC produce equal values");

    let alice = CharacterId::try_new("character.alice").unwrap();
    let bob = CharacterId::try_new("character.bob").unwrap();
    let expected = [
        (CharacterDialogueOperation::Factory, alice.clone(), None),
        (CharacterDialogueOperation::Factory, bob.clone(), None),
        (
            CharacterDialogueOperation::Reconfigure,
            alice,
            Some("ja-JP"),
        ),
        (CharacterDialogueOperation::Reconfigure, bob, Some("en-US")),
    ];
    assert_eq!(
        native
            .iter()
            .map(|(operation, _)| *operation)
            .collect::<Vec<_>>(),
        expected
            .iter()
            .map(|(operation, _, _)| *operation)
            .collect::<Vec<_>>(),
        "both branch factories return to the caller and reach reconfiguration"
    );

    let owner = RuntimeProgramOwner::Plan(Arc::new(compiled.plan.clone()));
    let schema = bind_character_dialogue_schema(&compiled, owner);
    let generation = compiled
        .character_dialogue_generation
        .as_ref()
        .expect("the fixture publishes accepted CharacterDialogue generation");
    for ((operation, value), (expected_operation, character, locale)) in native.iter().zip(expected)
    {
        assert_eq!(*operation, expected_operation);
        let RuntimeValue::Opaque(opaque) = value else {
            panic!("CharacterDialogue producer returns its opaque runtime value")
        };
        assert_eq!(
            opaque.producer(),
            &CharacterDialogueRuntimeSchema::opaque_type_producer()
        );
        assert_eq!(
            opaque.semantic_identity(),
            CharacterDialogueType::exact(character.clone()).runtime_semantic_identity()
        );
        let RuntimeValue::Tuple(payload) = opaque.payload() else {
            panic!("the opaque CharacterDialogue payload is its closed tuple")
        };
        assert_eq!(payload.len(), 18, "the admitted payload retains every slot");
        let RuntimeValue::EntityRef(RuntimeEntityReference::Project { family, public_id }) =
            &payload[0]
        else {
            panic!("payload slot zero retains the selected Character reference")
        };
        assert_eq!(*family, arcweft_id::DeclarationIdentityFamily::Character);
        assert_eq!(public_id.as_str(), character.as_str());
        assert_eq!(
            payload[1].builtin_variant_case().map(|(case, _)| case),
            Some(RuntimeBuiltinVariantCaseIdentity::OptionNone),
            "logical Character declarations do not invent a visual manifest"
        );

        let decoded = schema
            .try_decode_opaque(opaque)
            .expect("the exact compiler generation admits its produced opaque value");
        let dialogue = decoded.dialogue();
        assert_eq!(dialogue.character(), &character);
        let config = dialogue.config();
        let defaults = generation
            .characters()
            .get(&character)
            .expect("selected Character belongs to the accepted generation")
            .defaults()
            .config();
        assert_eq!(config.voice(), defaults.voice());
        assert_eq!(config.look(), defaults.look());
        assert_eq!(config.stage(), defaults.stage());
        assert_eq!(config.portrait(), defaults.portrait());
        assert_eq!(config.focus(), defaults.focus());
        assert_eq!(config.cleanup(), defaults.cleanup());
        assert_eq!(config.view(), defaults.view());
        assert_eq!(config.hooks(), defaults.hooks());
        assert_eq!(config.style(), defaults.style());
        assert_eq!(config.rich_text(), defaults.rich_text());
        assert_eq!(config.inline_failure(), defaults.inline_failure());
        assert_eq!(config.custom(), defaults.custom());
        assert_eq!(
            config
                .source_locale()
                .map(arcweft_dialogue::DialogueLocaleId::as_str),
            locale,
            "the caller's explicit reconfigure patch is retained"
        );

        let RuntimeValue::EntityRef(RuntimeEntityReference::Project {
            family: view_family,
            public_id: view_id,
        }) = &payload[11]
        else {
            panic!("payload slot eleven retains the accepted View default")
        };
        assert_eq!(*view_family, arcweft_id::DeclarationIdentityFamily::View);
        assert_eq!(view_id.as_str(), defaults.view().as_str());
        let (locale_case, locale_payload) = payload[12]
            .builtin_variant_case()
            .expect("payload slot twelve is the source-locale option");
        match locale {
            Some(locale) => {
                assert_eq!(locale_case, RuntimeBuiltinVariantCaseIdentity::OptionSome);
                assert!(
                    matches!(locale_payload, Some(RuntimeValue::String(value)) if value.as_str() == locale)
                );
            }
            None => {
                assert_eq!(locale_case, RuntimeBuiltinVariantCaseIdentity::OptionNone);
                assert!(locale_payload.is_none());
            }
        }
    }
}

callable_case!(
    project_variant_keeps_unselected_payload_types,
    r#"
enum Event { Empty, Text String }
fn create() -> Event { .Empty }
flow main() -> i64 { let event = create(); return 42i64 }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    project_variant_constructor_keeps_unselected_payload_types,
    r#"
enum Event { Empty, Text String }
fn create() -> Event { .Empty() }
flow main() -> i64 { let event = create(); return 42i64 }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    direct_variant_constructor_keeps_unselected_payload_types,
    r#"
enum Event { Empty, Text String }
flow main() -> i64 { let event: Event = .Empty(); return 42i64 }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    nested_closure_variant_keeps_unselected_payload_types,
    r#"
enum Event { Empty, Text String }
fn create() -> Event {
    let build = || -> Event { .Empty }
    build()
}
flow main() -> i64 { let event = create(); return 42i64 }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    root_closure_variant_keeps_unselected_payload_types,
    r#"
enum Event { Empty, Text String }
flow main() -> i64 {
    let create = || -> Event { .Empty }
    let event = create()
    return 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    mutually_recursive_functions,
    r#"
fn is_even(value: i64) -> bool {
    if value == 0i64 { true } else { is_odd(value - 1i64) }
}
fn is_odd(value: i64) -> bool {
    if value == 0i64 { false } else { is_even(value - 1i64) }
}
flow main() -> bool { return is_even(4i64) }
"#,
    RuntimeValue::Bool(true),
    "true"
);

callable_case!(
    and_skips_the_right_call,
    r#"
fn recurse() -> bool { recurse() }
flow main() -> bool { return false && recurse() }
"#,
    RuntimeValue::Bool(false),
    "false"
);

callable_case!(
    or_skips_the_right_call,
    r#"
fn recurse() -> bool { recurse() }
flow main() -> bool { return true || recurse() }
"#,
    RuntimeValue::Bool(true),
    "true"
);

callable_case!(
    short_circuit_evaluates_the_selected_call,
    r#"
fn identity(value: bool) -> bool { value }
flow main() -> bool { return (true && identity(false)) || identity(true) }
"#,
    RuntimeValue::Bool(true),
    "true"
);

callable_case!(
    match_skips_unselected_arm_calls,
    r#"
fn recurse() -> i64 { recurse() }
fn identity(value: i64) -> i64 { value }
fn choose(value: i64) -> i64 {
    match identity(value) {
        0i64 => identity(42i64),
        _ => recurse(),
    }
}
flow main() -> i64 { return choose(0i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    if_let_skips_the_unselected_branch_call,
    r#"
fn recurse() -> i64 { recurse() }
fn choose(input: Option<i64>) -> i64 {
    if let Some(value) = input { value } else { recurse() }
}
flow main() -> i64 { return choose(Some(42i64)) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    generic_option_payload_keeps_the_instantiated_owner,
    r#"
fn choose<T>(input: Option<T>, fallback: T) -> T {
    if let Some(value) = input { value } else { fallback }
}
flow main() -> i64 { return choose(Some(42i64), 0i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    later_argument_closes_an_earlier_contextual_variant,
    r#"
fn choose<T>(input: Option<T>, fallback: T) -> T {
    if let Some(value) = input { value } else { fallback }
}
flow main() -> i64 { return choose(None, 42i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    recursive_generic,
    r#"
fn repeat<T>(value: T, count: i64) -> T {
    if count == 0i64 { value } else { repeat(value, count - 1i64) }
}
flow main() -> i64 { return repeat(42i64, 3i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    recursive_callbacks_keep_independent_effects,
    r#"
fn report(value: i64) -> i64 { log.info("report"); value }
fn increment(value: i64) -> i64 effects { fs.read } { value + 1i64 }
fn swap(first: i64 -> i64, second: i64 -> i64, remaining: i64) -> i64 {
    if remaining == 0i64 { first(41i64) } else { swap(second, first, remaining - 1i64) }
}
flow main() -> i64 { return swap(report, increment, 3i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

mod recursive_three_callbacks_rotate_with_inferred_effects {
    use super::*;

    const SOURCE: &str = r#"fn log_callback(value: i64) -> i64 { log.info("log"); value }
fn read_callback(value: i64) -> i64 effects { fs.read } { value }
fn write_callback(value: i64) -> i64 effects { fs.write } { value }
fn rotate(first: i64 -> i64, second: i64 -> i64, third: i64 -> i64, value: i64, count: i64) -> i64 {
    if count == 0i64 { first(value) } else { rotate(second, third, first, value, count - 1i64) }
}
flow main() -> i64 { return rotate(log_callback, read_callback, write_callback, 42i64, 3i64) }
entry cli @entry.main { goto @flow.main }
"#;

    #[test]
    fn native() {
        assert_native_return(SOURCE, "42");
    }

    #[test]
    fn awbc() {
        assert_awbc_return(SOURCE, RuntimeValue::i64(42));
    }
}

callable_case!(
    mutually_recursive_generics_execute_for_distinct_types,
    r#"
fn forward<Left>(value: Left, remaining: i64) -> Left {
    if remaining == 0i64 { value } else { backward(value, remaining - 1i64) }
}
fn backward<Right>(value: Right, remaining: i64) -> Right {
    if remaining == 0i64 { value } else { forward(value, remaining - 1i64) }
}
flow main() -> bool {
    let number = forward(42i64, 4i64)
    let text = backward("kept", 3i64)
    return number == 42i64 && text == "kept"
}
"#,
    RuntimeValue::Bool(true),
    "true"
);

callable_case!(
    mutually_recursive_generic_function_values_execute_for_distinct_types,
    r#"
fn forward<T>(value: T, remaining: i64) -> T {
    log.info("forward")
    if remaining == 0i64 { value } else {
        let next = backward
        next(value, remaining - 1i64)
    }
}
fn backward<T>(value: T, remaining: i64) -> T {
    if remaining == 0i64 { value } else {
        let next = forward
        next(value, remaining - 1i64)
    }
}
flow main() -> bool {
    let number = forward(42i64, 4i64)
    let text = backward("kept", 3i64)
    return number == 42i64 && text == "kept"
}
"#,
    RuntimeValue::Bool(true),
    "true"
);

callable_case!(
    shared_prefix_with_distinct_later_types,
    r#"
fn choose<A, B>(first: A)(second: B) -> B { second }
flow main() -> i64 {
    let prefix = choose(1i64)
    let text = prefix("text")
    return prefix(42i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

mod returned_shared_prefix_with_distinct_later_types {
    use super::*;
    use arcweft_core::awbc::{
        codec::AwbcDecodeBudget,
        product_step::AwbcProductExecutorSaveSnapshot,
        schema::{AwbcEntryId, AwbcProgram},
    };
    use arcweft_core::engine::{FlowExit, FlowFiberStatus};
    use arcweft_core::executor::{ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot};
    use arcweft_core::plan::FlowEvent;
    use arcweft_core::pure::VmRuntimePureCallBackend;
    use arcweft_core::step::{
        RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions,
        RuntimeStepStopReason,
    };

    const ONE_SUFFIX: &str = r#"
entry cli @entry.main { goto @flow.main }
fn stage<A, B>(seed: A)(late: B) -> ((i64) -> i64 effects {}) {
    |amount: i64| -> i64 { let _ = seed; let _ = late; amount + 2i64 }
}
flow main() -> i64 {
    let create = |seed: i64| { stage(seed) }
    let shared = create(7i64)
    let first = shared("left")
    let second = shared(2i64)
    return first(19i64) + second(19i64)
}
"#;

    const TWO_SUFFIXES: &str = r#"
entry cli @entry.main { goto @flow.main }
fn stage<A, B, C>(seed: A)(middle: B)(late: C) -> ((i64) -> i64 effects {}) {
    |amount: i64| -> i64 { let _ = seed; let _ = middle; let _ = late; amount + 2i64 }
}
flow main() -> i64 {
    let create = |seed: i64| { stage(seed) }
    let shared = create(7i64)
    let first = shared("left")
    let second = shared(2i64)
    let callback1 = first(3i64)
    let callback2 = second("right")
    return callback1(19i64) + callback2(19i64)
}
"#;

    #[test]
    fn native() {
        for source in [ONE_SUFFIX, TWO_SUFFIXES] {
            assert_native_return(source, "42");
        }
    }

    #[test]
    fn awbc() {
        for source in [ONE_SUFFIX, TWO_SUFFIXES] {
            assert_awbc_return(source, RuntimeValue::i64(42));
        }
    }

    #[test]
    fn awbc_product_restores_each_stopped_step_from_public_json() {
        for source in [ONE_SUFFIX, TWO_SUFFIXES] {
            assert_awbc_product_restores_each_stopped_step(source);
        }
    }

    fn assert_awbc_product_restores_each_stopped_step(source: &str) {
        let compiled = compile_source(source).unwrap();
        let program = AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, "shared.arcw")
            .lower()
            .unwrap()
            .program;
        let encoded = program.encode_canonical().unwrap();
        let decoded = AwbcProgram::decode_canonical(&encoded, AwbcDecodeBudget::default()).unwrap();
        assert_eq!(decoded, program);
        let mut executor =
            ArcweftRuntimeExecutor::from_awbc_product(decoded, AwbcEntryId(0)).unwrap();
        let mut backend = VmRuntimePureCallBackend::default();
        let options = RuntimeStepOptions {
            mode: RuntimeStepMode::OneOp,
            budget: RuntimeStepBudget { max_ops: 1 },
            ..Default::default()
        };
        let mut returns = 0;
        for restored in 0..256 {
            let step =
                executor.step_with_pure_backend(RuntimeStepInput::default(), options, &mut backend);
            assert!(step.stats.executed_ops <= 1);
            assert!(
                step.output.diagnostics.is_empty(),
                "{:?}",
                step.output.diagnostics
            );
            assert!(step.output.requests.tasks.is_empty());
            for event in step.output.flow_events {
                if let FlowEvent::Return { value } = event {
                    assert_eq!(value, "42");
                    returns += 1;
                }
            }
            if step.stop_reason == RuntimeStepStopReason::Done {
                assert_eq!(
                    step.fiber_status,
                    FlowFiberStatus::Done(FlowExit::Return("42".into()))
                );
                assert_eq!(returns, 1);
                assert!(restored > 2);
                return;
            }
            let image = executor.product_inert_rollback_image().unwrap();
            let snapshot = AwbcProductExecutorSaveSnapshot::from_live(
                &image,
                executor.admitted_product_awbc_program().unwrap(),
            )
            .unwrap();
            let json = serde_json::to_vec(&snapshot).unwrap();
            let snapshot = executor
                .bind_product_save_snapshot(serde_json::from_slice(&json).unwrap())
                .unwrap();
            executor = executor
                .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(snapshot))
                .unwrap();
        }
        panic!("restored product never returned");
    }
}

callable_case!(
    contextual_prefix_keeps_its_fixed_later_type_through_the_middle_group,
    r#"
#[pure]
fn choose<A, B>(first: A)(middle: i64)(last: B) -> B { last }
flow main() -> i64 {
    let prefix: i64 -> (i64 -> i64 effects {}) effects {} = choose("captured")
    let next = prefix(2i64)
    return next(42i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    generic_prefix_as_monomorphic_callback,
    r#"
fn choose<A, B>(first: A)(second: B) -> B { second }
fn apply(handler: i64 -> i64 effects {}, value: i64) -> i64 { handler(value) }
flow main() -> i64 {
    let prefix = choose("first")
    let text = prefix("text")
    return apply(prefix, 42i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

const GENERIC_PREFIX_ORIGIN_BRANCH_SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
fn left<A, B>(first: A)(second: B) -> i64 { 1i64 }
fn right<A, B>(first: A)(second: B) -> i64 { 42i64 }
fn identity<T>(value: T) -> T { value }
fn apply(handler: i64 -> i64 effects {}, value: i64) -> i64 { handler(value) }
fn selected(pick: bool) -> i64 {
    let prefix = if pick { left("left") } else { right("right") }
    return apply(identity(prefix), 9i64)
}
flow main() -> bool {
    let left_result = selected(identity(true))
    let right_result = selected(identity(false))
    return left_result == 1i64 && right_result == 42i64
}
"#;

mod generic_prefix_origin_branch {
    use super::*;

    #[test]
    fn native() {
        assert_native_return(GENERIC_PREFIX_ORIGIN_BRANCH_SOURCE, "true");
    }

    #[test]
    fn awbc() {
        assert_awbc_return(
            GENERIC_PREFIX_ORIGIN_BRANCH_SOURCE,
            RuntimeValue::Bool(true),
        );
    }
}

#[test]
fn generic_prefix_origin_branch_has_deterministic_canonical_awbc_bytes() {
    fn lower_twice_source() -> Vec<u8> {
        let compiled = compile_source(GENERIC_PREFIX_ORIGIN_BRANCH_SOURCE)
            .expect("generic prefix origin branch source compiles");
        AwbcLowerer::new(
            &compiled.plan,
            &compiled.dialogue_content,
            "generic_prefix_origin_branch.arcw",
        )
        .lower()
        .expect("generic prefix origin branch lowers to verified AWBC")
        .program
        .encode_canonical()
        .expect("generic prefix origin branch encodes canonically")
    }

    assert_eq!(lower_twice_source(), lower_twice_source());
}

callable_case!(
    later_argument_closes_a_project_enum_owner,
    r#"
enum Slot<T> { Empty, Full T }
fn fallback<T>(input: Slot<T>, value: T) -> T { value }
flow main() -> i64 { return fallback(.Empty, 42i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    contextual_project_variant_payload_closes_its_owner,
    r#"
enum Slot<T> { Empty, Full T }
fn fallback<T>(input: Slot<T>, value: T) -> T {
    if let .Full(item) = input { item } else { value }
}
flow main() -> i64 { return fallback(.Full(42i64), 0i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    contextual_project_unit_constructor_closes_with_a_later_argument,
    r#"
enum Slot<T> { Empty, Full T }
fn fallback<T>(input: Slot<T>, value: T) -> T { value }
flow main() -> i64 { return fallback(.Empty(), 42i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    correlated_ordinary_call_closes_from_a_later_parent_argument,
    r#"
fn empty<T>() -> Option<T> { None }
fn fallback<T>(input: Option<T>, value: T) -> T { value }
flow main() -> i64 { return fallback(empty(), 42i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    correlated_ordinary_calls_combine_complementary_parent_evidence,
    r#"
enum Either<A, B> { Left A, Right B }
fn left<A, B>(value: A) -> Either<A, B> { .Left(value) }
fn right<A, B>(value: B) -> Either<A, B> { .Right(value) }
fn combine<A, B>(left: Either<A, B>, right: Either<A, B>) -> i64 { 42i64 }
flow main() -> i64 {
    let first = combine(left(1i64), right("two"))
    let second = combine(right("two"), left(1i64))
    return first + second
}
"#,
    RuntimeValue::i64(84),
    "84"
);

callable_case!(
    contextual_project_constructor_infers_an_unselected_case_parameter,
    r#"
enum Either<A, B> { Left A, Right B }
fn fallback<A, B>(input: Either<A, B>, value: A, other: B) -> A {
    if let .Left(item) = input { item } else { value }
}
flow main() -> i64 { return fallback(.Left(42i64), 0i64, "other") }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    contextual_constructor_sources_combine_complementary_type_evidence,
    r#"
enum Either<A, B> { Left A, Right B }
fn combine<A, B>(left: Either<A, B>, right: Either<A, B>) -> i64 { 42i64 }
flow main() -> i64 { return combine(.Left(1i64), .Right("two")) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    contextual_project_constructor_retains_the_enclosing_parameter,
    r#"
enum Slot<T> { Empty, Full T }
fn pack<T>(value: T) -> Slot<T> { .Full(value) }
fn fallback<T>(input: Slot<T>, value: T) -> T {
    if let .Full(item) = input { item } else { value }
}
flow main() -> i64 { return fallback(pack(42i64), 0i64) }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    root_closure_captures_its_enclosing_local,
    r#"
fn apply(handler: i64 -> i64 effects {}, value: i64) -> i64 { handler(value) }
flow main() -> i64 {
    let offset = 1i64
    let handler = |value: i64| value + offset
    return apply(handler, 41i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    same_group_generic_prefix_closes_its_type_in_the_first_argument,
    r#"
fn first<T>(first: T, second: i64) -> T { first }
flow main() -> i64 {
    let tail = first(40i64)
    return tail(2i64) + 2i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    same_group_generic_prefix_preserves_erased_middle_type_contexts,
    r#"
fn keep<T>(first: i64, second: T, third: i64) -> i64 { first + third }
flow main() -> i64 {
    let middle = keep(10i64)
    let text = middle("later")
    let flag = middle(true)
    return text(11i64) + flag(11i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    same_group_generic_prefix_can_be_applied_repeatedly,
    r#"
fn keep<T>(first: i64, second: i64, third: T) -> i64 { first + second }
flow main() -> i64 {
    let middle = keep(20i64)
    let tail = middle(1i64)
    return tail("later") + tail(true)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    same_group_generic_prefix_closes_its_type_in_an_intermediate_argument,
    r#"
fn keep<T>(first: i64, second: T, third: i64) -> i64 { first + third }
flow main() -> i64 {
    let middle = keep(20i64)
    let tail = middle("later")
    return tail(22i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    same_group_generic_prefix_advances_to_the_next_declared_group,
    r#"
fn keep<T>(first: i64, second: T)(third: i64) -> i64 { first + third }
flow main() -> i64 {
    let middle = keep(20i64)
    let tail = middle("later")
    return tail(22i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_value_prefix_returns_independently_selected_result_types,
    r#"
fn second<A, B>(first: A, second: B) -> B { second }
flow main() -> i64 {
    let function = second
    let tail = function(40i64)
    let text = tail("later")
    return tail(2i64) + 40i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_value_prefix_retains_independent_callback_effects,
    r#"
fn run(first: i64, callback: i64 -> i64) -> i64 { callback(first) }
flow main() -> i64 {
    let function = run
    let tail = function(21i64)
    let first = tail(|value| { log.info("effectful"); value })
    return tail(|value| value) + first
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_value_prefix_closes_the_first_argument_type,
    r#"
fn first<T>(first: T, second: i64) -> T { first }
flow main() -> i64 {
    let function = first
    let tail = function(40i64)
    return tail(2i64) + 2i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_value_prefix_can_be_applied_repeatedly,
    r#"
fn keep<T>(first: i64, second: i64, third: T) -> i64 { first + second }
flow main() -> i64 {
    let function = keep
    let middle = function(20i64)
    let tail = middle(1i64)
    return tail("later") + tail(true)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_value_prefix_preserves_independent_erased_type_contexts,
    r#"
fn keep<T, U>(first: T, second: i64, third: U) -> i64 { second }
flow main() -> i64 {
    let function = keep
    let text = function("first")
    let flag = function(true)
    let text_tail = text(21i64)
    let flag_tail = flag(21i64)
    return text_tail(false) + flag_tail("last")
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_value_prefix_preserves_later_declared_groups,
    r#"
fn keep<T>(first: i64, second: T)(third: i64) -> i64 { first + third }
flow main() -> i64 {
    let function = keep
    let middle = function(20i64)
    let tail = middle("later")
    return tail(22i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    same_group_generic_prefix_from_a_function_value,
    r#"
fn keep<T>(first: i64, second: T) -> i64 { first }
flow main() -> i64 {
    let function = keep
    let tail = function(40i64)
    return tail("later") + tail(true) - 38i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    declared_positional_prefix_preserves_later_groups,
    r#"
fn add(first: i64, second: i64)(third: i64) -> i64 { first + second + third }
flow main() -> i64 {
    let middle = add(20i64)
    let tail = middle(1i64)
    return tail(21i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    same_group_generic_prefix_is_shared_across_distinct_later_types,
    r#"
fn keep<T>(first: i64, second: T) -> i64 { first }
flow main() -> i64 {
    let tail = keep(40i64)
    let first = tail("later")
    let second = tail(true)
    return first + second - 38i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    declared_partial_retains_a_fixed_positional_prefix,
    r#"
fn add(a: i64, b: i64, c: i64) -> i64 { a + b + c }
fn bind(a: i64) -> ((i64, i64) -> i64 effects {}) { add([a]...) }
flow main() -> i64 {
    let tail = bind(39i64)
    return tail(1i64)(2i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    closure_partial_retains_a_fixed_spread_and_copyable_capture,
    r#"
flow main() -> i64 {
    let offset = 1i64
    let add = |a: i64, b: i64| a + b + offset
    let tail = add([40i64]...)
    let first = tail(0i64)
    return tail([1i64]...) + first - 41i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_value_partial_keeps_the_actual_contract_through_a_wider_parameter,
    r#"
fn bind(handler: (i64, i64) -> i64 effects { log.write }, first: i64) -> i64 {
    let tail = handler(first)
    tail(2i64)
}
flow main() -> i64 {
    let add = |a: i64, b: i64| a + b
    return bind(add, 40i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    root_closure_capture_and_project_call_share_one_frame,
    r#"
fn increment(value: i64) -> i64 { value + 1i64 }
fn apply(handler: i64 -> i64 effects {}, value: i64) -> i64 { handler(value) }
flow main() -> i64 {
    let offset = 1i64
    let handler = |value: i64| increment(value) + offset
    return apply(handler, 40i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    nested_root_closure_returns_an_executable_capture,
    r#"
fn increment(value: i64) -> i64 { value + 1i64 }
flow main() -> i64 {
    let factory = |offset: i64| { |value: i64| increment(value) + offset }
    let handler = factory(1i64)
    return handler(40i64)
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    function_callee_is_captured_before_a_later_call_argument,
    r#"
struct State { value: i64 }
fn identity(value: i64) -> i64 { value }
flow main() -> i64 {
    let state = State { value = 1i64 }
    return (|value: i64| value + state.value)({
        let input = 41i64
        state.value = 2i64
        identity(input)
    })
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    named_call_keeps_reads_before_and_after_its_last_control_transfer_in_source_order,
    r#"
struct State { value: i64 }
fn identity(value: i64) -> i64 { value }
fn combine(first: i64, second: i64, third: i64) -> i64 {
    first * 100i64 + second * 10i64 + third
}
flow main() -> i64 {
    let state = State { value = 1i64 }
    return combine(
        third = state.value,
        first = { let input = 3i64
            state.value = 2i64
            identity(input) },
        second = state.value,
    )
}
"#,
    RuntimeValue::i64(321),
    "321"
);

callable_case!(
    nominal_binary_read_precedes_later_operand_evaluation,
    r#"
struct State { value: i64 }
fn identity(value: i64) -> i64 { value }
flow main() -> i64 {
    let state = State { value = 1i64 }
    return state.value + {
        let input = 41i64
        state.value = 2i64
        identity(input)
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    direct_nominal_vec_field_pop_front_drains_the_original_field,
    r#"
struct Queue { items: Vec<i64> }
flow main() -> i64 {
    let queue = Queue { items = [1i64, 2i64, 3i64] }
    while let .Some(_) = queue.items.pop_front() {}
    match queue.items.pop_front() {
        .None => return 42i64
        .Some(_) => return 0i64
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    whole_live_local_replacement_survives_nested_scope_exit,
    r#"
flow main() -> i64 {
    let mut items = Vec<Content>::with_capacity(0usize)
    let ignored = { let marker = 0i64; items = Vec<Content>::with_capacity(0usize); () }
    match items.pop() {
        .None => return 42i64
        .Some(_) => return 0i64
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    pure_helper_replacement_updates_the_outer_declaration,
    r#"
fn update() -> i64 {
    let mut result = 1i64
    let ignored = { let marker = 0i64; result = 42i64; () }
    result
}
flow main() -> i64 { return update() }
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    local_vec_pop_front_drains_the_local,
    r#"
flow main() -> i64 {
    let items = [1i64, 2i64, 3i64]
    while let .Some(_) = items.pop_front() {}
    return 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    capacity_hints_preserve_the_empty_vec_result,
    r#"
flow main() -> i64 {
    let items = Vec<i64>::with_capacity(4usize)
    items.reserve(2usize)
    items.shrink_to(1usize)
    items.shrink()
    match items.pop_front() {
        .None => return 42i64
        .Some(_) => return 0i64
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    capacity_hints_preserve_string_value,
    r#"
flow main() -> i64 {
    let text = String.with_capacity(4usize)
    text.reserve(2usize)
    text.shrink_to(1usize)
    text.shrink()
    return 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    capacity_hints_preserve_bytes_value,
    r#"
flow main() -> i64 {
    let bytes = Bytes.with_capacity(4usize)
    bytes.reserve(2usize)
    bytes.shrink_to(1usize)
    bytes.shrink()
    return 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    vec_push_and_pop_mutate_the_same_local,
    r#"
flow main() -> i64 {
    let items = Vec<i64>::with_capacity(2usize)
    items.push(1i64)
    items.push(42i64)
    match items.pop() {
        .Some(value) => return value
        .None => return 0i64
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    vec_push_and_pop_mutate_a_direct_nominal_field,
    r#"
struct Queue { items: Vec<i64> }
flow main() -> i64 {
    let queue = Queue { items = Vec<i64>::with_capacity(2usize) }
    queue.items.push(42i64)
    match queue.items.pop() {
        .Some(value) => return value
        .None => return 0i64
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    vec_push_inside_function_returns_updated_value,
    r#"
fn build_numbers() -> Vec<i64> {
    let items = Vec<i64>::with_capacity(2usize)
    items.push(42i64)
    items
}
flow main() -> i64 {
    let items = build_numbers()
    match items.pop() {
        .Some(value) => return value
        .None => return 0i64
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    nominal_length_invariant_valid_records_and_checked_construction,
    r#"
struct Triples invariant self.values.len() % 3 == 0 {
    values: Vec<i32>,
}
fn try_triples(values: Vec<i32>) -> Option<Triples> {
    if values.len() % 3 == 0 {
        .Some(Triples { values })
    } else {
        .None
    }
}
flow main() -> usize {
    let empty = Triples { values: [] }
    let six = Triples { values: [1, 2, 3, 4, 5, 6] }
    match try_triples([1, 2, 3, 4, 5]) {
        .Some(invalid) => return invalid.values.len()
        .None => ()
    }
    match try_triples([7, 8, 9]) {
        .Some(three) => return empty.values.len() + six.values.len() + three.values.len()
        .None => return 99usize
    }
}
"#,
    RuntimeValue::usize(9),
    "9"
);

callable_case!(
    nominal_length_invariant_preserves_straight_line_updates,
    r#"
struct Triples invariant (self.values.len() % 3 == 0) { values: Vec<i32> }
fn append_three(base: Triples) -> Triples {
    let values = base.values
    values.push(4i32)
    values.push(5i32)
    values.push(6i32)
    Triples { values }
}
fn increment(value: i32) -> i32 { value + 1i32 }
fn rebuild(base: Triples) -> Triples { Triples { values: base.values.map(increment) } }
flow main() -> usize {
    let initial = Triples { values: [1, 2, 3] }
    let updated = rebuild(append_three(initial))
    if updated.values[0usize] == 2i32 { return updated.values.len() }
    return 99usize
}
"#,
    RuntimeValue::usize(6),
    "6"
);

callable_case!(
    nominal_length_invariant_inherent_methods,
    r#"
struct Triples invariant self.values.len() % 3 == 0 { values: Vec<i32> }
fn increment(value: i32) -> i32 { value + 1i32 }
impl Triples {
    fn count(self) -> usize { self.values.len() }
    fn first(self) -> i32 { self.values[0usize] }
    fn literal(self) -> Triples { Triples { values: [10, 20, 30] } }
    fn copy_values(self) -> Triples { Triples { values: self.values } }
    fn remap(self) -> Triples { Triples { values: self.values.map(increment) } }
    fn append_three(self, a: i32, b: i32, c: i32) -> Triples {
        let values = self.values
        values.push(a)
        values.push(b)
        values.push(c)
        Triples { values }
    }
    fn append_and_return(self) -> Triples {
        let values = self.values
        values.push(7i32)
        values.push(8i32)
        values.push(9i32)
        return Triples { values }
    }
    fn checked(self, values: Vec<i32>) -> Option<Triples> {
        if values.len() % 3 == 0 { .Some(Triples { values }) } else { .None }
    }
}
flow main() -> usize {
    let initial = Triples { values: [1, 2, 3] }
    let grown = initial.append_three(4i32, 5i32, 6i32)
    let mapped = grown.remap()
    let final_value = mapped.copy_values().append_and_return()
    let literal = initial.literal()
    if final_value.first() != 2i32 || literal.first() != 10i32 { return 99usize }
    match initial.checked([1, 2]) {
        .Some(invalid) => return invalid.count()
        .None => ()
    }
    match initial.checked([7, 8, 9]) {
        .Some(accepted) => return final_value.count() + literal.count() + accepted.count()
        .None => return 98usize
    }
}
"#,
    RuntimeValue::usize(15),
    "15"
);

callable_case!(
    fixed_numeric_arrays_retain_their_checked_element_and_length,
    r#"
flow main() -> i64 {
    let fixed: Array<i32, 3> = [1i32, 2i32, 3i32]
    let repeated: Array<i32, 4> = [0i32; 4i64]
    return 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

#[test]
fn vec_pop_front_rejects_indexed_nominal_fields() {
    for source in [r#"
struct Queue { items: Vec<i64> }
flow main() -> i64 {
    let queues = [Queue { items = [1i64] }]
    let popped = queues[0i64].items.pop_front()
    return 42i64
}
"#]
    {
        let error = compile_source(source)
            .expect_err("indexed field paths are not writable receiver places");
        assert!(
            !error.project().diagnostics().is_empty(),
            "unsupported receiver reports a source-backed compile diagnostic: {error:?}"
        );
        assert!(
            error.project().diagnostics().iter().all(|diagnostic| {
                diagnostic.diagnostic().code().map(|code| code.as_str())
                    != Some("sema.final_analysis")
            }),
            "unsupported receiver must not fail a final-analysis invariant: {error:?}"
        );
    }
}

#[test]
fn nominal_field_awbc_roundtrip_rejects_wrong_ordinals_and_replacement_types() {
    use arcweft_core::awbc::codec::AwbcDecodeBudget;
    use arcweft_core::awbc::schema::{AwbcInstruction, AwbcProgram};
    use arcweft_core::awbc::verify::{AwbcVerifyBudget, AwbcVerifyContext, AwbcVerifyError};

    let compiled = compile_source(
        r#"
entry cli @entry.main { goto @flow.main }
struct State { value: i64 }
flow main() -> i64 {
    let state = State { value = 1i64 }
    state.value = 42i64
    return state.value
}
"#,
    )
    .expect("nominal field program compiles");
    let report = AwbcLowerer::new(
        &compiled.plan,
        &compiled.dialogue_content,
        "nominal_field.arcw",
    )
    .lower()
    .expect("nominal field program verifies");
    let bytes = report
        .program
        .encode_canonical()
        .expect("canonical field instructions encode");
    let program = AwbcProgram::decode_canonical(&bytes, AwbcDecodeBudget::default())
        .expect("canonical field instructions decode");
    program
        .verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default())
        .expect("decoded nominal field program verifies");

    let mut wrong_write = program.clone();
    let write = wrong_write
        .instructions
        .iter_mut()
        .find(|instruction| matches!(instruction, AwbcInstruction::Assign { .. }))
        .expect("assignment instruction");
    let AwbcInstruction::Assign {
        place: arcweft_core::awbc::schema::AwbcMutablePlace::Fields { fields, .. },
        ..
    } = write
    else {
        unreachable!()
    };
    fields[0] = arcweft_core::value::RuntimeRecordFieldId::try_from_zero_based_ordinal(1).unwrap();
    assert!(matches!(
        wrong_write.verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default()),
        Err(AwbcVerifyError::InvalidInvariant { .. })
    ));

    let mut wrong_value = program.clone();
    let write = wrong_value
        .instructions
        .iter_mut()
        .find(|instruction| matches!(instruction, AwbcInstruction::Assign { .. }))
        .expect("assignment instruction");
    let AwbcInstruction::Assign {
        place: arcweft_core::awbc::schema::AwbcMutablePlace::Fields { base: target, .. },
        value,
        ..
    } = write
    else {
        unreachable!()
    };
    *value = *target;
    assert!(matches!(
        wrong_value.verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default()),
        Err(AwbcVerifyError::TypeMismatch { .. })
    ));

    let mut wrong_read = program;
    let read = wrong_read
        .instructions
        .iter_mut()
        .find(|instruction| matches!(instruction, AwbcInstruction::ReadPlace { .. }))
        .expect("schema-selected place read instruction");
    let AwbcInstruction::ReadPlace { fields, .. } = read else {
        unreachable!()
    };
    fields[0] = arcweft_core::value::RuntimeRecordFieldId::try_from_zero_based_ordinal(1)
        .expect("representable but nonexistent field");
    assert!(matches!(
        wrong_read.verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default()),
        Err(AwbcVerifyError::InvalidInvariant { .. })
    ));
}

#[test]
fn nested_record_places_share_assignment_and_sequence_mutation_in_both_backends() {
    const SOURCE: &str = r#"
entry cli @entry.main { goto @flow.main }
struct Leaf { items: Vec<i64>, total: i64 }
struct Node { leaf: Leaf, sibling: i64 }
struct Root { node: Node }
flow main() -> i64 {
    let mut root = Root { node = Node { leaf = Leaf { items = [2i64], total = 0i64 }, sibling = 99i64 } }
    root.node.leaf.total = 40i64
    root.node.leaf.items.push(7i64)
    let first = root.node.leaf.items.pop_front()
    match first {
        .Some(value) => return root.node.leaf.total + value
        .None => return 0i64
    }
}
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

callable_case!(
    nested_affine_field_reinitializes_while_siblings_remain_available,
    r#"
struct Leaf { items: Vec<Content>, total: i64 }
struct Root { leaf: Leaf }
flow main() -> i64 {
    let root = Root { leaf = Leaf { items = Vec<Content>::with_capacity(0usize), total = 40i64 } }
    let moved = root.leaf.items
    let sibling = root.leaf.total
    root.leaf.items = Vec<Content>::with_capacity(0usize)
    let current = root.leaf.items
    return sibling + 2i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    nested_mutation_loan_allows_a_disjoint_affine_sibling_move,
    r#"
struct Left { items: Vec<i64> }
struct Right { items: Vec<Content> }
struct Root { left: Left, right: Right }
flow main() -> i64 {
    let root = Root { left = Left { items = [35i64] }, right = Right { items = Vec<Content>::with_capacity(0usize) } }
    root.left.items.push({ let moved = root.right.items; 7i64 })
    match root.left.items.pop() {
        .Some(value) => return value + 35i64
        .None => return 0i64
    }
}
"#,
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    nested_generic_assignment_closes_every_field_schema_in_both_backends,
    r#"
struct Leaf<T> { value: T }
struct Root<T> { leaf: Leaf<T> }
fn replace<T>(root: Root<T>, value: T) -> Root<T> { root.leaf.value = value; root }
flow main() -> i64 {
    let root = replace(Root { leaf = Leaf { value = 1i64 } }, 42i64)
    return root.leaf.value
}
"#,
    RuntimeValue::i64(42),
    "42"
);

#[test]
fn nested_places_reject_moved_ancestors_and_overlapping_mutation_loans() {
    for (source, expected_message) in [
        (
            r#"struct Leaf { items: Vec<Content>, total: i64 }
struct Root { leaf: Leaf }
fn invalid(root: Root) -> i64 { let moved = root.leaf; root.leaf.total = 42i64; 0i64 }
flow main() -> i64 { return 0i64 }
"#,
            "unavailable",
        ),
        (
            r#"struct Leaf { items: Vec<Content> }
struct Root { leaf: Leaf }
fn invalid(root: Root, value: Content) { root.leaf.items.push({ let moved = root.leaf; value }) }
flow main() -> i64 { return 0i64 }
"#,
            "borrowed receiver",
        ),
    ] {
        let error =
            compile_source(source).expect_err("invalid ancestor availability or overlapping loan");
        assert!(
            error
                .project()
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic
                    .diagnostic()
                    .code()
                    .is_some_and(|code| code.as_str() == "sema.final_analysis")
                    && diagnostic.diagnostic().message().contains(expected_message)),
            "{error:?}"
        );
    }
}

callable_case!(
    nested_need_field_reinitialization_preserves_static_ownership,
    r#"
struct Leaf { items: Vec<Need<i64>>, total: i64 }
struct Root { leaf: Leaf }
flow main() -> i64 {
    let root = Root { leaf = Leaf { items = Vec<Need<i64>>::with_capacity(0usize), total = 42i64 } }
    let moved = root.leaf.items
    root.leaf.items = Vec<Need<i64>>::with_capacity(0usize)
    let current = root.leaf.items
    return root.leaf.total
}
"#,
    RuntimeValue::i64(42),
    "42"
);

#[test]
fn nested_awbc_places_reject_empty_paths_invalid_prefixes_and_wrong_leaf_types() {
    use arcweft_core::awbc::codec::AwbcDecodeBudget;
    use arcweft_core::awbc::schema::{AwbcInstruction, AwbcMutablePlace, AwbcProgram};
    use arcweft_core::awbc::verify::{AwbcVerifyBudget, AwbcVerifyContext, AwbcVerifyError};
    use arcweft_core::value::RuntimeRecordFieldId;

    let compiled = compile_source(r#"
entry cli @entry.main { goto @flow.main }
struct Leaf { items: Vec<i64>, total: i64 }
struct Node { leaf: Leaf, sibling: i64 }
struct Root { node: Node }
flow main() -> i64 {
    let root = Root { node = Node { leaf = Leaf { items = [1i64], total = 0i64 }, sibling = 99i64 } }
    root.node.leaf.total = 42i64
    return root.node.leaf.total
}
"#).expect("nested assignment compiles");
    let report = AwbcLowerer::new(
        &compiled.plan,
        &compiled.dialogue_content,
        "nested_place.arcw",
    )
    .lower()
    .expect("nested program verifies");
    let bytes = report
        .program
        .encode_canonical()
        .expect("complete path encodes");
    let program = AwbcProgram::decode_canonical(&bytes, AwbcDecodeBudget::default())
        .expect("complete path decodes");
    program
        .verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default())
        .expect("decoded complete path verifies");
    for (fields, type_mismatch) in [
        (Vec::new(), false),
        (vec![0, 1, 1], false),
        (vec![0, 0, 0], true),
    ] {
        let mut forged = program.clone();
        let instruction = forged
            .instructions
            .iter_mut()
            .find(|instruction| matches!(instruction, AwbcInstruction::Assign { .. }))
            .expect("nested assignment");
        let AwbcInstruction::Assign {
            place: AwbcMutablePlace::Fields { fields: path, .. },
            ..
        } = instruction
        else {
            unreachable!()
        };
        assert_eq!(path.len(), 3);
        *path = fields
            .into_iter()
            .map(|ordinal| {
                RuntimeRecordFieldId::try_from_zero_based_ordinal(ordinal)
                    .expect("representable typed coordinate")
            })
            .collect();
        let error = forged
            .verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default())
            .expect_err("invalid complete path rejects before execution");
        if type_mismatch {
            assert!(
                matches!(error, AwbcVerifyError::TypeMismatch { .. }),
                "{error:?}"
            );
        } else {
            assert!(
                matches!(error, AwbcVerifyError::InvalidInvariant { .. }),
                "{error:?}"
            );
        }
    }
}

callable_case!(
    typed_mutable_affine_binding_reinitializes_after_move,
    r#"
flow main() -> i64 {
    let mut values: Vec<Content> = Vec<Content>::with_capacity(0usize)
    let moved = values
    values = Vec<Content>::with_capacity(0usize)
    let current = values
    return 42i64
}
"#,
    RuntimeValue::i64(42),
    "42"
);

#[test]
fn nested_closure_captures_bind_to_their_own_frame_in_native_and_decoded_awbc() {
    for body in [
        "let value = 7i64; let compute = || { let inner = || value; inner() }; return compute()",
        "let value = 7i64; let factory = || { || value }; let compute = factory(); return compute()",
    ] {
        let source = format!(
            "entry cli @entry.main {{ goto @flow.main }}
flow main() -> i64 {{ {body} }}
"
        );
        assert_native_return(&source, "7");
        assert_awbc_return(&source, RuntimeValue::i64(7));
    }
}

#[test]
fn qualified_nullary_variants_preserve_global_and_function_owners_in_native_and_awbc() {
    const SOURCE: &str = r#"
enum Choice { Done, Data i64 }
fn selected() -> Choice { Choice.Done }
flow main() -> i64 {
    let direct = Choice.Done
    let from_function = selected()
    let payload: Choice = .Data(7i64)
    return match (direct, from_function, payload) {
        (.Done, .Done, .Data(value)) => value + 35i64,
        _ => 0i64,
    }
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}

#[test]
fn qualified_nullary_variant_line_output_reaches_typed_plan_and_awbc() {
    let compiled = compile_source(
        r#"
enum Outcome { Done }
pub character alice { display = "Alice" }
flow main() -> Unit {
    alice()[hello[p]]
    with:
        out Outcome.Done
}
entry cli @entry.main { goto @flow.main }
"#,
    )
    .expect("the checked enum member remains the line output's variant owner");
    assert_eq!(compiled.plan.line_task_groups().len(), 1);
    let program = AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, "line-out.arcw")
        .lower()
        .expect("line output lowers through the same variant selection")
        .program;
    let bytes = program.encode_canonical().unwrap();
    let decoded = arcweft_core::awbc::schema::AwbcProgram::decode_canonical(
        &bytes,
        arcweft_core::awbc::codec::AwbcDecodeBudget::default(),
    )
    .unwrap();
    assert_eq!(decoded, program);
}
