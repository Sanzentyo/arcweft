use std::{collections::BTreeMap, convert::Infallible, sync::atomic::AtomicBool};

use crate::{
    callable::{CallableGroupIndex, CallableSignatureSchema, PRODUCTION_CALLABLE_LIMITS},
    effect_row::{
        DecisionControl, DecisionWork, EffectConstraintEligibility, EffectConstraintVariable,
        EffectFormula, EffectPredicate, EffectRow,
        prepared::{PreparedEffectGraph, PreparedEffectRelation, PreparedEffectRow},
    },
    effects::EffectSet,
    types::{
        DetachedGenericOwnerId, GenericBinder, GenericEffectParameterId, GenericEffectReference,
        GenericParameterOwnerId, GenericScope, GenericTypeParameterId, TypeKind,
        TypeProjectionControl, TypeProjectionNodeKind,
    },
};

use super::super::{
    NoConstraintClient, TypeConstraintEffectScope, TypeConstraintError,
    TypeConstraintParameterScope, TypeConstraintProjectionClosure, TypeConstraintRejection,
    context::{LocalConstraintAccounting, TypeConstraintContext, TypeConstraintLimits},
    transaction::TypeConstraintTransaction,
};
use super::TypeConstraintSolution;

struct Decisions;

impl DecisionControl for Decisions {
    type Error = Infallible;
    fn charge(&mut self, _: DecisionWork) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn subset(reference: GenericEffectReference, labels: &[&str]) -> EffectPredicate {
    EffectFormula::literal(EffectSet::new(), Some(reference))
        .subset(
            &EffectFormula::literal(
                EffectSet::from_labels(labels.iter().copied()).unwrap(),
                None,
            ),
            &mut Decisions,
        )
        .unwrap()
}

fn scheme() -> TypeKind {
    let binder = GenericBinder::new(0, 0, 1);
    let scope = GenericScope::default().with_binder(binder);
    TypeKind::function_with_contract(
        binder,
        subset(scope.bound_effect(0, 0).unwrap(), &["fs.read"]),
        [],
        TypeKind::Unit,
        EffectRow::closed(EffectSet::new()),
    )
}

type Context<'a> = TypeConstraintContext<'a, LocalConstraintAccounting<'a>, NoConstraintClient>;

fn context(cancellation: &AtomicBool) -> Context<'_> {
    Context::with_accounting(LocalConstraintAccounting::new(
        TypeConstraintLimits::new(65_536, 32_768, 1024, 1024),
        cancellation,
    ))
}

fn parameters(
    binder: GenericBinder,
    reference: GenericEffectReference,
    role: EffectConstraintEligibility,
    predicate: EffectPredicate,
) -> TypeConstraintParameterScope {
    TypeConstraintParameterScope::seal_call_scope(
        binder,
        [],
        [],
        TypeConstraintEffectScope::seal_call_scope_with_predicate(
            [EffectConstraintVariable::new(reference, role)],
            [],
            crate::effect_row::prepared::PreparedEffectPredicate::Canonical(predicate),
        )
        .unwrap(),
        [],
        [],
    )
    .unwrap()
}

