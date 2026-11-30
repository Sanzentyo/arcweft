use arcweft_core::{
    step::{RuntimeStepBudget, RuntimeStepInput, RuntimeStepOptions, RuntimeStepResult},
    task::{
        LogicalEpoch, RuntimeRecoverableTaskDispatch, TaskDispatchIdentity,
        TaskPublicationRevision, TaskRequest, TaskSequence,
    },
};

/// Drives the restored executor's dispatch handshake without executing a new
/// operation or advancing narrative time. The caller still observes every new
/// launch and retirement from the source execution's ordinary steps.
pub(super) fn reensure_program_tasks(
    recoverable: Vec<RuntimeRecoverableTaskDispatch>,
    step: impl FnOnce(RuntimeStepInput, RuntimeStepOptions) -> RuntimeStepResult,
) {
    let mut expected: Vec<_> = recoverable
        .into_iter()
        .filter(|launch| launch.needs_reensure)
        .map(|launch| launch.submission)
        .collect();
    if expected.is_empty() {
        return;
    }
    assert!(
        expected
            .iter()
            .all(|task| matches!(task.spec().request, TaskRequest::Program(_)))
    );
    let result = step(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            budget: RuntimeStepBudget { max_ops: 0 },
            max_new_task_requests: 0,
            ..Default::default()
        },
    );
    assert_eq!(result.stats.executed_ops, 0);
    assert!(
        result.output.diagnostics.is_empty(),
        "{:?}",
        result.output.diagnostics
    );
    assert!(result.output.effects.line.is_empty());
    assert!(result.output.requests.host_calls.is_empty());
    let mut actual = result.output.requests.tasks;
    let correlation = |task: &arcweft_core::task::TaskSubmission| task.handle().correlation;
    expected.sort_by_key(correlation);
    actual.sort_by_key(correlation);
    assert_eq!(
        actual, expected,
        "checkpoint re-presents the complete original dispatches"
    );
    let mut retirement_ids = std::collections::BTreeSet::new();
    for report in result.output.requests.program_task_completions {
        let id = report.handle().correlation;
        assert!(
            retirement_ids.insert(id),
            "one replay of each pending retirement"
        );
        let index = actual.binary_search_by_key(&id, correlation).unwrap();
        let identity = TaskDispatchIdentity::new(
            id,
            LogicalEpoch(0),
            TaskSequence(u64::try_from(index).unwrap()),
        );
        report
            .bind_publication(&actual[index], identity, TaskPublicationRevision::FIRST)
            .expect("the replayed retirement authenticates its matching original Source");
    }
}
