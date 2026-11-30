use crate::session_save::BundleSessionTaskDispatchSnapshot;
use arcweft_core::task::{
    CancelScopeId, GenerationId, LogicalEpoch, RuntimeRecoverableTaskDispatch, RuntimeTaskFailure,
    RuntimeTaskFailureKind, RuntimeTaskIngress, TaskDispatchIdentity, TaskDispatchStart, TaskEvent,
    TaskEventKind, TaskId, TaskPublicationCursor, TaskPublicationRevision, TaskSequence,
    TaskSubmission,
};
pub use arcweft_core::task::{RuntimeTaskCancelOutcome, RuntimeTaskCancelTarget};
use arcweft_core::value::{RuntimeBundleAssetContext, RuntimePayload};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Runtime-owned lifecycle status for a host task projection.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeTaskStatus {
    Pending,
    Running,
    Completed,
    Cancelled,
    Failed,
}

impl RuntimeTaskStatus {
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        !self.is_active()
    }
    #[must_use]
    pub fn from_event_kind(kind: &TaskEventKind) -> Self {
        match kind {
            TaskEventKind::ProgramTerminal(status) => match status {
                arcweft_core::task::ProgramTaskTerminal::Completed => Self::Completed,
                arcweft_core::task::ProgramTaskTerminal::Failed(_) => Self::Failed,
                arcweft_core::task::ProgramTaskTerminal::Cancelled => Self::Cancelled,
            },
            TaskEventKind::Ready(_) => Self::Completed,
            TaskEventKind::InfrastructureFailure(_) => Self::Failed,
            TaskEventKind::Cancelled => Self::Cancelled,
            TaskEventKind::Progress(_) => Self::Running,
        }
    }
}

/// Accepted correlation, private attempt fence and publication position for one task.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeTaskRecord {
    pub dispatch: TaskDispatchIdentity,
    pub status: RuntimeTaskStatus,
    pub cursor: Option<TaskPublicationCursor>,
    pub cancel_scope: CancelScopeId,
    pub execution: arcweft_core::task::TaskExecutionKind,
}

