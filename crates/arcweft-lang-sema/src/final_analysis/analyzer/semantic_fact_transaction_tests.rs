use std::{
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use arcweft_lang_hir::{
    dialogue_application::HirPostfixBracketCandidates, expr::HirExprKind,
    project::HirLocalValueOrigin,
};
use arcweft_lang_syntax::ast::module_path::CanonicalModulePath;

use super::expression_error::AnalyzerExpressionError;
use super::state::CandidateFactTransactionAction;
use super::*;
use crate::final_analysis::model::PreparedResolvedExpression;

#[test]
fn source_annotation_context_clones_share_work_and_preserve_original_cancellation() {
    use arcweft_lang_hir::{
        pattern::{HirPatternBinding, HirPatternKind},
        project::HirSemanticPathOwnerId,
    };

    let fixture =
        crate::final_analysis::tests::fixture("fn caller<T>(value: T) -> T { value }", None);
    let cancellation = AtomicBool::new(false);
    let control = FinalSemanticAnalysisControl::new(&cancellation);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().unwrap(),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        control,
    )
    .unwrap();
    analyzer.resolve_region_types(None).unwrap();
    analyzer.staged_callables = Some(analyzer.stage_checked_callables().unwrap());
    let module = fixture
        .project
        .analysis_view()
        .unwrap()
        .module(&CanonicalModulePath::crate_root())
        .unwrap();
    let (pattern, annotation, local) = module
        .items()
        .find_map(|(_, item)| {
            let HirItemKind::Function(function) = item.kind() else {
                return None;
            };
            let parameter = &function.parameter_groups()[0].parameters()[0];
            let pattern = parameter.pattern();
            let HirPatternKind::Binding(HirPatternBinding::Bound { local, .. }) =
                module.resolve_pattern(pattern).unwrap().kind()
            else {
                return None;
            };
            Some((pattern, parameter.ty(), *local))
        })
        .unwrap();
    let TypeKind::GenericParam(expected) = analyzer.types.get(&annotation).unwrap() else {
        panic!("actual caller formal")
    };
    let source = analyzer
        .source_type_preparation(preparation_work::AnalyzerPreparationWork::root(
            128, control,
        ))
        .unwrap();
    let mut retained = 0;
    let mut stopped = None;
    for pass in 0..=128 {
        let owner = if pass % 2 == 0 {
            HirSemanticPathOwnerId::Pattern(pattern)
        } else {
            HirSemanticPathOwnerId::Local(local)
        };
        match source.clone().annotation(owner, annotation) {
            Ok(TypeKind::GenericParam(actual)) => {
                assert_eq!(&actual, expected);
                retained += 1;
            }
            Ok(_) => panic!("caller formal changed during retention"),
            Err(error) => {
                stopped = Some(error);
                break;
            }
        }
    }
    assert!(retained > 0);
    assert_eq!(
        stopped,
        Some(FinalSemanticAnalysisError::CallableEffectClosureWorkLimit { limit: 128 })
    );
    cancellation.store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(
        source.annotation(local, annotation),
        Err(FinalSemanticAnalysisError::Cancelled)
    );
}

#[test]
fn call_receiver_observation_keeps_the_original_nested_effect_term() {
    use crate::effect_row::{
        EffectPredicate,
        prepared::{PreparedEffectGraph, PreparedEffectPredicate, PreparedEffectRow},
    };

    let fixture = crate::final_analysis::tests::fixture("fn caller() { 1; }", None);
    let executable = fixture.project.analysis_view().unwrap();
    let module = executable
        .module(&CanonicalModulePath::crate_root())
        .unwrap();
    let owner = module.expressions().next().unwrap().0;
    let cancellation = AtomicBool::new(false);
    let control = FinalSemanticAnalysisControl::new(&cancellation);
    let mut analyzer = Analyzer::new(
        executable,
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        control,
    )
    .unwrap();
    analyzer.resolve_region_types(None).unwrap();
    analyzer.staged_callables = Some(analyzer.stage_checked_callables().unwrap());
    let mut work = preparation_work::AnalyzerPreparationWork::root(10_000, control);
    let mut graph = PreparedEffectGraph::default();
    let scheme = graph
        .declare(vec![], EffectPredicate::unconstrained(), &mut work)
        .unwrap();
    let canonical_row = EffectRow::closed(EffectSet::from_labels(["log.write"]).unwrap());
    graph
        .prepare_body(
            &scheme,
            PreparedEffectRow::Canonical(canonical_row.clone()),
            vec![],
            &mut work,
        )
        .unwrap();
    let term = graph.application(&scheme, vec![], &mut work).unwrap();
    assert!(matches!(term, PreparedEffectRow::Term(_)));
    let prepared = TypeKind::Vec(Box::new(TypeKind::Function {
        binder: crate::types::GenericBinder::EMPTY,
        predicate: PreparedEffectPredicate::Canonical(EffectPredicate::unconstrained()),
        params: vec![],
        return_type: Box::new(TypeKind::Unit),
        effects: term,
    }));

    let types = analyzer.source_type_preparation(work).unwrap();
    let receiver = types
        .call_value_operand(owner, &prepared, graph.read())
        .unwrap();

    assert_eq!(receiver.source(), owner);
    assert_eq!(receiver.original().as_ref(), &prepared);
    assert_eq!(
        receiver.observed(),
        &TypeKind::Vec(Box::new(TypeKind::function_with_effects(
            vec![],
            TypeKind::Unit,
            canonical_row,
        ))),
    );
}

#[test]
fn public_id_reference_family_checks_precede_cached_string_reuse() {
    let fixture =
        crate::final_analysis::tests::fixture("fn caller() { @target.sample.sprite; }", None);
    let module = fixture
        .project
        .analysis_view()
        .expect("HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::EntityReference(_)).then_some(owner)
        })
        .expect("reference token");
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let context = analyzer.published_expression_context();
    let expected = TypeKind::String;
    let accepted = analyzer
        .evaluate_expression_with_expectation(
            &context,
            owner,
            expressions::AnalyzerExpressionExpectation::from_complete(Some(&expected))
                .public_id_reference(arcweft_id::ProjectEntityReferenceFamily::Target),
        )
        .expect("target role");
    assert!(analyzer.facts.expressions().contains_key(&owner));
    assert!(matches!(
        analyzer.evaluate_expression_with_expectation(
            &context,
            owner,
            expressions::AnalyzerExpressionExpectation::from_complete(Some(&expected))
                .public_id_reference(arcweft_id::ProjectEntityReferenceFamily::Layer)
        ),
        Err(AnalyzerExpressionError::Rejected(_))
    ));
    assert_eq!(analyzer.facts.expressions().get(&owner), Some(&accepted));
}

