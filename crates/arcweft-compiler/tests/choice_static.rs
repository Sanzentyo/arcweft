use arcweft_compiler::project::ProjectCompileDiagnostic;
use arcweft_compiler::source::compile_source;
use arcweft_core::plan::FlowOp;
use arcweft_interaction_model::choice::PresentedChoiceOption;
use arcweft_interaction_model::input::{InputEpoch, InputSequence};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;

#[test]
fn compact_choice_goto_preserves_checked_ids_and_flow_target_through_awbc() {
    let compiled = compile_source(
        r#"
entry cli @entry.main { goto @flow.main }

flow main {
    choice @.first {
        @.next "Next" -> @flow.done
    }
}

flow done() -> String {
    return "done"
}
"#,
    )
    .expect("static Choice goto compiles");

    let (id, options) = compiled
        .plan
        .flows()
        .iter()
        .flat_map(|flow| flow.body().ops().iter())
        .find_map(|op| match op {
            FlowOp::Scope { body: ops, .. } => ops.iter().find_map(|op| match op {
                FlowOp::Choice { id, options, .. } => Some((id, options)),
                _ => None,
            }),
            FlowOp::Choice { id, options, .. } => Some((id, options)),
            _ => None,
        })
        .expect("one lowered Choice operation");
    assert_eq!(id.as_deref(), Some("choice.main.first"));
    let [option] = options.as_slice() else {
        panic!("one lowered Choice option")
    };
    assert_eq!(option.id.as_str(), "choice.main.first.next");
    assert_eq!(option.label, "Next");
    let target = option.target.as_ref().expect("checked Flow target");
    assert_eq!(target.public_label().as_str(), "flow.done");

    AwbcLowerer::new(
        &compiled.plan,
        &compiled.dialogue_content,
        "choice_static.arcw",
    )
    .lower()
    .expect("static Choice goto lowers to verified AWBC");

    use arcweft_core::engine::{Engine, FlowExit, FlowFiberStatus};
    use arcweft_core::plan::FlowEvent;
    use arcweft_core::step::{RuntimeStepInput, RuntimeStepOptions};
    let main = compiled.plan.flows()[0].id.clone();
    let mut engine = Engine::for_flow(compiled.plan.clone(), &main).unwrap();
    let mut sent = false;
    let mut selected = 0;
    let mut transferred = 0;
    for _ in 0..40 {
        let input = if let FlowFiberStatus::Choice(state) = &engine.fiber().frame.status {
            assert!(!sent, "one selection input is sufficient");
            assert_eq!(state.id(), Some("choice.main.first"));
            let option = &state.options()[0];
            sent = true;
            choice_input(option.selection().unwrap())
        } else {
            RuntimeStepInput::default()
        };
        let step = engine.step(input, RuntimeStepOptions::default());
        assert!(
            step.output.diagnostics.is_empty(),
            "{:?}",
            step.output.diagnostics
        );
        selected += step
            .output
            .flow_events
            .iter()
            .filter(|event| matches!(event, FlowEvent::ChoiceSelected { .. }))
            .count();
        transferred += step
            .output
            .flow_events
            .iter()
            .filter(|event| matches!(event, FlowEvent::Goto { .. }))
            .count();
        if let FlowFiberStatus::Done(FlowExit::Return(value)) = step.fiber_status {
            assert_eq!(value, "done");
            assert!(sent);
            assert_eq!(selected, 1);
            assert_eq!(transferred, 1);
            return;
        }
        assert!(
            !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
            "{:?}",
            step.fiber_status
        );
    }
    panic!("source-lowered Choice must reach its selected Flow");
}

fn choice_input(
    selection: arcweft_interaction_model::choice::ChoiceSelection,
) -> arcweft_core::step::RuntimeStepInput {
    arcweft_core::step::RuntimeStepInput {
        input_events: vec![selection.into_input(InputEpoch::default(), InputSequence::default())],
        ..Default::default()
    }
}

