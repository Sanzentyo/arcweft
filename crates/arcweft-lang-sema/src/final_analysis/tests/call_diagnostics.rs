use std::sync::atomic::AtomicBool;

use arcweft_lang_syntax::ast::module_path::CanonicalModulePath;
use arcweft_source::DiagnosticSeverity;

use super::{
    Fixture, TestCallableOverload, analyze, analyze_with_callable_limits, fixture,
    typed_overload_fixture,
};
use crate::{
    callable::{
        CallableDiagnosticCode, CallableDiagnosticSeverity, CallableLimits,
        CallableQueryLimitError, PRODUCTION_CALLABLE_LIMITS, SemanticSignatureError,
    },
    final_analysis::FinalSemanticAnalysisError,
    signature::{SignatureQuery, SignatureQueryControl, SignatureQueryOutcome, query_signature},
    types::TypeKind,
};

fn overload_fixture(argument: &str) -> Fixture {
    typed_overload_fixture(
        &format!("fn caller() {{ choose({argument}); }}\n"),
        "choose",
        vec![
            TestCallableOverload::strict([TypeKind::I64], TypeKind::I64),
            TestCallableOverload::strict([TypeKind::U64], TypeKind::U64),
        ],
    )
}

#[test]
fn rejected_result_root_call_keeps_its_source_diagnostic() {
    for source in [
        "fn caller() -> i64 { return choose(true) }\n",
        "flow main() -> i64 { return choose(true) }\n",
    ] {
        let fixture = typed_overload_fixture(
            source,
            "choose",
            vec![TestCallableOverload::strict([TypeKind::I64], TypeKind::I64)],
        );
        let analysis = analyze(&fixture).unwrap_or_else(|error| {
            panic!("rejected result root retains final call facts: {error:?}")
        });
        let calls = analysis.calls().collect::<Vec<_>>();
        let [(_, call)] = calls.as_slice() else {
            panic!("one rejected result-root call is retained");
        };
        let [diagnostic] = call.diagnostics() else {
            panic!("one source-backed call diagnostic is retained");
        };
        assert_eq!(diagnostic.code(), CallableDiagnosticCode::NoViableSignature);
        assert!(call.selected_application().is_none());
        let span = diagnostic
            .span()
            .expect("the rejected call has a source span");
        assert_eq!(&source[span.range().as_range()], "choose(true)");
    }
}

#[test]
fn ambiguous_and_noncallable_result_roots_keep_their_call_diagnostics() {
    for (fixture, expected) in [
        (
            typed_overload_fixture(
                "fn caller() -> i64 { return choose(1) }\n",
                "choose",
                vec![
                    TestCallableOverload::strict([TypeKind::I64], TypeKind::I64),
                    TestCallableOverload::strict([TypeKind::U64], TypeKind::I64),
                ],
            ),
            CallableDiagnosticCode::AmbiguousOverload,
        ),
        (
            fixture("fn caller(value: i64) -> i64 { return value() }\n", None),
            CallableDiagnosticCode::NonCallableTarget,
        ),
    ] {
        let analysis = analyze(&fixture)
            .unwrap_or_else(|error| panic!("unselected result root retains call facts: {error:?}"));
        let calls = analysis.calls().collect::<Vec<_>>();
        let [(_, call)] = calls.as_slice() else {
            panic!("one unselected result-root call is retained");
        };
        let [diagnostic] = call.diagnostics() else {
            panic!("one source-backed {expected:?} diagnostic is retained: {call:?}");
        };
        assert_eq!(diagnostic.code(), expected);
        assert!(call.selected_application().is_none());
        assert!(diagnostic.span().is_some());
    }
}