fn assert_outer_expression_failure_rolls_back_call_publication(
    fixture: &crate::final_analysis::tests::Fixture,
) {
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let (call_owner, call) = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::Call(call) => Some((owner, call)),
            _ => None,
        })
        .expect("nested call expression");
    let argument_owners = call
        .arguments()
        .iter()
        .map(HirCallArgument::value)
        .collect::<Vec<_>>();
    let local_owner = module
        .locals()
        .next()
        .map(|(owner, _)| owner)
        .expect("local");
    let pattern_owner = module
        .patterns()
        .next()
        .map(|(owner, _)| owner)
        .expect("pattern");
    let mut parents = BTreeMap::new();
    for (owner, expression) in module.expressions() {
        for child in expression.kind().direct_expression_children() {
            parents.insert(child, owner);
        }
    }
    let mut outer_owner = call_owner;
    while let Some(parent) = parents.get(&outer_owner).copied() {
        outer_owner = parent;
    }

    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let first_error = analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect_err("the outer expression fails after the inner call");
    assert!(
        analyzer
            .facts
            .physical_candidate_argument_evaluations()
            .values()
            .flatten()
            .all(|evaluation| evaluation.call_expression() != call_owner),
        "candidate-neutral recovery must not publish a synthetic physical candidate trace; error: {first_error:?}"
    );
    assert!(!analyzer.facts.calls().contains_key(&call_owner));
    assert!(!analyzer.facts.expressions().contains_key(&call_owner));
    assert!(
        !analyzer
            .facts
            .prepared_calls()
            .expect("prepared call graph")
            .selected_nodes()
            .any(|node| node.site() == crate::callable::CheckedCallSite::HirCall(call_owner))
    );
    assert_eq!(
        analyzer
            .facts
            .prepared_calls()
            .expect("prepared call graph")
            .selected_nodes()
            .count(),
        0,
        "rolled-back call publication must not retain prepared graph nodes"
    );
    for argument in &argument_owners {
        assert!(
            !analyzer.facts.expressions().contains_key(argument),
            "retained argument facts must roll back with call publication"
        );
    }

    let baseline_iteration = CheckedIteration::Builtin {
        family: crate::types::IteratorStateKind::Seq,
        item: TypeKind::I64,
    };
    analyzer
        .facts
        .set_local_type(local_owner, TypeKind::I64)
        .expect("baseline local");
    analyzer
        .facts
        .set_pattern_type(pattern_owner, TypeKind::U64)
        .expect("baseline pattern");
    analyzer
        .facts
        .set_iteration_fact(call_owner, baseline_iteration.clone())
        .expect("baseline iteration");
    let retry_error = analyzer
        .run_candidate_fact_transaction(
            analyzer.preparation_work.clone(),
            |this, _authority, _transaction| {
                this.facts
                    .set_local_type(local_owner, TypeKind::Bool)
                    .map_err(AnalyzerExpressionError::fact)?;
                this.facts
                    .set_pattern_type(pattern_owner, TypeKind::I16)
                    .map_err(AnalyzerExpressionError::fact)?;
                this.facts
                    .set_iteration_fact(
                        call_owner,
                        CheckedIteration::Builtin {
                            family: crate::types::IteratorStateKind::Array,
                            item: TypeKind::Bool,
                        },
                    )
                    .map_err(AnalyzerExpressionError::fact)?;
                this.check_expression_published(outer_owner, None)
                    .map(|_| CandidateFactTransactionAction::Commit(()))
                    .map_err(AnalyzerExpressionError::fatal)
            },
        )
        .map(|_| ())
        .map_err(|error| error.into_public(outer_owner))
        .expect_err("retry reaches the authored outer failure again");
    assert!(!matches!(
        first_error,
        crate::final_analysis::FinalSemanticProjectError::Semantic(error)
            if matches!(error.as_ref(), FinalSemanticAnalysisError::ExpressionCycle { .. })
    ));
    assert!(!matches!(
        retry_error,
        FinalSemanticAnalysisError::ExpressionCycle { .. }
    ));
    assert!(!analyzer.facts.calls().contains_key(&call_owner));
    assert!(!analyzer.facts.expressions().contains_key(&call_owner));
    assert!(
        !analyzer
            .facts
            .prepared_calls()
            .expect("prepared call graph")
            .selected_nodes()
            .any(|node| node.site() == crate::callable::CheckedCallSite::HirCall(call_owner))
    );
    assert_eq!(
        analyzer
            .facts
            .prepared_calls()
            .expect("prepared call graph")
            .selected_nodes()
            .count(),
        0,
        "retry rollback must not retain prepared graph nodes"
    );
    assert_eq!(
        analyzer.facts.locals().get(&local_owner),
        Some(&TypeKind::I64)
    );
    assert_eq!(
        analyzer.facts.patterns().get(&pattern_owner),
        Some(&TypeKind::U64)
    );
    assert_eq!(
        analyzer.facts.iteration_facts().get(&call_owner),
        Some(&baseline_iteration)
    );
}

#[test]
fn outer_failure_rolls_back_inner_selected_call_publication() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn consume(value: i64) -> i64 { value }\n",
            "fn caller(seed: i64) { (consume(1), missing); }\n",
        ),
        None,
    );
    assert_outer_expression_failure_rolls_back_call_publication(&fixture);
}

#[test]
fn outer_failure_rolls_back_inner_ambiguous_call_publication() {
    let fixture = crate::final_analysis::tests::environment_overload_fixture(
        "fn caller(seed: i64) { (choose(1), missing); }\n",
    );
    assert_outer_expression_failure_rolls_back_call_publication(&fixture);
}

#[test]
fn outer_failure_rolls_back_inner_rejected_call_publication() {
    let fixture = crate::final_analysis::tests::environment_overload_fixture(
        "fn caller(seed: i64) { (choose(\"no\"), missing); }\n",
    );
    assert_outer_expression_failure_rolls_back_call_publication(&fixture);
}

#[test]
fn candidate_call_keeps_nested_ordinary_call_on_candidate_context() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn inner(value: i64) -> i64 { value }\n",
            "fn consume(value: i64) -> i64 { value }\n",
            "fn caller(seed: i64) { consume(inner(seed)); }\n",
        ),
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let (outer_owner, inner_owner) = module
        .expressions()
        .find_map(|(owner, expression)| {
            if !matches!(expression.kind(), HirExprKind::Call(_)) {
                return None;
            }
            expression
                .kind()
                .direct_expression_children()
                .into_iter()
                .find(|child| {
                    module
                        .resolve_expr(*child)
                        .is_ok_and(|expression| matches!(expression.kind(), HirExprKind::Call(_)))
                })
                .map(|child| (owner, child))
        })
        .expect("nested ordinary calls");
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    analyzer.resolve_region_types(None).expect("types");
    analyzer
        .prepare_callable_analysis()
        .expect("checked callables");
    analyzer
        .seed_local_types(&analyzer.published_expression_context(), None)
        .expect("locals");
    analyzer.infer_statement_bindings().expect("bindings");

    analyzer
        .facts
        .publish_new_expression(
            inner_owner,
            PreparedResolvedExpression::value(
                TypeKind::String,
                CheckedTypeSelection::Inferred,
                EffectSet::new(),
                CheckedExpressionResolution::Structural,
            ),
        )
        .expect("unstable published cache");

    let outcome =
        analyzer
            .run_candidate_fact_transaction(
                analyzer.preparation_work.clone(),
                |this, authority, _transaction| {
                    let context = AnalyzerExpressionContext::candidate(
                        authority,
                        Rc::clone(&this.call_frames),
                        this.preparation_work.clone(),
                    );
                    let checked = this.evaluate_expression(&context, outer_owner, None)?;
                    drop(context);
                    Ok::<
                        CandidateFactTransactionAction<PreparedExpressionFact>,
                        AnalyzerExpressionError,
                    >(CandidateFactTransactionAction::Commit(checked))
                },
            )
            .expect("candidate call transaction");
    let checked = outcome.into_committed().expect("candidate call result");
    assert_eq!(checked.value_type(), Some(&TypeKind::I64));
    let selected_sites = analyzer
        .facts
        .prepared_calls()
        .expect("prepared call graph")
        .selected_nodes()
        .map(|node| node.site())
        .collect::<BTreeSet<_>>();
    assert!(selected_sites.contains(&crate::callable::CheckedCallSite::HirCall(outer_owner,)));
    assert!(selected_sites.contains(&crate::callable::CheckedCallSite::HirCall(inner_owner,)));
}

