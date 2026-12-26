//! Candidate completion must stop before issuing source materialization work.
use crate::types::constraints::test_support::ConstraintTestSetup;

use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering},
};

use super::*;
use crate::effect_row::{
    EffectConstraintEligibility, EffectConstraintVariable, EffectRow, prepared::PreparedEffectRow,
};
use crate::effects::EffectSet;
use crate::types::constraints::{
    NoConstraintClient, OriginalProducerContext, TypeConstraintFailureInvariant,
    TypeConstraintParameterEligibility, TypeConstraintParameterScope,
    context::{
        LocalConstraintAccounting, TypeConstraintContextIssuer, TypeConstraintEffectScope,
        TypeConstraintLimits, TypeConstraintWorkReport,
    },
};
use crate::types::{DetachedGenericOwnerId, GenericParameterOwnerId, GenericTypeParameterId};

mod effect_initialization;
mod source_value_scope;

pub(super) struct ApplicationSourceDomain;

impl ConstraintDomain for ApplicationSourceDomain {
    type Application = u32;
    type Source = u8;
    type AlternativeIndex = u8;
    type EvidenceRule = ();
    type ObservedEvidence = ();
    type CheckedEvidence = ();
    type ProbeSemanticBranch = u8;
    type SourceValue = OwnedSourceValue;
    type ProbePreparation = ();
    type SealedBranchValue = ();
    type Projection = ();
    type SourceErrorCause = &'static str;
    type ClientInvariant = u8;

    fn evidence_accepts((): &(), (): &()) -> bool {
        true
    }
    fn project_checked_evidence((): &(), _: &TypeKind) -> Option<()> {
        Some(())
    }
    fn alternative_ordinal(index: &u8) -> u32 {
        u32::from(*index)
    }
    fn client_invariant_source(source: &u8) -> u8 {
        *source
    }
    fn empty_sealed_branch() {}
}

type ApplicationSourceContext<'a> =
    TypeConstraintContext<'a, LocalConstraintAccounting<'a>, ApplicationSourceDomain>;

pub(super) struct OwnedSourceValue {
    source: ConstraintSourceId<u8>,
    original: OriginalProducerContext,
    receipt: Option<ConstraintSourceReceipt<ApplicationSourceDomain>>,
    value: TypeKind<PreparedEffects>,
}

impl crate::types::constraints::ConstraintSourceValueOwner<ApplicationSourceDomain>
    for OwnedSourceValue
{
    fn source(&self) -> ConstraintSourceId<u8> {
        self.source
    }
    fn original_context(&self) -> &OriginalProducerContext {
        &self.original
    }
    fn probe_receipt(&self) -> Option<&ConstraintSourceReceipt<ApplicationSourceDomain>> {
        self.receipt.as_ref()
    }
    fn value_type(&self) -> &TypeKind<PreparedEffects> {
        &self.value
    }
}

#[test]
fn unchecked_probe_reserves_its_input_without_opening_an_effect_checkpoint() {
    let cancellation = AtomicBool::new(false);
    for limit in [0, 1] {
        let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
        let (mut setup, parameters) = ConstraintTestSetup::<_, ApplicationSourceDomain>::new(
            TypeConstraintLimits::new(4096, 2048, 128, 128),
            &cancellation,
        )
        .into_parts();
        let mut transaction = TypeConstraintTransaction::initialize_fixture(
            &mut setup, &mut graph, 0, parameters, None,
        )
        .unwrap();
        let mut context =
            ApplicationSourceContext::with_accounting(LocalConstraintAccounting::new(
                TypeConstraintLimits::new(limit, limit, 0, 0),
                &cancellation,
            ));
        transaction
            .begin_prepared_probe(
                &mut context,
                PreparedSourceConstraint::unchecked(7, PreparedConstraintSourceProjection::Scalar),
                ConstraintAcceptance::PatternAcceptsActual,
            )
            .unwrap();
        let result = transaction.next_probe(&mut context, &mut graph);
        if limit == 0 {
            assert!(matches!(
                result,
                Err(TypeConstraintError::Abort(TypeConstraintAbort::WorkLimit {
                    requested: 1,
                    consumed: 0,
                    limit: 0,
                }))
            ));
            assert!(transaction.probe.as_ref().unwrap().active_input.is_none());
        } else {
            let ticket = result.unwrap().unwrap();
            assert!(ticket.effect_reads().is_none());
            ticket
                .input()
                .with_hint(|hint| assert!(matches!(hint, ExpectedHint::Unchecked)));
        }
    }
}

#[test]
fn closed_source_expectations_share_values_within_the_leaf_budget() {
    use super::super::{PreparedSourceAlternative, hints::PreparedSourceExpectation};

    let cancellation = AtomicBool::new(false);
    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (mut setup, parameters) = ConstraintTestSetup::<_, ApplicationSourceDomain>::new(
        TypeConstraintLimits::new(4096, 2048, 128, 128),
        &cancellation,
    )
    .into_parts();
    let mut transaction =
        TypeConstraintTransaction::initialize_fixture(&mut setup, &mut graph, 0, parameters, None)
            .unwrap();
    let declaration = PreparedSourceAlternative::new(0, (), TypeKind::I64);
    let PreparedSourceExpectation::Declaration(first) = declaration.expectation() else {
        unreachable!("declaration expectation")
    };
    let first = Arc::clone(first);
    let second = Arc::new(TypeKind::Never);
    let prepared = PreparedSourceConstraint::checked(
        7,
        PreparedConstraintSourceProjection::Scalar,
        [declaration],
        PreparedSourceAlternative::from_original(1, (), Arc::clone(&second)),
    )
    .unwrap();

    let mut context = ApplicationSourceContext::with_accounting(LocalConstraintAccounting::new(
        TypeConstraintLimits::new(2, 2, 0, 0),
        &cancellation,
    ));
    transaction
        .begin_prepared_probe(
            &mut context,
            prepared,
            ConstraintAcceptance::PatternAcceptsActual,
        )
        .unwrap();
    let ticket = transaction
        .next_probe(&mut context, &mut graph)
        .unwrap()
        .unwrap();
    assert!(ticket.effect_reads().is_none());
    ticket.input().with_hint(|hint| {
        let ExpectedHint::Alternatives([declared, original]) = hint else { panic!("both expected alternatives") };
        assert!(matches!(declared.value_expected(), ProjectedExpectedHint::Complete(value) if std::ptr::eq(*value, first.as_ref())));
        assert!(matches!(original.value_expected(), ProjectedExpectedHint::Complete(value) if std::ptr::eq(*value, second.as_ref())));
    });
}

#[test]
fn mixed_source_expectations_keep_their_order_across_graph_projection() {
    use super::super::PreparedSourceAlternative;

    let cancellation = AtomicBool::new(false);
    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (mut context, parameters) = ConstraintTestSetup::<_, ApplicationSourceDomain>::new(
        TypeConstraintLimits::new(4096, 2048, 128, 128),
        &cancellation,
    )
    .into_parts();
    let mut transaction = TypeConstraintTransaction::initialize_fixture(
        &mut context,
        &mut graph,
        0,
        parameters,
        None,
    )
    .unwrap();
    let middle = TypeKind::Vec(Box::new(TypeKind::I64));
    let last = Arc::new(TypeKind::Bool);
    let prepared = PreparedSourceConstraint::checked(
        8,
        PreparedConstraintSourceProjection::Scalar,
        [
            PreparedSourceAlternative::new(0, (), TypeKind::I64),
            PreparedSourceAlternative::new(1, (), middle.clone()),
        ],
        PreparedSourceAlternative::from_original(2, (), Arc::clone(&last)),
    )
    .unwrap();
    transaction
        .begin_prepared_probe(
            &mut context,
            prepared,
            ConstraintAcceptance::PatternAcceptsActual,
        )
        .unwrap();
    let ticket = transaction
        .next_probe(&mut context, &mut graph)
        .unwrap()
        .unwrap();
    ticket.input().with_hint(|hint| {
        let ExpectedHint::Alternatives([first, projected, original]) = hint else { panic!("three expected alternatives") };
        assert_eq!([first.alternative(), projected.alternative(), original.alternative()], [0, 1, 2]);
        assert_eq!(*first.value_expected(), ProjectedExpectedHint::Complete(&TypeKind::I64));
        assert_eq!(*projected.value_expected(), ProjectedExpectedHint::Complete(&middle));
        assert!(matches!(original.value_expected(), ProjectedExpectedHint::Complete(value) if std::ptr::eq(*value, last.as_ref())));
    });
}