#[test]
fn choice_conditions_freeze_the_offer_and_reject_disabled_stale_and_forged_selection() {
    use arcweft_core::{
        awbc::{
            codec::AwbcDecodeBudget,
            product_step::AwbcProductStepExecutor,
            schema::{AwbcEntryId, AwbcProgram},
        },
        engine::{Engine, FlowExit, FlowFiberStatus},
        plan::ChoiceAvailability,
        step::{RuntimeStepInput, RuntimeStepOptions, RuntimeStepResult},
    };
    use arcweft_interaction_model::choice::{
        ChoiceSelection, ChoiceSelectionError, resolve_choice_text,
    };

    let source = r#"
entry cli @entry.main { goto @flow.main }
fn allowed(n: i32) -> bool { n > 0i32 }
flow main() -> String {
    let n = 0i32
    choice @.ask {
        @.blocked "choice.main.ask.go" if allowed(n) -> @flow.wrong
        @.again "読む" -> @flow.main
        @.go "読む" if n == 0i32 -> @flow.done
    }
}
flow done() -> String { return "accepted" }
flow wrong() -> String { return "disabled" }
"#;
    let compiled = compile_source(source).expect("conditioned choice");
    let main = compiled
        .plan
        .flows()
        .iter()
        .find(|flow| flow.id.public_label().as_str() == "flow.main")
        .unwrap();
    let mut native = Engine::for_flow(compiled.plan.clone(), &main.id).unwrap();
    let program = AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, "choice.arcw")
        .lower()
        .unwrap()
        .program;
    let bytes = program.encode_canonical().unwrap();
    let decoded = AwbcProgram::decode_canonical(&bytes, AwbcDecodeBudget::default()).unwrap();
    assert_eq!(program, decoded);
    let product =
        || AwbcProductStepExecutor::for_entry(decoded.clone(), AwbcEntryId(0), 64).unwrap();
    let mut awbc = product();
    let run_to_choice = |step: &mut dyn FnMut(RuntimeStepInput) -> RuntimeStepResult| {
        for _ in 0..128 {
            let result = step(RuntimeStepInput::default());
            assert!(
                result.output.diagnostics.is_empty(),
                "{:?}",
                result.output.diagnostics
            );
            if let FlowFiberStatus::Choice(choice) = result.fiber_status {
                return choice;
            }
        }
        panic!("choice was not presented")
    };
    let mut previous = None;
    for round in 0..2 {
        let from_native =
            run_to_choice(&mut |input| native.step(input, RuntimeStepOptions::default()));
        let from_awbc = run_to_choice(&mut |input| awbc.step(input, RuntimeStepOptions::default()));
        assert_eq!(from_native, from_awbc);
        let offered = from_awbc.options();
        assert_eq!(offered.len(), 3);
        assert!(!offered[0].enabled);
        assert!(offered[0].selection().is_none());
        assert_eq!(
            resolve_choice_text(offered, "読む"),
            Err(ChoiceSelectionError::Ambiguous)
        );
        let select = resolve_choice_text(offered, "choice.main.ask.go").unwrap();
        assert_eq!(select.position(offered), Ok(2));

        let native_image = native.snapshot_for_save().unwrap();
        native.restore_save_snapshot(native_image).unwrap();
        let mut forged = awbc.snapshot_for_save().unwrap();
        forged
            .active_choice
            .as_mut()
            .unwrap()
            .activation
            .availability[0] = ChoiceAvailability::Enabled;
        let Err((intact, _)) = awbc.restore_snapshot_owned(forged) else {
            panic!("forged option accepted")
        };
        let snapshot = intact.snapshot_for_save().unwrap();
        awbc = product()
            .restore_snapshot_owned(snapshot)
            .unwrap_or_else(|(_, e)| panic!("{e}"));

        let invalid = ChoiceSelection::new(offered[0].instance, offered[0].id.as_str()).unwrap();
        for rejected in std::iter::once(invalid).chain(previous.take()) {
            for result in [
                native.step(
                    choice_input(rejected.clone()),
                    RuntimeStepOptions::default(),
                ),
                awbc.step(choice_input(rejected), RuntimeStepOptions::default()),
            ] {
                assert_eq!(result.output.diagnostics.len(), 1);
                assert_eq!(
                    result.fiber_status,
                    FlowFiberStatus::Choice(from_native.clone())
                );
            }
        }
        let action = if round == 0 {
            offered[1].selection().unwrap()
        } else {
            select
        };
        previous = Some(action.clone());
        for result in [
            native.step(choice_input(action.clone()), RuntimeStepOptions::default()),
            awbc.step(choice_input(action), RuntimeStepOptions::default()),
        ] {
            assert!(
                result.output.diagnostics.is_empty(),
                "{:?}",
                result.output.diagnostics
            );
        }
    }
    for product in [false, true] {
        let mut returned = false;
        for _ in 0..128 {
            let result = if product {
                awbc.step(RuntimeStepInput::default(), RuntimeStepOptions::default())
            } else {
                native.step(RuntimeStepInput::default(), RuntimeStepOptions::default())
            };
            assert!(
                result.output.diagnostics.is_empty(),
                "{:?}",
                result.output.diagnostics
            );
            if let FlowFiberStatus::Done(FlowExit::Return(value)) = result.fiber_status {
                assert_eq!(value, "accepted");
                returned = true;
                break;
            }
        }
        assert!(returned);
    }
}