#[test]
fn selected_call_publishes_one_prepared_graph_node() {
    let fixture = crate::final_analysis::tests::fixture(
        "fn consume(value: i64) -> i64 { value }\nfn caller(value: i64) { consume(value); }\n",
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let analysis = analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("simple selected call");
    let calls = analysis.calls().collect::<Vec<_>>();
    assert_eq!(calls.len(), 1);
    let (owner, facts) = calls[0];
    let application = facts
        .selected_application()
        .expect("selected call application");
    assert_eq!(
        application.core().site(),
        crate::callable::CheckedCallSite::HirCall(owner)
    );
    assert!(matches!(
        application.core().callee(),
        crate::callable::CheckedCallCalleeExecution::Direct
    ));
    assert!(matches!(
        application.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Base
    ));
    assert!(matches!(
        application.result(),
        crate::callable::CheckedCallResult::Value(TypeKind::I64)
    ));
    assert_eq!(application.result().value_type(), Some(&TypeKind::I64));
}

#[test]
fn multi_group_function_values_use_initializer_origin_and_shared_dependency() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn make(first: i64)(second: i64) -> i64 { second }\n",
            "fn caller() { let partial = make(1i64); partial(2i64); partial(3i64); }\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let analysis = analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("multi-group function-value analysis");
    let applications = analysis
        .calls()
        .filter_map(|(_, facts)| facts.selected_application())
        .collect::<Vec<_>>();
    assert_eq!(applications.len(), 3, "partial and both shared local calls");
    let origin = applications
        .iter()
        .find(|application| {
            matches!(
                application.result(),
                crate::callable::CheckedCallResult::Continuation(_)
            )
        })
        .expect("initializer partial application");
    assert_eq!(origin.core().current_group().get(), 0);
    assert!(matches!(
        origin.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Base
    ));
    let dependents = applications
        .iter()
        .filter(|application| {
            matches!(
                application.core().callee(),
                crate::callable::CheckedCallCalleeExecution::Value { .. }
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        dependents.len(),
        2,
        "both local uses retain the origin authority"
    );
    for dependent in dependents {
        assert!(matches!(
            dependent.core().candidates().selected().state(),
            crate::callable::ResolvedCallableState::Continuation(_)
        ));
        assert!(matches!(
            dependent.result(),
            crate::callable::CheckedCallResult::Value(TypeKind::I64)
        ));
        let crate::callable::ResolvedCallableState::Continuation(continuation) =
            dependent.core().candidates().selected().state()
        else {
            unreachable!("function-value dependent has a continuation state");
        };
        assert_eq!(
            continuation.prefix_application_core(),
            origin.core().digest()
        );
        assert_eq!(
            continuation.prefix_application_site(),
            origin.core().stable_site()
        );
        assert_eq!(
            continuation.inherited_solution().digest(),
            origin.core().solution().digest()
        );
    }
}

#[test]
fn direct_nested_function_value_call_uses_inner_graph_site() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn make(first: i64)(second: i64) -> i64 { second }\n",
            "fn caller() { make(1i64)(2i64); }\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let analysis = analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("direct nested function-value analysis");
    let applications = analysis
        .calls()
        .filter_map(|(_, facts)| facts.selected_application())
        .collect::<Vec<_>>();
    assert_eq!(applications.len(), 2, "inner and outer applications");
    let inner = applications
        .iter()
        .find(|application| {
            matches!(
                application.result(),
                crate::callable::CheckedCallResult::Continuation(_)
            )
        })
        .expect("inner application");
    let outer = applications
        .iter()
        .find(|application| {
            matches!(
                application.core().callee(),
                crate::callable::CheckedCallCalleeExecution::Value { .. }
            )
        })
        .expect("outer application");
    assert_eq!(inner.core().current_group().get(), 0);
    assert!(matches!(
        inner.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Base
    ));
    assert!(matches!(
        outer.core().callee(),
        crate::callable::CheckedCallCalleeExecution::Value { .. }
    ));
    assert!(matches!(
        outer.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Continuation(_)
    ));
    assert!(matches!(
        inner.result(),
        crate::callable::CheckedCallResult::Continuation(_)
    ));
    assert!(matches!(
        outer.result(),
        crate::callable::CheckedCallResult::Value(TypeKind::I64)
    ));
    let crate::callable::ResolvedCallableState::Continuation(continuation) =
        outer.core().candidates().selected().state()
    else {
        unreachable!("outer function-value application has a continuation state");
    };
    assert_eq!(
        continuation.prefix_application_core(),
        inner.core().digest()
    );
    assert_eq!(
        continuation.prefix_application_site(),
        inner.core().stable_site()
    );
    assert_eq!(
        continuation.inherited_solution().digest(),
        inner.core().solution().digest()
    );
}

#[test]
fn independent_function_parameter_value_applies_without_prepared_dependency() {
    let fixture = crate::final_analysis::tests::fixture(
        "fn caller(callback: (i64) -> i64 effects {}) { callback(1i64); }\n",
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let analysis = analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("independent function parameter analysis");
    let applications = analysis
        .calls()
        .filter_map(|(_, facts)| facts.selected_application())
        .collect::<Vec<_>>();
    assert_eq!(applications.len(), 1, "independent callback call");
    let independent = applications[0];
    assert!(matches!(
        independent.core().callee(),
        crate::callable::CheckedCallCalleeExecution::Value { .. }
    ));
    assert!(matches!(
        independent.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Base
    ));
    assert!(matches!(
        independent
            .core()
            .candidates()
            .selected()
            .base()
            .authority()
            .stable(),
        crate::callable::ResolvedCallableStableIdentity::Lexical(_)
    ));
    assert!(matches!(
        independent.result(),
        crate::callable::CheckedCallResult::Value(TypeKind::I64)
    ));
}

#[test]
fn terminal_function_result_enters_independent_origin_without_dependency() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn make_loader() -> ((Unit) -> Unit effects {}) {\n",
            "    |_unit: Unit| -> Unit {}\n",
            "}\n",
            "fn caller() { let loader = make_loader(); loader(()); }\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let analysis = analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("terminal function result analysis");
    let applications = analysis
        .calls()
        .filter_map(|(_, facts)| facts.selected_application())
        .collect::<Vec<_>>();
    assert_eq!(
        applications.len(),
        2,
        "factory and independent function-value call"
    );
    let producer = applications
        .iter()
        .find(|application| {
            matches!(
                application.result(),
                crate::callable::CheckedCallResult::Value(TypeKind::Function { .. })
            )
        })
        .expect("terminal function producer");
    let consumer = applications
        .iter()
        .find(|application| {
            matches!(
                application.core().callee(),
                crate::callable::CheckedCallCalleeExecution::Value { .. }
            )
        })
        .expect("independent function-value consumer");
    assert!(matches!(
        producer.core().callee(),
        crate::callable::CheckedCallCalleeExecution::Direct
    ));
    assert!(matches!(
        producer.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Base
    ));
    assert!(matches!(
        consumer.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Base
    ));
    assert!(matches!(
        consumer
            .core()
            .candidates()
            .selected()
            .base()
            .authority()
            .stable(),
        crate::callable::ResolvedCallableStableIdentity::FunctionValue(_)
    ));
    assert!(matches!(
        consumer.result(),
        crate::callable::CheckedCallResult::Value(TypeKind::Unit)
    ));
}

#[test]
fn three_group_function_values_follow_prepared_adjacency() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn make<T>(first: i64)(second: i64)(third: i64, later: T) -> i64 { third }\n",
            "fn caller() { let first = make(1i64); let second = first(2i64); second(3i64, true); }\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let analysis = analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("three-group function-value analysis");
    let mut applications = analysis
        .calls()
        .filter_map(|(_, facts)| facts.selected_application())
        .collect::<Vec<_>>();
    applications.sort_by_key(|application| application.core().current_group());
    assert_eq!(applications.len(), 3, "three selected applications");
    let origin = applications[0];
    let middle = applications[1];
    let terminal = applications[2];
    assert_eq!(origin.core().current_group().get(), 0);
    assert_eq!(middle.core().current_group().get(), 1);
    assert_eq!(terminal.core().current_group().get(), 2);
    for application in [origin, middle] {
        let [parameter] = application.core().solution().deferred() else {
            panic!("exactly one deferred parameter");
        };
        let first_use = parameter.first_remaining_parameter();
        assert_eq!(first_use.group().get(), 2);
        assert_eq!(first_use.parameter().get(), 1);
    }
    assert!(terminal.core().solution().deferred().is_empty());
    assert!(matches!(
        origin.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Base
    ));
    assert!(matches!(
        middle.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Continuation(_)
    ));
    assert!(matches!(
        terminal.core().candidates().selected().state(),
        crate::callable::ResolvedCallableState::Continuation(_)
    ));
    assert!(matches!(
        origin.result(),
        crate::callable::CheckedCallResult::Continuation(_)
    ));
    assert!(matches!(
        middle.result(),
        crate::callable::CheckedCallResult::Continuation(_)
    ));
    assert!(matches!(
        terminal.result(),
        crate::callable::CheckedCallResult::Value(TypeKind::I64)
    ));
    assert!(matches!(
        middle.core().callee(),
        crate::callable::CheckedCallCalleeExecution::Value { .. }
    ));
    assert!(matches!(
        terminal.core().callee(),
        crate::callable::CheckedCallCalleeExecution::Value { .. }
    ));
    let crate::callable::ResolvedCallableState::Continuation(middle_continuation) =
        middle.core().candidates().selected().state()
    else {
        unreachable!("middle function-value application has a continuation state");
    };
    let crate::callable::ResolvedCallableState::Continuation(terminal_continuation) =
        terminal.core().candidates().selected().state()
    else {
        unreachable!("terminal function-value application has a continuation state");
    };
    assert_eq!(
        middle_continuation.prefix_application_core(),
        origin.core().digest()
    );
    assert_eq!(
        middle_continuation.inherited_solution().digest(),
        origin.core().solution().digest()
    );
    assert_eq!(
        terminal_continuation.prefix_application_core(),
        middle.core().digest()
    );
    assert_eq!(
        terminal_continuation.inherited_solution().digest(),
        middle.core().solution().digest()
    );
}

#[test]
fn block_local_inference_rolls_back_with_its_candidate_expression() {
    let fixture = crate::final_analysis::tests::fixture(
        "flow main() -> i64 { return { let value = 41i64\n value + 1i64 } }",
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Block(_)).then_some(owner)
        })
        .expect("block expression");
    let local = module
        .locals()
        .next()
        .map(|(owner, _)| owner)
        .expect("block local");
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    analyzer.resolve_region_types(None).expect("types");
    analyzer.staged_callables = Some(analyzer.stage_checked_callables().expect("callables"));
    analyzer
        .seed_local_types(&analyzer.published_expression_context(), None)
        .expect("declaration locals");
    assert!(!analyzer.facts.locals().contains_key(&local));
    let expressions_before = analyzer.facts.expressions().clone();
    let patterns_before = analyzer.facts.patterns().clone();
    let locals_before = analyzer.facts.locals().clone();
    let outcome = analyzer
        .run_candidate_fact_transaction(
            analyzer.preparation_work.clone(),
            |this, authority, _transaction| {
                let context = AnalyzerExpressionContext::candidate(
                    authority,
                    Rc::clone(&this.call_frames),
                    this.preparation_work.clone(),
                );
                let checked = this.evaluate_expression(&context, owner, Some(&TypeKind::I64))?;
                assert_eq!(checked.value_type(), Some(&TypeKind::I64));
                assert_eq!(this.facts.locals().get(&local), Some(&TypeKind::I64));
                Ok::<_, AnalyzerExpressionError>(CandidateFactTransactionAction::Rollback(()))
            },
        )
        .expect("candidate block evaluation");
    assert!(matches!(
        outcome,
        super::state::CandidateFactTransactionOutcome::RolledBack(())
    ));
    assert_eq!(analyzer.facts.expressions(), &expressions_before);
    assert_eq!(analyzer.facts.patterns(), &patterns_before);
    assert_eq!(analyzer.facts.locals(), &locals_before);
    let checked = analyzer
        .check_expression_published(owner, Some(&TypeKind::I64))
        .expect("the same block can subsequently publish");
    assert_eq!(checked.value_type(), Some(&TypeKind::I64));
    assert_eq!(analyzer.facts.locals().get(&local), Some(&TypeKind::I64));
}