#[test]
fn checked_and_unchecked_source_values_keep_their_owner_and_reject_a_foreign_source() {
    for checked in [false, true] {
        let cancellation = AtomicBool::new(false);
        let (mut context, parameters) =
            ConstraintTestSetup::<LocalConstraintAccounting<'_>, ApplicationSourceDomain>::new(
                TypeConstraintLimits::new(4096, 2048, 128, 128),
                &cancellation,
            )
            .into_parts();
        let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
        let mut transaction = TypeConstraintTransaction::initialize_fixture(
            &mut context,
            &mut graph,
            0,
            parameters,
            None,
        )
        .unwrap();
        let sibling = context.fork_path(&transaction.frontier[0]).unwrap();
        transaction.frontier.push(sibling);
        let prepared = if checked {
            PreparedSourceConstraint::checked(
                7,
                PreparedConstraintSourceProjection::Scalar,
                [],
                super::super::PreparedSourceAlternative::new(0, (), TypeKind::I64),
            )
            .unwrap()
        } else {
            PreparedSourceConstraint::unchecked(7, PreparedConstraintSourceProjection::Scalar)
        };
        transaction
            .begin_prepared_probe(
                &mut context,
                prepared,
                ConstraintAcceptance::PatternAcceptsActual,
            )
            .unwrap();
        let probe = transaction
            .next_probe(&mut context, &mut graph)
            .unwrap()
            .unwrap();
        let stale = Arc::new(OwnedSourceValue {
            source: probe.source(),
            original: probe.original_context().unwrap().clone(),
            receipt: Some(probe.receipt()),
            value: TypeKind::I64,
        });
        transaction
            .submit_probe(
                &mut context,
                &mut graph,
                probe.input(),
                ProbeSubmission::Rejected("discard the first branch"),
            )
            .unwrap();
        drop(probe);
        let mut probe = transaction
            .next_probe(&mut context, &mut graph)
            .unwrap()
            .unwrap();
        assert_eq!(stale.source, probe.source());
        assert!(!stale.receipt.as_ref().unwrap().matches(&probe.receipt()));
        assert!(matches!(
            probe.observe(SourceProbeResult::unchecked_value(stale, 0)),
            Err(TypeConstraintError::Invariant(
                TypeConstraintInvariant::SourceProtocol(
                    TypeConstraintSourceProtocolInvariant::WrongSource
                )
            ))
        ));
        let foreign = Arc::new(OwnedSourceValue {
            source: ConstraintSourceId::new(probe.source().application(), 8),
            original: probe.original_context().unwrap().clone(),
            receipt: Some(probe.receipt()),
            value: TypeKind::I64,
        });
        assert!(matches!(
            probe.observe(SourceProbeResult::unchecked_value(foreign, 0)),
            Err(TypeConstraintError::Invariant(
                TypeConstraintInvariant::SourceProtocol(
                    TypeConstraintSourceProtocolInvariant::WrongSource
                )
            ))
        ));
        let recheck = Arc::new(OwnedSourceValue {
            source: probe.source(),
            original: probe.original_context().unwrap().clone(),
            receipt: None,
            value: TypeKind::I64,
        });
        assert!(matches!(
            probe.observe(SourceProbeResult::unchecked_value(recheck, 0)),
            Err(TypeConstraintError::Invariant(
                TypeConstraintInvariant::SourceProtocol(
                    TypeConstraintSourceProtocolInvariant::WrongSource
                )
            ))
        ));
        let value = Arc::new(OwnedSourceValue {
            source: probe.source(),
            original: probe.original_context().unwrap().clone(),
            receipt: Some(probe.receipt()),
            value: TypeKind::I64,
        });
        let retained = Arc::downgrade(&value);
        let observed = if checked {
            SourceProbeResult::checked_value(value.clone(), 0, 0, ())
        } else {
            SourceProbeResult::unchecked_value(value.clone(), 0)
        };
        let contribution = probe
            .observe_prepared(observed, &mut graph, &mut context)
            .expect("foreign observation did not consume the ticket")
            .close_preparation(());
        drop(value);
        transaction
            .submit_probe(
                &mut context,
                &mut graph,
                probe.input(),
                ProbeSubmission::Accepted(contribution),
            )
            .unwrap();
        assert!(
            transaction
                .next_probe(&mut context, &mut graph)
                .unwrap()
                .is_none()
        );
        assert!(retained.upgrade().is_some());
        let path = transaction.test_single_path();
        let effects = pure_component_effects(path, &mut graph, &mut context);
        let input = MaterializationInput::from_closed_original(
            path,
            path.root_id(),
            path,
            &mut effects.projection(),
            graph.read(),
            &mut context,
        )
        .unwrap();
        let graph_owner = graph.owner(&mut context).unwrap();
        let mut materialization =
            ConstraintMaterialization::from_component(input, &graph_owner, &mut context).unwrap();
        drop(transaction);
        let mut ticket = materialization
            .next_materialization_ticket(&mut context)
            .unwrap()
            .unwrap();
        let request = ticket.requests().next().unwrap();
        assert!(std::ptr::eq(
            request.retained_value().unwrap(),
            retained.upgrade().unwrap().as_ref(),
        ));
        assert_eq!(request.actual(), &TypeKind::I64);
        ticket.bind_callback().unwrap();
        let submission = ticket
            .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
            .unwrap();
        materialization
            .submit_closed_materialization(ticket, submission)
            .unwrap();
        let solved = materialization
            .finish(&mut context, |left, right, _| Ok(left == right))
            .unwrap()
            .into_unique()
            .unwrap();
        assert!(
            retained.upgrade().is_some(),
            "completed source trace retains the actual value owner"
        );
        drop(solved);
        assert!(retained.upgrade().is_none());
    }
}

fn repeated_source_component<'a>(
    cancellation: &'a AtomicBool,
    child_application: u32,
    graph: &mut crate::effect_row::prepared::PreparedEffectGraph,
) -> (
    ApplicationSourceContext<'a>,
    TypeConstraintTransaction<ApplicationSourceDomain>,
) {
    // The parameter scope issues the opening identity before graph admission.
    let child_parameters = TypeConstraintParameterScope::empty();
    let (mut context, parameters) =
        ConstraintTestSetup::<LocalConstraintAccounting<'_>, ApplicationSourceDomain>::new(
            TypeConstraintLimits::new(4096, 2048, 128, 128),
            cancellation,
        )
        .into_parts();
    // Prepare the child opening first so source precedence cannot accidentally
    // rely on monotonically issued application identities.
    let child_scope = ConstraintApplicationScope::test_root(
        child_application,
        child_parameters,
        graph,
        &mut context,
    );
    let mut child_scope = Some(child_scope);
    let mut transaction =
        TypeConstraintTransaction::initialize_fixture(&mut context, graph, 0, parameters, None)
            .unwrap();
    for (application, ty) in [(0, TypeKind::I64), (child_application, TypeKind::String)] {
        if application != 0 {
            let scope = child_scope.take().unwrap();
            let id = scope.id();
            let path = context
                .admit_application(transaction.frontier.pop().unwrap(), scope, graph)
                .unwrap();
            transaction =
                TypeConstraintTransaction::from_path(&mut context, graph, id, path, None).unwrap();
        }
        transaction
            .begin_prepared_probe(
                &mut context,
                PreparedSourceConstraint::checked(
                    7,
                    PreparedConstraintSourceProjection::Scalar,
                    [],
                    super::super::PreparedSourceAlternative::new(0, (), ty.clone()),
                )
                .unwrap(),
                ConstraintAcceptance::PatternAcceptsActual,
            )
            .unwrap();
        let mut ticket = transaction
            .next_probe(&mut context, graph)
            .unwrap()
            .unwrap();
        transaction
            .submit_probe(
                &mut context,
                graph,
                ticket.input(),
                ProbeSubmission::Accepted(
                    (ticket
                        .observe(SourceProbeResult::checked(ty, 0, 0, ()))
                        .expect("observed source branch"))
                    .close_preparation(()),
                ),
            )
            .unwrap();
        assert!(
            transaction
                .next_probe(&mut context, graph)
                .unwrap()
                .is_none()
        );
    }
    (context, transaction)
}

fn pure_component_effects(
    path: &ConstraintPath<ApplicationSourceDomain>,
    graph: &mut crate::effect_row::prepared::PreparedEffectGraph,
    context: &mut ApplicationSourceContext<'_>,
) -> Arc<ConstraintClosedEffects<ApplicationSourceDomain>> {
    // The repeated I64/String source fixtures have no effect variables or
    // function headers. Retain their actual C; no Future default is supplied.
    assert_eq!(path.effects.ambient.original_variables().count(), 0);
    let receipt = path.prepare_effect_constraint(graph, context).unwrap();
    let frozen = graph
        .read()
        .freeze_scoped(&[], &[], &[&receipt], context)
        .unwrap();
    let original = graph
        .bind_original_scoped(&frozen, context)
        .unwrap()
        .freeze(graph.read(), context)
        .unwrap();
    ConstraintClosedEffects::for_path(path, &original, &[], graph, context).unwrap()
}

