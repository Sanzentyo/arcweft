use super::*;
use crate::final_analysis::{CheckedCallableBoundary, CheckedFunctionSiteBoundary};

#[test]
fn try_uses_the_exact_impl_method_as_its_boundary() {
    let world = super::fixture(
        r#"
struct Stored { value: Result<i64, String> }
pub trait ReadStored {
    fn first(self) -> Result<i64, String>
    fn read(self) -> Result<i64, String>
}
impl ReadStored for Stored {
    fn first(self) -> Result<i64, String> { Ok(0i64) }
    fn read(self) -> Result<i64, String> { Ok(try self.value) }
}
"#,
        None,
    );
    let report = super::analyze(&world).expect("Try in an impl method");
    let expected = world
        .symbols
        .callable_symbols()
        .find(|symbol| {
            matches!(
                symbol.source_owner(),
                arcweft_lang_hir::source_index::HirCallableSourceOwner::ImplFunction { member: 1 }
            )
        })
        .expect("second impl method");
    let tried = report
        .expressions()
        .find_map(|(_, fact)| {
            let CheckedExpressionResolution::Try(tried) = fact.resolution() else {
                return None;
            };
            Some(tried)
        })
        .expect("checked Try");
    let crate::final_analysis::CheckedTryBoundaryOwner::Callable(
        CheckedCallableBoundary::Declaration(boundary),
    ) = tried.boundary().owner()
    else {
        panic!("Try must retain the declaration that owns its method body");
    };
    assert_eq!(boundary.declaration(), expected.declaration());
}

