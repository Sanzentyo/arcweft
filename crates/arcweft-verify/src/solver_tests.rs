use super::*;
use crate::smt::ProofExpr;

fn obligation(id: &str, kind: ProofObligationKind, smt: Option<SmtProblem>) -> ProofObligation {
    ProofObligation {
        id: id.to_owned(),
        kind,
        contract: None,
        message: String::new(),
        subject: None,
        source: None,
        insertion_target: None,
        discharge: ProofDischarge::Missing,
        smt,
        proof_artifact: None,
        statement: None,
    }
}

fn query(name: &str) -> ProofObligation {
    let problem = SmtProblem::counterexample(name, vec![], [], ProofExpr::bool(true), vec![]);
    obligation(name, ProofObligationKind::AssertionProof, Some(problem))
}

#[test]
fn discharge_does_not_match_labels_or_reconstruct_diagnostic_text() {
    let mut report = VerificationReport::default();
    report.policy.backend = BackendKind::Oxiz;
    report.policy.mode = VerificationMode::Test;
    for name in ["open", "proven"] {
        let mut row = query(name);
        row.id = "shared-display-label".to_owned();
        report.push_obligation(row, PendingReason::UnresolvedProof(None));
    }
    report.diagnostics.reverse();
    report.diagnostics[0].message = "localized".to_owned();
    let still_open = report.diagnostics[1].pending_owner;

    report.solve_with(|_, problem| {
        Ok(SmtCheck::new(match problem.name.as_str() {
            "open" => SmtOutcome::Unknown,
            "proven" => SmtOutcome::Unsat,
            _ => unreachable!(),
        }))
    });
    assert!(report.obligations[0].discharge.is_missing());
    assert!(report.obligations[1].discharge.is_machine_proven());
    let [pending, failure] = report.diagnostics.as_slice() else {
        panic!("expected one unresolved claim and one solver failure");
    };
    assert!(still_open.is_some());
    assert_eq!(pending.pending_owner, still_open);
    assert!(failure.pending_owner.is_none());
    assert!(report.has_solver_failures());
}

#[test]
fn only_encoded_queries_reach_the_adapter_and_each_answer_stays_on_its_row() {
    let mut report = VerificationReport {
        policy: VerificationPolicy {
            mode: VerificationMode::Test,
            backend: BackendKind::Emit,
            allow_trusted_proofs: false,
        },
        obligations: vec![
            obligation("lifetime", ProofObligationKind::LifetimePromotion, None),
            obligation("unsupported", ProofObligationKind::AssertionProof, None),
            query("unknown"),
            query("failed"),
            query("proved"),
        ],
        ..VerificationReport::default()
    };
    let before_emit = report.clone();
    report.solve_with(|_, _| panic!("emit must not call a solver"));
    assert_eq!(report, before_emit);

    report.policy.backend = BackendKind::Oxiz;
    let mut calls = Vec::new();
    report.solve_with(|id, problem| {
        assert_eq!(id, problem.name);
        calls.push(problem.name.clone());
        match id {
            "unknown" => Ok(SmtCheck::new(SmtOutcome::Unknown)),
            "failed" => Err(SmtError::new("test adapter")),
            "proved" => Ok(SmtCheck::new(SmtOutcome::Unsat)),
            _ => panic!("unexpected solver call: {id}"),
        }
    });
    assert_eq!(calls, ["unknown", "failed", "proved"]);
    let [skipped, unknown, failed, proved] = report.solver_checks.as_slice() else {
        panic!("expected one unavailable input and three adapter calls");
    };
    assert_eq!(skipped.obligation, "lifetime");
    assert_eq!(skipped.outcome, Some(SmtOutcome::Unknown));
    assert!(skipped.error.is_some() && skipped.model.is_empty() && skipped.raw_output.is_none());
    assert_eq!(unknown.outcome, Some(SmtOutcome::Unknown));
    assert!(unknown.error.is_none());
    assert!(failed.outcome.is_none() && failed.error.is_some());
    assert!(
        [skipped, unknown, failed]
            .into_iter()
            .all(SolverCheck::is_failure)
    );
    assert!(proved.proves_claim() && !proved.is_failure());
    assert!(
        report.obligations[..4]
            .iter()
            .all(|item| item.discharge.is_missing())
    );
    assert_eq!(
        report.obligations[4].discharge,
        ProofDischarge::Solver {
            backend: BackendKind::Oxiz
        }
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .map(|d| d.obligation.as_deref())
            .collect::<Vec<_>>(),
        [Some("lifetime"), Some("unknown"), Some("failed")]
    );
}