#[test]
fn application_local_source_coordinates_materialize_without_collisions() {
    let cancellation = AtomicBool::new(false);
    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (mut context, mut transaction) = repeated_source_component(&cancellation, 1, &mut graph);
    let equations = &transaction.test_single_path().equations;
    assert_eq!(equations.len(), 2);
    assert_ne!(equations[0].ordinal, equations[1].ordinal);
    let mut ticket = transaction
        .next_materialization_ticket(&mut context, &mut graph)
        .unwrap()
        .unwrap();
    let sources = ticket
        .requests()
        .map(|request| *request.source())
        .collect::<Vec<_>>();
    assert_eq!(
        sources
            .iter()
            .map(|source| source.local())
            .collect::<Vec<_>>(),
        [7, 7]
    );
    assert_ne!(sources[0].application(), sources[1].application());
    assert_eq!(
        ticket
            .requests()
            .map(|request| request.application_id())
            .collect::<Vec<_>>(),
        [0, 1]
    );
    for (request, expected) in ticket.requests().zip([TypeKind::I64, TypeKind::String]) {
        assert_eq!(request.actual(), &expected);
        assert_eq!(request.expected(), Some(&expected));
        assert!(std::ptr::eq(
            request.application(),
            request
                .component()
                .application(request.application_id())
                .unwrap(),
        ));
    }
    let component = ticket
        .requests()
        .next()
        .expect("completed source request")
        .component();
    assert_eq!(
        component
            .sources_for(0)
            .expect("root application is admitted")
            .map(|source| source.source().local())
            .collect::<Vec<_>>(),
        vec![7]
    );
    assert_eq!(
        component
            .sources_for(1)
            .expect("child application is admitted")
            .map(|source| source.source().local())
            .collect::<Vec<_>>(),
        vec![7]
    );
    assert!(component.sources_for(2).is_none());
    let binding = ticket.bind_callback().unwrap();
    assert!(binding.authorizes(&sources[0]));
    assert!(binding.authorizes(&sources[1]));
    let foreign = crate::types::constraints::test_support::source_id(7);
    assert!(!binding.authorizes(&foreign));
    let closed = ticket
        .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
        .unwrap();
    transaction
        .submit_closed_materialization(ticket, closed)
        .unwrap();
    assert!(
        transaction
            .next_materialization_ticket(&mut context, &mut graph)
            .unwrap()
            .is_none()
    );
    let solved = transaction
        .finish(&mut context, &mut graph, |left, right, _| Ok(left == right))
        .unwrap();
    assert_eq!(solved.component.sources().all().len(), 2);
    let selected = solved.component.sources().selected().collect::<Vec<_>>();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].source(), sources[1]);
    assert_eq!(selected[0].actual(), &TypeKind::String);
}

#[test]
fn source_equation_operands_keep_their_receipts_when_closed_and_transported() {
    let cancellation = AtomicBool::new(false);
    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (mut context, transaction) = repeated_source_component(&cancellation, 1, &mut graph);
    let path = context.fork_path(transaction.test_single_path()).unwrap();
    let before = path.equations[0].actual.clone();
    let receipt = before.source_receipt().unwrap().clone();
    let original = before.original_context().clone();
    let effects = pure_component_effects(&path, &mut graph, &mut context);
    let trace = path
        .lineage
        .close_trace(&path, &mut effects.projection(), graph.read(), &mut context)
        .unwrap();
    let closed = trace.sources();
    let equation = &path.equations[0];
    assert!(equation.actual.source_receipt().unwrap().matches(&receipt));
    assert_eq!(equation.actual.original_context(), &original);
    assert_eq!(equation.actual.value(), &TypeKind::I64);
    assert!(equation.actual.result_origin().is_none());
    assert_eq!(
        closed[0].expected_operand().unwrap().original_context(),
        equation.pattern.original_context()
    );

    let enclosing = context.enter_binder_scope(crate::types::GenericBinder::new(1, 0, 0));
    let target = context.capture_lexical_scope().unwrap();
    let transported = equation
        .actual
        .view()
        .transport(&Arc::new(target.clone()), &mut graph, &mut context)
        .unwrap();
    assert_ne!(before.scope(), transported.scope());
    assert_eq!(transported.scope(), &target);
    assert_eq!(transported.original_context(), &original);
    assert!(transported.source_receipt().unwrap().matches(&receipt));
    let closed_actual = closed[0]
        .actual_operand()
        .transport_canonical(&Arc::new(target.clone()), &mut context)
        .unwrap();
    assert_eq!(closed_actual.scope(), &target);
    assert!(closed_actual.source_receipt().unwrap().matches(&receipt));
    context.restore_binder_scope(enclosing);
}

#[test]
fn a_completed_projection_input_keeps_its_type_const_and_effect_environment() {
    use crate::effect_row::prepared::{
        PreparedEffectGraph, PreparedEffectPredicate, PreparedEffectRow,
    };
    let cancellation = AtomicBool::new(false);
    let (mut context, parameters) =
        ConstraintTestSetup::<LocalConstraintAccounting<'_>, ApplicationSourceDomain>::new(
            TypeConstraintLimits::new(4096, 2048, 128, 128),
            &cancellation,
        )
        .into_parts();
    let binder = crate::types::GenericBinder::new(1, 1, 1);
    let outer = context.enter_binder_scope(binder);
    let input = TypeKind::function_with_contract(
        crate::types::GenericBinder::EMPTY,
        PreparedEffectPredicate::Canonical(crate::effect_row::EffectPredicate::unconstrained()),
        [TypeKind::Array {
            item: Box::new(TypeKind::GenericParam(
                context.lexical_scope().bound_type(0, 0).unwrap(),
            )),
            len: ArrayLength::Generic(context.lexical_scope().bound_const(0, 0).unwrap()),
        }],
        TypeKind::I64,
        PreparedEffectRow::Canonical(EffectRow::open(
            EffectSet::new(),
            context.lexical_scope().bound_effect(0, 0).unwrap(),
        )),
    );
    let mut graph = PreparedEffectGraph::default();
    let mut transaction = TypeConstraintTransaction::initialize_fixture(
        &mut context,
        &mut graph,
        0,
        parameters,
        None,
    )
    .unwrap();
    transaction.request_projection_with_input(
        &mut context,
        &mut graph,
        (),
        &TypeKind::I64,
        TypeConstraintProjectionClosure::Closed,
        Some(&input),
    );
    context.restore_binder_scope(outer);
    let unrelated = context.enter_binder_scope(crate::types::GenericBinder::new(2, 0, 0));
    let receiving = context.capture_lexical_scope().unwrap();
    let solved = transaction
        .finish(&mut context, &mut graph, |left, right, _| Ok(left == right))
        .unwrap();
    let projection = solved.component.projection(0, &()).unwrap();
    assert!(!projection.projection().has_exact_input_match());
    let actual = projection.projection().input_type().unwrap();
    assert_eq!(actual.scope().binders(), &[binder]);
    assert_eq!(actual.scope(), projection.projection().value().scope());
    assert!(actual.to_root_type().is_err());
    actual
        .semantic_identity_digest_with_control(&mut context)
        .unwrap();
    let TypeKind::Function {
        params, effects, ..
    } = actual.value()
    else {
        panic!("input function")
    };
    let TypeKind::Array { item, len } = &params[0] else {
        panic!("input array")
    };
    assert_eq!(
        item.as_ref(),
        &TypeKind::GenericParam(actual.scope().bound_type(0, 0).unwrap())
    );
    assert_eq!(
        len,
        &ArrayLength::Generic(actual.scope().bound_const(0, 0).unwrap())
    );
    assert_eq!(
        effects,
        &EffectRow::open(EffectSet::new(), actual.scope().bound_effect(0, 0).unwrap())
    );
    assert_eq!(context.capture_lexical_scope().unwrap(), receiving);
    context.restore_binder_scope(unrelated);
}