impl RuntimeTaskRecord {
    #[must_use]
    pub fn from_dispatch(dispatch: &HostTaskDispatch) -> Self {
        Self {
            dispatch: dispatch.identity(),
            status: RuntimeTaskStatus::Pending,
            cursor: dispatch.publication_cursor(),
            cancel_scope: dispatch.task.spec().cancel_scope.clone(),
            execution: dispatch.task.spec().request.kind(),
        }
    }
    fn cancel_event(&self, revision: TaskPublicationRevision) -> TaskEvent {
        TaskEvent::from_dispatch(self.dispatch.clone(), revision, TaskEventKind::Cancelled)
    }
    #[must_use]
    pub fn matches_cancel_target(&self, target: &RuntimeTaskCancelTarget) -> bool {
        target.matches(&self.dispatch.correlation.task_id, &self.cancel_scope)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeTaskListOptions {
    pub include_completed: bool,
}

pub trait RuntimeTaskOwner {
    fn runtime_tasks(&self, options: RuntimeTaskListOptions) -> Vec<RuntimeTaskRecord>;
    fn cancel_runtime_tasks(&mut self, target: RuntimeTaskCancelTarget)
    -> RuntimeTaskCancelOutcome;
}

/// Driver projection indexed by accepted task identity, never publication sequence.
#[derive(Debug, Default, PartialEq)]
pub struct RuntimeTaskRegistry {
    records: BTreeMap<TaskId, RuntimeTaskRecord>,
    pending_events: Vec<RuntimeTaskIngress>,
}

impl RuntimeTaskRegistry {
    pub(crate) fn owns_active_dispatch(&self, dispatch: &HostTaskDispatch) -> bool {
        self.records
            .get(&dispatch.task.task_id())
            .is_some_and(|record| {
                record.status.is_active()
                    && record.dispatch == dispatch.identity()
                    && record.cursor == dispatch.publication_cursor()
                    && record.cancel_scope == dispatch.task.spec().cancel_scope
                    && record.execution == dispatch.task.spec().request.kind()
            })
    }

    pub(crate) fn has_active_program_tasks(&self) -> bool {
        self.records.values().any(|record| {
            record.execution == arcweft_core::task::TaskExecutionKind::Program
                && record.status.is_active()
        })
    }
    #[must_use]
    pub(crate) fn contains_sequence(&self, sequence: TaskSequence) -> bool {
        self.records
            .values()
            .any(|record| record.dispatch.sequence == sequence)
    }
    pub(crate) fn snapshot_recoverable(
        &self,
        launches: &[RuntimeRecoverableTaskDispatch],
        next_sequence: u64,
    ) -> Result<Vec<BundleSessionTaskDispatchSnapshot>, String> {
        if self.active_count() != launches.len() {
            return Err(
                "active driver dispatches differ from the recoverable runtime launches".to_owned(),
            );
        }
        let mut seen = BTreeSet::new();
        let mut rows = Vec::with_capacity(launches.len());
        for launch in launches {
            let correlation = launch.submission.handle().correlation;
            if !seen.insert(correlation) {
                return Err("duplicate recoverable runtime launch".to_owned());
            }
            let record = self
                .records
                .get(&correlation.task_id)
                .filter(|record| record.status.is_active())
                .ok_or_else(|| "recoverable launch has no active driver dispatch".to_owned())?;
            if record.dispatch.correlation != correlation
                || record.dispatch.sequence.0 >= next_sequence
                || record.cancel_scope != launch.submission.spec().cancel_scope
                || record.execution != launch.submission.spec().request.kind()
                || record.cursor != launch.publication
                || (record.status == RuntimeTaskStatus::Running) != record.cursor.is_some()
            {
                return Err("recoverable dispatch or publication disagrees with driver".to_owned());
            }
            let last_publication_revision = record
                .cursor
                .map(|cursor| {
                    std::num::NonZeroU64::new(cursor.sequence.0)
                        .map(TaskPublicationRevision::new)
                        .ok_or_else(|| "accepted publication sequence cannot be zero".to_owned())
                })
                .transpose()?;
            if !launch.matches_dispatch_start(&TaskDispatchStart::new(
                record.dispatch.clone(),
                last_publication_revision,
            )) {
                return Err("recoverable dispatch changed its publication identity".to_owned());
            }
            rows.push(BundleSessionTaskDispatchSnapshot {
                correlation,
                logical_epoch: record.dispatch.logical_epoch,
                sequence: record.dispatch.sequence,
                last_publication_revision,
                status: record.status,
            });
        }
        rows.sort_by_key(|row| row.sequence);
        Ok(rows)
    }
    pub(crate) fn restore_recoverable(
        rows: &[BundleSessionTaskDispatchSnapshot],
        launches: &[RuntimeRecoverableTaskDispatch],
        next_sequence: u64,
    ) -> Result<Self, String> {
        if rows.len() != launches.len() {
            return Err("saved dispatches and restored runtime launches differ".to_owned());
        }
        let mut registry = Self::default();
        for row in rows {
            let launch = launches
                .iter()
                .find(|launch| launch.submission.handle().correlation == row.correlation)
                .ok_or_else(|| "saved dispatch has no restored accepted launch".to_owned())?;
            let start = TaskDispatchStart::new(
                TaskDispatchIdentity::new(row.correlation, row.logical_epoch, row.sequence),
                row.last_publication_revision,
            );
            if !launch.needs_reensure
                || !launch.matches_dispatch_start(&start)
                || row.sequence.0 >= next_sequence
                || !row.status.is_active()
                || (row.status == RuntimeTaskStatus::Running)
                    != row.last_publication_revision.is_some()
                || registry.contains_sequence(row.sequence)
                || registry.records.contains_key(&row.correlation.task_id)
            {
                return Err(
                    "saved dispatch cannot be recovered at its original frontier".to_owned(),
                );
            }
            registry.register_dispatch(&HostTaskDispatch {
                logical_epoch: row.logical_epoch,
                sequence: row.sequence,
                task: launch.submission.clone(),
                last_publication_revision: row.last_publication_revision,
                bundle_asset_context: None,
            });
            registry
                .records
                .get_mut(&row.correlation.task_id)
                .expect("registered dispatch exists")
                .status = row.status;
        }
        if registry.snapshot_recoverable(launches, next_sequence)? != rows {
            return Err("restored dispatch projection differs".to_owned());
        }
        Ok(registry)
    }
    pub fn register_dispatch(&mut self, dispatch: &HostTaskDispatch) {
        assert!(
            !self.contains_sequence(dispatch.sequence),
            "dispatch attempt sequence must be unique"
        );
        assert!(
            self.records
                .insert(
                    dispatch.task.task_id(),
                    RuntimeTaskRecord::from_dispatch(dispatch)
                )
                .is_none(),
            "accepted task must have one driver dispatch"
        );
    }
    #[must_use]
    pub(crate) fn active_count(&self) -> usize {
        self.records
            .values()
            .filter(|record| record.status.is_active())
            .count()
    }
    #[must_use]
    pub fn list(&self, options: RuntimeTaskListOptions) -> Vec<RuntimeTaskRecord> {
        self.records
            .values()
            .filter(|record| options.include_completed || record.status.is_active())
            .cloned()
            .collect()
    }
    pub fn apply_task_events(
        &mut self,
        mut events: Vec<RuntimeTaskIngress>,
    ) -> Vec<RuntimeTaskIngress> {
        if !events.is_sorted_by(|left, right| RuntimeTaskIngress::compare(left, right).is_le()) {
            events.sort_by(RuntimeTaskIngress::compare);
        }
        let mut batch = BTreeMap::new();
        for packet in &events {
            let event = packet.event();
            let Some(record) = self.record_for_event(event) else {
                return Vec::new();
            };
            if record.execution != event.kind.execution_kind() {
                return Vec::new();
            }
            match packet {
                RuntimeTaskIngress::Host(_)
                    if matches!(event.kind, TaskEventKind::ProgramTerminal(_)) =>
                {
                    return Vec::new();
                }
                RuntimeTaskIngress::Program(publication)
                    if publication.dispatch() != &record.dispatch =>
                {
                    return Vec::new();
                }
                _ => {}
            }
            let (status, cursor) = batch
                .entry(event.correlation.task_id)
                .or_insert((record.status, record.cursor));
            if status.is_terminal()
                || event.cursor.sequence.0 == 0
                || cursor.is_some_and(|previous| event.cursor <= previous)
                || (matches!(event.kind, TaskEventKind::Progress(_))
                    && event.cursor.sequence.0 == u64::MAX)
            {
                return Vec::new();
            }
            *status = RuntimeTaskStatus::from_event_kind(&event.kind);
            *cursor = Some(event.cursor);
        }
        for (id, (status, cursor)) in batch {
            let record = self
                .records
                .get_mut(&id)
                .expect("event preflight retained task");
            record.status = status;
            record.cursor = cursor;
        }
        events
    }
    fn record_for_event(&self, event: &TaskEvent) -> Option<&RuntimeTaskRecord> {
        self.records
            .get(&event.correlation.task_id)
            .filter(|record| event.belongs_to_dispatch(&record.dispatch))
    }

    /// Borrows dispatches whose local cancellation is queued for step ingress.
    pub(crate) fn pending_host_task_cancellations(&self) -> HostTaskCancellations<'_> {
        let dispatches = self
            .pending_events
            .iter()
            .map(RuntimeTaskIngress::event)
            .filter_map(|event| self.record_for_event(event))
            .filter(|record| record.execution == arcweft_core::task::TaskExecutionKind::Host)
            .map(|record| (record.dispatch.correlation.task_id, &record.dispatch))
            .collect();
        HostTaskCancellations { dispatches }
    }
    #[must_use]
    pub fn generation_for_event(&self, event: &TaskEvent) -> Option<GenerationId> {
        self.record_for_event(event)
            .map(|record| record.dispatch.correlation.generation)
    }
    #[must_use]
    pub fn dispatch_sequence_for_event(&self, event: &TaskEvent) -> Option<TaskSequence> {
        self.record_for_event(event)
            .map(|record| record.dispatch.sequence)
    }
    pub fn cancel(&mut self, target: &RuntimeTaskCancelTarget) -> RuntimeTaskCancelOutcome {
        let mut cancelled = 0;
        for record in self.records.values_mut().filter(|record| {
            record.execution == arcweft_core::task::TaskExecutionKind::Host
                && record.status.is_active()
                && record.matches_cancel_target(target)
        }) {
            let next = record
                .cursor
                .map_or(Some(TaskPublicationRevision::FIRST), |cursor| {
                    std::num::NonZeroU64::new(cursor.sequence.0)
                        .map(TaskPublicationRevision::new)
                        .and_then(TaskPublicationRevision::checked_next)
                })
                .expect("accepted progress reserves a cancellation publication");
            let event = record.cancel_event(next);
            record.status = RuntimeTaskStatus::Cancelled;
            record.cursor = Some(event.cursor);
            self.pending_events.push(event.into());
            cancelled += 1;
        }
        self.pending_events.sort_by(RuntimeTaskIngress::compare);
        RuntimeTaskCancelOutcome {
            cancelled,
            pending_after: self.active_count(),
        }
    }
    pub fn drain_task_events(&mut self) -> Vec<RuntimeTaskIngress> {
        std::mem::take(&mut self.pending_events)
    }
    #[must_use]
    pub fn queued_task_event_count(&self) -> usize {
        self.pending_events.len()
    }
}
impl RuntimeTaskOwner for RuntimeTaskRegistry {
    fn runtime_tasks(&self, options: RuntimeTaskListOptions) -> Vec<RuntimeTaskRecord> {
        self.list(options)
    }
    fn cancel_runtime_tasks(
        &mut self,
        target: RuntimeTaskCancelTarget,
    ) -> RuntimeTaskCancelOutcome {
        self.cancel(&target)
    }
}

/// The session's accepted Host cancellations awaiting Core ingress.
pub struct HostTaskCancellations<'a> {
    dispatches: BTreeMap<TaskId, &'a TaskDispatchIdentity>,
}