#[test]
fn return_targets_the_callable_frame_through_a_carrier_block() {
    let world = super::fixture(
        "fn root() -> i64 { let unused = result { return 7i64; 0i64 }; return 9i64 }",
        None,
    );
    let report = super::analyze(&world).unwrap();
    let targets = report
        .statements()
        .filter_map(|(_, statement)| match statement.payload() {
            CheckedStatementPayload::ControlTransfer(target) => target.return_target(),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [
        CheckedCallableBoundary::Declaration(inner),
        CheckedCallableBoundary::Declaration(outer),
    ] = targets.as_slice()
    else {
        panic!("both returns belong to the function, including the return inside Result")
    };
    assert_eq!(inner, outer);
}

#[test]
fn closure_return_keeps_its_frame_and_declared_result() {
    let world = super::fixture(
        "flow root() -> i64 { let callback = || -> String { return \"inner\" }; return 9i64 }",
        None,
    );
    let report = super::analyze(&world).unwrap();
    let target = report
        .statements()
        .find_map(|(_, statement)| match statement.payload() {
            CheckedStatementPayload::ControlTransfer(target) => match target.return_target() {
                Some(CheckedCallableBoundary::FunctionSite(
                    CheckedFunctionSiteBoundary::Explicit(site),
                )) => Some(site),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    let closure = report.expression(target.lookup_owner()).unwrap();
    let Some(TypeKind::Function { return_type, .. }) = closure.value_type() else {
        panic!("the closure has complete callable value evidence")
    };
    assert_eq!(return_type.as_ref(), &TypeKind::String);
    assert!(
        report
            .calls()
            .all(|(_, call)| call.selected_application().is_some())
    );
}

#[test]
fn implicit_body_return_uses_the_selected_callable_identity() {
    let world = super::fixture(
        "fn root() -> i64 { let callback: (i64) -> i64 = { return _; 0i64 }; return 9i64 }",
        None,
    );
    let report = super::analyze(&world).unwrap();
    let (owner, callable) = report
        .expressions()
        .find_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::ImplicitCallable(callable) => Some((owner, callable)),
            _ => None,
        })
        .unwrap();
    let target = report
        .statements()
        .find_map(|(_, statement)| match statement.payload() {
            CheckedStatementPayload::ControlTransfer(target) => match target.return_target() {
                Some(CheckedCallableBoundary::FunctionSite(
                    CheckedFunctionSiteBoundary::Implicit { site, callable },
                )) => Some((site, callable)),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    assert_eq!(target.0.lookup_owner(), owner);
    assert_eq!(*target.1, callable.identity());
    assert_eq!(callable.result(), &TypeKind::I64);
    assert_eq!(
        input_abi(&report, &world, owner).unwrap().control(),
        crate::final_analysis::CheckedExecutableControlRole::ExpressionCompatible
    );
    assert_eq!(
        report.callable_body_control(owner),
        Some(crate::final_analysis::CheckedExecutableControlRole::FlowRequired)
    );
}

#[test]
fn returning_an_implicit_callable_value_does_not_invoke_it() {
    let world = super::fixture("fn root() -> (i64) -> i64 { return _ + 1i64 }", None);
    let report = super::analyze(&world).unwrap();
    assert!(report.expressions().any(|(_, expression)| matches!(
        expression.resolution(),
        CheckedExpressionResolution::ImplicitCallable(_)
    )));
    let statements = report.statements().collect::<Vec<_>>();
    let [(_, statement)] = statements.as_slice() else {
        panic!("one Return statement")
    };
    let CheckedStatementPayload::ControlTransfer(target) = statement.payload() else {
        panic!("Return has its selected frame")
    };
    assert!(matches!(
        target.return_target(),
        Some(CheckedCallableBoundary::Declaration(_))
    ));
}

#[test]
fn nested_return_rejects_a_value_of_the_wrong_type() {
    let world = super::fixture(
        "fn root() -> i64 { let unused = { return true; 0i64 }; 9i64 }",
        None,
    );
    assert!(
        matches!(super::analyze(&world), Err(FinalSemanticAnalysisError::ReturnValueTypeMismatch {
        expected, actual, ..
    }) if expected.as_ref() == &TypeKind::I64 && actual.as_ref() == &TypeKind::Bool)
    );
}

#[test]
fn thread_results_and_returns_belong_to_their_original_child_frames() {
    let world = super::fixture(
        "fn root() -> ThreadHandle<i64> effects { control.spawn } { thread { thread nested { return \"child\" }; let callback = || { return true }; return 7i64 } }",
        None,
    );
    let report = super::analyze(&world).unwrap();
    let results = report
        .expressions()
        .filter(|&(_, expression)| {
            matches!(
                expression.resolution(),
                CheckedExpressionResolution::Thread(_)
            )
        })
        .map(|(_, expression)| expression.value_type().unwrap().clone())
        .collect::<Vec<_>>();
    let expected = [
        TypeKind::ThreadHandle(Box::new(TypeKind::I64)),
        TypeKind::ThreadHandle(Box::new(TypeKind::String)),
    ];
    assert_eq!(results.len(), expected.len());
    assert!(expected.iter().all(|ty| results.contains(ty)));
    let targets = report
        .statements()
        .filter_map(|(_, statement)| match statement.payload() {
            CheckedStatementPayload::ControlTransfer(target) => target.return_target(),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        targets
            .iter()
            .filter(|target| matches!(target, CheckedCallableBoundary::Thread(_)))
            .count(),
        2
    );
    assert_eq!(
        targets
            .iter()
            .filter(|target| matches!(target, CheckedCallableBoundary::FunctionSite(_)))
            .count(),
        1
    );
}

#[test]
fn thread_joins_distinct_prepared_callbacks_at_effect_closure() {
    let world = super::fixture(
        r#"fn left(value: i64) -> i64 { value }
fn right(value: i64) -> i64 { value }
fn root(pick: bool) -> ThreadHandle<(i64) -> i64 effects {}> effects { control.spawn } {
    thread { if pick { return left }; return right }
}"#,
        None,
    );
    let report = super::analyze(&world).unwrap();
    let expected = TypeKind::function_with_effects(
        [TypeKind::I64],
        TypeKind::I64,
        crate::effect_row::EffectRow::closed(crate::effects::EffectSet::new()),
    );
    let checked = report
        .expressions()
        .find_map(|(_, expression)| {
            let CheckedExpressionResolution::Thread(thread) = expression.resolution() else {
                return None;
            };
            Some((expression.value_type(), thread.result()))
        })
        .expect("checked child thread");
    assert_eq!(checked.1, &expected);
    assert_eq!(checked.0, Some(&TypeKind::ThreadHandle(Box::new(expected))));
}

#[test]
fn contextual_thread_result_types_its_return_literal_before_publication() {
    let world = super::fixture(
        "fn root() -> ThreadHandle<i32> effects { control.spawn } { thread { return 7 } }",
        None,
    );
    let report = super::analyze(&world).unwrap();
    assert!(report.expressions().any(|(_, expression)| {
        matches!(
            expression.resolution(),
            CheckedExpressionResolution::Thread(_)
        ) && expression.value_type() == Some(&TypeKind::ThreadHandle(Box::new(TypeKind::I32)))
    }));
}

#[test]
fn thread_fallthrough_contributes_unit_and_cannot_satisfy_a_non_unit_result() {
    let world = super::fixture(
        "fn root(flag: bool) -> ThreadHandle<i64> effects { control.spawn } { thread { if flag { return 7i64 } } }",
        None,
    );
    assert!(super::analyze(&world).is_err());
    let world = super::fixture(
        "fn root() -> ThreadHandle<Unit> effects { control.spawn } { thread {} }",
        None,
    );
    let report = super::analyze(&world).unwrap();
    assert!(report.expressions().any(|(_, expression)| {
        matches!(
            expression.resolution(),
            CheckedExpressionResolution::Thread(_)
        ) && expression.value_type() == Some(&TypeKind::ThreadHandle(Box::new(TypeKind::Unit)))
    }));
}

#[test]
fn try_inside_thread_propagates_to_the_child_result() {
    let world = super::fixture(
        "fn read() -> Result<i64, String> { Ok(7i64) }\nfn root() -> ThreadHandle<Result<i64, String>> effects { control.spawn } { thread { let value = try read(); return Ok(value) } }",
        None,
    );
    let report = super::analyze(&world).unwrap();
    assert!(report.expressions().any(|(_, expression)| matches!(
        expression.resolution(),
        CheckedExpressionResolution::Try(tried) if matches!(tried.boundary().owner(), CheckedTryBoundaryOwner::Callable(CheckedCallableBoundary::Thread(_)))
    )));
}