#[test]
fn a_child_result_equation_retains_the_selected_port_after_closure_and_transport() {
    let cancellation = AtomicBool::new(false);
    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (mut context, mut transaction) = repeated_source_component(&cancellation, 1, &mut graph);
    transaction
        .begin_prepared_probe(
            &mut context,
            PreparedSourceConstraint::checked(
                8,
                PreparedConstraintSourceProjection::Scalar,
                [],
                super::super::PreparedSourceAlternative::new(0, (), TypeKind::String),
            )
            .unwrap(),
            ConstraintAcceptance::PatternAcceptsActual,
        )
        .unwrap();
    let mut ticket = transaction
        .next_probe(&mut context, &mut graph)
        .unwrap()
        .unwrap();
    let receipt = ticket.receipt();
    let nested = ticket.fork_for_child(&mut context).unwrap();
    let mut child = TypeConstraintTransaction::initialize_from_nested_path(
        &mut context,
        &mut graph,
        nested.original_context().unwrap().clone(),
        2,
        TypeConstraintParameterScope::empty(),
        None,
        nested,
    )
    .unwrap();
    let child_id = child.application;
    child.request_projection(
        &mut context,
        &mut graph,
        (),
        &TypeKind::String,
        TypeConstraintProjectionClosure::Closed,
    );
    let pending = child
        .suspend_result(&mut context, ())
        .unwrap()
        .into_child(&mut context)
        .unwrap();
    let contribution = ticket
        .observe_child(
            pending,
            0,
            SourceProbeSelection::Checked {
                alternative: 0,
                evidence: Arc::new(()),
            },
        )
        .unwrap()
        .close_preparation(());
    let mut observed = transaction
        .submit_probe(
            &mut context,
            &mut graph,
            ticket.input(),
            ProbeSubmission::Accepted(contribution),
        )
        .unwrap();
    assert_eq!(observed.len(), 1);
    let (recorded_source, recorded_value) = observed.pop().unwrap().into_parts();
    assert_eq!(recorded_source, receipt.source());
    assert!(
        transaction
            .next_probe(&mut context, &mut graph)
            .unwrap()
            .is_none()
    );
    let path = context.fork_path(transaction.test_single_path()).unwrap();
    let before = path.equations.last().unwrap().actual.clone();
    assert_eq!(before.value(), &TypeKind::String);
    assert!(Arc::ptr_eq(
        &recorded_value,
        before.shared_result_observation().unwrap()
    ));
    assert_eq!(before.result_origin().unwrap().application(), child_id);
    assert!(before.source_receipt().unwrap().matches(&receipt));
    let effects = pure_component_effects(&path, &mut graph, &mut context);
    let trace = path
        .lineage
        .close_trace(&path, &mut effects.projection(), graph.read(), &mut context)
        .unwrap();
    let closed = trace.sources();
    assert!(Arc::ptr_eq(
        &recorded_value,
        closed.last().unwrap().observed_result().unwrap()
    ));
    assert_eq!(
        closed
            .last()
            .unwrap()
            .actual_operand()
            .result_origin()
            .unwrap()
            .application(),
        child_id
    );
    let enclosing = context.enter_binder_scope(crate::types::GenericBinder::new(1, 0, 0));
    let target = context.capture_lexical_scope().unwrap();
    let equation = path.equations.last().unwrap();
    let transported = equation
        .actual
        .view()
        .transport(&Arc::new(target.clone()), &mut graph, &mut context)
        .unwrap();
    let pattern = equation
        .pattern
        .view()
        .transport(&Arc::new(target.clone()), &mut graph, &mut context)
        .unwrap();
    assert_eq!(transported.result_origin().unwrap().application(), child_id);
    assert!(transported.source_receipt().unwrap().matches(&receipt));
    assert_eq!(transported.original_context(), before.original_context());
    assert_eq!(transported.scope(), &target);
    assert_eq!(pattern.result_origin().unwrap().application(), child_id);
    assert!(pattern.source_receipt().unwrap().matches(&receipt));
    context.restore_binder_scope(enclosing);
}

#[test]
fn materialization_source_failures_keep_their_application() {
    for fatal in [false, true] {
        let cancellation = AtomicBool::new(false);
        let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
        let (mut context, mut transaction) =
            repeated_source_component(&cancellation, 1, &mut graph);
        let mut ticket = transaction
            .next_materialization_ticket(&mut context, &mut graph)
            .unwrap()
            .unwrap();
        let source = *ticket.requests().nth(1).unwrap().source();
        ticket.bind_callback().unwrap();
        let submission = if fatal {
            ClosedMaterializationSubmission::Fatal(SourceError::new(
                source,
                SourcePhase::Materialize,
                "child failure",
            ))
        } else {
            ClosedMaterializationSubmission::Rejected {
                source,
                cause: "child rejection",
            }
        };
        let closed = ticket.bind_closed_submission(submission).unwrap();
        transaction
            .submit_closed_materialization(ticket, closed)
            .unwrap();
        assert!(
            transaction
                .next_materialization_ticket(&mut context, &mut graph)
                .unwrap()
                .is_none()
        );
        match transaction
            .finish(&mut context, &mut graph, |left, right, _| Ok(left == right))
            .unwrap_err()
        {
            TypeConstraintFailure::FatalSource(error) if fatal => {
                assert_eq!(*error.source(), source);
            }
            TypeConstraintFailure::Rejected(TypeConstraintCandidateFailure::Source(error))
                if !fatal =>
            {
                assert_eq!(*error.source(), source);
            }
            other => panic!("unexpected completion: {other:?}"),
        }
    }
}

#[test]
fn completed_source_traces_compare_call_sites_across_fresh_openings() {
    let complete = |child_application| {
        let cancellation = AtomicBool::new(false);
        let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
        let (mut context, mut transaction) =
            repeated_source_component(&cancellation, child_application, &mut graph);
        let mut ticket = transaction
            .next_materialization_ticket(&mut context, &mut graph)
            .unwrap()
            .unwrap();
        ticket.bind_callback().unwrap();
        let closed = ticket
            .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
            .unwrap();
        transaction
            .submit_closed_materialization(ticket, closed)
            .unwrap();
        assert!(
            transaction
                .next_materialization_ticket(&mut context, &mut graph)
                .unwrap()
                .is_none()
        );
        transaction
            .finish(&mut context, &mut graph, |left, right, _| Ok(left == right))
            .unwrap()
            .component
    };
    let first = complete(1);
    let replay = complete(1);
    let other_call = complete(2);
    assert!(first == replay);
    assert!(first != other_call);
    assert_ne!(
        first.sources().all()[1].source(),
        replay.sources().all()[1].source()
    );
    let cancellation = AtomicBool::new(false);
    let mut accepted = false;
    for limit in 0..=128 {
        let (mut context, _) =
            ConstraintTestSetup::<LocalConstraintAccounting<'_>, ApplicationSourceDomain>::new(
                TypeConstraintLimits::new(4096, limit, 128, 128),
                &cancellation,
            )
            .into_parts();
        match first.equal_with(&replay, &mut context) {
            Err(TypeConstraintError::Abort(TypeConstraintAbort::NodeLimit {
                actual,
                limit: observed,
            })) => {
                assert_eq!((actual, observed), (limit + 1, limit));
            }
            Ok(true) => {
                accepted = true;
                break;
            }
            result => panic!("fresh openings retain one completed meaning: {result:?}"),
        }
    }
    assert!(
        accepted,
        "bounded comparison reaches the complete component"
    );
    cancellation.store(true, Ordering::Relaxed);
    let (mut context, _) = ConstraintTestSetup::<
        LocalConstraintAccounting<'_>,
        ApplicationSourceDomain,
    >::new(TypeConstraintLimits::new(4096, 0, 128, 128), &cancellation)
    .into_parts();
    assert!(matches!(
        first.equal_with(&other_call, &mut context),
        Err(TypeConstraintError::Abort(TypeConstraintAbort::Cancelled))
    ));
}

#[test]
fn materialization_failures_follow_trace_order_across_applications() {
    let cancellation = AtomicBool::new(false);
    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (mut context, mut transaction) = repeated_source_component(&cancellation, 1, &mut graph);
    let mut alternative = context.fork_path(&transaction.frontier[0]).unwrap();
    let probe = alternative.lineage.probe_trace.last_mut().unwrap();
    probe.branch = SourceProbeObservation::closed_for_test(1, ());
    transaction.frontier.push(alternative);
    let mut attempts = 0;
    let mut parent_source = None;
    while let Some(mut ticket) = transaction
        .next_materialization_ticket(&mut context, &mut graph)
        .unwrap()
    {
        let sources = ticket
            .requests()
            .map(|request| *request.source())
            .collect::<Vec<_>>();
        // The child opening was prepared before the parent, while the parent
        // source precedes the child in the component's trace.
        assert!(sources[1].application() < sources[0].application());
        parent_source = Some(sources[0]);
        let source = if attempts == 0 {
            sources[1]
        } else {
            sources[0]
        };
        attempts += 1;
        ticket.bind_callback().unwrap();
        let closed = ticket
            .bind_closed_submission(ClosedMaterializationSubmission::Fatal(SourceError::new(
                source,
                SourcePhase::Materialize,
                "source failure",
            )))
            .unwrap();
        transaction
            .submit_closed_materialization(ticket, closed)
            .unwrap();
    }
    assert_eq!(attempts, 2);
    let TypeConstraintFailure::FatalSource(error) = transaction
        .finish(&mut context, &mut graph, |left, right, _| Ok(left == right))
        .unwrap_err()
    else {
        panic!("fatal source must retain precedence");
    };
    assert_eq!(Some(*error.source()), parent_source);
}