#[test]
fn function_predicate_is_part_of_type_identity_rigid_compatibility_and_schema_inventory() {
    let restricted = scheme();
    let mut unrestricted = restricted.clone();
    let TypeKind::Function { predicate, .. } = &mut unrestricted else {
        unreachable!()
    };
    *predicate = EffectPredicate::unconstrained();
    assert!(restricted.accepts(&restricted.clone()));
    assert!(!restricted.accepts(&unrestricted));
    assert!(!unrestricted.accepts(&restricted));
    assert_ne!(
        restricted.stable_ordering(&unrestricted),
        std::cmp::Ordering::Equal
    );
    assert_ne!(
        restricted.semantic_identity_digest().unwrap(),
        unrestricted.semantic_identity_digest().unwrap()
    );

    let signature =
        CallableSignatureSchema::for_function_value(&restricted, &PRODUCTION_CALLABLE_LIMITS)
            .unwrap();
    assert_eq!(
        signature.generic_inventory().effects().len(),
        1,
        "predicate-only slots remain owned"
    );
    let TypeKind::Function { predicate, .. } = &restricted else {
        unreachable!()
    };
    assert_eq!(signature.effect_predicate(), predicate);
    let projected = signature
        .declared_function_type_from_group(
            CallableGroupIndex::ZERO,
            &EffectRow::closed(EffectSet::new()),
        )
        .unwrap();
    let TypeKind::Function {
        predicate: projected,
        ..
    } = projected
    else {
        unreachable!()
    };
    assert_eq!(&projected, predicate);

    let wider = GenericScope::default().with_binder(GenericBinder::new(0, 0, 2));
    let mut malformed = restricted;
    let TypeKind::Function { predicate, .. } = &mut malformed else {
        unreachable!()
    };
    *predicate = subset(wider.bound_effect(0, 1).unwrap(), &["fs.read"]);
    assert!(malformed.semantic_identity_digest().is_err());
    assert!(
        CallableSignatureSchema::for_function_value(&malformed, &PRODUCTION_CALLABLE_LIMITS)
            .is_err()
    );
}

#[test]
fn freshly_opened_scheme_predicates_reject_forbidden_effects_without_mutating_the_source() {
    let source = scheme();
    let source_digest = source.semantic_identity_digest().unwrap();
    let signature =
        CallableSignatureSchema::for_function_value(&source, &PRODUCTION_CALLABLE_LIMITS).unwrap();
    let binder = signature.generic_inventory().template_binder();
    let predicate = signature.effect_predicate();
    let lexical = GenericScope::default().with_binder(binder);
    let reference = lexical.bound_effect(0, 0).unwrap();
    let cancellation = AtomicBool::new(false);
    let mut openings = Vec::new();
    for (labels, accepted) in [
        (&[][..], true),
        (&["fs.read"][..], true),
        (&["fs.write"][..], false),
    ] {
        let mut context = context(&cancellation);
        let mut graph = PreparedEffectGraph::default();
        let application = context
            .fixture_application_scope(
                (),
                parameters(
                    binder,
                    reference.clone(),
                    EffectConstraintEligibility::Bindable,
                    predicate.clone(),
                ),
                &mut graph,
            )
            .unwrap();
        let mut path = context.start_path(application, &mut graph).unwrap();
        let opening = path
            .root_scope()
            .parameters()
            .effect_reference(&reference)
            .unwrap();
        openings.push(opening.clone());
        let actual = EffectRow::closed(EffectSet::from_labels(labels.iter().copied()).unwrap());
        path.effects
            .ambient
            .constrain_relation(
                &mut graph,
                PreparedEffectRelation::AdmittedSubset,
                &PreparedEffectRow::Canonical(actual.clone()),
                &PreparedEffectRow::Canonical(EffectRow::open(EffectSet::new(), opening)),
                &mut context,
            )
            .unwrap();
        let effects = path.close_original_path_effects(&mut graph, &mut context);
        if accepted {
            let solution = TypeConstraintSolution::complete_application(
                &path,
                path.root_id(),
                &effects.unwrap(),
                graph.read(),
                &mut context,
            )
            .unwrap();
            let value = solution
                .apply_result_template(&TypeKind::function_with_effects(
                    [],
                    TypeKind::Unit,
                    EffectRow::open(EffectSet::new(), reference.clone()),
                ))
                .unwrap();
            let TypeKind::Function {
                binder,
                predicate,
                effects,
                ..
            } = value
            else {
                unreachable!()
            };
            assert!(binder.is_empty());
            assert!(predicate.is_unconstrained());
            assert_eq!(effects, actual);
        } else {
            assert!(matches!(
                effects,
                Err(TypeConstraintError::Rejected(
                    TypeConstraintRejection::EffectUnsatisfiable
                ))
            ));
        }
    }
    assert!(openings.windows(2).all(|pair| pair[0] != pair[1]));
    assert_eq!(source.semantic_identity_digest().unwrap(), source_digest);
}

