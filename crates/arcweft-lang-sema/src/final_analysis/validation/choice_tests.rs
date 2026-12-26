use super::*;
use crate::final_analysis::tests::{analyze, fixture};

const SOURCE: &str = r#"
flow main {
    scope menu {
        choice @.pick {
            @.first "First" -> @flow.first
            @.second "Second" -> @flow.second
        }
    }
}
flow first() -> String { return "first" }
flow second() -> String { return "second" }
"#;

#[test]
fn choice_seal_binds_header_options_and_complete_gotos_to_the_authored_owner() {
    let world = fixture(SOURCE, None);
    let analysis = analyze(&world).unwrap();
    let (owner, choice) = analysis
        .expressions()
        .find_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::Choice(choice) => Some((owner, choice)),
            _ => None,
        })
        .unwrap();
    let project = world.project.analysis_view().unwrap();
    let modules = project
        .modules()
        .map(|(_, module)| (module.module_id(), module.as_ref()))
        .collect::<BTreeMap<_, _>>();
    validate_choice(
        &world.symbols,
        analysis.checked_callables(),
        &modules,
        owner,
        choice,
    )
    .unwrap();
    let unrelated = arcweft_id::PublicId::try_new("choice.unrelated").unwrap();
    let mut header = choice.routes().clone();
    header.public_id = Some(unrelated);
    let mut swapped = choice.routes().clone();
    swapped.options.swap(0, 1);
    let mut omitted = choice.routes().clone();
    omitted.options[0].action = crate::final_analysis::ChoiceAction::Out(owner);
    let mut changed = choice.routes().clone();
    changed.options[0].action = changed.options[1].action.clone();
    let mut extra = choice.routes().clone();
    extra.fallback = extra.options[0].target().cloned();
    for routes in [header, swapped, omitted, changed, extra] {
        let invalid = CheckedChoice::new(routes, choice.plan().cloned());
        assert_eq!(
            validate_choice(
                &world.symbols,
                analysis.checked_callables(),
                &modules,
                owner,
                &invalid
            ),
            Err(FinalSemanticAnalysisError::WrongPayloadFamily)
        );
    }
}

#[test]
fn choice_seal_rejects_foreign_same_source_flow_target_generation() {
    let world = fixture(SOURCE, None);
    let foreign = fixture(SOURCE, None);
    let analysis = analyze(&world).unwrap();
    let foreign_analysis = analyze(&foreign).unwrap();
    let (owner, choice) = analysis
        .expressions()
        .find_map(|(owner, checked)| match checked.resolution() {
            CheckedExpressionResolution::Choice(choice) => Some((owner, choice)),
            _ => None,
        })
        .unwrap();
    let foreign_choice = foreign_analysis
        .expressions()
        .find_map(|(_, checked)| match checked.resolution() {
            CheckedExpressionResolution::Choice(choice) => Some(choice),
            _ => None,
        })
        .unwrap();
    let project = world.project.analysis_view().unwrap();
    let modules = project
        .modules()
        .map(|(_, module)| (module.module_id(), module.as_ref()))
        .collect::<BTreeMap<_, _>>();
    validate_choice(
        &world.symbols,
        analysis.checked_callables(),
        &modules,
        owner,
        choice,
    )
    .unwrap();
    assert_ne!(
        choice.routes(),
        foreign_choice.routes(),
        "equal readable ids do not substitute the item generation"
    );
    let forged = CheckedChoice::new(foreign_choice.routes().clone(), choice.plan().cloned());
    assert_eq!(
        validate_choice(
            &world.symbols,
            analysis.checked_callables(),
            &modules,
            owner,
            &forged
        ),
        Err(FinalSemanticAnalysisError::WrongPayloadFamily)
    );
}

#[test]
fn choice_admission_refuses_duplicate_options_and_wrong_target_family() {
    for (source, expected) in [
        (
            "flow main { choice @choice.menu {\n @choice.same \"A\" -> @flow.done\n @choice.same \"B\" -> @flow.done\n } }\nflow done() -> String { return \"done\" }\n",
            "sema.choice.duplicate_id",
        ),
        (
            "signal ready: Watch<bool>\nflow main { choice @choice.menu {\n @choice.first \"A\" -> @signal.ready\n } }\n",
            "sema.final_analysis",
        ),
    ] {
        let world = fixture(source, None);
        let error = analyze(&world).expect_err("invalid option");
        assert_eq!(error.diagnostic_code(), expected);
    }
}