impl HostTaskCancellations<'_> {
    pub fn dispatches(&self) -> impl Iterator<Item = &TaskDispatchIdentity> {
        self.dispatches.values().copied()
    }

    /// Discards only buffered publications for the session's cancelled dispatches.
    pub fn remove_retired_publications(&self, events: &mut Vec<RuntimeTaskIngress>) {
        if !self.dispatches.is_empty() {
            events.retain(|packet| {
                let event = packet.event();
                !self
                    .dispatches
                    .get(&event.correlation.task_id)
                    .is_some_and(|dispatch| event.belongs_to_dispatch(dispatch))
            });
        }
    }
}

/// Accepted task with its private physical dispatch order and restart frontier.
#[derive(Clone, Debug, PartialEq)]
pub struct HostTaskDispatch {
    pub logical_epoch: LogicalEpoch,
    pub sequence: TaskSequence,
    pub task: TaskSubmission,
    pub last_publication_revision: Option<TaskPublicationRevision>,
    pub(crate) bundle_asset_context: Option<RuntimeBundleAssetContext>,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum HostTaskDispatchBindingError {
    #[error("dispatch correlation differs from its accepted submission")]
    Correlation {
        expected: arcweft_core::task::TaskCorrelation,
        actual: arcweft_core::task::TaskCorrelation,
    },
    #[error("asset context generation {context:?} differs from accepted task generation {task:?}")]
    AssetGeneration {
        context: GenerationId,
        task: GenerationId,
    },
    #[error("active dispatch has no remaining publication revision")]
    PublicationExhausted,
}

impl HostTaskDispatch {
    /// Binds one accepted receipt to its exact attempt and optional asset image.
    pub fn try_new(
        start: TaskDispatchStart,
        task: TaskSubmission,
        bundle_asset_context: Option<RuntimeBundleAssetContext>,
    ) -> Result<Self, HostTaskDispatchBindingError> {
        let identity = start.identity();
        let expected = task.handle().correlation;
        if identity.correlation != expected {
            return Err(HostTaskDispatchBindingError::Correlation {
                expected,
                actual: identity.correlation,
            });
        }
        if let Some(context) = bundle_asset_context
            && context.generation() != expected.generation
        {
            return Err(HostTaskDispatchBindingError::AssetGeneration {
                context: context.generation(),
                task: expected.generation,
            });
        }
        if start.next_publication_revision().is_none() {
            return Err(HostTaskDispatchBindingError::PublicationExhausted);
        }
        Ok(Self {
            logical_epoch: identity.logical_epoch,
            sequence: identity.sequence,
            task,
            last_publication_revision: start.last_publication_revision(),
            bundle_asset_context,
        })
    }