#[test]
fn rolled_back_prepared_continuation_is_stale_without_independent_fallback() {
    use crate::callable::{
        CallConstraintInvariant, CallResolverAuthority, CharacterDialoguePatchContext,
        FinalCallCalleeFacts, FinalCallValueOperandPreparation, PrepareFinalCallCalleeError,
        PreparedCallCalleeConstraintInputs, PreparedCallContinuationAuthority,
        PreparedCallGraphIngress, PreparedFunctionValueOperand,
        PreparedFunctionValueOriginProgress, prepare_final_call_callee,
        prepare_function_value_origin_query,
    };
    use arcweft_lang_hir::expr::HirCallCallee;

    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn make(first: i64)(second: i64) -> i64 { second }\n",
            "fn caller() { make(1i64)(42i64); }\n",
        ),
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let (invocation, call_owner) = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Call(call) = expression.kind() else {
                return None;
            };
            let HirCallCallee::Value { value } = call.callee() else {
                return None;
            };
            matches!(
                module.resolve_expr(*value).ok()?.kind(),
                HirExprKind::Call(_)
            )
            .then_some((owner, *value))
        })
        .expect("invocation and the staged call supplying its callee");
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    analyzer.resolve_region_types(None).expect("types");
    analyzer
        .prepare_callable_analysis()
        .expect("checked callables");
    analyzer
        .seed_local_types(&analyzer.published_expression_context(), None)
        .expect("locals");
    analyzer.infer_statement_bindings().expect("bindings");

    let work = analyzer.published_expression_context().work();
    let outcome = analyzer
        .run_candidate_fact_transaction(work.clone(), |this, authority, _transaction| {
            let context =
                AnalyzerExpressionContext::candidate(authority, Rc::clone(&this.call_frames), work);
            this.evaluate_expression(&context, call_owner, None)?;
            let graph = this.facts.prepared_calls().expect("prepared call graph");
            let expressions = this.facts.expressions();
            let types = this
                .source_type_preparation(context.work())
                .expect("source types");
            let prepare = |override_result: Option<&TypeKind>| {
                let PreparedFunctionValueOriginProgress::Ready(origin) =
                    prepare_function_value_origin_query(
                        Arc::clone(&this.topology),
                        module,
                        call_owner,
                        expressions,
                    )
                    .expect("call origin")
                else {
                    panic!("a resolved call is its own origin");
                };
                let mut origin = Some(origin);
                let callee = prepare_final_call_callee(
                    CallResolverAuthority::accepted(
                        this.project,
                        module,
                        this.symbols,
                        this.catalogs.world,
                    ),
                    invocation,
                    FinalCallCalleeFacts::new(
                        expressions,
                        PreparedCallGraphIngress::new(graph),
                        &this.type_reports,
                        &this.types,
                        &mut origin,
                        &|owner, ty| types.project_annotations(owner, ty),
                        FinalCallValueOperandPreparation {
                            observe: &|_, _| {
                                panic!("continuation lookup observes no canonical operand")
                            },
                            retain: &|owner, ty| match override_result {
                                Some(ty) => types.retain(owner, ty),
                                None => types.retain_prepared(
                                    owner,
                                    ty,
                                    this.facts.effect_declarations()?.read(),
                                ),
                            },
                        },
                    ),
                    CharacterDialoguePatchContext::ReusableValue,
                    &this.catalogs.callable_limits,
                )?;
                let PreparedCallCalleeConstraintInputs::FunctionValue(
                    PreparedFunctionValueOperand::Continuation(operand),
                ) = callee.constraint_inputs()
                else {
                    panic!("the call uses the original continuation");
                };
                Ok(operand)
            };
            let different_result = TypeKind::function(vec![TypeKind::I64], TypeKind::Bool);
            assert!(matches!(
                prepare(Some(&different_result)),
                Err(PrepareFinalCallCalleeError::PreparedContinuationInvariant(
                    CallConstraintInvariant::PreparedFunctionTypeMismatch
                ))
            ));
            let operand = prepare(None).expect("prepared continuation type agrees with its source");
            assert!(graph.resolve_prepared_continuation(&operand).is_ok());
            Ok::<_, AnalyzerExpressionError>(CandidateFactTransactionAction::Rollback(operand))
        })
        .expect("candidate rollback");
    let super::state::CandidateFactTransactionOutcome::RolledBack(stale) = outcome else {
        panic!("candidate transaction must roll back");
    };
    assert_eq!(
        analyzer
            .facts
            .prepared_calls()
            .expect("prepared call graph")
            .selected_nodes()
            .count(),
        0,
        "rollback removes the issued continuation node"
    );
    assert_eq!(
        analyzer
            .facts
            .prepared_calls()
            .expect("prepared graph")
            .effect_rows()
            .rows()
            .count(),
        0,
        "rollback also removes the inferred body prerequisite"
    );
    let result = analyzer
        .facts
        .prepared_calls()
        .expect("prepared call graph")
        .resolve_prepared_continuation(&stale);
    assert!(matches!(
        result,
        Err(crate::callable::CallConstraintInvariant::MissingOrStalePreparedNode)
    ));
}

