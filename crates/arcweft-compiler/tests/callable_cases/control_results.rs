use super::*;

#[test]
fn nominal_length_invariant_survives_public_cold_restore() {
    let source = r#"
struct Triples invariant self.values.len() % 3 == 0 { values: Vec<i32> }
flow main() -> usize {
    let retained = Triples { values: [10, 20, 30] }
    let size = retained.values.len()
    return size
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_return_after_public_cold_restore(source, "record-invariant.arcw", "3");
}

#[test]
fn nominal_length_invariant_method_survives_public_cold_restore() {
    let source = r#"
struct NonEmpty invariant self.items.len() >= 1 { items: Vec<i32> }
impl NonEmpty {
    fn append(self, item: i32) -> NonEmpty {
        let items = self.items
        items.push(item)
        return NonEmpty { items }
    }
    fn count(self) -> usize { self.items.len() }
}
flow main() -> usize {
    let initial = NonEmpty { items: [10] }
    let grown = initial.append(20i32)
    return grown.count()
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_return_after_public_cold_restore(source, "record-invariant-method.arcw", "2");
}

#[test]
fn audited_presentation_promotion_keeps_a_live_handle_after_scope_exit() {
    const SOURCE: &str = r#"
flow main() -> String {
    let mut kept: Option<Handle<ImageSurface>> = None
    unsafe lifetime @unsafe.surface reason = "retain the registered surface for this flow" {
        /// SAFETY: the surface is issued here and is owned until the current flow ends.
        let inner = image(opacity = 0.5)
        kept = Some(inner.promote_unchecked('flow))
    }
    let .Some(kept) = kept else { return "missing" }
    kept.hide()
    kept.release()
    return "kept"
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_return_after_public_cold_restore(SOURCE, "scoped-promotion.arcw", "kept");
}

#[test]
fn assignment_retires_the_displaced_presentation_handle() {
    const SOURCE: &str = r#"
flow main() -> String {
    let mut kept = image(opacity = 0.5)
    unsafe lifetime @unsafe.surface reason = "replace the surface for this flow" {
        /// SAFETY: the replacement is issued here and is owned until the current flow ends.
        let inner = image(opacity = 0.25)
        kept = inner.promote_unchecked('flow)
    }
    kept.hide()
    kept.release()
    return "kept"
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_return_after_public_cold_restore(SOURCE, "displaced-presentation.arcw", "kept");
}

#[test]
fn audited_promotion_keeps_a_dynamically_returned_callable_and_its_capture() {
    const SOURCE: &str = r#"
fn make(seed: String) -> (i64 -> String effects {}) {
    |_: i64| seed
}
flow main() -> String {
    let make_alias = make
    let produced = make_alias("dynamic")
    let mut kept = make("unpromoted")
    unsafe lifetime @unsafe.function_value reason = "retain the selected function and captured string" {
        /// SAFETY: the returned function retains an owned String and reaches the current Flow.
        kept = produced.promote_unchecked('flow)
    }
    return kept(0i64)
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_return_after_public_cold_restore(SOURCE, "callable-promotion.arcw", "dynamic");
}

#[test]
fn audited_promotion_keeps_nominal_callable_storage_from_an_attached_default() {
    const SOURCE: &str = r#"
struct Payload<T> { value: T }
fn prepare(prefix: String, marker: i64)[body: DialogueContent = {
    let _ = prefix
    let _ = marker
    fmt("default")
}] -> DialogueContent { body }
fn make(prefix: String)(marker: i64) -> (i64 -> String effects {}) {
    let _ = prepare(prefix, marker)
    |_: i64| prefix
}
flow main() -> String {
    let shared = make("attached")
    let payload = Payload { value = shared(7i64) }
    let fallback = make("unpromoted")
    let mut kept = Payload { value = fallback(0i64) }
    unsafe lifetime @unsafe.function_value reason = "retain the function in the complete nominal value" {
        /// SAFETY: the attached default and the published function use the owned prefix.
        kept = payload.promote_unchecked('flow)
    }
    let invoke = kept.value
    return invoke(0i64)
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_return_after_public_cold_restore(SOURCE, "attached-callable-promotion.arcw", "attached");
}

fn assert_return_after_public_cold_restore(source: &str, path: &str, expected: &str) {
    use arcweft_core::effect::RuntimeArtifactFingerprint;
    use arcweft_core::engine::{Engine, FlowExit, FlowFiberStatus};

    let compiled = compile_source(source).expect("source compiles for cold restore");
    let encoded = AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, path)
        .lower()
        .unwrap()
        .program
        .encode_canonical()
        .unwrap();
    let mut plan = compiled.plan;
    plan.bind_artifact(
        RuntimeArtifactFingerprint::try_from_bytes(*blake3::hash(&encoded).as_bytes()).unwrap(),
    )
    .unwrap();
    let open = || Engine::for_flow(plan.clone(), &plan.flows()[0].id).unwrap();
    let mut native = open();
    let mut returned = false;
    for operation in 0..256 {
        let step = native.step(Default::default(), Default::default());
        assert!(step.stats.executed_ops <= 1);
        assert!(
            step.output.diagnostics.is_empty(),
            "operation {operation}: {:?}",
            step.output.diagnostics,
        );
        if let FlowFiberStatus::Done(FlowExit::Return(value)) = &native.fiber().frame.status {
            assert_eq!(value, expected);
            returned = true;
            break;
        }
        assert_eq!(native.fiber().frame.status, FlowFiberStatus::Running);
        let bytes = serde_json::to_vec(&native.snapshot_for_save().unwrap()).unwrap();
        let mut restored = open();
        restored
            .restore_save_snapshot(serde_json::from_slice(&bytes).unwrap())
            .unwrap();
        assert_eq!(
            serde_json::to_vec(&restored.snapshot_for_save().unwrap()).unwrap(),
            bytes
        );
        native = restored;
    }
    assert!(returned);
    assert_awbc_return_after_public_cold_restore(source, path, expected, &[]);
}

#[test]
fn replay_safe_promotion_keeps_closed_owned_values_across_native_and_awbc_saves() {
    for target in ["session", "global", "persistent"] {
        let source = format!(
            r#"
struct Payload<T> {{ value: T }}
proof keep(value: Payload<String>) ensures value.outlives('{target}) = ()
flow main() -> String {{
    let payload: Payload<String> = Payload {{ value = "{target}" }}
    let moved = payload.promote('{target}, proof = @proof.keep)
    return moved.value
}}
entry cli @entry.main {{ goto @flow.main }}
"#
        );
        assert_return_after_public_cold_restore(
            &source,
            &format!("{target}-promotion.arcw"),
            target,
        );
    }
    const AUDITED: &str = r#"
flow main() -> String {
    let mut retained = ""
    unsafe lifetime @unsafe.keep reason = "retain an owned summary" {
        /// SAFETY: this String owns its bytes and uses the replay value schema.
        retained = "summary".promote_unchecked('session)
    }
    return retained
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_return_after_public_cold_restore(AUDITED, "audited-session-promotion.arcw", "summary");
}

#[test]
fn formally_proved_lifetime_promotion_requires_the_exact_type_and_scope() {
    const SOURCE: &str = r#"
proof keep(value: String) ensures value.outlives('flow) = ()
flow main() -> String {
    let value = "kept"
    return value.promote('flow, proof = @proof.keep)
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_native_return(SOURCE, "kept");
    assert_awbc_return(SOURCE, RuntimeValue::String("kept".into()));
    assert_awbc_return_after_public_cold_restore(SOURCE, "proved-promotion.arcw", "kept", &[]);

    for (declared, replacement) in [
        ("value: String", "value: i64"),
        ("outlives('flow)", "outlives('line)"),
    ] {
        let wrong = SOURCE.replace(declared, replacement);
        let error = compile_source(&wrong).expect_err("the proof must cover the actual request");
        assert!(error.project().diagnostics().iter().any(|diagnostic| {
            diagnostic
                .diagnostic()
                .code()
                .is_some_and(|code| code.as_str() == "verify.promotion.execution_unavailable")
        }));
    }
}

#[test]
fn formally_proved_lifetime_promotion_uses_closed_nominal_storage() {
    const SOURCE: &str = r#"
struct Payload<T> { value: T }
proof keep(value: Payload<String>) ensures value.outlives('flow) = ()
flow main() -> String {
    let payload: Payload<String> = Payload { value = "kept" }
    let moved = payload.promote('flow, proof = @proof.keep)
    return moved.value
}
entry cli @entry.main { goto @flow.main }
"#;
    assert_native_return(SOURCE, "kept");
    assert_awbc_return(SOURCE, RuntimeValue::String("kept".into()));
    assert_awbc_return_after_public_cold_restore(SOURCE, "nominal-promotion.arcw", "kept", &[]);
}

#[test]
fn audited_unrestricted_promotion_runs_native_and_decoded_awbc() {
    use arcweft_core::engine::{Engine, FlowExit, FlowFiberStatus, NativeEngineSaveError};

    const SOURCE: &str = r#"
flow main() -> String {
    let value = "kept"
    let mut retained = ""
    unsafe lifetime @unsafe.keep reason = "retain an owned value" {
        /// SAFETY: the String owns its bytes and carries no scoped handles.
        retained = value.promote_unchecked('flow)
    }
    return retained
}
entry cli @entry.main { goto @flow.main }
"#;
    let compiled = compile_source(SOURCE).unwrap();
    let flow = &compiled.plan.flows()[0].id;
    let open = || Engine::for_flow(compiled.plan.clone(), flow).unwrap();
    let mut engine = open();
    let replacement = compile_source(&SOURCE.replace("\"kept\"", "\"changed\"")).unwrap();
    let mut wrong_engine = Engine::for_flow(replacement.plan, flow).unwrap();
    let mut result = None;
    let mut cold_resumes = 0;
    for _ in 0..256 {
        let step = engine.step(Default::default(), Default::default());
        assert!(step.stats.executed_ops <= 1);
        assert!(
            step.output.diagnostics.is_empty(),
            "{:?}",
            step.output.diagnostics
        );
        match &engine.fiber().frame.status {
            FlowFiberStatus::Running => {}
            FlowFiberStatus::Done(FlowExit::Return(value)) => {
                result = Some(value.clone());
                break;
            }
            status => panic!("promotion stopped unexpectedly: {status:?}"),
        }
        let saved = serde_json::to_vec(&engine.snapshot_for_save().unwrap()).unwrap();
        let wrong_before = wrong_engine.snapshot_for_save().unwrap();
        assert!(matches!(
            wrong_engine.restore_save_snapshot(serde_json::from_slice(&saved).unwrap()),
            Err(NativeEngineSaveError::Program)
        ));
        assert_eq!(wrong_engine.snapshot_for_save().unwrap(), wrong_before);
        let mut reopened = open();
        reopened
            .restore_save_snapshot(serde_json::from_slice(&saved).unwrap())
            .unwrap();
        assert_eq!(
            serde_json::to_vec(&reopened.snapshot_for_save().unwrap()).unwrap(),
            saved
        );
        engine = reopened;
        cold_resumes += 1;
    }
    assert!(cold_resumes > 0);
    assert_eq!(result.as_deref(), Some("kept"));
    assert_awbc_return(SOURCE, RuntimeValue::String("kept".into()));
    assert_awbc_return_after_public_cold_restore(SOURCE, "audited-promotion.arcw", "kept", &[]);
    let incomplete = SOURCE.replace(
        "/// SAFETY: the String owns its bytes and carries no scoped handles.",
        "",
    );
    let error = compile_source(&incomplete).expect_err("the exact audit needs its SAFETY note");
    assert!(error.project().diagnostics().iter().any(|diagnostic| {
        diagnostic
            .diagnostic()
            .code()
            .is_some_and(|code| code.as_str() == "verify.promotion.execution_unavailable")
    }));
}

fn assert_labelled_loop_return(body: &str) {
    let source =
        format!("flow main() -> i64 {{ {body} }}\nentry cli @entry.main {{ goto @flow.main }}\n");
    assert_native_return(&source, "42");
    assert_awbc_return(&source, RuntimeValue::i64(42));
    // Loop intrinsics run through the actual Product host, including its
    // owned iterator state, rather than the dialogue-only scalar test host.
    let compiled = compile_source(&source).expect("loop source compiles");
    let lowered = AwbcLowerer::new(
        &compiled.plan,
        &compiled.dialogue_content,
        "loop-control.arcw",
    )
    .lower()
    .expect("loop source lowers to verified AWBC");
    let encoded = lowered.program.encode_canonical().unwrap();
    let program = arcweft_core::awbc::schema::AwbcProgram::decode_canonical(
        &encoded,
        arcweft_core::awbc::codec::AwbcDecodeBudget::default(),
    )
    .unwrap();
    assert_eq!(program, lowered.program);
    let mut executor = arcweft_core::awbc::product_step::AwbcProductStepExecutor::for_entry_arc(
        Arc::new(program),
        arcweft_core::awbc::schema::AwbcEntryId(0),
        1,
    )
    .unwrap();
    let mut backend = arcweft_core::pure::VmRuntimePureCallBackend::default();
    for _ in 0..256 {
        let step =
            executor.step_with_pure_backend(Default::default(), Default::default(), &mut backend);
        assert!(step.stats.executed_ops <= 1);
        assert!(
            step.output.diagnostics.is_empty(),
            "{:?}",
            step.output.diagnostics
        );
        assert!(step.output.requests.tasks.is_empty());
        let snapshot = executor.inert_rollback_image().unwrap();
        executor = executor
            .restore_rollback_image(snapshot.clone())
            .unwrap_or_else(|(_, error)| panic!("loop Product rollback: {error}"));
        assert_eq!(executor.inert_rollback_image().unwrap(), snapshot);
        match &executor.fiber().frame.status {
            arcweft_core::engine::FlowFiberStatus::Running => {}
            arcweft_core::engine::FlowFiberStatus::Done(exit) => {
                assert_eq!(
                    exit,
                    &arcweft_core::engine::FlowExit::Return("42".to_owned())
                );
                // Emitting the Flow summary retains the typed Root result. The
                // Product rollback above must preserve that exact value.
                assert_eq!(
                    executor.compact_fiber().terminal,
                    Some(arcweft_core::awbc::fiber::FiberTerminalValue::Returned(
                        Some(RuntimeValue::i64(42))
                    ))
                );
                assert_eq!(
                    executor.compact_fiber().return_summary.as_deref(),
                    Some("42")
                );
                return;
            }
            status => panic!("loop Product stopped unexpectedly: {status:?}"),
        }
    }
    panic!("loop Product exceeded the unchanged deterministic step limit");
}

#[test]
fn labelled_loop_break_crosses_nested_value_loop() {
    assert_labelled_loop_return(
        "let value = 'outer: loop { loop { break 'outer 42i64 } }; return value",
    );
}

#[test]
fn labelled_loop_continue_crosses_nested_value_loop() {
    assert_labelled_loop_return(
        "let mut count = 0i64; let value = 'outer: loop { count = count + 1i64; loop { if count < 3i64 { continue 'outer }; break 'outer 42i64 } }; return value",
    );
}

#[test]
fn labelled_loop_shadowing_selects_the_nearest_same_name() {
    assert_labelled_loop_return(
        "let value = 'same: loop { let inner = 'same: loop { break 'same 21i64 }; break 'same inner + 21i64 }; return value",
    );
}

#[test]
fn labelled_loop_break_crosses_statement_while() {
    assert_labelled_loop_return(
        "let value = 'outer: loop { while true { break 'outer 42i64 } }; return value",
    );
}

#[test]
fn labelled_loop_break_crosses_statement_while_let() {
    assert_labelled_loop_return(
        "let value = 'outer: loop { while let .Some(item) = Some(42i64) { break 'outer item } }; return value",
    );
}

#[test]
fn labelled_loop_enclosing_while_preserves_unlabelled_break_and_continue() {
    assert_labelled_loop_return(
        "let mut count = 0i64; let value = 'outer: loop { while count < 3i64 { count = count + 1i64; if count < 3i64 { continue }; break }; break 'outer count + 39i64 }; return value",
    );
}

#[test]
fn labelled_loop_break_crosses_statement_for() {
    assert_labelled_loop_return(
        "let value = 'outer: loop { for item in [1i64] { break 'outer item + 41i64 } }; return value",
    );
}

#[test]
fn labelled_loop_continue_crosses_statement_for() {
    assert_labelled_loop_return(
        "let mut count = 0i64; let value = 'outer: loop { count = count + 1i64; for item in [1i64] { if count < 3i64 { continue 'outer }; break 'outer item + 41i64 } }; return value",
    );
}

#[test]
fn labelled_loop_enclosing_iterator_preserves_unlabelled_break_and_continue() {
    assert_labelled_loop_return(
        "let value = 'outer: loop { for item in [1i64, 2i64, 3i64] { if item == 1i64 { continue }; break }; break 'outer 42i64 }; return value",
    );
}

#[test]
fn control_branch_context_runs_both_orders_in_native_and_decoded_awbc() {
    for expression in [
        "if flag { [] } else { values }",
        "if flag { values } else { [] }",
        "if let .Some(items) = maybe { [] } else { values }",
        "if let .Some(items) = maybe { items } else { [] }",
        "match flag { true => [], false => values }",
        "match flag { true => values, false => [] }",
        "match flag { _ when flag => [], _ => values }",
        "if flag { match flag { true => [], false => values } } else { values }",
    ] {
        let source = format!(
            r"
fn joined(flag: bool, values: Vec<i64>, maybe: Option<Vec<i64>>) -> i64 {{
    let selected = {expression}
    match selected {{ [] => 0i64, [head, ..] => head }}
}}
flow main() -> i64 {{
    return joined(true, [42i64], Some([42i64])) + joined(false, [42i64], None)
}}
entry cli @entry.main {{ goto @flow.main }}
"
        );
        assert_native_return(&source, "42");
        assert_awbc_return(&source, RuntimeValue::i64(42));
    }
}

#[test]
fn control_branch_generic_capture_runs_native_and_decoded_awbc() {
    const SOURCE: &str = r"
fn identity<T>(value: T) -> T { value }
fn joined<T>(flag: bool, values: Vec<T>) -> Vec<T> {
    let choose = |condition: bool| match condition {
        true => identity([])
        false => values
    }
    choose(flag)
}
fn head(values: Vec<i64>) -> i64 {
    match values { [] => 0i64, [value, ..] => value }
}
flow main() -> i64 {
    return head(joined(false, [42i64])) + head(joined(true, [21i64]))
}
entry cli @entry.main { goto @flow.main }
";
    assert_native_return(SOURCE, "42");
    assert_awbc_return(SOURCE, RuntimeValue::i64(42));
}