fn assert_choice_paths(source: &str, expected_rows: &[(&str, bool)], result: Option<&str>) {
    use arcweft_core::{
        awbc::{
            codec::AwbcDecodeBudget,
            product_step::AwbcProductStepExecutor,
            schema::{AwbcEntryId, AwbcProgram},
        },
        engine::{Engine, FlowExit, FlowFiberStatus},
        step::{RuntimeStepInput, RuntimeStepOptions, RuntimeStepResult},
    };
    let compiled = compile_source(source).unwrap_or_else(|error| panic!("{source}\n{error:?}"));
    let main = compiled
        .plan
        .flows()
        .iter()
        .find(|flow| flow.id.public_label().as_str() == "flow.main")
        .unwrap();
    let mut native = Engine::for_flow(compiled.plan.clone(), &main.id).unwrap();
    let program = AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, "choice.arcw")
        .lower()
        .unwrap()
        .program;
    let decoded = AwbcProgram::decode_canonical(
        &program.encode_canonical().unwrap(),
        AwbcDecodeBudget::default(),
    )
    .unwrap();
    let mut product = AwbcProductStepExecutor::for_entry(decoded, AwbcEntryId(0), 64).unwrap();
    let run = |name: &str, step: &mut dyn FnMut(RuntimeStepInput) -> RuntimeStepResult| {
        let mut selected = false;
        let mut input = RuntimeStepInput::default();
        for _ in 0..256 {
            let step = step(std::mem::take(&mut input));
            if result.is_some() {
                assert!(
                    step.output.diagnostics.is_empty(),
                    "{name}: {:?}",
                    step.output.diagnostics
                );
            }
            match step.fiber_status {
                FlowFiberStatus::Choice(state) => {
                    assert!(!selected, "{name} repeated an answered choice");
                    let rows = state.options();
                    assert_eq!(
                        rows.iter()
                            .map(|row| (row.label.as_str(), row.enabled))
                            .collect::<Vec<_>>(),
                        expected_rows,
                        "{name}"
                    );
                    let answer = rows
                        .iter()
                        .find_map(PresentedChoiceOption::selection)
                        .expect("no empty wait");
                    input = choice_input(answer);
                    selected = true;
                }
                FlowFiberStatus::Done(FlowExit::Return(actual)) => {
                    assert_eq!(result, Some(actual.as_str()), "{name}");
                    assert_eq!(selected, !expected_rows.is_empty(), "{name}");
                    return;
                }
                FlowFiberStatus::Failed(failure) => {
                    assert!(result.is_none(), "{name}: {failure}");
                    assert_eq!(
                        failure.trap_code(),
                        Some(arcweft_core::step::RuntimeTrapCode::NoSelectableOption),
                        "{name}"
                    );
                    assert!(!selected);
                    assert!(expected_rows.is_empty());
                    return;
                }
                _ => {}
            }
        }
        panic!("{name} did not complete the menu")
    };
    run("native", &mut |input| {
        native.step(input, RuntimeStepOptions::default())
    });
    run("awbc", &mut |input| {
        product.step(input, RuntimeStepOptions::default())
    });
}

