//! Sans-I/O launch admission. The complete bound start specification is the
//! input; one journal alone issues ordinals and exact task/Need correlations.

use super::{
    GenerationId, NeedProducerInstanceKey, TaskEnsureError, TaskHandle, TaskId, TaskKey,
    TaskLaunchOrdinal, TaskPolicy, TaskSpec,
};
use std::collections::BTreeMap;

/// Accepted work transported to an executor. The receipt is validated against
/// the exact start specification before either is exposed to the backend.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "TaskSpec<P, Plan, S>: serde::Serialize",
        deserialize = "P: crate::value::InertRuntimeValueStorage, TaskSpec<P, Plan, S>: serde::Deserialize<'de>"
    )
)]
pub struct TaskSubmission<
    P = crate::value::RuntimePayload,
    Plan = super::TaskPlanSemanticDigest,
    S = crate::plan::RuntimeTaskSource,
> {
    pub(super) spec: TaskSpec<P, Plan, S>,
    pub(super) handle: TaskHandle,
}

impl TaskSubmission {
    pub(crate) fn try_from_accepted(
        spec: TaskSpec,
        handle: TaskHandle,
    ) -> Result<Self, TaskEnsureError> {
        spec.validate_task_descriptor()?;
        spec.validate_handle(handle)?;
        Ok(Self { spec, handle })
    }
}

impl<P, S> TaskSubmission<P, super::TaskPlanSemanticDigest, S> {
    pub(crate) fn map_source_admitted<T, E>(
        self,
        source: impl FnOnce(S) -> Result<T, E>,
    ) -> Result<TaskSubmission<P, super::TaskPlanSemanticDigest, T>, E> {
        Ok(TaskSubmission {
            spec: self.spec.map_source_admitted(source)?,
            handle: self.handle,
        })
    }

    pub(crate) fn admit_retained(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> Result<(), crate::value::AwbcRuntimeValueSnapshotError>
    where
        P: crate::value::RuntimeStoredValue,
        S: super::TaskExecutionSource,
    {
        admission.validate_metadata(&self.handle)?;
        self.spec
            .admit_retained_with_handle(Some(self.handle), admission)
    }
    pub const fn spec(&self) -> &TaskSpec<P, super::TaskPlanSemanticDigest, S> {
        &self.spec
    }
    pub const fn handle(&self) -> TaskHandle {
        self.handle
    }
    pub const fn task_id(&self) -> TaskId {
        self.handle.correlation.task_id
    }
    pub const fn task_key(&self) -> TaskKey {
        self.handle.correlation.task_key
    }
    pub fn into_parts(self) -> (TaskSpec<P, super::TaskPlanSemanticDigest, S>, TaskHandle) {
        (self.spec, self.handle)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct TaskAdmission {
    spec: TaskSpec,
    handle: TaskHandle,
}

pub(super) struct PreparedTaskAdmission {
    spec: TaskSpec,
    handle: TaskHandle,
    following: Option<u64>,
    existing: bool,
}

pub(crate) struct TaskAdmissionUndo {
    handle: TaskHandle,
    joined: bool,
    previous_ordinal: Option<u64>,
}

impl TaskAdmissionUndo {
    pub(super) fn apply(self, journal: &mut TaskAdmissionJournal) {
        let correlation = self.handle.correlation;
        assert_eq!(
            journal
                .accepted
                .remove(&correlation.task_id)
                .map(|row| row.handle),
            Some(self.handle)
        );
        if self.joined {
            assert_eq!(
                journal.joined.remove(&correlation.task_key),
                Some(correlation.task_id)
            );
        } else {
            let key = (correlation.generation, correlation.producer);
            match self.previous_ordinal {
                Some(previous) => {
                    journal.next_ordinal.insert(key, previous);
                }
                None => {
                    journal.next_ordinal.remove(&key);
                }
            }
        }
    }
}

/// Keep the common single admission inline. A batch must unwind in reverse
/// issue order, including repeated starts in the same producer namespace.
#[must_use = "uncommitted admissions are rolled back"]
pub(crate) struct TaskAdmissionTransaction<'a> {
    journal: &'a mut TaskAdmissionJournal,
    first: Option<TaskAdmissionUndo>,
    following: Vec<TaskAdmissionUndo>,
}

impl TaskAdmissionTransaction<'_> {
    fn admit(&mut self, prepared: PreparedTaskAdmission) -> TaskHandle {
        let (handle, undo) = self.journal.commit_provisional(prepared);
        if let Some(undo) = undo {
            if self.first.is_none() {
                self.first = Some(undo);
            } else {
                self.following.push(undo);
            }
        }
        handle
    }

    pub(crate) fn ensure_task(
        &mut self,
        spec: TaskSpec,
    ) -> Result<TaskSubmission, TaskEnsureError> {
        let prepared = self.journal.inspect_task(spec)?;
        let handle = self.admit(prepared);
        Ok(self
            .journal
            .submission(handle)
            .expect("admitted by this transaction"))
    }

    pub(crate) fn commit(mut self) {
        self.first = None;
        self.following.clear();
    }
}

impl Drop for TaskAdmissionTransaction<'_> {
    fn drop(&mut self) {
        for undo in self.following.drain(..).rev().chain(self.first.take()) {
            undo.apply(self.journal);
        }
    }
}

