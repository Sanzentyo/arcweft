//! Logical state transition of a derived Need deadline.

use super::{NeedTimeoutContractDigest, RuntimeNeedProducerState};
use crate::pattern::{
    RuntimeCheckedType, RuntimeSemanticTypeId, RuntimeSemanticTypeIdentityEncoder,
};
use crate::plan::{
    RuntimeBodySemanticError, RuntimeTaskPlanSealLimits,
    task_source::{RuntimeTaskSourceError, RuntimeTaskSourceProgram},
};
use crate::task::semantic::TaskSemanticMeter;
use crate::time::{LogicalDuration, LogicalWait};
use crate::value::{
    RuntimeRetainedValueAdmission, RuntimeStoredValue, RuntimeValue, RuntimeVariantView,
};
use std::collections::BTreeSet;

/// Shared type and contract of the standard Need timeout combinator.
pub struct RuntimeTimeoutContract;

impl RuntimeTimeoutContract {
    pub const RECORD_NAME: &str = "Timeout";
    pub const RUNTIME_RECORD_ID: &str = "standard::Timeout";
    pub const LIMIT_FIELD: &str = "limit";

    pub fn error_type() -> RuntimeSemanticTypeId {
        let mut identity = RuntimeSemanticTypeIdentityEncoder::new();
        identity.write_standard_nominal(Self::RECORD_NAME, 0);
        identity.finish()
    }

    pub fn digest(
        source_payload: RuntimeSemanticTypeId,
        result: RuntimeSemanticTypeId,
    ) -> NeedTimeoutContractDigest {
        let mut digest = blake3::Hasher::new();
        digest.update(b"arcweft.need.timeout.contract.v1\0");
        digest.update(source_payload.as_bytes());
        digest.update(
            RuntimeCheckedType::Duration
                .semantic_identity_digest()
                .as_bytes(),
        );
        digest.update(Self::error_type().as_bytes());
        digest.update(result.as_bytes());
        NeedTimeoutContractDigest::from_bytes(*digest.finalize().as_bytes())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RuntimeTimeoutNeed {
    limit: LogicalDuration,
    phase: RuntimeTimeoutPhase,
}

/// Inert timeout checkpoint. The registry validates it against both original launches.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeTimeoutLaunch {
    source: super::TaskCorrelation,
    clock: RuntimeTimeoutNeed,
    observed: Option<super::RuntimeNeedPublicationCursor>,
    revision: u64,
}

impl RuntimeTimeoutLaunch {
    pub(super) const fn new(source: super::TaskCorrelation, limit: LogicalDuration) -> Self {
        Self {
            source,
            clock: RuntimeTimeoutNeed::new(limit),
            observed: None,
            revision: 0,
        }
    }

    pub(crate) fn publication(self) -> Option<super::RuntimeNeedPublicationCursor> {
        std::num::NonZeroU64::new(self.revision).map(super::RuntimeNeedPublicationCursor::Timeout)
    }

    pub(super) const fn source(self) -> super::TaskCorrelation {
        self.source
    }

    pub(super) fn matches_checkpoint<P: RuntimeStoredValue>(
        self,
        state: &RuntimeNeedProducerState<P>,
        output: super::TaskCorrelation,
        arguments: crate::entry::RuntimeValueDigest,
    ) -> bool {
        if self.source == output
            || arguments != RuntimeTimeoutNeed::arguments(self.source, self.clock.limit)
        {
            return false;
        }
        match self.clock.phase {
            RuntimeTimeoutPhase::NotStarted => {
                self.revision == 0
                    && self.observed.is_none()
                    && matches!(state, RuntimeNeedProducerState::NotStarted)
            }
            RuntimeTimeoutPhase::Waiting(wait) => {
                (self.revision == 0) == self.observed.is_none()
                    && self.revision != u64::MAX
                    && wait.remaining() <= self.clock.limit
                    && matches!(state, RuntimeNeedProducerState::Pending(_))
            }
            RuntimeTimeoutPhase::Resolved => {
                self.revision > 0
                    && state.is_terminal()
                    && match state {
                        RuntimeNeedProducerState::Ready(value) => {
                            self.matches_ready_value(value.borrowed_view())
                        }
                        _ => true,
                    }
            }
        }
    }