#[test]
fn closing_a_source_rejects_a_foreign_application_or_ordinal() {
    for foreign_application in [false, true] {
        let cancellation = AtomicBool::new(false);
        let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
        let (mut context, mut transaction) =
            repeated_source_component(&cancellation, 1, &mut graph);
        let path = &mut transaction.frontier[0];
        let parent = path.root_id();
        let probe = path.lineage.probe_trace.last_mut().unwrap();
        if foreign_application {
            probe.source = crate::types::constraints::test_support::source_id(7);
        } else {
            probe.source_ordinal.application = parent;
        }
        let error = transaction
            .next_materialization_ticket(&mut context, &mut graph)
            .err()
            .expect("invalid source cannot materialize");
        let MaterializationImmediateFailure::Invariant(TypeConstraintFailureInvariant::Constraint(
            invariant,
        )) = error
        else {
            panic!("expected source ownership invariant");
        };
        if foreign_application {
            assert_eq!(
                invariant,
                TypeConstraintInvariant::ParameterScope(
                    super::super::TypeConstraintParameterScopeInvariant::ApplicationOutOfScope
                )
            );
        } else {
            assert_eq!(
                invariant,
                TypeConstraintInvariant::SourceProtocol(
                    TypeConstraintSourceProtocolInvariant::Outcome
                )
            );
        }
    }
}

fn scope() -> TypeConstraintParameterScope {
    TypeConstraintParameterScope::new([(parameter(), TypeConstraintParameterEligibility::Bindable)])
        .expect("one candidate parameter")
}

fn parameter() -> GenericTypeParameterId {
    GenericTypeParameterId::new(
        GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(721)),
        0,
    )
}

fn effect_scope() -> (
    TypeConstraintParameterScope,
    crate::types::GenericEffectReference,
) {
    let key: crate::types::GenericEffectReference = crate::types::GenericEffectParameterId::new(
        GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(721)),
        0,
    )
    .into();
    let effects = TypeConstraintEffectScope::seal_call_scope(
        [EffectConstraintVariable::new(
            key.clone(),
            EffectConstraintEligibility::Bindable,
        )],
        [],
    )
    .expect("one declared effect parameter");
    let parameters = TypeConstraintParameterScope::seal_call_scope(
        crate::types::GenericBinder::EMPTY,
        [],
        [],
        effects,
        [],
        [],
    )
    .expect("joint parameter scope");
    let variable = parameters.effect_reference(&key).expect("opened effect");
    (parameters, variable)
}

struct ForkedProbe<'a> {
    context: TypeConstraintContext<'a, LocalConstraintAccounting<'a>, NoConstraintClient>,
    transaction: TypeConstraintTransaction<NoConstraintClient>,
    ticket: ProbeTicket<NoConstraintClient>,
    second: ProbeTicket<NoConstraintClient>,
    actual: TypeKind<PreparedEffects>,
}

impl ForkedProbe<'_> {
    fn observe(&mut self) -> super::SourceProbeContribution<NoConstraintClient> {
        let mut contribution = self
            .ticket
            .observe(SourceProbeResult::unchecked(
                TypeKind::Option(Box::new(self.actual.clone())),
                (),
            ))
            .unwrap();
        contribution
            .append(
                self.second
                    .observe(SourceProbeResult::unchecked(
                        TypeKind::Vec(Box::new(self.actual.clone())),
                        (),
                    ))
                    .unwrap(),
            )
            .unwrap();
        contribution
    }
}

fn forked_probe<'a>(
    cancellation: &'a AtomicBool,
    graph: &mut crate::effect_row::prepared::PreparedEffectGraph,
) -> ForkedProbe<'a> {
    let (mut context, parameters) =
        ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
            TypeConstraintLimits::new(4096, 2048, 128, 128),
            cancellation,
            scope(),
        )
        .into_parts();
    let mut transaction =
        TypeConstraintTransaction::initialize_fixture(&mut context, graph, (), parameters, None)
            .unwrap();
    transaction
        .begin_prepared_probe(
            &mut context,
            PreparedSourceConstraint::unchecked((), PreparedConstraintSourceProjection::Scalar),
            ConstraintAcceptance::PatternAcceptsActual,
        )
        .unwrap();
    let mut ticket = transaction
        .next_probe(&mut context, graph)
        .unwrap()
        .unwrap();
    let variable = ticket
        .test_path()
        .root_scope()
        .parameters()
        .type_reference(&parameter().into())
        .unwrap();
    let mut second = ticket.fork(&mut context).unwrap();
    for (branch, value) in [
        (&mut ticket, TypeKind::I64),
        (&mut second, TypeKind::String),
    ] {
        branch.path = context
            .fixture_add_binding(branch.path.take().unwrap(), variable.clone(), &value, graph)
            .unwrap();
    }
    ForkedProbe {
        context,
        transaction,
        ticket,
        second,
        actual: TypeKind::GenericParam(variable),
    }
}

#[test]
fn one_probe_submission_retains_each_correlated_path_and_actual_until_materialization() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut fixture = forked_probe(&cancellation, &mut effect_graph);
    let input = fixture.ticket.input();
    input.with_hint(|hint| assert!(matches!(hint, ExpectedHint::Unchecked)));
    let contribution = fixture.observe();
    fixture
        .transaction
        .submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            input,
            ProbeSubmission::Accepted((contribution).close_preparation(())),
        )
        .unwrap();
    assert!(
        fixture
            .transaction
            .next_probe(&mut fixture.context, &mut effect_graph)
            .unwrap()
            .is_none()
    );
    assert_eq!(fixture.transaction.frontier.len(), 2);
    fixture
        .transaction
        .close(&mut fixture.context, &mut effect_graph)
        .unwrap();
    let mut actuals = Vec::new();
    while let Some(mut ticket) = fixture
        .transaction
        .materialization
        .next_materialization_ticket(&mut fixture.context)
        .unwrap()
    {
        let mut requests = ticket.requests();
        actuals.push(requests.next().unwrap().actual().clone());
        assert!(requests.next().is_none());
        drop(requests);
        let binding = ticket.bind_callback().unwrap();
        ticket.validate_callback_binding(&binding).unwrap();
        let closed = ticket
            .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
            .unwrap();
        fixture
            .transaction
            .materialization
            .submit_closed_materialization(ticket, closed)
            .unwrap();
    }
    assert_eq!(actuals.len(), 2);
    assert!(actuals.contains(&TypeKind::Option(Box::new(TypeKind::I64))));
    assert!(actuals.contains(&TypeKind::Vec(Box::new(TypeKind::String))));
}

#[test]
fn observed_probe_branches_cannot_be_reused_or_forked() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut fixture = forked_probe(&cancellation, &mut effect_graph);
    let contribution = fixture
        .ticket
        .observe(SourceProbeResult::unchecked(TypeKind::I64, ()))
        .unwrap();
    assert!(matches!(
        fixture
            .ticket
            .observe(SourceProbeResult::unchecked(TypeKind::String, ())),
        Err(TypeConstraintError::Invariant(
            TypeConstraintInvariant::SourceProtocol(TypeConstraintSourceProtocolInvariant::Ticket)
        ))
    ));
    assert!(matches!(
        fixture.ticket.fork(&mut fixture.context),
        Err(TypeConstraintError::Invariant(
            TypeConstraintInvariant::SourceProtocol(TypeConstraintSourceProtocolInvariant::Ticket)
        ))
    ));
    fixture
        .transaction
        .submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            fixture.ticket.input(),
            ProbeSubmission::Accepted((contribution).close_preparation(())),
        )
        .unwrap();
    assert!(
        fixture
            .transaction
            .next_probe(&mut fixture.context, &mut effect_graph)
            .unwrap()
            .is_none()
    );
    assert_eq!(fixture.transaction.frontier.len(), 1);
}

#[test]
fn probe_forks_keep_the_shared_budget_even_when_discarded() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut fixture = forked_probe(&cancellation, &mut effect_graph);
    // Initialization and the fixture's second alternative own two branches.
    for _ in 2..128 {
        drop(fixture.ticket.fork(&mut fixture.context).unwrap());
    }
    assert!(matches!(
        fixture.ticket.fork(&mut fixture.context),
        Err(TypeConstraintError::Abort(
            TypeConstraintAbort::BranchLimit {
                actual: 129,
                limit: 128
            }
        ))
    ));
    cancellation.store(true, Ordering::Relaxed);
    assert!(matches!(
        fixture.ticket.fork(&mut fixture.context),
        Err(TypeConstraintError::Abort(TypeConstraintAbort::Cancelled))
    ));
    assert!(
        fixture.ticket.path.is_some(),
        "aborted forks do not consume their source"
    );
}