#[test]
fn postfix_both_fail_rolls_back_both_candidate_subgraphs_and_guard() {
    let fixture = crate::final_analysis::tests::fixture("fn caller() { 1[true]; }\n", None);
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let (owner, postfix) = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::PostfixBracket(postfix) => Some((owner, postfix)),
            _ => None,
        })
        .expect("postfix expression");
    let HirPostfixBracketCandidates::Ambiguous { index, dialogue } = postfix.candidates() else {
        panic!("postfix retains both interpretation candidates");
    };
    let candidate_owners = [*index, *dialogue];
    let target = postfix.target();
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");

    for _ in 0..2 {
        assert!(matches!(
            analyzer.check_expression_published(owner, None),
            Err(FinalSemanticAnalysisError::UnresolvedPostfixBracket {
                owner: failed
            }) if failed == owner
        ));
        assert!(!analyzer.facts.expressions().contains_key(&owner));
        assert!(!analyzer.facts.expressions().contains_key(&target));
        for candidate in candidate_owners {
            assert!(!analyzer.facts.expressions().contains_key(&candidate));
            assert!(!analyzer.facts.calls().contains_key(&candidate));
        }
    }
}

#[test]
fn postfix_ambiguous_rolls_back_both_successful_candidate_rows() {
    let fixture = crate::final_analysis::tests::fixture(
        "fn caller(items: Seq<i64>, key: usize) { items[key]; }\n",
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let (owner, postfix) = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::PostfixBracket(postfix) => Some((owner, postfix)),
            _ => None,
        })
        .expect("postfix expression");
    let HirPostfixBracketCandidates::Ambiguous { index, dialogue } = postfix.candidates() else {
        panic!("postfix retains both interpretation candidates");
    };
    let index = *index;
    let dialogue = *dialogue;
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");

    // The closed type algebra intentionally has no value that is both an
    // index source and a dialogue target. Exercise the defensive
    // ambiguity branch with two already-checked candidate rows, but mint
    // and roll them back through the real semantic-fact transaction.
    let outcome = analyzer.run_candidate_fact_transaction(
        analyzer.preparation_work.clone(),
        |this, authority, _transaction| {
            this.facts
                .publish_new_expression(
                    index,
                    PreparedResolvedExpression::value(
                        TypeKind::I64,
                        CheckedTypeSelection::Inferred,
                        EffectSet::new(),
                        CheckedExpressionResolution::Structural,
                    ),
                )
                .map_err(|_| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::WrongPayloadFamily)
                })?;
            this.facts
                .publish_new_expression(
                    dialogue,
                    PreparedResolvedExpression::value(
                        TypeKind::I64,
                        CheckedTypeSelection::Inferred,
                        EffectSet::new(),
                        CheckedExpressionResolution::Structural,
                    ),
                )
                .map_err(|_| {
                    AnalyzerExpressionError::fatal(FinalSemanticAnalysisError::WrongPayloadFamily)
                })?;
            let context = AnalyzerExpressionContext::candidate(
                authority,
                Rc::clone(&this.call_frames),
                this.preparation_work.clone(),
            );
            let _ = this.evaluate_expression(&context, owner, None)?;
            drop(context);
            Ok::<CandidateFactTransactionAction<()>, AnalyzerExpressionError>(
                CandidateFactTransactionAction::Commit(()),
            )
        },
    );
    let outcome = outcome
        .map(|_| ())
        .map_err(|error| error.into_public(owner));
    assert!(matches!(
        outcome,
        Err(FinalSemanticAnalysisError::AmbiguousPostfixBracket {
            owner: failed
        }) if failed == owner
    ));
    assert!(!analyzer.facts.expressions().contains_key(&owner));
    assert!(!analyzer.facts.expressions().contains_key(&index));
    assert!(!analyzer.facts.expressions().contains_key(&dialogue));
    assert!(!matches!(
        analyzer.check_expression_published(owner, None),
        Err(FinalSemanticAnalysisError::ExpressionCycle { .. })
    ));
}

#[test]
fn contextual_literal_cache_rewrite_rolls_back_and_retry_replaces_baseline() {
    let fixture = crate::final_analysis::tests::fixture("fn caller() { 1; }\n", None);
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Literal(_)).then_some(owner)
        })
        .expect("literal expression");
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    let baseline = analyzer
        .check_expression_published(owner, None)
        .expect("default literal fact");

    let outcome = analyzer.run_candidate_fact_transaction(
        analyzer.preparation_work.clone(),
        |this, _authority, _transaction| {
            let contextual = this
                .check_expression_published(owner, Some(&TypeKind::I64))
                .map_err(AnalyzerExpressionError::fatal)?;
            assert_eq!(contextual.value_type(), Some(&TypeKind::I64));
            Err::<CandidateFactTransactionAction<()>, _>(AnalyzerExpressionError::fatal(
                FinalSemanticAnalysisError::CheckedCallableCatalog,
            ))
        },
    );
    let outcome = outcome
        .map(|_| ())
        .map_err(|error| error.into_public(owner));
    assert!(matches!(
        outcome,
        Err(FinalSemanticAnalysisError::CheckedCallableCatalog)
    ));
    assert_eq!(analyzer.facts.expressions().get(&owner), Some(&baseline));

    let retry = analyzer
        .check_expression_published(owner, Some(&TypeKind::U64))
        .expect("contextual retry");
    assert_eq!(retry.value_type(), Some(&TypeKind::U64));
    assert_eq!(analyzer.facts.expressions().get(&owner), Some(&retry));
}

#[test]
fn uncached_expression_failure_retry_cleans_structured_guard() {
    for (source, missing) in [
        ("fn caller() { missing; }\n", "missing"),
        ("fn caller() { missing.value; }\n", "missing"),
        ("fn caller() { crate::missing; }\n", "crate::missing"),
    ] {
        let fixture = crate::final_analysis::tests::fixture(source, None);
        let module = fixture
            .project
            .analysis_view()
            .expect("executable HIR")
            .module(&CanonicalModulePath::crate_root())
            .expect("root module");
        let owner = module
            .expressions()
            .find_map(|(owner, expression)| {
                matches!(expression.kind(), HirExprKind::Path(_)).then_some(owner)
            })
            .expect("unresolved path expression");
        let cancellation = AtomicBool::new(false);
        let mut analyzer = Analyzer::new(
            fixture.project.analysis_view().expect("executable HIR"),
            &fixture.symbols,
            FinalSemanticCatalogs::production(&fixture.registered),
            FinalSemanticAnalysisControl::new(&cancellation),
        )
        .expect("analyzer");
        analyzer.resolve_region_types(None).expect("resolved types");
        analyzer
            .prepare_callable_analysis()
            .expect("checked callables");

        for _ in 0..2 {
            let error = analyzer
                .check_expression_published(owner, None)
                .expect_err("unresolved values never publish checked facts");
            let FinalSemanticAnalysisError::UnknownValuePath {
                owner: failed,
                ref path_source,
                ..
            } = error
            else {
                panic!("the authored unknown value retains its diagnostic: {error:?}");
            };
            assert_eq!(failed, owner);
            assert_eq!(&source[path_source.range().as_range()], missing);
            let diagnostic = error.source_diagnostic().expect("source-backed failure");
            assert_eq!(diagnostic.span(), Some(path_source));
            assert_eq!(
                diagnostic
                    .code()
                    .map(arcweft_source::DiagnosticCode::as_str),
                Some("sema.value.unknown_symbol")
            );
            assert!(!analyzer.facts.expressions().contains_key(&owner));
        }
    }
}

