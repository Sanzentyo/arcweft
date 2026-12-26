use arcweft_compiler::project::ProjectCompileDiagnostic;
use std::sync::Arc;

use arcweft_compiler::source::compile_source;
use arcweft_core::{
    awbc::{
        codec::AwbcDecodeBudget,
        product_step::{AwbcProductExecutorSaveSnapshot, AwbcProductProgram},
        schema::AwbcProgram,
        verify::{AwbcVerifyBudget, AwbcVerifyContext},
    },
    engine::{Engine, FlowExit, FlowFiberStatus},
    executor::{ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot, RuntimeExecutor},
    plan::{RuntimeEntryTarget, RuntimeTaskSourceArtifactLimits},
    step::{RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions},
};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;

#[test]
fn flow_contract_requires_all_reachable_exits_to_supply_the_result() {
    for body in [
        "",
        "let n = 0i32",
        "if flag { return 1i32 }",
        "loop { break }",
    ] {
        let source = format!("flow decide(flag: bool) -> i32 {{ {body} }}");
        let error = compile_source(&source).expect_err("a reachable end cannot supply i32");
        let diagnostic = error
            .project()
            .diagnostics()
            .iter()
            .map(ProjectCompileDiagnostic::diagnostic)
            .find(|diagnostic| {
                diagnostic
                    .code()
                    .is_some_and(|code| code.as_str() == "sema.flow.fallthrough")
            })
            .unwrap_or_else(|| panic!("{source}: {error:?}"));
        let [end, declaration, path @ ..] = diagnostic.labels() else {
            panic!("expected exit and declaration labels: {diagnostic:?}")
        };
        assert_eq!(end.span().range().start(), source.len() - 1);
        let result = declaration.span().range();
        assert_eq!(&source[result.start()..result.end()], "i32");
        let witness = path
            .first()
            .map(|label| &source[label.span().range().as_range()]);
        match body {
            "if flag { return 1i32 }" => assert_eq!(witness, Some("flag")),
            "loop { break }" => assert_eq!(witness, Some("break")),
            _ => assert!(path.is_empty()),
        }
    }
    for body in [
        "if flag { return 1i32 } else { return 2i32 }",
        "if flag { goto @flow.next }; return 2i32",
        "loop { if flag { return 1i32 } }",
    ] {
        let source = format!(
            "flow decide(flag: bool) -> i32 {{ {body} }}\nflow next() -> i32 {{ return 9i32 }}"
        );
        compile_source(&source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn match_coverage_is_independent_of_the_emitted_call_graph() {
    for covered in [false, true] {
        let missing = format!("match x {{ {covered} => 1i32 }}");
        let both = format!("match x {{ {covered} => 1i32, {} => 0i32 }}", !covered);
        for call in ["1i32", "answer(false)", "answer(true)"] {
            let source = format!(
                "pub fn answer(x: bool) -> i32 {{ {missing} }}\nentry cli @entry.main {{ goto @flow.main }}\nflow main() -> i32 {{ return {call} }}"
            );
            let error = compile_source(&source).expect_err("one boolean case is missing");
            let diagnostic = error
                .project()
                .diagnostics()
                .iter()
                .map(ProjectCompileDiagnostic::diagnostic)
                .find(|issue| {
                    issue
                        .code()
                        .is_some_and(|code| code.as_str() == "sema.match.coverage")
                })
                .unwrap_or_else(|| panic!("{source}: {error:?}"));
            assert_eq!(
                &source[diagnostic.span().unwrap().range().as_range()],
                missing
            );
            let complete = source.replace(&missing, &both);
            compile_source(&complete).expect("both alternatives covered");
        }
    }
}

#[test]
fn result_type_errors_include_the_authored_expression_and_declaration() {
    for source in [
        "flow main() -> i32 { let 名前 = \"🌙\"; return 3u32 }",
        "fn main() -> i32 { return 3u32 }",
        "fn main() -> i32 { 3u32 }",
    ] {
        let error =
            compile_source(source).expect_err("a different signedness is not implicitly converted");
        let diagnostic = error
            .project()
            .diagnostics()
            .iter()
            .map(ProjectCompileDiagnostic::diagnostic)
            .find(|diagnostic| {
                diagnostic
                    .code()
                    .is_some_and(|code| code.as_str() == "sema.type.mismatch")
            })
            .unwrap_or_else(|| panic!("{error:?}"));
        let [value, declaration] = diagnostic.labels() else {
            panic!("{diagnostic:?}")
        };
        assert_eq!(&source[value.span().range().as_range()], "3u32");
        assert_eq!(&source[declaration.span().range().as_range()], "i32");
        let [suggestion] = diagnostic.suggestions() else {
            panic!("{diagnostic:?}")
        };
        let [edit] = suggestion.edits() else {
            panic!("{suggestion:?}")
        };
        assert_eq!(&source[edit.span().range().as_range()], "u32");
        assert_eq!(edit.replacement(), "i32");
        let mut fixed = source.to_owned();
        fixed.replace_range(edit.span().range().as_range(), edit.replacement());
        compile_source(&fixed).expect("the suggested suffix resolves the mismatch");
    }
}

fn source(arguments: &str) -> String {
    format!(
        "entry cli @entry.main {{ goto @flow.main }}\n\
         flow main() -> i64 {{ goto @flow.next({arguments}) }}\n\
         flow next(left: i64, right: i64) -> i64 {{ return left * 10i64 + right }}\n\
         fn add(left: i64, right: i64) -> i64 {{ left + right }}\n"
    )
}

fn sources() -> Vec<String> {
    let mut cases = [
        "4i64, 2i64",
        "right = 2i64, left = 4i64",
        "right = add(1i64, 1i64), left = add(2i64, 2i64)",
    ]
    .map(source)
    .to_vec();
    cases.push(
        "entry cli @entry.main { goto @flow.main }\n\
         flow main() -> i64 { goto @flow.next(3i64) }\n\
         flow next(remaining: i64) -> i64 { if remaining > 0i64 { goto @flow.next(remaining - 1i64) }; return 42i64 }\n".to_owned()
    );
    cases.push(
        "entry cli @entry.main { goto @flow.main }\n\
         flow main() -> i64 { goto @flow.next(label = \"route\", value = 42i64) }\n\
         flow next(value: i64, label: String) -> i64 { if label == \"route\" { return value }; return 99i64 }\n".to_owned()
    );
    for selected in [true, false] {
        let next = if selected { 42 } else { 99 };
        let other = if selected { 99 } else { 42 };
        cases.push(format!(
            "entry cli @entry.main {{ goto @flow.main }}\n\
             fn choose(flag: bool) -> Ref<Flow> {{ if flag {{ @flow.next }} else {{ @flow.other }} }}\n\
             flow main() -> i64 {{ goto choose({selected}) }}\n\
             flow next() -> i64 {{ return {next}i64 }}\n\
             flow other() -> i64 {{ return {other}i64 }}\n"
        ));
    }
    cases.push(
        "entry cli @entry.main { goto @flow.main }\n\
         fn leave() -> Unit { let handle = image(id = \"transfer.call\", width = 20px, height = 10px); goto @flow.next(handle) }\n\
         flow main() -> i64 { leave(); return 99i64 }\n\
         flow next(handle: Handle<ImageSurface>) -> i64 { handle.hide(); handle.show(); handle.release(); return 42i64 }\n".to_owned()
    );
    cases
}
#[test]
fn explicit_flow_inputs_reach_the_native_receiving_root() {
    for source in sources() {
        let compiled = compile_source(&source).expect("transfer source compiles");
        let [entry] = compiled.plan.entries() else {
            panic!("one authored entry");
        };
        let RuntimeEntryTarget::Flow(flow) = &entry.target else {
            panic!("the authored entry selects its Flow");
        };
        let bytes = AwbcLowerer::for_entry(
            &compiled.plan,
            &compiled.dialogue_content,
            "flow-transfer.arcw",
            &entry.id,
        )
        .lower()
        .unwrap()
        .program
        .encode_canonical()
        .unwrap();
        let mut plan = compiled.plan.clone();
        plan.bind_artifact(
            arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes(
                *blake3::hash(&bytes).as_bytes(),
            )
            .unwrap(),
        )
        .unwrap();
        let mut engine = Engine::for_flow(plan, flow).unwrap();
        for _ in 0..256 {
            let result = engine.step(RuntimeStepInput::default(), RuntimeStepOptions::default());
            assert!(result.stats.executed_ops <= 1);
            assert!(result.output.diagnostics.is_empty(), "{:?}", result.output);
            match &engine.fiber().frame.status {
                FlowFiberStatus::Running => {}
                FlowFiberStatus::Done(exit) => {
                    assert_eq!(exit, &FlowExit::Return("42".to_owned()));
                    break;
                }
                status => panic!("transfer stopped: {status:?}"),
            }
        }
        assert!(matches!(
            engine.fiber().frame.status,
            FlowFiberStatus::Done(_)
        ));
    }
}

#[test]
fn explicit_flow_inputs_reach_the_decoded_awbc_receiving_root() {
    for source in sources() {
        let compiled = compile_source(&source).expect("transfer source compiles");
        let [entry] = compiled.plan.entries() else {
            panic!("one authored entry");
        };
        let RuntimeEntryTarget::Flow(flow) = &entry.target else {
            panic!("the authored entry selects its Flow");
        };
        let bytes = AwbcLowerer::for_entry(
            &compiled.plan,
            &compiled.dialogue_content,
            "flow-transfer.arcw",
            &entry.id,
        )
        .lower()
        .expect("transfer lowers to verified AWBC")
        .program
        .encode_canonical()
        .unwrap();
        let fresh = || {
            let program =
                AwbcProgram::decode_canonical(&bytes, AwbcDecodeBudget::default()).unwrap();
            let admitted = AwbcProductProgram::admit(
                Arc::new(program),
                AwbcVerifyBudget::default(),
                AwbcVerifyContext::default(),
                RuntimeTaskSourceArtifactLimits::default(),
                None,
            )
            .unwrap();
            ArcweftRuntimeExecutor::from_admitted_awbc_product_flow_invocation(
                admitted,
                compiled
                    .plan
                    .clone()
                    .seal_flow_invocation(flow.clone(), [])
                    .unwrap(),
            )
            .unwrap()
        };
        let mut executor = fresh();
        let mut saves = 0;
        for _ in 0..256 {
            let result = executor.step(
                RuntimeStepInput::default(),
                RuntimeStepOptions {
                    mode: RuntimeStepMode::OneOp,
                    budget: RuntimeStepBudget { max_ops: 1 },
                    ..Default::default()
                },
            );
            assert!(result.output.diagnostics.is_empty(), "{:?}", result.output);
            assert!(result.stats.executed_ops <= 1);
            let snapshot = executor.snapshot_product_for_save().unwrap();
            let saved = AwbcProductExecutorSaveSnapshot::from_live(
                &snapshot,
                executor.admitted_product_awbc_program().unwrap(),
            )
            .unwrap();
            let decoded = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
            assert_eq!(saved, decoded);
            drop(executor);
            let cold = fresh();
            let bound = cold.bind_product_save_snapshot(decoded).unwrap();
            executor = cold
                .restore_snapshot(ArcweftRuntimeExecutorSnapshot::AwbcProduct(bound))
                .unwrap();
            saves += 1;
            match &executor.fiber().frame.status {
                FlowFiberStatus::Running => {}
                FlowFiberStatus::Done(exit) => {
                    assert_eq!(exit, &FlowExit::Return("42".to_owned()));
                    assert!(saves > 1);
                    break;
                }
                status => panic!("transfer stopped: {status:?}"),
            }
        }
        assert!(matches!(
            executor.fiber().frame.status,
            FlowFiberStatus::Done(_)
        ));
    }
}