#[test]
fn final_call_diagnostics_follow_the_retained_outcome_and_source() {
    for (fixture, expected) in [
        (
            overload_fixture("true"),
            CallableDiagnosticCode::NoViableSignature,
        ),
        (
            overload_fixture("1"),
            CallableDiagnosticCode::AmbiguousOverload,
        ),
        (
            fixture("fn caller(value: i64) { value(); }\n", None),
            CallableDiagnosticCode::NonCallableTarget,
        ),
    ] {
        let analysis = analyze(&fixture)
            .unwrap_or_else(|error| panic!("final {expected:?} tooling evidence: {error:?}"));
        let calls = analysis.calls().collect::<Vec<_>>();
        let [(owner, facts)] = calls.as_slice() else {
            panic!("one final call: {calls:?}");
        };
        let [diagnostic] = facts.diagnostics() else {
            panic!("one diagnostic for final {expected:?}");
        };
        assert_eq!(diagnostic.code(), expected);
        assert_eq!(diagnostic.severity(), CallableDiagnosticSeverity::Error);
        let module = fixture
            .project
            .analysis_view()
            .unwrap()
            .module(&CanonicalModulePath::crate_root())
            .unwrap();
        let expected_span = module.source_anchor(facts.source_query()).unwrap().unwrap();
        assert_eq!(diagnostic.span(), Some(&expected_span));
        assert_eq!(
            analysis.call_diagnostics().collect::<Vec<_>>(),
            [diagnostic]
        );
        assert_eq!(analysis.work().call_diagnostics(), 1);
        let projected = diagnostic.to_source_diagnostic();
        assert_eq!(projected.span(), Some(&expected_span));
        assert_eq!(
            projected.code().map(arcweft_source::DiagnosticCode::as_str),
            Some(expected.as_str())
        );
        assert_eq!(projected.severity(), DiagnosticSeverity::Error);
        super::callable_values::assert_unselected_call_has_no_execution(&analysis, *owner);
    }
}

#[test]
fn final_call_diagnostics_are_shared_with_signature_help() {
    for argument in ["true", "1"] {
        let fixture = overload_fixture(argument);
        let analysis = analyze(&fixture).unwrap();
        let facts = analysis.calls().next().unwrap().1;
        let module = fixture
            .project
            .analysis_view()
            .unwrap()
            .module(&CanonicalModulePath::crate_root())
            .unwrap();
        let offset = fixture.root_document.text().find(argument).unwrap();
        let cancellation = AtomicBool::new(false);
        let SignatureQueryOutcome::Help(help) = query_signature(
            SignatureQuery::production(
                &fixture.registered,
                &fixture.root_document,
                module,
                &analysis,
                offset,
                SignatureQueryControl::new(&cancellation, None),
            )
            .unwrap(),
        )
        .unwrap() else {
            panic!("rejected and ambiguous candidates remain available to signature help");
        };
        assert_eq!(help.diagnostics(), facts.diagnostics());
        assert_eq!(analysis.work().call_diagnostics(), 1);
    }
}

#[test]
fn final_call_diagnostics_do_not_leak_from_losing_candidates() {
    let fixture = overload_fixture("1i64");
    let analysis = analyze(&fixture).unwrap();
    assert!(
        analysis
            .calls()
            .all(|(_, call)| call.selected_application().is_some())
    );
    assert_eq!(analysis.call_diagnostics().count(), 0);
    assert_eq!(analysis.work().call_diagnostics(), 0);
}

#[test]
fn final_call_diagnostics_limit_rejects_the_generation() {
    let fixture = overload_fixture("true");
    let production = PRODUCTION_CALLABLE_LIMITS;
    let limits = |diagnostics| {
        CallableLimits::for_test(
            production.max_path_segments(),
            production.max_groups_per_callable(),
            production.max_parameters_per_callable(),
            production.max_overloads_per_key(),
            production.max_candidates_per_call(),
            production.max_nested_calls(),
            production.max_recovery_nodes(),
            diagnostics,
            production.max_catalog_build_work(),
            production.max_query_work(),
        )
    };
    assert_eq!(
        analyze_with_callable_limits(&fixture, limits(1))
            .unwrap()
            .call_diagnostics()
            .count(),
        1,
    );
    assert!(matches!(
        analyze_with_callable_limits(&fixture, limits(0)),
        Err(FinalSemanticAnalysisError::CallFactsSeal { error, .. })
            if matches!(*error, SemanticSignatureError::Limit(
                CallableQueryLimitError::Diagnostics { actual: 1, limit: 0 }
            ))
    ));
}