impl PreparedTaskAdmission {
    pub(super) const fn correlation(&self) -> super::TaskCorrelation {
        self.handle.correlation
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskAdmissionJournal {
    accepted: BTreeMap<TaskId, TaskAdmission>,
    joined: BTreeMap<TaskKey, TaskId>,
    next_ordinal: BTreeMap<(GenerationId, NeedProducerInstanceKey), u64>,
}

impl TaskAdmissionJournal {
    pub(super) fn accepted_len(&self) -> usize {
        self.accepted.len()
    }
    pub(super) fn submissions(&self) -> impl Iterator<Item = TaskSubmission> + '_ {
        self.accepted.values().map(|row| TaskSubmission {
            spec: row.spec.clone(),
            handle: row.handle,
        })
    }

    pub(super) fn borrowed_submissions(
        &self,
    ) -> impl Iterator<Item = (&TaskSpec, TaskHandle)> + '_ {
        self.accepted.values().map(|row| (&row.spec, row.handle))
    }

    pub(super) fn validate_submission_journal<P, S: super::TaskExecutionSource>(
        submissions: &[TaskSubmission<P, super::TaskPlanSemanticDigest, S>],
    ) -> Result<BTreeMap<(GenerationId, NeedProducerInstanceKey), u64>, TaskEnsureError> {
        let mut tasks = std::collections::BTreeSet::new();
        let mut joins = std::collections::BTreeSet::new();
        let mut ordinals: BTreeMap<_, std::collections::BTreeSet<u64>> = BTreeMap::new();
        for submission in submissions {
            let spec = submission.spec();
            let correlation = submission.handle().correlation;
            spec.validate_handle(submission.handle())?;
            if !tasks.insert(correlation.task_id) {
                return Err(TaskEnsureError::TaskIdSpecificationConflict {
                    task_id: correlation.task_id,
                });
            }
            if spec.policy == TaskPolicy::JoinSameKey {
                if !joins.insert(correlation.task_key) {
                    return Err(TaskEnsureError::TaskIdSpecificationConflict {
                        task_id: correlation.task_id,
                    });
                }
            } else {
                ordinals
                    .entry((spec.generation, spec.producer.key()))
                    .or_default()
                    .insert(correlation.launch_ordinal.get());
            }
        }
        ordinals
            .into_iter()
            .map(|(key, values)| {
                let mut next = 1_u64;
                for ordinal in values {
                    if ordinal != next {
                        return Err(TaskEnsureError::LaunchOrdinalExhausted);
                    }
                    next = next
                        .checked_add(1)
                        .ok_or(TaskEnsureError::LaunchOrdinalExhausted)?;
                }
                Ok((key, next))
            })
            .collect()
    }
    pub(super) fn transaction(&mut self) -> TaskAdmissionTransaction<'_> {
        TaskAdmissionTransaction {
            journal: self,
            first: None,
            following: Vec::new(),
        }
    }

    /// Makes the receipt available only inside an accepted journal transaction.
    /// A failed owner publication, including unwinding, restores its frontier.
    pub(super) fn with_admission<T, E>(
        &mut self,
        prepared: PreparedTaskAdmission,
        publish: impl FnOnce(TaskHandle) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut transaction = self.transaction();
        let result = publish(transaction.admit(prepared))?;
        transaction.commit();
        Ok(result)
    }

    pub(super) fn commit_provisional(
        &mut self,
        prepared: PreparedTaskAdmission,
    ) -> (TaskHandle, Option<TaskAdmissionUndo>) {
        let correlation = prepared.handle.correlation;
        let undo = (!prepared.existing).then(|| TaskAdmissionUndo {
            handle: prepared.handle,
            joined: prepared.spec.policy == TaskPolicy::JoinSameKey,
            previous_ordinal: self
                .next_ordinal
                .get(&(correlation.generation, correlation.producer))
                .copied(),
        });
        (self.commit_task(prepared), undo)
    }
    /// Every rejection precedes journal mutation and ordinal advancement.
    /// Join is ordinal zero; AlwaysStart takes the next journal-owned ordinal.
    pub fn ensure_task(&mut self, spec: TaskSpec) -> Result<TaskHandle, TaskEnsureError> {
        let prepared = self.inspect_task(spec)?;
        Ok(self.commit_task(prepared))
    }

    pub(super) fn inspect_task(
        &self,
        spec: TaskSpec,
    ) -> Result<PreparedTaskAdmission, TaskEnsureError> {
        spec.validate_task_descriptor()?;
        spec.validate_outcome()?;
        let input = &spec;
        let key = TaskKey::try_for(input.generation, input.producer.key(), input.policy)?;
        if input.policy == TaskPolicy::JoinSameKey
            && let Some(owner) = self.joined.get(&key)
        {
            let admission = self
                .accepted
                .get(owner)
                .expect("joined journal row has an owner");
            if !admission.spec.same_join_contract(&spec) {
                return Err(TaskEnsureError::JoinSpecificationConflict {
                    task_id: admission.handle.correlation.task_id,
                    owner_id: *owner,
                    key,
                });
            }
            return Ok(PreparedTaskAdmission {
                spec,
                handle: admission.handle,
                following: None,
                existing: true,
            });
        }
        let counter = (input.generation, input.producer.key());
        let (ordinal, following) = match input.policy {
            TaskPolicy::JoinSameKey => (TaskLaunchOrdinal::JOIN, None),
            TaskPolicy::AlwaysStart => {
                let value = self.next_ordinal.get(&counter).copied().unwrap_or(1);
                let following = value
                    .checked_add(1)
                    .ok_or(TaskEnsureError::LaunchOrdinalExhausted)?;
                (
                    TaskLaunchOrdinal::try_for_policy(input.policy, value)?,
                    Some(following),
                )
            }
        };
        let correlation = input.correlation(ordinal)?;
        let handle = TaskHandle { correlation };
        if self.accepted.contains_key(&correlation.task_id) {
            return Err(TaskEnsureError::TaskIdSpecificationConflict {
                task_id: correlation.task_id,
            });
        }
        Ok(PreparedTaskAdmission {
            spec,
            handle,
            following,
            existing: false,
        })
    }

    pub(super) fn commit_task(&mut self, prepared: PreparedTaskAdmission) -> TaskHandle {
        let PreparedTaskAdmission {
            spec,
            handle,
            following,
            existing,
        } = prepared;
        let correlation = handle.correlation;
        if existing {
            assert!(
                self.accepted_spec(handle)
                    .is_some_and(|accepted| accepted.same_join_contract(&spec))
            );
            return handle;
        }
        if let Some(following) = following {
            let counter = (spec.generation, spec.producer.key());
            assert_eq!(
                self.next_ordinal(counter.0, counter.1),
                correlation.launch_ordinal.get()
            );
            self.next_ordinal.insert(counter, following);
        }
        if spec.policy == TaskPolicy::JoinSameKey {
            assert!(
                self.joined
                    .insert(correlation.task_key, correlation.task_id)
                    .is_none()
            );
        }
        assert!(
            self.accepted
                .insert(correlation.task_id, TaskAdmission { spec, handle })
                .is_none()
        );
        handle
    }

    /// Restores a descriptor already admitted on the enclosing owner's bank.
    /// This stage checks only the journal and receipt, without reopening value
    /// admission with a fresh work budget.
    pub(super) fn restore_admitted_accepted(
        &mut self,
        spec: TaskSpec,
        handle: TaskHandle,
    ) -> Result<(), TaskEnsureError> {
        spec.validate_handle(handle)?;
        let correlation = handle.correlation;
        if self.accepted.contains_key(&correlation.task_id)
            || (spec.policy == TaskPolicy::JoinSameKey
                && self.joined.contains_key(&correlation.task_key))
        {
            return Err(TaskEnsureError::TaskIdSpecificationConflict {
                task_id: correlation.task_id,
            });
        }
        let following = if spec.policy == TaskPolicy::AlwaysStart {
            Some(
                correlation
                    .launch_ordinal
                    .get()
                    .checked_add(1)
                    .ok_or(TaskEnsureError::LaunchOrdinalExhausted)?,
            )
        } else {
            None
        };
        if let Some(following) = following {
            let entry = self
                .next_ordinal
                .entry((spec.generation, spec.producer.key()))
                .or_insert(1);
            *entry = (*entry).max(following);
        }
        if spec.policy == TaskPolicy::JoinSameKey {
            self.joined
                .insert(correlation.task_key, correlation.task_id);
        }
        self.accepted
            .insert(correlation.task_id, TaskAdmission { spec, handle });
        Ok(())
    }

    pub(super) fn next_ordinal(
        &self,
        generation: GenerationId,
        producer: NeedProducerInstanceKey,
    ) -> u64 {
        self.next_ordinal
            .get(&(generation, producer))
            .copied()
            .unwrap_or(1)
    }

    pub(super) fn frontiers(
        &self,
    ) -> impl Iterator<Item = ((GenerationId, NeedProducerInstanceKey), u64)> + '_ {
        self.next_ordinal.iter().map(|(key, value)| (*key, *value))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.accepted.is_empty() && self.joined.is_empty() && self.next_ordinal.is_empty()
    }

    pub fn accepted_spec(&self, handle: TaskHandle) -> Option<&TaskSpec> {
        self.accepted
            .get(&handle.correlation.task_id)
            .filter(|entry| entry.handle == handle)
            .map(|entry| &entry.spec)
    }

    pub fn submission(&self, handle: TaskHandle) -> Option<TaskSubmission> {
        self.accepted_spec(handle).map(|entry| TaskSubmission {
            spec: entry.clone(),
            handle,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pattern::RuntimeCheckedType;
    use crate::task::{
        CancelScopeId, HostTaskRequest, NeedProducerContractDigest, NeedProducerFamily,
        NeedProducerInstance, NeedProducerSiteDigest, NeedProducerSpec, RuntimeTypeSemanticDigest,
        TaskClass, TaskOutcomeContract, TaskPlanSemanticDigest, TaskPriority,
    };
    use crate::value::RuntimeValue;

    fn specification(policy: TaskPolicy) -> TaskSpec {
        let input = NeedProducerSpec::new(
            NeedProducerFamily::HostAdapterTask,
            NeedProducerContractDigest::from_bytes([1; 32]),
            TaskPlanSemanticDigest::from_bytes([2; 32]),
            NeedProducerSiteDigest::from_bytes([3; 32]),
            crate::task::TaskHandleType::Need {
                payload: RuntimeTypeSemanticDigest::from_bytes(
                    *RuntimeCheckedType::Bool
                        .semantic_identity_digest()
                        .as_bytes(),
                ),
            },
            RuntimeValue::Tuple(Vec::new()).try_digest(1024).unwrap(),
        );
        TaskSpec {
            generation: GenerationId::new(0),
            producer: NeedProducerInstance::try_from(&input).unwrap(),
            class: TaskClass::Cpu,
            priority: TaskPriority(0),
            cancel_scope: CancelScopeId("fixture".into()),
            policy,
            outcome: TaskOutcomeContract::new(RuntimeCheckedType::Bool),
            request: (HostTaskRequest::custom("fixture", "run", [])).into(),
            debug_label: "diagnostic".into(),
        }
    }

    #[test]
    fn rejected_publication_preserves_ordinal_and_accepted_rows() {
        let mut journal = TaskAdmissionJournal::default();
        let spec = specification(TaskPolicy::AlwaysStart);
        let before = journal.clone();
        let prepared = journal.inspect_task(spec.clone()).unwrap();
        assert_eq!(prepared.correlation().launch_ordinal.get(), 1);
        let rejected = journal.with_admission(prepared, |handle| {
            Err::<(), _>(handle.correlation.launch_ordinal)
        });
        assert_eq!(rejected.unwrap_err().get(), 1);
        assert_eq!(journal, before);
        let first = journal.ensure_task(spec.clone()).unwrap();
        let second = journal.ensure_task(spec).unwrap();
        assert_eq!(first.correlation.launch_ordinal.get(), 1);
        assert_eq!(second.correlation.launch_ordinal.get(), 2);
        assert_ne!(first.correlation.task_id, second.correlation.task_id);
    }

    #[test]
    fn rejected_batch_restores_repeated_launch_frontier_and_existing_join() {
        let mut journal = TaskAdmissionJournal::default();
        let join = specification(TaskPolicy::JoinSameKey);
        let owner = journal.ensure_task(join.clone()).unwrap();
        let start = specification(TaskPolicy::AlwaysStart);
        journal.ensure_task(start.clone()).unwrap();
        let before = journal.clone();
        {
            let mut batch = journal.transaction();
            assert_eq!(batch.ensure_task(join.clone()).unwrap().handle(), owner);
            for _ in 0..3 {
                batch.ensure_task(start.clone()).unwrap();
            }
            let mut conflict = join;
            conflict.priority = TaskPriority(7);
            assert!(matches!(
                batch.ensure_task(conflict),
                Err(TaskEnsureError::JoinSpecificationConflict { owner_id, .. })
                    if owner_id == owner.correlation.task_id
            ));
        }
        assert_eq!(journal, before);
        assert_eq!(
            journal
                .ensure_task(start)
                .unwrap()
                .correlation
                .launch_ordinal
                .get(),
            2
        );
    }

    #[test]
    fn join_compares_full_contract_before_mutation_and_ignores_diagnostic_text() {
        let mut journal = TaskAdmissionJournal::default();
        let spec = specification(TaskPolicy::JoinSameKey);
        let first = journal.ensure_task(spec.clone()).unwrap();
        let mut diagnostic = spec.clone();
        diagnostic.debug_label = "other diagnostic".into();
        assert_eq!(journal.ensure_task(diagnostic).unwrap(), first);
        let before = journal.clone();
        let mut conflicting = spec;
        conflicting.priority = TaskPriority(7);
        assert!(matches!(
            journal.ensure_task(conflicting),
            Err(TaskEnsureError::JoinSpecificationConflict { .. })
        ));
        assert_eq!(journal, before);
        assert_eq!(first.correlation.launch_ordinal, TaskLaunchOrdinal::JOIN);
    }

    #[test]
    fn unwinding_publication_restores_journal_frontier() {
        let mut journal = TaskAdmissionJournal::default();
        let spec = specification(TaskPolicy::AlwaysStart);
        let prepared = journal.inspect_task(spec.clone()).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            journal.with_admission(prepared, |_| -> Result<(), ()> {
                panic!("publication panic")
            })
        }));
        assert!(result.is_err());
        assert!(journal.is_empty());
        assert_eq!(
            journal
                .ensure_task(spec)
                .unwrap()
                .correlation
                .launch_ordinal
                .get(),
            1
        );
    }
}