    #[must_use]
    pub fn identity(&self) -> TaskDispatchIdentity {
        TaskDispatchIdentity::new(
            self.task.handle().correlation,
            self.logical_epoch,
            self.sequence,
        )
    }
    #[must_use]
    pub fn dispatch_start(&self) -> TaskDispatchStart {
        TaskDispatchStart::new(self.identity(), self.last_publication_revision)
    }
    fn publication_cursor(&self) -> Option<TaskPublicationCursor> {
        self.last_publication_revision
            .map(|revision| TaskPublicationCursor {
                logical_epoch: self.logical_epoch,
                sequence: TaskSequence(revision.get()),
            })
    }
    #[must_use]
    pub const fn bundle_asset_context(&self) -> Option<RuntimeBundleAssetContext> {
        self.bundle_asset_context
    }
    pub fn ready(self, value: RuntimePayload) -> TaskEvent {
        self.into_event(TaskEventKind::Ready(value))
    }
    pub fn failed(self, message: impl Into<String>) -> TaskEvent {
        self.into_event(TaskEventKind::InfrastructureFailure(
            RuntimeTaskFailure::new(RuntimeTaskFailureKind::WorkerFailure, message),
        ))
    }
    pub fn progress(self, value: arcweft_core::value::Progress) -> TaskEvent {
        self.into_event(TaskEventKind::Progress(value))
    }
    pub fn into_event(self, kind: TaskEventKind) -> TaskEvent {
        let revision = self
            .dispatch_start()
            .next_publication_revision()
            .expect("active dispatch reserves its next publication");
        self.into_event_at_revision(revision, kind)
    }
    pub fn into_event_at_revision(
        self,
        revision: TaskPublicationRevision,
        kind: TaskEventKind,
    ) -> TaskEvent {
        TaskEvent::from_dispatch(self.identity(), revision, kind)
    }
    pub fn ordering_key(&self) -> (LogicalEpoch, TaskSequence, TaskId) {
        (self.logical_epoch, self.sequence, self.task.task_id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_core::task::{CancelScopeId, HostTaskRequest, TaskClass, TaskPolicy, TaskPriority};
    use arcweft_core::value::RuntimeValue;

    #[test]
    fn completion_preserves_correlation_and_separates_publication_from_attempt() {
        let dispatch = task_dispatch("task.test", "test", 7);
        let identity = dispatch.identity();
        let event = dispatch.ready(unit_payload());
        assert_eq!(event.correlation, identity.correlation);
        assert_eq!(event.cursor.logical_epoch, identity.logical_epoch);
        assert_eq!(event.cursor.sequence, TaskSequence(1));
        assert_eq!(identity.sequence, TaskSequence(7));
    }

    #[test]
    fn dispatch_binding_checks_full_receipt_and_reserves_next_publication() {
        let dispatch = task_dispatch("binding", "scope", 7);
        let accepted = dispatch.task.clone();
        assert_eq!(
            HostTaskDispatch::try_new(dispatch.dispatch_start(), accepted.clone(), None).unwrap(),
            dispatch
        );
        let mut wrong = dispatch.identity();
        wrong.correlation.generation = GenerationId::new(8);
        assert!(matches!(
            HostTaskDispatch::try_new(TaskDispatchStart::new(wrong, None), accepted.clone(), None),
            Err(HostTaskDispatchBindingError::Correlation { .. })
        ));
        assert_eq!(
            HostTaskDispatch::try_new(
                TaskDispatchStart::new(
                    dispatch.identity(),
                    Some(TaskPublicationRevision::new(
                        std::num::NonZeroU64::new(u64::MAX).unwrap()
                    ))
                ),
                accepted,
                None
            ),
            Err(HostTaskDispatchBindingError::PublicationExhausted)
        );
    }

    #[test]
    fn registry_lists_active_tasks_and_filters_completed_by_default() {
        let first = task_dispatch("task.first", "scope.a", 0);
        let second = task_dispatch("task.second", "scope.b", 1);
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&first);
        registry.register_dispatch(&second);

        let accepted = registry.apply_task_events(vec![first.clone().ready(unit_payload()).into()]);

        assert_eq!(accepted.len(), 1);
        assert_eq!(
            registry.list(RuntimeTaskListOptions::default()),
            vec![RuntimeTaskRecord::from_dispatch(&second)]
        );
        let all = registry.list(RuntimeTaskListOptions {
            include_completed: true,
        });
        assert_eq!(all.len(), 2);
        assert_eq!(
            all.iter()
                .find(|record| record.dispatch.correlation == first.task.handle().correlation)
                .unwrap()
                .status,
            RuntimeTaskStatus::Completed
        );
        assert_eq!(
            all.iter()
                .find(|record| record.dispatch.correlation == second.task.handle().correlation)
                .unwrap()
                .status,
            RuntimeTaskStatus::Pending
        );
    }

    #[test]
    fn registry_rejects_unknown_or_mismatched_dispatch_events() {
        let dispatch = task_dispatch("task.first", "scope.a", 7);
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&dispatch);

        let mut wrong_id = dispatch.clone().ready(unit_payload());
        wrong_id.correlation = task_dispatch("task.other", "other", 8)
            .task
            .handle()
            .correlation;
        let mut wrong_epoch = dispatch.clone().ready(unit_payload());
        wrong_epoch.cursor.logical_epoch = LogicalEpoch(wrong_epoch.cursor.logical_epoch.0 + 1);
        let mut unknown = dispatch.clone().ready(unit_payload());
        unknown.correlation = task_dispatch("unknown", "other", 8)
            .task
            .handle()
            .correlation;
        let mut wrong_generation = dispatch.clone().ready(unit_payload());
        wrong_generation.correlation.generation = GenerationId::new(5);

        assert!(
            registry
                .apply_task_events(vec![
                    wrong_id.into(),
                    wrong_epoch.into(),
                    unknown.into(),
                    wrong_generation.into()
                ])
                .is_empty()
        );
        assert_eq!(
            registry.generation_for_event(&dispatch.clone().ready(unit_payload())),
            Some(dispatch.task.spec().generation)
        );
        assert_eq!(
            registry.list(RuntimeTaskListOptions::default())[0].status,
            RuntimeTaskStatus::Pending
        );
        let valid = dispatch.clone().ready(unit_payload());
        let mut invalid = dispatch.clone().ready(unit_payload());
        invalid.correlation.generation = GenerationId::new(5);
        assert!(
            registry
                .apply_task_events(vec![valid.into(), invalid.into()])
                .is_empty()
        );
        assert_eq!(
            registry.list(RuntimeTaskListOptions::default())[0].status,
            RuntimeTaskStatus::Pending
        );
    }