#[test]
fn foreign_contribution_rejection_preserves_the_accepted_alternatives() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut fixture = forked_probe(&cancellation, &mut effect_graph);
    let mut foreign = forked_probe(&cancellation, &mut effect_graph);
    let mut contribution = fixture.observe();
    assert_eq!(
        contribution.append(foreign.observe()),
        Err(protocol_error(
            TypeConstraintSourceProtocolInvariant::Ticket
        ))
    );
    fixture
        .transaction
        .submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            fixture.ticket.input(),
            ProbeSubmission::Accepted((contribution).close_preparation(())),
        )
        .unwrap();
    assert!(
        fixture
            .transaction
            .next_probe(&mut fixture.context, &mut effect_graph)
            .unwrap()
            .is_none()
    );
    assert_eq!(fixture.transaction.frontier.len(), 2);
}

#[test]
fn rejecting_a_probe_cannot_publish_any_of_its_retained_paths() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut fixture = forked_probe(&cancellation, &mut effect_graph);
    fixture
        .transaction
        .submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            fixture.ticket.input(),
            ProbeSubmission::Rejected(()),
        )
        .unwrap();
    assert!(
        fixture
            .transaction
            .next_probe(&mut fixture.context, &mut effect_graph)
            .unwrap()
            .is_none()
    );
    assert!(fixture.transaction.frontier.is_empty());
    assert_eq!(fixture.transaction.materialization.pending_len(), 0);
    assert!(matches!(
        fixture.transaction.finish(
            &mut fixture.context,
            &mut effect_graph,
            |left, right, _| Ok(left == right)
        ),
        Err(TypeConstraintFailure::Rejected(
            TypeConstraintCandidateFailure::Source(_)
        ))
    ));
}

#[test]
fn equal_source_coordinates_cannot_substitute_foreign_inputs_or_contributions() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut fixture = forked_probe(&cancellation, &mut effect_graph);
    let mut foreign = forked_probe(&cancellation, &mut effect_graph);
    let foreign_input = foreign.ticket.input();
    let observation = foreign
        .ticket
        .observe(SourceProbeResult::unchecked(TypeKind::I64, ()))
        .unwrap();
    assert_eq!(
        fixture.transaction.submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            foreign_input,
            ProbeSubmission::Accepted((observation).close_preparation(())),
        ),
        Err(protocol_error(
            TypeConstraintSourceProtocolInvariant::Ticket
        ))
    );
    let observation = foreign
        .second
        .observe(SourceProbeResult::unchecked(TypeKind::String, ()))
        .unwrap();
    assert_eq!(
        fixture.transaction.submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            fixture.ticket.input(),
            ProbeSubmission::Accepted((observation).close_preparation(())),
        ),
        Err(protocol_error(
            TypeConstraintSourceProtocolInvariant::Ticket
        ))
    );
    let contribution = fixture.observe();
    fixture
        .transaction
        .submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            fixture.ticket.input(),
            ProbeSubmission::Accepted((contribution).close_preparation(())),
        )
        .unwrap();
    assert!(
        fixture
            .transaction
            .next_probe(&mut fixture.context, &mut effect_graph)
            .unwrap()
            .is_none()
    );
    assert_eq!(fixture.transaction.frontier.len(), 2);
}

#[test]
fn an_outstanding_probe_cannot_be_skipped_by_advancing_or_closing() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut fixture = forked_probe(&cancellation, &mut effect_graph);
    assert!(matches!(
        fixture
            .transaction
            .next_probe(&mut fixture.context, &mut effect_graph),
        Err(TypeConstraintError::Invariant(
            TypeConstraintInvariant::SourceProtocol(TypeConstraintSourceProtocolInvariant::Ticket)
        ))
    ));
    assert_eq!(
        fixture
            .transaction
            .close(&mut fixture.context, &mut effect_graph),
        Err(protocol_error(
            TypeConstraintSourceProtocolInvariant::Outcome
        ))
    );
    assert_eq!(fixture.transaction.materialization.pending_len(), 0);
    let contribution = fixture.observe();
    fixture
        .transaction
        .submit_probe(
            &mut fixture.context,
            &mut effect_graph,
            fixture.ticket.input(),
            ProbeSubmission::Accepted((contribution).close_preparation(())),
        )
        .unwrap();
    assert!(
        fixture
            .transaction
            .next_probe(&mut fixture.context, &mut effect_graph)
            .unwrap()
            .is_none()
    );
    fixture
        .transaction
        .close(&mut fixture.context, &mut effect_graph)
        .unwrap();
    assert_eq!(fixture.transaction.materialization.pending_len(), 2);
}
#[test]
fn fixed_effect_evidence_survives_candidate_sealing() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (parameters, variable) = effect_scope();
    let effect_key = parameters
        .effect_contract()
        .variables()
        .next()
        .expect("effect parameter")
        .variable()
        .clone();
    let cancellation = AtomicBool::new(false);
    let (mut context, test_parameters) =
        ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
            // This test checks semantic preservation, not a fixed operation
            // count. Decision construction and completion are now metered too.
            TypeConstraintLimits::new(1_024, 1_024, 16, 16),
            &cancellation,
            parameters,
        )
        .into_parts();
    let mut transaction = TypeConstraintTransaction::initialize_fixture(
        &mut context,
        &mut effect_graph,
        (),
        test_parameters,
        None,
    )
    .unwrap();
    let known = EffectRow::closed(EffectSet::from_labels(["fs.read"]).unwrap());
    transaction.constrain_effect_equality(
        &mut context,
        &mut effect_graph,
        &PreparedEffectRow::Canonical(EffectRow::open(EffectSet::new(), variable)),
        &PreparedEffectRow::Canonical(known.clone()),
    );
    let solved = transaction
        .finish(&mut context, &mut effect_graph, |left, right, _| {
            Ok(left == right)
        })
        .expect("fixed effect solution");
    assert_eq!(
        solved
            .component
            .selected()
            .solution()
            .effect_bindings()
            .map(|(key, value)| (key.value(), value.value()))
            .collect::<Vec<_>>(),
        vec![(&effect_key, &known)],
    );
}

#[test]
fn fixed_effect_evidence_rejects_shrinking_and_expanding_function_relations() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    for shrink in [true, false] {
        let (parameters, variable) = effect_scope();
        let cancellation = AtomicBool::new(false);
        let (mut context, test_parameters) =
            ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
                TypeConstraintLimits::new(1_024, 1_024, 16, 16),
                &cancellation,
                parameters,
            )
            .into_parts();
        let mut transaction = TypeConstraintTransaction::initialize_fixture(
            &mut context,
            &mut effect_graph,
            (),
            test_parameters,
            None,
        )
        .unwrap();
        let projected = EffectRow::open(EffectSet::new(), variable);
        transaction.constrain_effect_equality(
            &mut context,
            &mut effect_graph,
            &PreparedEffectRow::Canonical(projected.clone()),
            &PreparedEffectRow::Canonical(EffectRow::closed(
                EffectSet::from_labels(["fs.read"]).unwrap(),
            )),
        );
        let projected = TypeKind::function_with_canonical_effects([], TypeKind::I64, projected);
        let incompatible = TypeKind::function_with_canonical_effects(
            [],
            TypeKind::I64,
            EffectRow::closed(if shrink {
                EffectSet::new()
            } else {
                EffectSet::from_labels(["fs.read", "fs.write"]).unwrap()
            }),
        );
        let (pattern, actual) = if shrink {
            (&incompatible, &projected)
        } else {
            (&projected, &incompatible)
        };
        transaction.constrain_application_template(
            &mut context,
            &mut effect_graph,
            pattern,
            actual,
            ConstraintAcceptance::PatternAcceptsActual,
        );
        assert!(matches!(
            transaction.finish(&mut context, &mut effect_graph, |left, right, _| Ok(
                left == right
            )),
            Err(TypeConstraintFailure::Rejected(
                TypeConstraintCandidateFailure::Constraint(
                    TypeConstraintRejection::EffectUnsatisfiable
                )
            ))
        ));
    }
}