#[test]
fn known_callback_predicates_distinguish_callable_digests_and_selected_call_candidates() {
    let reading = scheme();
    let mut writing = reading.clone();
    let TypeKind::Function {
        binder, predicate, ..
    } = &mut writing
    else {
        unreachable!()
    };
    *predicate = subset(
        GenericScope::default()
            .with_binder(*binder)
            .bound_effect(0, 0)
            .unwrap(),
        &["fs.write"],
    );
    let callbacks = [reading.clone(), writing];
    let signatures = callbacks
        .iter()
        .map(|callback| {
            CallableSignatureSchema::for_function_value(
                &TypeKind::function_with_effects(
                    [callback.clone()],
                    TypeKind::I64,
                    EffectRow::closed(EffectSet::new()),
                ),
                &PRODUCTION_CALLABLE_LIMITS,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    assert_ne!(
        signatures[0].semantic_digest(),
        signatures[1].semantic_digest()
    );

    let cancellation = AtomicBool::new(false);
    for (index, expected) in callbacks.iter().enumerate() {
        let mut context = context(&cancellation);
        let mut graph = PreparedEffectGraph::default();
        let application = context
            .fixture_application_scope((), TypeConstraintParameterScope::empty(), &mut graph)
            .unwrap();
        let path = context.start_path(application, &mut graph).unwrap();
        let scope = GenericScope::default();
        let expected = expected.prepare_effects(&scope, &mut context).unwrap();
        let actual = reading.prepare_effects(&scope, &mut context).unwrap();
        let expected = context.fixture_operand(expected);
        let actual = context.fixture_operand(actual);
        let paths = super::super::relate_selected_call(
            &mut graph,
            &expected.view(),
            &actual.view(),
            path,
            &mut context,
            super::super::ConstraintAcceptance::PatternAcceptsActual,
        )
        .unwrap();
        let [candidate] = paths.as_slice() else {
            panic!("expected one candidate pending effect closure");
        };
        let effects = candidate.close_original_path_effects(&mut graph, &mut context);
        if index == 0 {
            effects.expect("the matching callback predicate and row admit the candidate");
        } else {
            assert!(matches!(
                effects,
                Err(TypeConstraintError::Rejected(
                    TypeConstraintRejection::EffectUnsatisfiable
                ))
            ));
        }
    }
}

#[test]
fn returned_scheme_fuses_residual_and_local_predicates_in_templates_and_completed_projections() {
    let external = GenericEffectReference::Free(GenericEffectParameterId::new(
        GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(87_531)),
        0,
    ));
    let cancellation = AtomicBool::new(false);
    let mut context = context(&cancellation);
    let mut graph = PreparedEffectGraph::default();
    let mut transaction = TypeConstraintTransaction::initialize_fixture(
        &mut context,
        &mut graph,
        (),
        parameters(
            GenericBinder::EMPTY,
            external.clone(),
            EffectConstraintEligibility::FutureEligible,
            subset(external.clone(), &["fs.read"]),
        ),
        None,
    )
    .unwrap();
    let own = GenericBinder::new(0, 0, 1);
    let local = GenericScope::default().with_binder(own);
    let template = TypeKind::function_with_contract(
        own,
        subset(local.bound_effect(0, 0).unwrap(), &["ui.write"]),
        [TypeKind::function_with_effects(
            [],
            TypeKind::Unit,
            EffectRow::open(EffectSet::new(), external),
        )],
        TypeKind::Unit,
        EffectRow::open(EffectSet::new(), local.bound_effect(0, 0).unwrap()),
    );
    let prepared = template
        .prepare_effects(&GenericScope::default(), &mut context)
        .unwrap();
    transaction.request_projection(
        &mut context,
        &mut graph,
        (),
        &prepared,
        TypeConstraintProjectionClosure::AllowFutureEligible,
    );
    let completed = transaction
        .finish(&mut context, &mut graph, |_, _, _| Ok(true))
        .expect("the prefix must retain the residual effect predicate");
    let application = completed.component.selected();
    let solution = application.solution();
    let result = solution.apply_result_template(&template).unwrap();
    let merged = GenericScope::default().with_binder(GenericBinder::new(0, 0, 2));
    let expected = subset(merged.bound_effect(0, 0).unwrap(), &["fs.read"])
        .and(
            &subset(merged.bound_effect(0, 1).unwrap(), &["ui.write"]),
            &mut Decisions,
        )
        .unwrap();
    let TypeKind::Function {
        binder, predicate, ..
    } = &result
    else {
        unreachable!()
    };
    assert_eq!(*binder, GenericBinder::new(0, 0, 2));
    assert_eq!(predicate, &expected);
    assert!(result.semantic_identity_digest().is_ok());

    let [projection] = application.projections() else {
        panic!("the original projection is retained");
    };
    assert_eq!(projection.to_quantified_type().unwrap(), result);
}

#[test]
fn function_scheme_use_declaration_closure_preserves_nested_binders_and_predicates() {
    use crate::types::{
        ArrayLength, GenericConstParameterId, GenericConstReference, GenericTypeReference,
    };
    let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(87_539));
    let ty = GenericTypeReference::Free(GenericTypeParameterId::new(owner.clone(), 0));
    let length = GenericConstReference::Free(GenericConstParameterId::new(owner.clone(), 0));
    let effect = GenericEffectReference::Free(GenericEffectParameterId::new(owner, 0));
    let binder = GenericBinder::new(1, 1, 1);
    let local = GenericScope::default().with_binder(binder);
    let nested_parameter = TypeKind::Array {
        item: Box::new(TypeKind::GenericParam(local.bound_type(0, 0).unwrap())),
        len: ArrayLength::Generic(local.bound_const(0, 0).unwrap()),
    };
    let predicate = subset(local.bound_effect(0, 0).unwrap(), &["ui.write"]);
    let source = TypeKind::function_with_contract(
        GenericBinder::EMPTY,
        subset(effect.clone(), &["fs.read"]),
        [TypeKind::GenericParam(ty.clone())],
        TypeKind::function_with_contract(
            binder,
            predicate.clone(),
            [nested_parameter.clone()],
            TypeKind::Array {
                item: Box::new(TypeKind::GenericParam(ty.clone())),
                len: ArrayLength::Generic(length.clone()),
            },
            EffectRow::open(EffectSet::new(), effect.clone()),
        ),
        EffectRow::closed(EffectSet::new()),
    );
    let closed = crate::types::GenericDeclarationBinder::new(
        GenericScope::default(),
        Box::new([ty]),
        Box::new([length]),
        Box::new([effect]),
    )
    .unwrap()
    .quantify_function_with_control(&source, &mut crate::types::UnmeteredTypeProjection)
    .unwrap();
    let nested = local.with_binder(binder);
    let expected = TypeKind::function_with_contract(
        binder,
        subset(local.bound_effect(0, 0).unwrap(), &["fs.read"]),
        [TypeKind::GenericParam(local.bound_type(0, 0).unwrap())],
        TypeKind::function_with_contract(
            binder,
            predicate,
            [nested_parameter],
            TypeKind::Array {
                item: Box::new(TypeKind::GenericParam(nested.bound_type(1, 0).unwrap())),
                len: ArrayLength::Generic(nested.bound_const(1, 0).unwrap()),
            },
            EffectRow::open(EffectSet::new(), nested.bound_effect(1, 0).unwrap()),
        ),
        EffectRow::closed(EffectSet::new()),
    );
    assert_eq!(closed, expected);
    assert!(closed.semantic_identity_digest().is_ok());
    assert!(
        source.semantic_identity_digest().is_ok(),
        "the declaration source is unchanged"
    );
}

#[derive(Debug, thiserror::Error)]
#[error("predicate projection budget exhausted")]
struct Stop;

struct ProjectionBudget(usize);

impl TypeProjectionControl for ProjectionBudget {
    type Error = Stop;
    fn check(&mut self) -> Result<(), Stop> {
        Ok(())
    }
    fn visit_node(&mut self, _: TypeProjectionNodeKind, _: u64) -> Result<(), Stop> {
        self.0 = self.0.checked_sub(1).ok_or(Stop)?;
        Ok(())
    }
    fn visit_binding(&mut self) -> Result<(), Stop> {
        Ok(())
    }
}

#[test]
fn predicate_binders_survive_known_scheme_substitution_and_bounded_copy() {
    let replacement = scheme();
    let parameter = GenericTypeParameterId::new(
        GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(87_532)),
        0,
    );
    let owner = GenericBinder::new(0, 0, 1);
    let outer = GenericScope::default().with_binder(owner);
    let template = TypeKind::function_with_binder(
        owner,
        [TypeKind::generic_parameter(parameter.clone())],
        TypeKind::Unit,
        EffectRow::open(EffectSet::new(), outer.bound_effect(0, 0).unwrap()),
    );
    let bindings = BTreeMap::from([(&parameter, &replacement)]);
    let mut budget = ProjectionBudget(65_536);
    let projected = template
        .instantiate_type_parameters_with_control(&bindings, &GenericScope::default(), &mut budget)
        .unwrap();
    let TypeKind::Function { params, .. } = &projected else {
        unreachable!()
    };
    assert_eq!(params, std::slice::from_ref(&replacement));
    assert!(projected.semantic_identity_digest().is_ok());
    for budget in 0..65_536 - budget.0 {
        assert!(
            template
                .instantiate_type_parameters_with_control(
                    &bindings,
                    &GenericScope::default(),
                    &mut ProjectionBudget(budget)
                )
                .is_err()
        );
    }
    assert_eq!(replacement, scheme());
}