#[test]
fn final_call_diagnostics_retain_unselected_argument_sources() {
    let fixture = fixture(
        "fn identity(value: i64) -> i64 { value }\nfn caller(value: i64) { value(identity(1i64)); }\n",
        None,
    );
    let analysis = analyze(&fixture).unwrap();
    let call = analysis
        .calls()
        .find_map(|(_, call)| {
            matches!(
                call.outcome(),
                crate::callable::CallAnalysisOutcome::NonCallable(_)
            )
            .then_some(call)
        })
        .unwrap();
    assert_eq!(call.accounting().logical_argument_checks(), 1);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
    assert_eq!(call.accounting().candidate_argument_probes(), 0);
    assert_eq!(
        analysis
            .calls()
            .filter(|(_, call)| call.selected_application().is_some())
            .count(),
        1
    );
    assert_eq!(analysis.call_diagnostics().count(), 1);
    super::callable_values::assert_unselected_call_has_no_execution(&analysis, call.expression());

    let nested = analysis
        .calls()
        .find_map(|(owner, facts)| facts.selected_application().is_some().then_some(owner))
        .expect("the independently checked nested identity call remains admitted");
    assert_eq!(
        analysis.expression(nested).unwrap().value_type(),
        Some(&crate::types::TypeKind::I64),
    );

    let invalid = super::fixture("fn caller(value: i64) { value(unknown()); }\n", None);
    assert!(matches!(
        analyze(&invalid),
        Err(FinalSemanticAnalysisError::UnknownCallTarget { .. })
    ));
}

#[test]
fn invalid_type_arguments_stop_at_the_type_constructor_with_exact_evidence() {
    use crate::nominal::{
        NominalTypeDiagnosticCode, NominalTypeDiagnosticKind, TypeArityExpectation,
    };

    for (ty, count) in [("Vec", 0), ("Vec<i32, i64>", 2)] {
        for value in ["1usize", "identity(1usize)"] {
            let source = format!(
                "fn identity(n: usize) -> usize {{ n }}\nfn caller() {{ {ty}.with_capacity({value}); }}\n"
            );
            let fixture = fixture(&source, None);
            let error = analyze(&fixture).unwrap_err();
            let FinalSemanticAnalysisError::NominalType { report, .. } = &error else {
                panic!("expected a type argument rejection for {ty}: {error:?}");
            };
            let [row] = report.diagnostics() else {
                panic!("one bad type constructor")
            };
            assert!(matches!(row.kind(), NominalTypeDiagnosticKind::WrongArity {
                expected: TypeArityExpectation::Exact(1), actual, ..
            } if *actual == count));
            let diagnostic = error.source_diagnostic().unwrap();
            assert_eq!(
                diagnostic.code().unwrap().as_str(),
                NominalTypeDiagnosticCode::WrongArity.as_str()
            );
            let span = diagnostic.span().unwrap();
            span.validate_for(&fixture.root_document).unwrap();
            assert_eq!(&source[span.range().as_range()], "Vec");
        }
    }

    let valid = fixture(
        "fn identity(n: usize) -> usize { n }\nfn caller() { Vec<i64>.with_capacity(identity(1usize)); }\n",
        None,
    );
    let analysis = analyze(&valid).unwrap();
    assert_eq!(analysis.calls().count(), 2);
    assert!(analysis.calls().any(|(_, call)| {
        call.selected_application()
            .and_then(|application| application.result().value_type())
            == Some(&TypeKind::Vec(Box::new(TypeKind::I64)))
    }));
}

#[test]
fn type_rejection_projects_each_bad_argument_and_the_declaration_site() {
    use crate::nominal::NominalTypeDiagnosticCode;

    let source = "fn caller() { let table: BTreeMap<LeftMissing, RightMissing> = [1i64]; }\n";
    let bad = fixture(source, None);
    let error = analyze(&bad).unwrap_err();
    let diagnostics = error.diagnostics_for(bad.project.analysis_view().unwrap());
    let rejected = diagnostics
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic.code().unwrap().as_str(),
                NominalTypeDiagnosticCode::UnknownType.as_str()
            );
            &source[diagnostic.span().unwrap().range().as_range()]
        })
        .collect::<Vec<_>>();
    assert_eq!(rejected, ["LeftMissing", "RightMissing"]);

    let source = "struct Boxed<T> { value: T }\nfn caller() { let x: Boxed<i64, bool> = Boxed { value: 1i64 }; }\n";
    let project = fixture(source, None);
    let error = analyze(&project).unwrap_err();
    let issue = error.source_diagnostic().unwrap();
    assert_eq!(
        issue.code().unwrap().as_str(),
        NominalTypeDiagnosticCode::WrongArity.as_str()
    );
    let [primary, declaration] = issue.labels() else {
        panic!("expected use and declaration")
    };
    assert_eq!(
        primary.style(),
        arcweft_source::DiagnosticLabelStyle::Primary
    );
    assert_eq!(
        declaration.style(),
        arcweft_source::DiagnosticLabelStyle::Secondary
    );
    assert_eq!(&source[primary.span().range().as_range()], "Boxed");
    assert_eq!(&source[declaration.span().range().as_range()], "<T>");
}