#[test]
fn fixed_effect_evidence_abort_cannot_publish_a_partial_equality() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let (parameters, variable) = effect_scope();
    let cancellation = AtomicBool::new(false);
    let (mut setup, path) =
        ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
            TypeConstraintLimits::new(4096, 2048, 16, 16),
            &cancellation,
            parameters,
        )
        .into_path(&mut effect_graph);
    let open = PreparedEffectRow::Canonical(EffectRow::open(EffectSet::new(), variable));
    let fixed = EffectRow::closed(EffectSet::from_labels(["fs.read"]).unwrap());
    let retained_terms = effect_graph.retained_terms();
    // Sweep from input admission through the last node before graph commit.
    for limit in 1..=128 {
        let mut transaction = TypeConstraintTransaction::from_path(
            &mut setup,
            &mut effect_graph,
            path.root_id(),
            path.clone(),
            None,
        )
        .unwrap();
        let mut context = TypeConstraintContext::with_accounting(LocalConstraintAccounting::new(
            TypeConstraintLimits::new(128, limit, 16, 16),
            &cancellation,
        ));
        transaction.constrain_effect_equality(
            &mut context,
            &mut effect_graph,
            &open,
            &PreparedEffectRow::Canonical(fixed.clone()),
        );
        if !transaction.frontier.is_empty() {
            assert!(limit > 1);
            let solved = transaction
                .finish(&mut setup, &mut effect_graph, |left, right, _| {
                    Ok(left == right)
                })
                .unwrap();
            assert_eq!(
                solved
                    .component
                    .selected()
                    .solution()
                    .effect_bindings()
                    .map(|(_, row)| row.value())
                    .collect::<Vec<_>>(),
                vec![&fixed],
            );
            return;
        }
        assert_eq!(effect_graph.retained_terms(), retained_terms);
        assert_eq!(transaction.materialization.pending_len(), 0);
        assert!(transaction.materialization.records_are_empty());
        assert!(matches!(
            transaction.finish(&mut context, &mut effect_graph, |left, right, _| Ok(left == right)),
            Err(TypeConstraintFailure::Abort(TypeConstraintAbort::NodeLimit {
                actual,
                limit: observed,
            })) if actual == limit + 1 && observed == limit
        ));
    }
    panic!("fixed effect equality must complete at an admissible node limit");
}

fn source_frontier<A: TypeConstraintAccounting>(
    context: &mut TypeConstraintContext<'_, A, NoConstraintClient>,
    graph: &mut crate::effect_row::prepared::PreparedEffectGraph,
    path: &ConstraintPath<NoConstraintClient>,
) -> TypeConstraintTransaction<NoConstraintClient> {
    let parameter = path
        .root_scope()
        .parameters()
        .type_reference(&parameter().into())
        .expect("opened candidate parameter");
    let [first, second] = [(); 2].map(|()| {
        let mut path = context.fork_path(path).expect("admitted frontier row");
        path.bindings
            .insert(parameter.clone(), context.fixture_operand(TypeKind::I64));
        path.lineage
            .probe_trace
            .push(source::ActiveConstraintProbe {
                source: ConstraintSourceId::new(path.root_id(), ()),
                source_ordinal: PreparedSourceOrdinal {
                    application: path.root_id(),
                    ordinal: 0,
                },
                branch: SourceProbeObservation::closed_for_test((), ()),
                selection: StoredSourceSelection::Unchecked,
                prepared_source_projection: PreparedConstraintSourceProjection::Scalar,
                value_expected: None,
                actual: context.fixture_operand(TypeKind::I64),
            });
        path
    });
    let mut transaction =
        TypeConstraintTransaction::from_path(context, graph, path.root_id(), first, None).unwrap();
    transaction.frontier.push(second);
    transaction
}

fn fixture_source_frontier(
    graph: &mut crate::effect_row::prepared::PreparedEffectGraph,
    cancellation: &AtomicBool,
) -> TypeConstraintTransaction<NoConstraintClient> {
    let (mut setup, path) = ConstraintTestSetup::<LocalConstraintAccounting<'_>, _>::with_scope(
        TypeConstraintLimits::new(4096, 2048, 128, 128),
        cancellation,
        scope(),
    )
    .into_path(graph);
    source_frontier(&mut setup, graph, &path)
}

#[test]
fn sealed_branch_equivalence_is_decided_by_its_live_owner_and_propagates_failure() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    for decision in [Some(true), Some(false), None] {
        let cancellation = AtomicBool::new(false);
        let (mut context, path) =
            ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
                TypeConstraintLimits::new(4096, 2048, 128, 128),
                &cancellation,
                scope(),
            )
            .into_path(&mut effect_graph);
        let mut transaction = source_frontier(&mut context, &mut effect_graph, &path);
        while let Some(mut ticket) = transaction
            .next_materialization_ticket(&mut context, &mut effect_graph)
            .unwrap()
        {
            transaction
                .validate_materialization_callback_begin(&ticket)
                .unwrap();
            let binding = ticket.bind_callback().unwrap();
            ticket.validate_callback_binding(&binding).unwrap();
            let closed = ticket
                .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
                .unwrap();
            transaction
                .submit_closed_materialization(ticket, closed)
                .unwrap();
        }
        let mut comparisons = 0;
        let result = transaction.finish_alternatives(&mut context, &mut effect_graph, |_, _, _| {
            comparisons += 1;
            decision.ok_or(TypeConstraintFailure::Abort(TypeConstraintAbort::Cancelled))
        });
        assert_eq!(comparisons, 1);
        match decision {
            Some(true) => assert_eq!(result.unwrap().len(), 1),
            Some(false) => assert_eq!(result.unwrap().len(), 2),
            None => assert!(matches!(
                result,
                Err(TypeConstraintFailure::Abort(TypeConstraintAbort::Cancelled))
            )),
        }
    }
}

#[test]
fn advancing_materialization_preserves_the_queue_until_the_current_ticket_is_submitted() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let (mut context, path) =
        ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
            TypeConstraintLimits::new(4096, 2048, 128, 128),
            &cancellation,
            scope(),
        )
        .into_path(&mut effect_graph);
    let mut transaction = source_frontier(&mut context, &mut effect_graph, &path);
    for remaining in [1, 0] {
        let mut ticket = transaction
            .next_materialization_ticket(&mut context, &mut effect_graph)
            .unwrap()
            .expect("every retained path is materialized");
        assert!(matches!(
            transaction.next_materialization_ticket(&mut context, &mut effect_graph),
            Err(MaterializationImmediateFailure::Invariant(
                TypeConstraintFailureInvariant::Constraint(
                    TypeConstraintInvariant::SourceProtocol(
                        TypeConstraintSourceProtocolInvariant::Ticket
                    )
                )
            ))
        ));
        assert_eq!(transaction.materialization.pending_len(), remaining);
        transaction
            .validate_materialization_callback_begin(&ticket)
            .unwrap();
        let binding = ticket.bind_callback().unwrap();
        ticket.validate_callback_binding(&binding).unwrap();
        let closed = ticket
            .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
            .unwrap();
        transaction
            .submit_closed_materialization(ticket, closed)
            .unwrap();
    }
    assert!(
        transaction
            .next_materialization_ticket(&mut context, &mut effect_graph)
            .unwrap()
            .is_none()
    );
    transaction
        .finish(&mut context, &mut effect_graph, |left, right, _| {
            Ok(left == right)
        })
        .expect("both equivalent paths completed");
}

#[test]
fn a_completed_alternative_cannot_hide_an_outstanding_materialization() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let (mut context, path) =
        ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
            TypeConstraintLimits::new(4096, 2048, 128, 128),
            &cancellation,
            scope(),
        )
        .into_path(&mut effect_graph);
    let mut transaction = source_frontier(&mut context, &mut effect_graph, &path);
    let mut first = transaction
        .next_materialization_ticket(&mut context, &mut effect_graph)
        .unwrap()
        .unwrap();
    first.bind_callback().unwrap();
    let closed = first
        .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
        .unwrap();
    transaction
        .submit_closed_materialization(first, closed)
        .unwrap();
    let _outstanding = transaction
        .next_materialization_ticket(&mut context, &mut effect_graph)
        .unwrap()
        .unwrap();
    assert!(matches!(
        transaction.finish(&mut context, &mut effect_graph, |left, right, _| Ok(
            left == right
        )),
        Err(TypeConstraintFailure::Invariant(
            TypeConstraintFailureInvariant::Constraint(TypeConstraintInvariant::SourceProtocol(
                TypeConstraintSourceProtocolInvariant::Outcome
            ))
        ))
    ));
}

#[test]
fn completion_and_comparison_limits_prevent_partial_materialization_ticket_issuance() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    let mut first_accepted_limit = None;
    for limit in 4..=256 {
        let mut transaction = fixture_source_frontier(&mut effect_graph, &cancellation);
        let mut context = TypeConstraintContext::with_accounting(LocalConstraintAccounting::new(
            TypeConstraintLimits::new(4096, limit, 16, 16),
            &cancellation,
        ));
        let result = transaction.close(&mut context, &mut effect_graph);
        match result {
            Err(TypeConstraintError::Abort(TypeConstraintAbort::NodeLimit {
                actual,
                limit: observed,
            })) => {
                assert_eq!(observed, limit);
                assert_eq!(actual, limit + 1);
                assert_eq!(transaction.materialization.pending_len(), 0);
                assert!(transaction.materialization.records_are_empty());
                assert!(
                    transaction
                        .next_materialization_ticket(&mut context, &mut effect_graph)
                        .unwrap()
                        .is_none()
                );
                assert!(
                    matches!(transaction.finish(&mut context, &mut effect_graph, |left, right, _| Ok(left == right)), Err(TypeConstraintFailure::Abort(
                    TypeConstraintAbort::NodeLimit { actual, limit: observed }
                )) if actual == limit + 1 && observed == limit)
                );
            }
            Ok(()) => {
                assert_eq!(transaction.materialization.pending_len(), 2);
                assert!(transaction.materialization.records_are_empty());
                first_accepted_limit = Some(limit);
                break;
            }
            Err(error) => panic!("unexpected completion failure at limit {limit}: {error:?}"),
        }
    }
    assert!(first_accepted_limit.is_some_and(|limit| limit > 5));
}