#[test]
fn function_value_origin_query_resumes_exact_checked_owner() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn make(first: i64)(second: i64) -> i64 { second }\n",
            "fn caller() { let first = make(1i64); let alias = first; alias(2i64); }\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("alias function-value analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let topology = Arc::clone(&analyzer.topology);
    let local_origins = topology
        .module(module.module_id())
        .expect("module topology")
        .local_origins();
    let facts = analyzer.facts.expressions();
    let candidate = module
        .expressions()
        .find_map(|(owner, _expression)| {
            let checked = facts.get(&owner)?;
            let Some(CheckedExpressionResolution::Value(CheckedValueResolution::Local(local))) =
                checked.checked_resolution()
            else {
                return None;
            };
            if !matches!(checked.value_type(), Some(TypeKind::Function { .. })) {
                return None;
            }
            let HirLocalValueOrigin::DirectInitializer(initializer) =
                local_origins.origin(*local)?
            else {
                return None;
            };
            let HirExprKind::Path(_) = module.resolve_expr(initializer).ok()?.kind() else {
                return None;
            };
            Some((owner, checked.clone()))
        })
        .expect("aliased function-value path");

    let mut progress = crate::callable::prepare_function_value_origin_query(
        Arc::clone(&topology),
        module,
        candidate.0,
        &BTreeMap::new(),
    )
    .expect("origin query starts");
    let mut needs = 0_u32;
    loop {
        match progress {
            crate::callable::PreparedFunctionValueOriginProgress::Need(need) => {
                needs = needs.checked_add(1).expect("query depth");
                let owner = need.expression();
                let checked = facts
                    .get(&owner)
                    .expect("query owner has checked expression");
                progress = need
                    .resume(owner, checked, module)
                    .expect("exact checked owner resumes query");
            }
            crate::callable::PreparedFunctionValueOriginProgress::CheckBinding(_) => {
                panic!("inferred aliases do not request an authored binding check")
            }
            crate::callable::PreparedFunctionValueOriginProgress::Ready(evidence) => {
                assert!(needs >= 2, "the alias chain should cross two local origins");
                assert!(matches!(
                    evidence.producer(),
                    crate::callable::PreparedFunctionValueOriginProducer::Call(
                        crate::callable::CheckedCallSite::HirCall(_)
                    )
                ));
                break;
            }
        }
    }

    let wrong_query = crate::callable::prepare_function_value_origin_query(
        Arc::clone(&topology),
        module,
        candidate.0,
        &BTreeMap::new(),
    )
    .expect("wrong-owner query starts");
    let crate::callable::PreparedFunctionValueOriginProgress::Need(need) = wrong_query else {
        panic!("the initial path must require its checked fact");
    };
    let wrong_owner = module
        .expressions()
        .map(|(owner, _)| owner)
        .find(|owner| *owner != need.expression())
        .expect("foreign expression owner");
    let wrong_checked = facts.get(&need.expression()).expect("query owner fact");
    let error = need.resume(wrong_owner, wrong_checked, module);
    assert!(matches!(
        error,
        Err(crate::callable::PreparedFunctionValueOriginQueryError::Invalid)
    ));
}

#[test]
fn authored_function_alias_checks_its_binding_before_using_the_initializer() {
    use crate::callable::{
        CheckedCallSite, PreparedFunctionValueOriginProducer, PreparedFunctionValueOriginProgress,
        PreparedFunctionValueOriginQueryError, prepare_function_value_origin_query,
    };
    use crate::types::{GenericScope, UnmeteredTypeProjection};
    let fixture = crate::final_analysis::tests::fixture(
        r#"
fn make(first: i64)(second: i64) -> i64 { second }
fn caller() {
    let alias: (i64) -> i64 effects { log.write } = make(1i64)
    alias(2i64)
}
"#,
        None,
    );
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let topology = project
        .accept_symbol_generation(&fixture.symbols)
        .expect("accepted generation")
        .into_evaluation_topology()
        .expect("evaluation topology");
    let local = module
        .locals()
        .find_map(|(owner, local)| (local.name().as_str() == "alias").then_some(owner))
        .expect("alias local");
    let use_site = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Path(path) = expression.kind() else {
                return None;
            };
            (path.as_resolved()?.lexical_name() == Some("alias")).then_some(owner)
        })
        .expect("alias use");
    let binding = topology
        .module(module.module_id())
        .and_then(|module| module.local_origins().binding(local))
        .expect("alias binding");
    let initializer = binding.value().expect("direct initializer");
    let prepared_arrow = |effects| {
        TypeKind::function_with_effects(
            [TypeKind::I64],
            TypeKind::I64,
            crate::effect_row::EffectRow::closed(effects),
        )
        .prepare_effects(&GenericScope::default(), &mut UnmeteredTypeProjection)
        .expect("prepared arrow")
    };
    let narrow = prepared_arrow(EffectSet::new());
    let wide = prepared_arrow(EffectSet::from_labels(["log.write"]).unwrap());
    for (interface, checked_interface) in [(&wide, &wide), (&narrow, &narrow), (&wide, &narrow)] {
        let local_fact = PreparedResolvedExpression::value(
            interface.clone(),
            CheckedTypeSelection::Inferred,
            EffectSet::new(),
            CheckedExpressionResolution::Value(CheckedValueResolution::Local(local)),
        );
        let call_fact = PreparedResolvedExpression::value(
            narrow.clone(),
            CheckedTypeSelection::Inferred,
            EffectSet::new(),
            CheckedExpressionResolution::Call,
        )
        .into();
        let progress = prepare_function_value_origin_query(
            Arc::clone(&topology),
            module,
            use_site,
            &BTreeMap::from([(use_site, local_fact.into())]),
        )
        .expect("origin query");
        let PreparedFunctionValueOriginProgress::CheckBinding(need) = progress else {
            panic!("the authored binding has to be checked first");
        };
        assert_eq!(Some(need.statement()), binding.statement());
        assert_eq!(need.initializer(), initializer);
        let result = need.resume(
            module,
            (local, checked_interface),
            (initializer, &call_fact),
        );
        if interface != checked_interface {
            assert!(matches!(
                result,
                Err(PreparedFunctionValueOriginQueryError::Invalid)
            ));
            continue;
        }
        let PreparedFunctionValueOriginProgress::Ready(evidence) = result.expect("valid binding")
        else {
            panic!("the checked binding resolves the alias");
        };
        let expected = if interface == &narrow {
            PreparedFunctionValueOriginProducer::Call(CheckedCallSite::HirCall(initializer))
        } else {
            PreparedFunctionValueOriginProducer::Lexical { local }
        };
        assert_eq!(evidence.producer(), &expected);
    }
}