#[test]
fn choice_presence_visibility_and_enabled_are_distinct_even_after_a_skipped_group() {
    let source = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let n = 0i32
    if true {
        choice @.menu {
            if n > 0i32 {
                if 10i32 / n > 1i32 { @.inactive "inactive" -> @flow.wrong }
                else { @.nested "not visited" -> @flow.wrong }
            } else if n == 0i32 {
                option @.hidden {
                    label = "hidden"
                    visible = n > 0i32
                    select { goto @flow.wrong }
                }
                option @.locked {
                    label = "locked"
                    visible = true
                    enabled = n > 0i32
                    select { goto @flow.wrong }
                }
                @.next "続ける" -> @flow.done
            } else {
                @.skipped "other" if 10i32 / n > 1i32 -> @flow.wrong
            }
            else -> @flow.none
        }
    }
    return "fell through"
}
flow wrong() -> String { return "wrong" }
flow done() -> String { return "done" }
flow none() -> String { return "nothing available" }
"#;
    assert_choice_paths(source, &[("locked", false), ("続ける", true)], Some("done"));
}

#[test]
fn choice_fallback_skips_suspension_and_empty_dynamic_offers_fail_without_it() {
    let source = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let active = false
    choice @.menu {
        @.one "disabled" if active -> @flow.done
        if active { @.two "absent" -> @flow.done }
        else -> @flow.none
    }
}
flow done() -> String { return "done" }
flow none() -> String { return "nothing available" }
"#;
    assert_choice_paths(source, &[], Some("nothing available"));
    assert_choice_paths(&source.replace("else -> @flow.none", ""), &[], None);
    assert_choice_paths(
        &source.replace("let active = false", "let active = true"),
        &[("disabled", true), ("absent", true)],
        Some("done"),
    );
}

#[test]
fn choice_rejects_statically_unusable_menus_and_labels_both_duplicate_sites() {
    for (body, code) in [
        ("", "sema.choice.empty"),
        (
            r#"@.one "disabled" if false -> @flow.done"#,
            "sema.choice.empty",
        ),
        (
            r#"if false { @.one "absent" -> @flow.done }"#,
            "sema.choice.empty",
        ),
        (
            "else -> @flow.done\n@.one \"late\" -> @flow.done",
            "sema.choice.invalid_menu",
        ),
        (
            r#"if true { @.one "重複" -> @flow.done }
            @choice.main.menu.one "再度" -> @flow.done"#,
            "sema.choice.duplicate_id",
        ),
    ] {
        let source = format!("flow main {{ choice @.menu {{\n{body}\n}} }}\nflow done {{}}");
        let error = compile_source(&source)
            .err()
            .unwrap_or_else(|| panic!("accepted {source}"));
        let diagnostic = error
            .project()
            .diagnostics()
            .iter()
            .map(ProjectCompileDiagnostic::diagnostic)
            .find(|diagnostic| {
                diagnostic
                    .code()
                    .is_some_and(|actual| actual.as_str() == code)
            })
            .unwrap_or_else(|| panic!("{source}: {error:?}"));
        assert_eq!(
            diagnostic.labels().len(),
            if code == "sema.choice.duplicate_id" {
                2
            } else {
                1
            }
        );
    }
}

#[test]
fn choice_expression_resumes_only_the_selected_value_arm() {
    let source = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let zero = 0i32
    let answer = choice @.reply {
        @.later "あとで" if false => 10i32 / zero
        @.read "読む" => 20i32 + 22i32
        @.stop "中止" -> @flow.cancel
    }
    if answer == 42i32 { return "read" }
    return "wrong value"
}
flow cancel() -> String { return "cancelled" }
"#;
    assert_choice_paths(
        source,
        &[("あとで", false), ("読む", true), ("中止", true)],
        Some("read"),
    );
}

#[test]
fn choice_value_arms_keep_their_own_continuation_across_later_menu_conditions() {
    let source = r#"
entry cli @entry.main { goto @flow.main }
flow main() -> String {
    let zero = 0i32
    let answer = choice @.reply {
        @.first "先頭" => 42i32
        @.blocked "選べない" if zero > 0i32 => 1i32 / zero
        if zero == 0i32 {
            @.later "次へ" => 24i32
        }
    }
    if answer == 42i32 { return "first" }
    if answer == 24i32 { return "later" }
    return "wrong value"
}
"#;
    assert_choice_paths(
        source,
        &[("先頭", true), ("選べない", false), ("次へ", true)],
        Some("first"),
    );
    let later = source.replace(r#""先頭" =>"#, r#""先頭" if zero != 0i32 =>"#);
    assert_choice_paths(
        &later,
        &[("先頭", false), ("選べない", false), ("次へ", true)],
        Some("later"),
    );
}