    #[test]
    fn registry_requires_new_revision_within_one_dispatch() {
        use std::num::NonZeroU64;

        let dispatch = task_dispatch("task.first", "scope.a", 7);
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&dispatch);
        let progress = |revision| {
            dispatch.clone().into_event_at_revision(
                TaskPublicationRevision::new(NonZeroU64::new(revision).unwrap()),
                TaskEventKind::Progress(arcweft_core::value::Progress::new(0.5).unwrap()),
            )
        };
        let accepted = registry.apply_task_events(vec![progress(2).into(), progress(1).into()]);
        assert_eq!(
            accepted
                .iter()
                .map(|packet| packet.event().cursor.sequence.0)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(
            registry
                .apply_task_events(vec![progress(2).into(), progress(1).into()])
                .is_empty()
        );
        let ready = dispatch.clone().into_event_at_revision(
            TaskPublicationRevision::new(NonZeroU64::new(3).unwrap()),
            TaskEventKind::Ready(unit_payload()),
        );
        assert_eq!(registry.apply_task_events(vec![ready.into()]).len(), 1);
        assert!(
            registry
                .apply_task_events(vec![progress(4).into()])
                .is_empty()
        );
    }

    #[test]
    fn local_cancellation_advances_the_last_publication_revision() {
        use std::num::NonZeroU64;

        let dispatch = task_dispatch("task.first", "scope.a", 7);
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&dispatch);
        let progress = dispatch.clone().into_event_at_revision(
            TaskPublicationRevision::new(NonZeroU64::new(2).unwrap()),
            TaskEventKind::Progress(arcweft_core::value::Progress::new(0.5).unwrap()),
        );
        assert_eq!(registry.apply_task_events(vec![progress.into()]).len(), 1);
        registry.cancel(&RuntimeTaskCancelTarget::All);
        let cancel = registry.drain_task_events().pop().unwrap();
        assert_eq!(cancel.event().cursor.sequence.0, 3);
        assert!(
            registry
                .apply_task_events(vec![
                    dispatch
                        .into_event_at_revision(
                            TaskPublicationRevision::new(NonZeroU64::new(4).unwrap()),
                            TaskEventKind::Ready(unit_payload()),
                        )
                        .into()
                ])
                .is_empty()
        );
    }