    pub(super) fn observes_source(
        self,
        accepted: Option<super::RuntimeNeedPublicationCursor>,
    ) -> bool {
        self.observed.is_none_or(|observed| {
            accepted.is_some_and(|accepted| {
                matches!(
                    observed.compare_same_source(accepted),
                    Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                )
            })
        })
    }

    fn matches_ready_value(self, value: crate::value::RuntimeValueView<'_>) -> bool {
        use crate::pattern::RuntimeBuiltinVariantCaseIdentity::{ResultErr, ResultOk};
        use crate::value::{RuntimeScalarView, RuntimeValueView};
        match value.builtin_variant_case() {
            Some((ResultOk, Some(_))) => true,
            Some((ResultErr, Some(RuntimeValueView::NominalRecord(error)))) => {
                let fields = error.fields();
                error.semantic_identity() == RuntimeTimeoutContract::error_type()
                    && fields.len() == 1
                    && matches!(fields.get(0), Some(RuntimeValueView::Scalar(RuntimeScalarView::Duration(limit))) if limit == self.clock.limit)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
enum RuntimeTimeoutPhase {
    NotStarted,
    Waiting(LogicalWait),
    Resolved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RuntimeTimeoutDecision {
    Pending,
    SourceTerminal,
    Expired,
    Cancelled,
}

impl RuntimeTimeoutNeed {
    pub(super) const fn new(limit: LogicalDuration) -> Self {
        Self {
            limit,
            phase: RuntimeTimeoutPhase::NotStarted,
        }
    }

    pub(super) fn arguments(
        source: super::TaskCorrelation,
        limit: LogicalDuration,
    ) -> crate::entry::RuntimeValueDigest {
        let mut digest = blake3::Hasher::new();
        digest.update(b"arcweft.need.timeout.arguments.v1\0");
        digest.update(source.need.as_bytes());
        digest.update(&limit.as_nanos().to_le_bytes());
        crate::entry::RuntimeValueDigest::from_bytes(*digest.finalize().as_bytes())
    }

    /// Prepares the next clock state without changing the live launch. The
    /// registry commits it alongside the admitted output and publication.
    pub(super) fn prepare(
        self,
        source_is_terminal: bool,
        scope_cancelled: bool,
        elapsed: LogicalDuration,
    ) -> Option<(Self, RuntimeTimeoutDecision)> {
        if self.phase == RuntimeTimeoutPhase::Resolved {
            return None;
        }
        let (phase, decision) = if scope_cancelled {
            (
                RuntimeTimeoutPhase::Resolved,
                RuntimeTimeoutDecision::Cancelled,
            )
        } else if source_is_terminal {
            (
                RuntimeTimeoutPhase::Resolved,
                RuntimeTimeoutDecision::SourceTerminal,
            )
        } else {
            let wait = match self.phase {
                RuntimeTimeoutPhase::NotStarted => LogicalWait::start(self.limit),
                RuntimeTimeoutPhase::Waiting(wait) => wait.advance(elapsed),
                RuntimeTimeoutPhase::Resolved => unreachable!("resolved launch returned above"),
            };
            match wait {
                Some(wait) => (
                    RuntimeTimeoutPhase::Waiting(wait),
                    RuntimeTimeoutDecision::Pending,
                ),
                None => (
                    RuntimeTimeoutPhase::Resolved,
                    RuntimeTimeoutDecision::Expired,
                ),
            }
        };
        Some((Self { phase, ..self }, decision))
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RuntimeTimeoutTransitionError {
    #[error("timeout source no longer belongs to the accepted producer registry")]
    MissingSource,
    #[error("timeout output has no accepted nominal error layout")]
    ErrorLayout,
    #[error("timeout publication revision exhausted")]
    Revision,
    #[error(transparent)]
    Transfer(#[from] super::NeedProducerAdmissionError),
    #[error(transparent)]
    Value(#[from] crate::value::AwbcRuntimeValueSnapshotError),
}

/// Staged cancellation and generation decision for a Product executable swap.
#[must_use]
pub struct RuntimeTimeoutReload {
    pub(crate) original: std::sync::Arc<crate::awbc::schema::AwbcProgram>,
    pin_original: bool,
    cancel: BTreeSet<super::TaskCorrelation>,
}

impl RuntimeTimeoutReload {
    pub fn keeps_original_program(&self) -> bool {
        self.pin_original
    }
}

/// Waits present at ingress whose local sources can still publish while this
/// step executes. Newly demanded waits never pay the step's elapsed time.
pub(crate) struct RuntimeTimeoutStep {
    elapsed: LogicalDuration,
    ordered: Vec<super::TaskCorrelation>,
}

impl RuntimeTimeoutStep {
    pub(crate) fn has_deferred_waits(&self) -> bool {
        !self.ordered.is_empty()
    }
}

impl super::NeedProducerRegistry {
    pub(crate) fn prepare_timeout_reload(
        &self,
        original: std::sync::Arc<crate::awbc::schema::AwbcProgram>,
        replacement: Option<&RuntimeTaskSourceProgram>,
        exact_executable: impl FnOnce() -> bool,
    ) -> Result<RuntimeTimeoutReload, RuntimeTaskSourceError> {
        use super::{RuntimeProgramNeedWork as Work, RuntimeTaskLaunchOrigin as Origin};
        let mut transaction = RuntimeTimeoutReload {
            original,
            pin_original: false,
            cancel: BTreeSet::new(),
        };
        let mut timers = self
            .launches
            .values()
            .filter_map(|row| match &row.origin {
                Origin::Program {
                    work: Work::Timeout(work),
                    ..
                } => Some((row, *work)),
                _ => None,
            })
            .peekable();
        if timers.peek().is_none() || exact_executable() {
            return Ok(transaction);
        }
        let limits = RuntimeTaskPlanSealLimits::default();
        let mut meter =
            TaskSemanticMeter::new(limits.max_semantic_work, limits.max_transcript_bytes);
        let sites = replacement
            .map(|program| program.timeout_reload_sites(limits, &mut meter))
            .transpose()?
            .unwrap_or_default();
        let mut receipts = BTreeSet::new();
        for (row, work) in timers {
            meter
                .charge_work(1)
                .map_err(RuntimeBodySemanticError::from)?;
            receipts.insert(row.correlation);
            receipts.insert(work.source());
            if !row.task_terminal {
                let source = row.source().borrow(limits, &mut meter).map_err(|_| {
                    match meter.status() {
                        Err(error) if error != crate::task::semantic::TaskSemanticEncodingError::OwnerRejected => {
                            RuntimeTaskSourceError::Function(error.into())
                        }
                        _ => RuntimeTaskSourceError::ForeignRow,
                    }
                })?;
                let site = source
                    .timeout_reload_site()
                    .ok_or(RuntimeTaskSourceError::ForeignRow)?;
                if !sites.contains(&site) {
                    transaction.cancel.insert(row.correlation);
                }
            }
        }
        // A different seal or execution address cannot own an existing receipt.
        // Keep the old generation so waiting fibers and subsequent saves still
        // use the original identities, including for reload-cancelled timers.
        transaction.pin_original = !transaction.cancel.is_empty();
        if !transaction.pin_original {
            for correlation in receipts {
                meter
                    .charge_work(1)
                    .map_err(RuntimeBodySemanticError::from)?;
                let launch = self
                    .launch_for_correlation(&correlation)
                    .ok_or(RuntimeTaskSourceError::ForeignRow)?;
                let Some(replacement) = replacement.filter(|candidate| {
                    candidate.original().executable_semantic_digest()
                        == launch
                            .source()
                            .program()
                            .original()
                            .executable_semantic_digest()
                }) else {
                    transaction.pin_original = true;
                    break;
                };
                if replacement
                    .borrow_assertion(&launch.source().assertion(), limits, &mut meter)
                    .is_err()
                {
                    use crate::task::semantic::TaskSemanticEncodingError::OwnerRejected;
                    if let Err(error) = meter.status()
                        && error != OwnerRejected
                    {
                        return Err(RuntimeBodySemanticError::from(error).into());
                    }
                    transaction.pin_original = true;
                    break;
                }
            }
        }
        Ok(transaction)
    }

    pub(crate) fn commit_timeout_reload(&mut self, transaction: RuntimeTimeoutReload) {
        for correlation in transaction.cancel {
            let key = super::NeedProducerLaunchKey {
                generation: correlation.generation,
                instance_key: correlation.producer,
                ordinal: correlation.launch_ordinal,
            };
            if let Some(row) = self
                .launches
                .get_mut(&key)
                .filter(|row| row.correlation == correlation)
                && row.cancel_timeout()
            {
                self.waiting_timeouts.remove(&correlation);
            }
        }
    }

    pub(crate) fn cancel_timeouts(
        &mut self,
        target: &super::RuntimeTaskCancelTarget,
    ) -> super::RuntimeTaskCancelOutcome {
        let mut outcome = super::RuntimeTaskCancelOutcome::default();
        for launch in self.launches.values_mut() {
            if launch.task_terminal || !launch.is_timeout() {
                continue;
            }
            let matches = target.matches(launch.task(), &launch.task_spec().cancel_scope);
            if !matches {
                outcome.pending_after += 1;
                continue;
            }
            assert!(
                launch.cancel_timeout(),
                "active timeout has one cancellation"
            );
            self.waiting_timeouts.remove(&launch.correlation);
            outcome.cancelled += 1;
        }
        outcome
    }

    /// Starts the wrapper and, if the source is another dormant timeout,
    /// applies the same first-demand rule to it without consuming elapsed time.
    pub(crate) fn demand_timeout(
        &mut self,
        correlation: super::TaskCorrelation,
    ) -> Result<(), RuntimeTimeoutTransitionError> {
        let mut work = Vec::new();
        let mut next = correlation;
        while let Some(timeout) = self.timeout_work(&next) {
            if timeout.clock.phase != RuntimeTimeoutPhase::NotStarted {
                break;
            }
            self.transition_timeout(next, timeout, LogicalDuration::default())?;
            if self
                .timeout_work(&next)
                .is_some_and(RuntimeTimeoutLaunch::waiting)
            {
                work.push(next);
            }
            next = timeout.source;
        }
        for output in work.into_iter().rev() {
            let timeout = self
                .timeout_work(&output)
                .expect("admitted timeout remains registered");
            self.transition_timeout(output, timeout, LogicalDuration::default())?;
        }
        Ok(())
    }

    pub(crate) fn has_waiting_timeouts(&self) -> bool {
        !self.waiting_timeouts.is_empty()
    }

    /// Applies normalized adapter publications immediately. A local source
    /// with runnable program work may still publish during this step, so its
    /// countdown and progress commit together after that work. An inner
    /// wrapper is always decided before the wrappers that observe it.
    pub(crate) fn begin_timeout_step(
        &mut self,
        elapsed: LogicalDuration,
        local_work_can_publish: bool,
    ) -> Result<RuntimeTimeoutStep, RuntimeTimeoutTransitionError> {
        let mut step = RuntimeTimeoutStep {
            elapsed,
            ordered: Vec::new(),
        };
        let mut after_local_work = BTreeSet::new();
        let mut waiting = self.waiting_timeouts.clone();
        let mut ordered = Vec::new();
        while let Some(mut work) = waiting.pop_first() {
            loop {
                ordered.push(work);
                let timeout = self
                    .timeout_work(&work)
                    .expect("waiting timeout remains registered");
                if !waiting.remove(&timeout.source) {
                    break;
                }
                work = timeout.source;
            }
            while let Some(output) = ordered.pop() {
                let timeout = self
                    .timeout_work(&output)
                    .expect("waiting timeout remains registered");
                let source = self
                    .launch_for_correlation(&timeout.source)
                    .ok_or(RuntimeTimeoutTransitionError::MissingSource)?;
                let wait_for_local = local_work_can_publish
                    && !source.state.is_terminal()
                    && source.execution_kind() == super::TaskExecutionKind::Program
                    && (!source.is_timeout() || after_local_work.contains(&timeout.source));
                if wait_for_local {
                    after_local_work.insert(output);
                    step.ordered.push(output);
                } else {
                    self.transition_timeout(output, timeout, elapsed)?;
                }
            }
        }
        Ok(step)
    }

    pub(crate) fn finish_timeout_step(
        &mut self,
        step: RuntimeTimeoutStep,
    ) -> Result<(), RuntimeTimeoutTransitionError> {
        for output in step.ordered {
            let timeout = self
                .timeout_work(&output)
                .expect("the active timeout remains registered for the step");
            self.transition_timeout(output, timeout, step.elapsed)?;
        }
        Ok(())
    }

    fn timeout_work(&self, correlation: &super::TaskCorrelation) -> Option<RuntimeTimeoutLaunch> {
        match &self.launch_for_correlation(correlation)?.origin {
            super::RuntimeTaskLaunchOrigin::Program {
                work: super::RuntimeProgramNeedWork::Timeout(timeout),
                ..
            } => Some(*timeout),
            _ => None,
        }
    }

    fn transition_timeout(
        &mut self,
        output: super::TaskCorrelation,
        mut timeout: RuntimeTimeoutLaunch,
        elapsed: LogicalDuration,
    ) -> Result<(), RuntimeTimeoutTransitionError> {
        use super::{
            RuntimeNeedProducerState as State, RuntimeProgramNeedWork as Work,
            RuntimeTaskLaunchOrigin as Origin,
        };
        let source = self
            .launch_for_correlation(&timeout.source)
            .ok_or(RuntimeTimeoutTransitionError::MissingSource)?;
        let Some((clock, decision)) =
            timeout
                .clock
                .prepare(source.state.is_terminal(), false, elapsed)
        else {
            return Ok(());
        };
        let source_publication = source.need_publication_cursor();
        let publish = clock.phase == RuntimeTimeoutPhase::Resolved
            || (matches!(source.state, State::Pending(_))
                && source_publication.is_some()
                && source_publication != timeout.observed);
        timeout.clock = clock;
        if publish {
            timeout.revision = timeout
                .revision
                .checked_add(1)
                .ok_or(RuntimeTimeoutTransitionError::Revision)?;
            if timeout.revision == u64::MAX && clock.phase != RuntimeTimeoutPhase::Resolved {
                return Err(RuntimeTimeoutTransitionError::Revision);
            }
        }
        timeout.observed = source_publication;
        let launch = self
            .launch_for_correlation(&output)
            .expect("timeout transition is privately addressed");
        let Origin::Program { launch, .. } = &launch.origin else {
            unreachable!("timeout work has an accepted local Program receipt");
        };
        let mut admission = RuntimeRetainedValueAdmission::for_program(
            launch.source().program_owner(),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        let next = match (decision, &source.state) {
            (RuntimeTimeoutDecision::Cancelled, _)
            | (RuntimeTimeoutDecision::SourceTerminal, State::Cancelled) => State::Cancelled,
            (RuntimeTimeoutDecision::SourceTerminal, State::InfrastructureFailure(error)) => {
                State::InfrastructureFailure(error.clone())
            }
            (RuntimeTimeoutDecision::SourceTerminal, State::ReadyTransferred) => {
                State::InfrastructureFailure(super::RuntimeTaskFailure::new(
                    super::RuntimeTaskFailureKind::RuntimeInvariant,
                    "timeout source payload was already transferred",
                ))
            }
            (RuntimeTimeoutDecision::SourceTerminal, State::Ready(value)) => {
                use crate::pattern::RuntimeBuiltinVariantCaseIdentity::ResultOk;
                RuntimeVariantView::with_live_builtin_payload(
                    ResultOk,
                    value.borrowed_view(),
                    |view| {
                        launch.admit_result_view(
                            view,
                            crate::value::RuntimePayload::admission_origin(),
                            &mut admission,
                        )
                    },
                )?;
                let owned = if value.value().ownership().permits_copy() {
                    value.clone()
                } else {
                    let take = self.inspect_ready_take_for_correlation(&timeout.source)?;
                    self.take_ready_for_need_prepared(take)
                };
                State::Ready(RuntimeValue::result_ok(owned.0).into())
            }
            (RuntimeTimeoutDecision::SourceTerminal, State::NotStarted | State::Pending(_)) => {
                unreachable!("only terminal source states are selected")
            }
            (RuntimeTimeoutDecision::Expired, _) => {
                let original = launch.source().program().original();
                let types = original.type_table();
                let error_type = RuntimeTimeoutContract::error_type();
                let error = types
                    .id_for_semantic(error_type)
                    .and_then(|id| types.get(id))
                    .ok_or(RuntimeTimeoutTransitionError::ErrorLayout)?;
                let crate::plan::RuntimePlanTypeProjection::Nominal {
                    nominal, layout, ..
                } = error.projection()
                else {
                    return Err(RuntimeTimeoutTransitionError::ErrorLayout);
                };
                let error =
                    RuntimeValue::NominalRecord(crate::value::RuntimeNominalRecordValue::new(
                        nominal.clone(),
                        error_type,
                        *layout,
                        vec![RuntimeValue::Duration(clock.limit)],
                    ));
                let result = RuntimeValue::result_err(error);
                launch.admit_result(&result, &mut admission)?;
                State::Ready(result.into())
            }
            (RuntimeTimeoutDecision::Pending, state) => State::Pending(match state {
                State::Pending(progress) => progress.clone(),
                _ => super::Progress::new(0.0).expect("zero is valid initial progress"),
            }),
        };
        let key = super::NeedProducerLaunchKey {
            generation: output.generation,
            instance_key: output.producer,
            ordinal: output.launch_ordinal,
        };
        let launch = self
            .launches
            .get_mut(&key)
            .expect("prepared timeout output remains registered");
        let Origin::Program {
            work, retirement, ..
        } = &mut launch.origin
        else {
            unreachable!("timeout output retains its original local Program work");
        };
        if next.is_terminal() {
            launch.task_terminal = true;
            *retirement = super::ProgramTaskRetirementPhase::Local;
            self.waiting_timeouts.remove(&output);
        } else if timeout.waiting() {
            self.waiting_timeouts.insert(output);
        }
        *work = Work::Timeout(timeout);
        launch.state = next;
        Ok(())
    }
}

impl super::RuntimeNeedProducerLaunch {
    fn is_timeout(&self) -> bool {
        matches!(
            self.origin,
            super::RuntimeTaskLaunchOrigin::Program {
                work: super::RuntimeProgramNeedWork::Timeout(_),
                ..
            }
        )
    }

    fn cancel_timeout(&mut self) -> bool {
        use super::{RuntimeProgramNeedWork as Work, RuntimeTaskLaunchOrigin as Origin};
        let Origin::Program {
            work: Work::Timeout(timeout),
            retirement,
            ..
        } = &mut self.origin
        else {
            return false;
        };
        let Some((clock, decision)) =
            timeout
                .clock
                .prepare(false, true, LogicalDuration::default())
        else {
            return false;
        };
        debug_assert_eq!(decision, RuntimeTimeoutDecision::Cancelled);
        timeout.clock = clock;
        timeout.revision = timeout
            .revision
            .checked_add(1)
            .expect("active timeout reserves its terminal revision");
        self.task_terminal = true;
        *retirement = super::ProgramTaskRetirementPhase::Local;
        self.state = RuntimeNeedProducerState::Cancelled;
        true
    }
}

impl RuntimeTimeoutLaunch {
    pub(super) fn waiting(self) -> bool {
        matches!(self.clock.phase, RuntimeTimeoutPhase::Waiting(_))
    }
}

impl From<RuntimeTimeoutTransitionError> for crate::step::RuntimeDiagnostic {
    fn from(error: RuntimeTimeoutTransitionError) -> Self {
        match error {
            RuntimeTimeoutTransitionError::Transfer(source) => source.into(),
            RuntimeTimeoutTransitionError::Value(source) => source.into(),
            _ => Self::trapped(
                crate::step::RuntimeTrapCode::InternalInvariant,
                error.to_string(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_duration_uses_the_source_snapshot_and_scope_cancellation_wins() {
        let zero = LogicalDuration::default();
        let timeout = RuntimeTimeoutNeed::new(zero);
        let ready = RuntimeNeedProducerState::Ready(());
        let not_started = RuntimeNeedProducerState::<()>::NotStarted;
        for (state, cancelled, expected) in [
            (&ready, true, RuntimeTimeoutDecision::Cancelled),
            (&ready, false, RuntimeTimeoutDecision::SourceTerminal),
            (&not_started, false, RuntimeTimeoutDecision::Expired),
        ] {
            let (resolved, decision) = timeout
                .prepare(state.is_terminal(), cancelled, zero)
                .unwrap();
            assert_eq!(decision, expected);
            assert_eq!(resolved.prepare(ready.is_terminal(), false, zero), None);
        }
    }

    #[test]
    fn only_ingress_after_start_counts_and_a_same_step_terminal_source_wins() {
        let nanos = LogicalDuration::from_nanos;
        let timeout = RuntimeTimeoutNeed::new(nanos(13));
        let not_started = RuntimeNeedProducerState::<()>::NotStarted;
        let (waiting, decision) = timeout
            .prepare(not_started.is_terminal(), false, nanos(100))
            .unwrap();
        assert_eq!(decision, RuntimeTimeoutDecision::Pending);
        assert_eq!(
            waiting.phase,
            RuntimeTimeoutPhase::Waiting(LogicalWait::start(nanos(13)).unwrap())
        );

        let (waiting, decision) = waiting
            .prepare(not_started.is_terminal(), false, nanos(8))
            .unwrap();
        assert_eq!(decision, RuntimeTimeoutDecision::Pending);
        assert_eq!(
            waiting.phase,
            RuntimeTimeoutPhase::Waiting(LogicalWait::start(nanos(5)).unwrap())
        );
        assert_eq!(
            waiting
                .prepare(not_started.is_terminal(), false, nanos(5))
                .unwrap()
                .1,
            RuntimeTimeoutDecision::Expired
        );
        assert_eq!(
            waiting
                .prepare(
                    RuntimeNeedProducerState::Ready(()).is_terminal(),
                    false,
                    nanos(5)
                )
                .unwrap()
                .1,
            RuntimeTimeoutDecision::SourceTerminal
        );
        assert_eq!(
            waiting
                .prepare(
                    RuntimeNeedProducerState::<()>::Cancelled.is_terminal(),
                    false,
                    nanos(5)
                )
                .unwrap()
                .1,
            RuntimeTimeoutDecision::SourceTerminal
        );
    }
}