#[test]
fn function_value_origin_query_classifies_independent_parameters_and_cycles() {
    let independent_fixture = crate::final_analysis::tests::fixture(
        "fn caller(callback: (i64) -> i64 effects {}) { callback(1i64); }\n",
        None,
    );
    let independent_module = independent_fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let independent_topology = independent_fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .accept_symbol_generation(&independent_fixture.symbols)
        .expect("accepted HIR generation")
        .into_evaluation_topology()
        .expect("evaluation topology");
    let independent_local = independent_module
        .locals()
        .find_map(|(owner, local)| (local.name().as_str() == "callback").then_some(owner))
        .expect("callback local");
    let independent_expression = independent_module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Path(path) = expression.kind() else {
                return None;
            };
            (path.as_resolved().and_then(|path| path.lexical_name()) == Some("callback"))
                .then_some(owner)
        })
        .expect("callback path");
    let function_type = TypeKind::function([TypeKind::I64], TypeKind::I64)
        .prepare_effects(
            &crate::types::GenericScope::default(),
            &mut crate::types::UnmeteredTypeProjection,
        )
        .unwrap();
    let independent_checked = PreparedResolvedExpression::value(
        function_type.clone(),
        CheckedTypeSelection::Inferred,
        EffectSet::new(),
        CheckedExpressionResolution::Value(CheckedValueResolution::Local(independent_local)),
    );
    let independent_facts = BTreeMap::from([(independent_expression, independent_checked.into())]);
    let independent = crate::callable::prepare_function_value_origin_query(
        Arc::clone(&independent_topology),
        independent_module,
        independent_expression,
        &independent_facts,
    )
    .expect("independent origin query");
    assert!(matches!(
        independent,
        crate::callable::PreparedFunctionValueOriginProgress::Ready(evidence)
            if matches!(
                evidence.producer(),
                crate::callable::PreparedFunctionValueOriginProducer::Lexical { .. }
                    | crate::callable::PreparedFunctionValueOriginProducer::IndependentExpression {
                        ..
                    }
            )
    ));

    let cycle_fixture =
        crate::final_analysis::tests::fixture("fn caller() { let x = x; x(1i64); }\n", None);
    let cycle_module = cycle_fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let cycle_topology = cycle_fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .accept_symbol_generation(&cycle_fixture.symbols)
        .expect("accepted HIR generation")
        .into_evaluation_topology()
        .expect("evaluation topology");
    let cycle_local = cycle_module
        .locals()
        .find_map(|(owner, local)| (local.name().as_str() == "x").then_some(owner))
        .expect("cycle local");
    let cycle_expression = cycle_module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Path(path) = expression.kind() else {
                return None;
            };
            (path.as_resolved().and_then(|path| path.lexical_name()) == Some("x")).then_some(owner)
        })
        .expect("cycle path");
    let cycle_checked = PreparedResolvedExpression::value(
        function_type,
        CheckedTypeSelection::Inferred,
        EffectSet::new(),
        CheckedExpressionResolution::Value(CheckedValueResolution::Local(cycle_local)),
    );
    let cycle_checked: PreparedExpressionFact = cycle_checked.into();
    let cycle_facts = BTreeMap::from([(cycle_expression, cycle_checked.clone())]);
    let progress = crate::callable::prepare_function_value_origin_query(
        Arc::clone(&cycle_topology),
        cycle_module,
        cycle_expression,
        &cycle_facts,
    )
    .expect("cycle query begins with a checked path");
    let crate::callable::PreparedFunctionValueOriginProgress::Need(need) = progress else {
        panic!("cycle query must request the direct initializer fact");
    };
    let error = match need.resume(cycle_expression, &cycle_checked, cycle_module) {
        Ok(_) => panic!("revisiting the same local must be a typed cycle"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        crate::callable::PreparedFunctionValueOriginQueryError::Cycle
    ));
}

#[test]
fn lexical_function_parameter_issues_top_level_prepared_identity() {
    let fixture = crate::final_analysis::tests::fixture(
        "fn caller(callback: (i64) -> i64 effects {}) { callback(1i64); }\n",
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    analyzer
        .analyze_staged(NoPreparedStatementMutation)
        .expect("lexical function call");
    let selected = analyzer
        .facts
        .calls()
        .values()
        .find_map(|call| call.selected_application())
        .map(|application| application.core().candidates().selected())
        .expect("selected lexical candidate");
    assert!(matches!(
        selected.base().authority().stable(),
        crate::callable::ResolvedCallableStableIdentity::Lexical(_)
    ));
}

#[test]
fn evaluator_records_implicit_and_explicit_capture_modes_on_terminal_facts() {
    let fixture = crate::final_analysis::tests::fixture(
        concat!(
            "fn caller() {\n",
            "    let mut outer = 1i64;\n",
            "    let implicit_read = _ + outer;\n",
            "    result { outer; outer = _; () };\n",
            "    let explicit_read = || { outer };\n",
            "    let explicit_write = || { outer; outer = 2i64; () };\n",
            "}\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .expect("analyzer");
    analyzer.resolve_region_types(None).expect("resolved types");
    analyzer
        .prepare_callable_analysis()
        .expect("checked callables");
    analyzer
        .seed_local_types(&analyzer.published_expression_context(), None)
        .expect("seeded locals");
    analyzer
        .infer_statement_bindings()
        .expect("inferred statement bindings");
    assert!(
        analyzer
            .topology
            .modules()
            .iter()
            .flat_map(|module| module.expression_uses().rows())
            .any(|row| row.capture_access() == arcweft_lang_hir::scope::CaptureAccess::Reassign),
        "typed statement target must be classified as Reassign"
    );
    let implicit_write = analyzer
        .modules
        .values()
        .flat_map(|module| module.expressions())
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::ComputationBlock(_)).then_some(owner)
        })
        .expect("implicit reassign producer");
    let context = analyzer.published_expression_context();
    analyzer
        .evaluate_expression(
            &context,
            implicit_write,
            Some(&TypeKind::function_with_canonical_effects(
                [TypeKind::I64],
                TypeKind::Result {
                    ok: Box::new(TypeKind::Unit),
                    error: Box::new(TypeKind::Never),
                },
                crate::effect_row::EffectRow::unknown(),
            )),
        )
        .expect("contextual implicit reassign producer");

    let mut implicit_by_callable = BTreeMap::new();
    let mut explicit = Vec::new();
    for checked in analyzer.facts.expressions().values() {
        match checked {
            PreparedExpressionFact::OwnerBound(prepared) => {
                assert!(matches!(
                    prepared.resolution(),
                    PreparedOwnerBoundResolution::ImplicitCallable(_)
                        | PreparedOwnerBoundResolution::ImplicitParameter(_)
                ));
            }
            PreparedExpressionFact::Resolved(checked) => match checked.resolution() {
                CheckedExpressionResolution::Closure(closure) => {
                    assert!(Arc::ptr_eq(closure.topology(), &analyzer.topology));
                    let [capture] = closure.captures() else {
                        continue;
                    };
                    explicit.push(capture.mode());
                }
                _ => {}
            },
            _ => {}
        }
    }
    for (callable, expression) in analyzer.facts.pending_implicit_capture_uses().keys() {
        let access = analyzer
            .topology
            .module(callable.module())
            .and_then(|module| module.expression_uses().row(expression.expression_owner()?))
            .expect("pending implicit capture topology row")
            .capture_access();
        implicit_by_callable
            .entry(*callable)
            .and_modify(|mode| {
                if access == arcweft_lang_hir::scope::CaptureAccess::Reassign {
                    *mode = access;
                }
            })
            .or_insert(access);
    }
    let mut implicit = implicit_by_callable.into_values().collect::<Vec<_>>();
    implicit.sort();
    explicit.sort();
    let expected = vec![
        arcweft_lang_hir::scope::CaptureAccess::Read,
        arcweft_lang_hir::scope::CaptureAccess::Reassign,
    ];
    assert_eq!(implicit, expected);
    assert_eq!(explicit, expected);
}