#[test]
fn incomplete_alternatives_are_rejected_before_any_materialization() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    for (retain_valid_alternative, source_demand) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let (mut context, path) =
            ConstraintTestSetup::<LocalConstraintAccounting<'_>, NoConstraintClient>::with_scope(
                TypeConstraintLimits::new(4096, 2048, 128, 128),
                &cancellation,
                scope(),
            )
            .into_path(&mut effect_graph);
        let mut transaction = source_frontier(&mut context, &mut effect_graph, &path);
        for path in transaction
            .frontier
            .iter_mut()
            .skip(usize::from(retain_valid_alternative))
        {
            if source_demand {
                let unresolved = path.bindings.keys().next().unwrap().clone();
                let probe = &mut path.lineage.probe_trace[0];
                probe.actual = context.fixture_operand(TypeKind::GenericParam(unresolved));
            }
            path.bindings.clear();
        }
        let ticket = transaction
            .next_materialization_ticket(&mut context, &mut effect_graph)
            .unwrap();
        if retain_valid_alternative {
            let mut ticket = ticket.expect("only the complete alternative is materialized");
            assert_eq!(ticket.requests().len(), 1);
            ticket.bind_callback().unwrap();
            let closed = ticket
                .bind_closed_submission(ClosedMaterializationSubmission::Sealed(()))
                .unwrap();
            transaction
                .submit_closed_materialization(ticket, closed)
                .unwrap();
            assert!(
                transaction
                    .next_materialization_ticket(&mut context, &mut effect_graph)
                    .unwrap()
                    .is_none()
            );
            transaction
                .finish(&mut context, &mut effect_graph, |left, right, _| {
                    Ok(left == right)
                })
                .expect("complete alternative remains viable");
        } else {
            assert!(ticket.is_none());
            assert_eq!(transaction.materialization.pending_len(), 0);
            assert!(transaction.materialization.records_are_empty());
            assert!(
                transaction
                    .next_materialization_ticket(&mut context, &mut effect_graph)
                    .unwrap()
                    .is_none()
            );
            assert!(matches!(
                transaction.finish(&mut context, &mut effect_graph, |left, right, _| Ok(
                    left == right
                )),
                Err(TypeConstraintFailure::Rejected(
                    TypeConstraintCandidateFailure::Constraint(
                        TypeConstraintRejection::IncompleteInstantiation { .. }
                    )
                ))
            ));
        }
    }
}

struct CancelDuringComparison<'a> {
    cancellation: &'a AtomicBool,
    limits: TypeConstraintLimits,
    nodes: u64,
    first_comparison_node: u64,
}

#[derive(Default)]
struct AccountingReceipt {
    commits: Cell<u32>,
    branches: Cell<u64>,
}

struct ContextLifetimeAccounting<'a> {
    cancellation: &'a AtomicBool,
    receipt: &'a AccountingReceipt,
    proposed: TypeConstraintWorkReport,
    committed: bool,
}

impl TypeConstraintAccounting for ContextLifetimeAccounting<'_> {
    fn charge_constraint(
        &mut self,
        delta: &TypeConstraintWorkReport,
        _limits: TypeConstraintLimits,
    ) -> Result<(), TypeConstraintError> {
        self.proposed = self.proposed.checked_add(delta)?;
        Ok(())
    }

    fn commit(&mut self) {
        if !self.committed {
            self.receipt.branches.set(self.proposed.branches);
            self.receipt.commits.set(self.receipt.commits.get() + 1);
            self.committed = true;
        }
    }
}

impl<'a> TypeConstraintContextIssuer<'a> for ContextLifetimeAccounting<'a> {
    fn context_limits(&self) -> TypeConstraintLimits {
        TypeConstraintLimits::new(4096, 2048, 1, 128)
    }

    fn context_cancellation(&self) -> &'a AtomicBool {
        self.cancellation
    }
}

#[test]
fn transaction_completion_cannot_release_or_reset_the_surrounding_context() {
    let mut effect_graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let cancellation = AtomicBool::new(false);
    for complete in [false, true] {
        let receipt = AccountingReceipt::default();
        let mut context = TypeConstraintContext::with_accounting(ContextLifetimeAccounting {
            cancellation: &cancellation,
            receipt: &receipt,
            proposed: TypeConstraintWorkReport::default(),
            committed: false,
        });
        let first = TypeConstraintTransaction::<NoConstraintClient>::initialize_fixture(
            &mut context,
            &mut effect_graph,
            (),
            TypeConstraintParameterScope::empty(),
            None,
        )
        .unwrap();
        if complete {
            first
                .finish(&mut context, &mut effect_graph, |left, right, _| {
                    Ok(left == right)
                })
                .unwrap();
        } else {
            drop(first);
        }
        assert_eq!(receipt.commits.get(), 0);

        assert!(matches!(
            TypeConstraintTransaction::<NoConstraintClient>::initialize_fixture(
                &mut context,
                &mut effect_graph,
                (),
                TypeConstraintParameterScope::empty(),
                None,
            ),
            Err(super::super::TypeConstraintInitializationFailure::Abort(
                TypeConstraintAbort::BranchLimit {
                    actual: 2,
                    limit: 1
                }
            ))
        ));
        assert_eq!(receipt.commits.get(), 0);
        drop(context);
        assert_eq!(receipt.commits.get(), 1);
        assert_eq!(receipt.branches.get(), 1);
    }
}

impl TypeConstraintAccounting for CancelDuringComparison<'_> {
    fn charge_constraint(
        &mut self,
        delta: &TypeConstraintWorkReport,
        _limits: TypeConstraintLimits,
    ) -> Result<(), TypeConstraintError> {
        self.nodes += delta.nodes();
        if self.nodes == self.first_comparison_node {
            self.cancellation.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn commit(&mut self) {}
}

impl<'a> TypeConstraintContextIssuer<'a> for CancelDuringComparison<'a> {
    fn context_limits(&self) -> TypeConstraintLimits {
        self.limits
    }

    fn context_cancellation(&self) -> &'a AtomicBool {
        self.cancellation
    }
}

#[test]
fn comparison_cancellation_prevents_materialization_ticket_issuance() {
    let cancellation = AtomicBool::new(false);
    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let mut transaction = fixture_source_frontier(&mut graph, &cancellation);
    let limits = TypeConstraintLimits::new(4096, 2048, 128, 128);
    let mut measure = TypeConstraintContext::with_accounting(LocalConstraintAccounting::new(
        limits,
        &cancellation,
    ));
    // Measure the real normalization and completion on a separate fixture.
    // Cancel on the first node charged by comparing the two completed rows.
    measure
        .with_effect_transaction(&mut graph, |context, graph| {
            let mut normalized = Vec::new();
            for path in core::mem::take(&mut transaction.frontier) {
                let NormalizedPath::Acyclic(path) =
                    transaction.normalize_path(path, graph, context)?
                else {
                    panic!("the fixture has two acyclic alternatives");
                };
                normalized.push(path);
            }
            for path in normalized {
                TypeConstraintTransaction::complete_component(
                    &path,
                    transaction.application,
                    graph,
                    context,
                )?;
            }
            Ok::<_, TypeConstraintError>(())
        })
        .unwrap();
    let first_comparison_node = measure.accounting_mut().report().nodes() + 1;

    let mut graph = crate::effect_row::prepared::PreparedEffectGraph::default();
    let mut transaction = fixture_source_frontier(&mut graph, &cancellation);
    let mut context = TypeConstraintContext::with_accounting(CancelDuringComparison {
        cancellation: &cancellation,
        limits,
        nodes: 0,
        first_comparison_node,
    });
    assert_eq!(
        transaction.close(&mut context, &mut graph),
        Err(TypeConstraintError::Abort(TypeConstraintAbort::Cancelled))
    );
    assert_eq!(transaction.materialization.pending_len(), 0);
    assert!(transaction.materialization.records_are_empty());
    cancellation.store(false, Ordering::Release);
    assert!(
        transaction
            .next_materialization_ticket(&mut context, &mut graph)
            .unwrap()
            .is_none()
    );
}