#[test]
fn scoped_nominal_replacements_lift_all_namespaces_past_a_local_function_binder() {
    use crate::types::ArrayLength;
    let caller = GenericScope::default().with_binder(GenericBinder::new(1, 1, 1));
    let local_binder = GenericBinder::new(0, 0, 1);
    let nested = caller.with_binder(local_binder);
    let parameter = GenericTypeParameterId::new(
        GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(87_533)),
        0,
    );
    let replacement = TypeKind::Tuple(vec![
        TypeKind::GenericParam(caller.bound_type(0, 0).unwrap()),
        TypeKind::Array {
            item: Box::new(TypeKind::I64),
            len: ArrayLength::Generic(caller.bound_const(0, 0).unwrap()),
        },
        TypeKind::function_with_binder(
            GenericBinder::EMPTY,
            [],
            TypeKind::Unit,
            EffectRow::open(EffectSet::new(), caller.bound_effect(0, 0).unwrap()),
        ),
    ]);
    let source_scope = GenericScope::default().with_binder(local_binder);
    let template = TypeKind::function_with_binder(
        local_binder,
        [TypeKind::generic_parameter(parameter.clone())],
        TypeKind::Unit,
        EffectRow::open(EffectSet::new(), source_scope.bound_effect(0, 0).unwrap()),
    );
    let projected = template
        .instantiate_type_parameters_with_control(
            &BTreeMap::from([(&parameter, &replacement)]),
            &caller,
            &mut ProjectionBudget(65_536),
        )
        .unwrap();
    let expected = TypeKind::function_with_binder(
        local_binder,
        [TypeKind::Tuple(vec![
            TypeKind::GenericParam(nested.bound_type(1, 0).unwrap()),
            TypeKind::Array {
                item: Box::new(TypeKind::I64),
                len: ArrayLength::Generic(nested.bound_const(1, 0).unwrap()),
            },
            TypeKind::function_with_binder(
                GenericBinder::EMPTY,
                [],
                TypeKind::Unit,
                EffectRow::open(EffectSet::new(), nested.bound_effect(1, 0).unwrap()),
            ),
        ])],
        TypeKind::Unit,
        EffectRow::open(EffectSet::new(), nested.bound_effect(0, 0).unwrap()),
    );
    assert_eq!(projected, expected);
    assert!(projected.semantic_identity_digest_in_scope(&caller).is_ok());
    assert!(projected.semantic_identity_digest().is_err());
}