#[test]
fn final_call_diagnostics_reject_a_foreign_hir_source() {
    let first = overload_fixture("true");
    let second = overload_fixture("true");
    let analysis = analyze(&first).unwrap();
    let call = analysis.calls().next().unwrap().1;
    let foreign_module = second
        .project
        .analysis_view()
        .unwrap()
        .module(&CanonicalModulePath::crate_root())
        .unwrap();
    let result = crate::callable::CallTargetFacts::try_new(
        crate::callable::CallTargetFactsInput {
            enclosing_callable: call.enclosing_callable().cloned(),
            outcome: call.outcome().clone(),
            accounting: call.accounting(),
        },
        foreign_module,
        &PRODUCTION_CALLABLE_LIMITS,
    );
    assert!(matches!(result, Err(SemanticSignatureError::CallSource(_))));
}

#[test]
fn final_call_diagnostics_on_project_bindings_have_no_candidate_execution() {
    let fixture = fixture(
        concat!(
            "pub signal @signal.payload Payload: Watch<i64>\n",
            "fn caller() { @signal.payload(1i64); }\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let (result, physical) =
        crate::final_analysis::analyzer::analyze_final_project_with_physical_trace_for_test(
            fixture.project.analysis_view().unwrap(),
            &fixture.symbols,
            crate::final_analysis::FinalSemanticCatalogs::production(&fixture.registered),
            crate::final_analysis::FinalSemanticAnalysisControl::new(&cancellation),
        );
    let analysis = result.expect("a non-callable project binding retains its diagnostic");
    let (owner, call) = analysis.calls().next().unwrap();
    assert!(matches!(
        call.outcome(),
        crate::callable::CallAnalysisOutcome::NonCallable(_)
    ));
    assert_eq!(
        call.diagnostics()[0].code(),
        CallableDiagnosticCode::NonCallableTarget
    );
    assert_eq!(call.accounting().candidate_argument_probes(), 0);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
    assert!(physical.is_empty());
    super::callable_values::assert_unselected_call_has_no_execution(&analysis, owner);
}

#[test]
fn unselected_signature_tracks_argument_coordinates_without_granting_execution() {
    let sum = "fn sum(left: i64, right: i64) -> i64 { left + right }";
    let matrix = [
        (sum, "sum(1i64, 2i64, 3i64)", "2i64", Some((0, 1))),
        (sum, "sum(1i64, 2i64, 3i64)", "3i64", None),
        (sum, "sum(right = true, left = 1i64)", "true", Some((0, 1))),
        (sum, "sum(right = true, left = 1i64)", "1i64", Some((0, 0))),
        (sum, "sum([1i64, 2i64]..., 3i64)", "2i64", None),
        (sum, "sum([1i64]..., 2i64, 3i64)", "2i64", Some((0, 1))),
        (
            "fn sum(left: i64)(right: i64) -> i64 { left + right }",
            "sum(1i64)(true)",
            "true",
            Some((1, 0)),
        ),
    ];
    for (declaration, invocation, anchor, expected) in matrix {
        let source = format!("{declaration}\nfn caller() {{ {invocation}; }}\n");
        let fixture = fixture(&source, None);
        let analysis = analyze(&fixture).unwrap_or_else(|error| panic!("{invocation}: {error:?}"));
        let module = fixture
            .project
            .analysis_view()
            .unwrap()
            .module(&CanonicalModulePath::crate_root())
            .unwrap();
        let (owner, call) = analysis
            .calls()
            .find(|(_, facts)| !facts.diagnostics().is_empty())
            .unwrap_or_else(|| panic!("{invocation} should be rejected"));
        let cancellation = AtomicBool::new(false);
        let offset = source.rfind(anchor).unwrap() + 1;
        let SignatureQueryOutcome::Help(help) = query_signature(
            SignatureQuery::production(
                &fixture.registered,
                &fixture.root_document,
                module,
                &analysis,
                offset,
                SignatureQueryControl::new(&cancellation, None),
            )
            .unwrap(),
        )
        .unwrap() else {
            panic!("missing help for {invocation}")
        };
        let actual = help
            .active_parameter()
            .map(|position| (position.group().get(), position.parameter().get()));
        assert_eq!(actual, expected, "{invocation} at {anchor}");
        assert_eq!(help.diagnostics(), call.diagnostics());
        super::callable_values::assert_unselected_call_has_no_execution(&analysis, owner);
    }
}

#[test]
fn a_rejected_invocation_keeps_independently_checked_calls_and_its_own_span() {
    let identity = "fn identity(value: i64) -> i64 { value }";
    let factory = format!("{identity}\nfn factory() -> (i64 -> i64 effects {{}}) {{ identity }}");
    let method = format!("{identity}\nfn combine(self: i64, tail: i64) -> i64 {{ self + tail }}");
    let callback = format!("{identity}\nfn combine(self: i64, tail: i64 -> i64) -> i64 {{ self }}");
    for (declaration, invocation, selected_count) in [
        (
            "fn sum(left: i64, right: i64) -> i64 { left + right }",
            "sum(1i64)(true)",
            1,
        ),
        (
            "fn sum(x: i64)(y: i64)(z: i64) -> i64 { x + y + z }",
            "sum(1i64)(2i64)(true)",
            2,
        ),
        (factory.as_str(), "factory()(true)", 1),
        (method.as_str(), "identity(1i64).combine(true)", 1),
        (
            callback.as_str(),
            "identity(1i64).combine(|number| true)",
            1,
        ),
    ] {
        let source = format!("{declaration}\nfn caller() {{ {invocation}; }}\n");
        let fixture = fixture(&source, None);
        let analysis = analyze(&fixture).unwrap_or_else(|error| panic!("{invocation}: {error:?}"));
        let (owner, call) = analysis
            .calls()
            .find(|(_, call)| call.selected_application().is_none())
            .unwrap();
        let [diagnostic] = call.diagnostics() else {
            panic!("expected one rejection for {invocation}")
        };
        assert_eq!(diagnostic.code(), CallableDiagnosticCode::NoViableSignature);
        assert_eq!(
            &source[diagnostic.span().unwrap().range().as_range()],
            invocation
        );
        super::callable_values::assert_unselected_call_has_no_execution(&analysis, owner);
        let mut parent = owner;
        for _ in 0..selected_count {
            let producer = analysis
                .selected_call_expression_inventory(parent)
                .unwrap()
                .callee()
                .unwrap();
            let selected = analysis
                .call(producer)
                .unwrap()
                .selected_application()
                .unwrap();
            assert_eq!(
                analysis
                    .execution_projection()
                    .plan(producer)
                    .unwrap()
                    .call_application(),
                Some(selected.digest())
            );
            parent = producer;
        }
        assert_eq!(analysis.calls().count(), selected_count + 1, "{invocation}");
    }
}

#[test]
fn overload_tie_keeps_the_focused_parameter_on_the_displayed_signature() {
    let source = "fn caller() { choose(1, 2); }\n";
    let fixture = typed_overload_fixture(
        source,
        "choose",
        vec![
            TestCallableOverload::strict([TypeKind::I64, TypeKind::I64], TypeKind::I64),
            TestCallableOverload::strict([TypeKind::U64, TypeKind::U64], TypeKind::U64),
        ],
    );
    let analysis = analyze(&fixture).unwrap();
    let module = fixture
        .project
        .analysis_view()
        .unwrap()
        .module(&CanonicalModulePath::crate_root())
        .unwrap();
    let cancellation = AtomicBool::new(false);
    let SignatureQueryOutcome::Help(help) = query_signature(
        SignatureQuery::production(
            &fixture.registered,
            &fixture.root_document,
            module,
            &analysis,
            source.find('2').unwrap(),
            SignatureQueryControl::new(&cancellation, None),
        )
        .unwrap(),
    )
    .unwrap() else {
        panic!("overload help")
    };
    assert_eq!(help.signatures().len(), 2);
    assert_eq!(
        help.diagnostics()[0].code(),
        CallableDiagnosticCode::AmbiguousOverload
    );
    assert_eq!(help.active_parameter().unwrap().parameter().get(), 1);
}