#[test]
fn function_value_origin_retains_terminal_captures_through_aliases() {
    for (source, mode) in [
        (
            "fn caller() { let outer = 1i64; let producer = || -> i64 { outer }; let alias = producer; alias(); }\n",
            arcweft_lang_hir::scope::CaptureAccess::Read,
        ),
        (
            "fn caller() { let mut outer = 1i64; let producer: (i64) -> Result<Unit, Never> = result { outer; outer = _; () }; let alias = producer; alias(2i64); }\n",
            arcweft_lang_hir::scope::CaptureAccess::Reassign,
        ),
    ] {
        let fixture = crate::final_analysis::tests::fixture(source, None);
        let module = fixture
            .project
            .analysis_view()
            .expect("executable HIR")
            .module(&CanonicalModulePath::crate_root())
            .expect("root module");
        let outer = module
            .locals()
            .find_map(|(id, local)| (local.name().as_str() == "outer").then_some(id))
            .expect("outer local");
        let alias_use = module
            .expressions()
            .find_map(|(id, expression)| {
                let HirExprKind::Path(path) = expression.kind() else {
                    return None;
                };
                (path.as_resolved().and_then(|path| path.lexical_name()) == Some("alias"))
                    .then_some(id)
            })
            .expect("alias use");
        let cancellation = AtomicBool::new(false);
        let mut analyzer = Analyzer::new(
            fixture.project.analysis_view().expect("executable HIR"),
            &fixture.symbols,
            FinalSemanticCatalogs::production(&fixture.registered),
            FinalSemanticAnalysisControl::new(&cancellation),
        )
        .expect("analyzer");
        analyzer.resolve_region_types(None).expect("resolved types");
        analyzer
            .prepare_callable_analysis()
            .expect("checked callables");
        analyzer
            .seed_local_types(&analyzer.published_expression_context(), None)
            .expect("seeded locals");
        analyzer
            .infer_statement_bindings()
            .expect("inferred statement bindings");
        analyzer
            .validate_callable_body_results()
            .expect("validated callable results");
        analyzer
            .analyze_all_expressions()
            .expect("analyzed expression facts");
        let producer = analyzer
            .facts
            .expressions()
            .iter()
            .find_map(|(owner, checked)| {
                (matches!(
                    checked.checked_resolution(),
                    Some(
                        CheckedExpressionResolution::Closure(_)
                            | CheckedExpressionResolution::ImplicitCallable(_)
                    )
                ) || matches!(
                    checked,
                    PreparedExpressionFact::OwnerBound(prepared)
                        if matches!(
                            prepared.resolution(),
                            PreparedOwnerBoundResolution::ImplicitCallable(_)
                        )
                ))
                .then_some(*owner)
            })
            .expect("terminal function-value producer");
        let producer_is_prepared = matches!(
            analyzer.facts.expressions().get(&producer),
            Some(PreparedExpressionFact::OwnerBound(_))
        );
        let mut progress =
            crate::callable::prepare_function_value_origin_query_with_pending_captures(
                Arc::clone(&analyzer.topology),
                module,
                alias_use,
                analyzer.facts.expressions().get(&alias_use),
                analyzer
                    .pending_capture_identity_rows()
                    .expect("pending capture identity rows"),
                crate::callable::PreparedFunctionValueOriginPurpose::Selection,
            )
            .expect("origin query");
        let evidence = loop {
            match progress {
                crate::callable::PreparedFunctionValueOriginProgress::Ready(evidence) => {
                    break evidence;
                }
                crate::callable::PreparedFunctionValueOriginProgress::Need(need) => {
                    let owner = need.expression();
                    progress = need
                        .resume(
                            owner,
                            analyzer
                                .facts
                                .expressions()
                                .get(&owner)
                                .expect("queried fact"),
                            module,
                        )
                        .expect("resume origin query");
                }
                crate::callable::PreparedFunctionValueOriginProgress::CheckBinding(need) => {
                    let local = need.local();
                    let initializer = need.initializer();
                    progress = need
                        .resume(
                            module,
                            (local, &analyzer.facts.locals()[&local]),
                            (initializer, &analyzer.facts.expressions()[&initializer]),
                        )
                        .expect("resume with the validated capture alias binding");
                }
            }
        };
        assert_eq!(evidence.captures().len(), 1);
        assert_eq!(evidence.captures()[0].local(), outer);
        assert_eq!(evidence.captures()[0].mode(), mode);
        assert!(matches!(
            evidence.producer(),
            crate::callable::PreparedFunctionValueOriginProducer::IndependentExpression {
                producer: actual
            } if *actual == producer
        ));

        // The implicit callable is deliberately still owner-bound in this
        // pre-seal analyzer fixture. Foreign-topology and producer-mismatch
        // authority checks apply to the final closure row; the callable's
        // accepted identity is issued only by the later atomic owner seal.
        if producer_is_prepared {
            continue;
        }

        let foreign_topology = fixture
            .project
            .analysis_view()
            .expect("executable HIR")
            .accept_symbol_generation(&fixture.symbols)
            .expect("accepted HIR generation")
            .into_evaluation_topology()
            .expect("foreign allocation");
        assert!(!Arc::ptr_eq(&foreign_topology, &analyzer.topology));
        let mut foreign_progress = crate::callable::prepare_function_value_origin_query(
            foreign_topology,
            module,
            alias_use,
            analyzer.facts.expressions(),
        )
        .expect("foreign query starts before terminal fact");
        loop {
            let result = match foreign_progress {
                crate::callable::PreparedFunctionValueOriginProgress::Need(need) => {
                    let owner = need.expression();
                    need.resume(
                        owner,
                        analyzer
                            .facts
                            .expressions()
                            .get(&owner)
                            .expect("foreign query owner fact"),
                        module,
                    )
                }
                crate::callable::PreparedFunctionValueOriginProgress::CheckBinding(need) => {
                    let local = need.local();
                    let initializer = need.initializer();
                    need.resume(
                        module,
                        (local, &analyzer.facts.locals()[&local]),
                        (initializer, &analyzer.facts.expressions()[&initializer]),
                    )
                }
                crate::callable::PreparedFunctionValueOriginProgress::Ready(_) => {
                    panic!("foreign topology query unexpectedly succeeded")
                }
            };
            match result {
                Err(
                    crate::callable::PreparedFunctionValueOriginQueryError::CaptureTopologyMismatch(
                        crate::final_analysis::CheckedCaptureAuthorityViolation::TopologyMismatch,
                    ),
                ) => break,
                Err(error) => {
                    panic!("unexpected foreign topology result: {error:?}")
                }
                Ok(progress) => foreign_progress = progress,
            }
        }

        let wrong_producer = module
            .expressions()
            .find_map(|(owner, expression)| {
                (owner != producer && matches!(expression.kind(), HirExprKind::Literal(_)))
                    .then_some(owner)
            })
            .expect("independent wrong producer");
        let terminal = analyzer
            .facts
            .expressions()
            .get(&producer)
            .expect("terminal checked fact")
            .clone();
        assert!(matches!(
            crate::callable::prepare_function_value_origin_query(
                Arc::clone(&analyzer.topology),
                module,
                wrong_producer,
                &BTreeMap::from([(wrong_producer, terminal)]),
            ),
            Err(
                crate::callable::PreparedFunctionValueOriginQueryError::CaptureProducerMismatch(
                    crate::final_analysis::CheckedCaptureAuthorityViolation::ProducerMismatch {
                        expected,
                        actual,
                    }
                )
            ) if expected == wrong_producer && actual == producer
        ));
    }
}

#[test]
fn failed_implicit_branch_synthesis_restores_scope_before_contextual_recheck() {
    let fixture = crate::final_analysis::tests::fixture(
        "fn root() { let callback = if _ { [] } else { [] }; }\n",
        None,
    );
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project.module(&CanonicalModulePath::crate_root()).unwrap();
    let (owner, condition) = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::If(conditional) = expression.kind() else {
                return None;
            };
            Some((owner, conditional.condition()))
        })
        .expect("implicit callable control body");
    let cancellation = AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        project,
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .unwrap();
    analyzer.resolve_region_types(None).expect("resolved types");
    analyzer
        .prepare_callable_analysis()
        .expect("checked callables");
    let context = analyzer.published_expression_context();
    let initial_facts = analyzer.facts.expressions().clone();
    assert!(matches!(
        analyzer.evaluate_expression(&context, owner, None),
        Err(AnalyzerExpressionError::Rejected(_))
    ));
    assert!(analyzer.implicit_callable_stack.is_empty());
    assert_eq!(analyzer.facts.expressions(), &initial_facts);
    let result = TypeKind::Vec(Box::new(TypeKind::I64));
    let effects = crate::effect_row::EffectRow::closed(EffectSet::new());
    let incompatible =
        TypeKind::function_with_canonical_effects([TypeKind::I64], result.clone(), effects.clone());
    let rejected = analyzer
        .evaluate_expression(&context, owner, Some(&incompatible))
        .expect_err("the condition requires a Bool placeholder inside the implicit scope");
    let AnalyzerExpressionError::Rejected(
        super::expression_error::AnalyzerExpressionRejection::TypeMismatch(mismatch),
    ) = rejected
    else {
        panic!("the placeholder must report its conflicting types: {rejected:?}");
    };
    assert_eq!(mismatch.expected, "bool");
    assert_eq!(mismatch.actual, "i64");
    assert_eq!(
        mismatch.at,
        super::statements::expression_span(module, condition).unwrap()
    );
    assert!(analyzer.implicit_callable_stack.is_empty());
    assert_eq!(analyzer.facts.expressions(), &initial_facts);
    let expected = TypeKind::function_with_canonical_effects([TypeKind::Bool], result, effects);
    let checked = analyzer
        .evaluate_expression(&context, owner, Some(&expected))
        .expect("the same source can be checked with its real function context");
    assert_eq!(checked.value_type(), Some(&expected));
    assert_eq!(
        analyzer
            .facts
            .expressions()
            .get(&condition)
            .and_then(PreparedExpressionFact::implicit_parameter_owner),
        Some(owner)
    );
    assert!(analyzer.implicit_callable_stack.is_empty());
}