    #[test]
    fn restartable_dispatch_restore_preserves_tuple_and_publication_frontier() {
        use std::num::NonZeroU64;

        let dispatch = task_dispatch("task.first", "scope.a", 7);
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&dispatch);
        let progress = dispatch.clone().into_event_at_revision(
            TaskPublicationRevision::new(NonZeroU64::new(2).unwrap()),
            TaskEventKind::Progress(arcweft_core::value::Progress::new(0.5).unwrap()),
        );
        let publication = TaskPublicationCursor::from_event(&progress);
        assert_eq!(registry.apply_task_events(vec![progress.into()]).len(), 1);
        let mut launch = RuntimeRecoverableTaskDispatch {
            submission: dispatch.task.clone(),
            publication: Some(publication),
            needs_reensure: false,
        };
        let saved = registry.snapshot_recoverable(&[launch.clone()], 8).unwrap();
        assert_eq!(saved[0].last_publication_revision.unwrap().get(), 2);
        launch.needs_reensure = true;
        let mut changed_sequence = saved.clone();
        changed_sequence[0].sequence = TaskSequence(8);
        assert!(
            RuntimeTaskRegistry::restore_recoverable(&changed_sequence, &[launch.clone()], 8)
                .is_err()
        );
        let mut changed_need = saved.clone();
        changed_need[0].correlation = task_dispatch("need.other", "other", 8)
            .task
            .handle()
            .correlation;
        assert!(
            RuntimeTaskRegistry::restore_recoverable(&changed_need, &[launch.clone()], 8).is_err()
        );
        let mut restored = RuntimeTaskRegistry::restore_recoverable(&saved, &[launch], 8).unwrap();
        let terminal = dispatch.into_event_at_revision(
            TaskPublicationRevision::new(NonZeroU64::new(3).unwrap()),
            TaskEventKind::Ready(unit_payload()),
        );
        assert_eq!(restored.apply_task_events(vec![terminal.into()]).len(), 1);
        assert_eq!(restored.list(RuntimeTaskListOptions::default()).len(), 0);
    }

    #[test]
    fn registry_cancels_one_task_by_task_id() {
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&task_dispatch("task.first", "scope.a", 0));
        registry.register_dispatch(&task_dispatch("task.second", "scope.b", 1));

        let outcome = registry.cancel(&RuntimeTaskCancelTarget::Task(
            task_dispatch("task.first", "scope.a", 0).task.task_id(),
        ));

        assert_eq!(
            outcome,
            RuntimeTaskCancelOutcome {
                cancelled: 1,
                pending_after: 1,
            }
        );
        let events = registry.drain_task_events();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].event().correlation.task_id,
            task_dispatch("task.first", "scope.a", 0).task.task_id()
        );
        assert!(matches!(events[0].event().kind, TaskEventKind::Cancelled));
        let active = registry.list(RuntimeTaskListOptions::default());
        assert_eq!(active.len(), 1);
        assert_eq!(
            active[0].dispatch.correlation.task_id,
            task_dispatch("task.second", "scope.b", 1).task.task_id()
        );
    }

    #[test]
    fn registry_cancels_tasks_by_scope() {
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&task_dispatch("task.first", "scope.shared", 0));
        registry.register_dispatch(&task_dispatch("task.second", "scope.shared", 1));
        registry.register_dispatch(&task_dispatch("task.third", "scope.other", 2));

        let outcome = registry.cancel(&RuntimeTaskCancelTarget::Scope(CancelScopeId(
            "scope.shared".to_owned(),
        )));

        assert_eq!(
            outcome,
            RuntimeTaskCancelOutcome {
                cancelled: 2,
                pending_after: 1,
            }
        );
        let events = registry.drain_task_events();
        assert_eq!(
            events
                .iter()
                .map(|packet| packet.event().correlation.task_id)
                .collect::<Vec<_>>(),
            vec![
                task_dispatch("task.first", "scope.shared", 0)
                    .task
                    .task_id(),
                task_dispatch("task.second", "scope.shared", 1)
                    .task
                    .task_id()
            ]
        );
    }

    #[test]
    fn host_cancellation_retires_only_its_exact_buffered_publications() {
        let selected = task_dispatch("task.first", "scope.a", 0);
        let independent = task_dispatch("task.second", "scope.a", 1);
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&selected);
        registry.register_dispatch(&independent);
        let selected_ready = selected
            .clone()
            .into_event(TaskEventKind::Ready(unit_payload()));
        let independent_ready = || {
            independent
                .clone()
                .into_event(TaskEventKind::Ready(unit_payload()))
        };
        let wrong_epoch = || {
            let mut event = selected
                .clone()
                .into_event(TaskEventKind::Ready(unit_payload()));
            event.cursor.logical_epoch.0 += 1;
            event
        };
        let mut buffered = vec![
            selected_ready.into(),
            wrong_epoch().into(),
            independent_ready().into(),
        ];
        assert_eq!(
            registry
                .cancel(&RuntimeTaskCancelTarget::Task(selected.task.task_id()))
                .cancelled,
            1,
        );
        let pending = registry.pending_host_task_cancellations();
        assert_eq!(
            pending.dispatches().cloned().collect::<Vec<_>>(),
            vec![selected.identity()]
        );
        pending.remove_retired_publications(&mut buffered);
        assert_eq!(
            buffered,
            vec![
                RuntimeTaskIngress::from(wrong_epoch()),
                independent_ready().into()
            ]
        );
        assert!(registry.apply_task_events(buffered).is_empty());
        assert_eq!(
            registry.apply_task_events(vec![independent_ready().into()]),
            vec![RuntimeTaskIngress::from(independent_ready())]
        );
        assert!(matches!(
            registry.drain_task_events()[0].event().kind,
            TaskEventKind::Cancelled
        ));
        assert_eq!(
            registry
                .pending_host_task_cancellations()
                .dispatches()
                .count(),
            0
        );
    }

    #[test]
    fn registry_cancels_all_tasks_deterministically_and_idempotently() {
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&task_dispatch("task.second", "scope.b", 1));
        registry.register_dispatch(&task_dispatch("task.first", "scope.a", 0));

        let outcome = registry.cancel(&RuntimeTaskCancelTarget::All);

        assert_eq!(
            outcome,
            RuntimeTaskCancelOutcome {
                cancelled: 2,
                pending_after: 0,
            }
        );
        let events = registry.drain_task_events();
        assert_eq!(
            events
                .iter()
                .map(|packet| registry
                    .dispatch_sequence_for_event(packet.event())
                    .unwrap()
                    .0)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(
            registry.cancel(&RuntimeTaskCancelTarget::All),
            RuntimeTaskCancelOutcome {
                cancelled: 0,
                pending_after: 0,
            }
        );
    }

    #[test]
    fn registry_reports_failed_and_cancelled_tasks_only_when_completed_are_included() {
        let failed = task_dispatch("task.failed", "scope.a", 0);
        let cancelled = task_dispatch("task.cancelled", "scope.b", 1);
        let mut registry = RuntimeTaskRegistry::default();
        registry.register_dispatch(&failed);
        registry.register_dispatch(&cancelled);

        registry.apply_task_events(vec![failed.clone().failed("boom").into()]);
        registry.cancel(&RuntimeTaskCancelTarget::Task(
            task_dispatch("task.cancelled", "scope.b", 1).task.task_id(),
        ));

        assert!(registry.list(RuntimeTaskListOptions::default()).is_empty());
        let all = registry.list(RuntimeTaskListOptions {
            include_completed: true,
        });
        assert_eq!(all.len(), 2);
        assert_eq!(
            all.iter()
                .find(|record| record.dispatch.correlation == failed.task.handle().correlation)
                .unwrap()
                .status,
            RuntimeTaskStatus::Failed
        );
        assert_eq!(
            all.iter()
                .find(|record| record.dispatch.correlation == cancelled.task.handle().correlation)
                .unwrap()
                .status,
            RuntimeTaskStatus::Cancelled
        );
    }

    fn task_dispatch(id: &str, scope: &str, sequence: u64) -> HostTaskDispatch {
        use arcweft_core::{
            pattern::RuntimeCheckedType,
            task::{
                NeedProducerContractDigest, NeedProducerFamily, NeedProducerInstance,
                NeedProducerSiteDigest, NeedProducerSpec, RuntimeTypeSemanticDigest,
                TaskAdmissionJournal, TaskOutcomeContract, TaskPlanSemanticDigest, TaskSpec,
            },
        };
        let outcome = TaskOutcomeContract::new(RuntimeCheckedType::Unit);
        let producer = NeedProducerSpec::new(
            NeedProducerFamily::HostAdapterTask,
            NeedProducerContractDigest::from_bytes([1; 32]),
            TaskPlanSemanticDigest::from_bytes([2; 32]),
            NeedProducerSiteDigest::from_bytes([3; 32]),
            arcweft_core::task::TaskHandleType::Need {
                payload: RuntimeTypeSemanticDigest::from_bytes(
                    *outcome.payload_semantic_identity().as_bytes(),
                ),
            },
            RuntimeValue::Tuple(vec![RuntimeValue::String(id.into())])
                .try_digest(1024)
                .unwrap(),
        );
        let spec = TaskSpec {
            generation: GenerationId::new(4),
            producer: NeedProducerInstance::try_from(&producer).unwrap(),
            class: TaskClass::Background,
            priority: TaskPriority(0),
            cancel_scope: CancelScopeId(scope.into()),
            policy: TaskPolicy::AlwaysStart,
            outcome,
            request: (HostTaskRequest::custom("test", "unit", [RuntimePayload::from(id)])).into(),
            debug_label: id.into(),
        };
        let mut journal = TaskAdmissionJournal::default();
        let handle = journal.ensure_task(spec).unwrap();
        HostTaskDispatch {
            logical_epoch: LogicalEpoch(12 + sequence),
            sequence: TaskSequence(sequence),
            last_publication_revision: None,
            bundle_asset_context: None,
            task: journal.submission(handle).unwrap(),
        }
    }

    fn unit_payload() -> RuntimePayload {
        RuntimePayload::new(RuntimeValue::Unit)
    }
}
