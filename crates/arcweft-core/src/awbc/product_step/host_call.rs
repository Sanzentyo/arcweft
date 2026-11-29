use super::{
    AwbcProductStepBuildError, AwbcProductStepExecutor, DeferredChildResumeJournal,
    ProductStepError,
};
use crate::awbc::fiber::{AwbcFiberStateSnapshot, FiberSuspensionReason};
use crate::awbc::schema::{
    AwbcHostCall, AwbcHostCallId, AwbcHostCallMode, AwbcProgram, AwbcRuntimeTypeShape,
};
use crate::entry::RuntimeSchemaLimits;
use crate::pattern::RuntimeSemanticTypeId;
use crate::step::{
    RuntimeHostCallError, RuntimeHostCallId, RuntimeHostCallMode, RuntimeHostCallRequest,
    RuntimeHostCallResult, RuntimeStepOutput,
};
use crate::task::{
    GenerationId, HostCapabilityId, HostTaskRequest, NamedHostArg, RetainedTaskReceiptIndex,
    TaskCorrelation, TaskSpec,
};
use crate::value::{
    AwbcRuntimeValueSnapshot, AwbcRuntimeValueSnapshotError, RuntimeBorrowedValue, RuntimePayload,
    RuntimeRetainedValueAdmission, RuntimeStoredValue, RuntimeValue, RuntimeValueRestoreContext,
    RuntimeValueView,
};
use std::collections::{BTreeMap, BTreeSet};

/// An issued direct host call. The response ID is derived from the original
/// executable's public call ID and the session's issue sequence.
#[derive(Clone, Copy, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AwbcProductPendingHostCallSnapshot {
    pub call: AwbcHostCallId,
    pub sequence: u64,
    pub correlation: TaskCorrelation,
}

impl AwbcProductPendingHostCallSnapshot {
    pub(super) fn response_id(self, program: &AwbcProgram) -> Option<RuntimeHostCallId> {
        let host = program.host_calls.get(self.call.index())?;
        let public_id = program.strings.get(host.public_id.index())?;
        Some(RuntimeHostCallId::for_issued_call(public_id, self.sequence))
    }
}

/// An admitted response belongs to its original pending call until consumed.
/// Live custody and the inert save share the same receipt and outcome shape.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProductHostCallReply<V> {
    pub(super) receipt: AwbcProductPendingHostCallSnapshot,
    pub(super) outcome: Result<V, RuntimeHostCallError>,
}

pub(super) fn deserialize_host_call_replies<'de, D>(
    deserializer: D,
) -> Result<Vec<ProductHostCallReply<AwbcRuntimeValueSnapshot>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Replies;
    impl<'de> serde::de::Visitor<'de> for Replies {
        type Value = Vec<ProductHostCallReply<AwbcRuntimeValueSnapshot>>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("bounded AWBC host-call reply rows")
        }

        fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            let limit = RuntimeSchemaLimits::engine_default().max_sequence_items as usize;
            let limit_error = || {
                serde::de::Error::custom("host-call replies exceed the runtime collection limit")
            };
            if sequence.size_hint().is_some_and(|count| count > limit) {
                return Err(limit_error());
            }
            let mut values = Vec::new();
            while values.len() < limit {
                let Some(value) = sequence.next_element()? else {
                    return Ok(values);
                };
                values.push(value);
            }
            if sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(limit_error());
            }
            Ok(values)
        }
    }
    deserializer.deserialize_seq(Replies)
}

impl<V: RuntimeStoredValue> ProductHostCallReply<V> {
    pub(super) fn admit_value(
        &self,
        expected: RuntimeSemanticTypeId,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), AwbcRuntimeValueSnapshotError> {
        admission.validate_metadata(&self.receipt)?;
        admit_reply_outcome(
            self.outcome
                .as_ref()
                .map(RuntimeStoredValue::borrowed_value),
            expected,
            admission,
        )
    }
}

impl ProductHostCallReply<RuntimePayload> {
    pub(super) fn to_admitted_image(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<ProductHostCallReply<AwbcRuntimeValueSnapshot>, AwbcProductStepBuildError> {
        let outcome = match &self.outcome {
            Ok(value) => Ok(AwbcRuntimeValueSnapshot::from_admitted_runtime_value(
                value.value(),
                owner,
            )
            .map_err(reply_error)?),
            Err(error) => Err(error.clone()),
        };
        Ok(ProductHostCallReply {
            receipt: self.receipt,
            outcome,
        })
    }
}

impl ProductHostCallReply<AwbcRuntimeValueSnapshot> {
    pub(super) fn into_admitted_live(
        self,
        context: RuntimeValueRestoreContext<'_>,
    ) -> Result<ProductHostCallReply<RuntimePayload>, AwbcProductStepBuildError> {
        let outcome = match self.outcome {
            Ok(value) => Ok(value
                .into_admitted_runtime_value(context)
                .map(RuntimePayload::from)
                .map_err(reply_error)?),
            Err(error) => Err(error),
        };
        Ok(ProductHostCallReply {
            receipt: self.receipt,
            outcome,
        })
    }
}

fn reply_error(error: impl std::fmt::Display) -> AwbcProductStepBuildError {
    AwbcProductStepBuildError::RestoreSnapshot {
        message: error.to_string(),
    }
}

fn admit_reply_outcome(
    outcome: Result<RuntimeBorrowedValue<'_>, &RuntimeHostCallError>,
    expected: RuntimeSemanticTypeId,
    admission: &mut RuntimeRetainedValueAdmission,
) -> Result<(), AwbcRuntimeValueSnapshotError> {
    match outcome {
        Ok(value) => {
            admission.validate_typed_borrowed(value, expected)?;
            admission.validate_admitted_unrestricted_borrowed(value)
        }
        Err(error) => {
            admission.validate_metadata(&error.kind)?;
            admission.validate_metadata_string(&error.message)
        }
    }
}

impl AwbcHostCall {
    pub(super) fn accepts_product_result(
        &self,
        program: &AwbcProgram,
        value: &RuntimeValue,
        has_destination: bool,
    ) -> bool {
        program
            .signatures
            .get(self.signature.index())
            .is_some_and(|signature| match signature.result {
                Some(ty) => program
                    .validate_live_value(ty, value, RuntimeSchemaLimits::engine_default())
                    .is_ok(),
                None => !has_destination && *value == RuntimeValue::Unit,
            })
    }

    pub(super) fn product_result(&self, program: &AwbcProgram) -> Option<RuntimeSemanticTypeId> {
        let signature = program.signatures.get(self.signature.index())?;
        let result = match signature.result {
            Some(result) => program.runtime_types.get(result.index()),
            None => program
                .runtime_types
                .iter()
                .find(|ty| matches!(ty.shape(), AwbcRuntimeTypeShape::Unit)),
        }?;
        Some(result.semantic_identity())
    }

    fn product_mode(&self) -> RuntimeHostCallMode {
        match self.mode {
            AwbcHostCallMode::Immediate => RuntimeHostCallMode::Immediate,
            AwbcHostCallMode::Suspend => RuntimeHostCallMode::Suspend,
        }
    }

    // Both issuing and restoration project the ABI from the original argument
    // descriptors. Spread reads logical rows without materializing a sequence.
    fn projected_request<'a, V: RuntimeStoredValue, P>(
        &self,
        program: &AwbcProgram,
        values: &'a [V],
        max_arguments: u32,
        project: impl Fn(&'a V, Option<usize>) -> Option<P>,
    ) -> Option<HostTaskRequest<P>> {
        if self.arguments.len() != values.len() || values.len() > max_arguments as usize {
            return None;
        }
        let mut args = Vec::new();
        let mut named_args = Vec::new();
        for (descriptor, value) in self.arguments.iter().zip(values) {
            if descriptor.spread {
                let len = match value.borrowed_view() {
                    RuntimeValueView::Tuple(tuple) => tuple.len(),
                    RuntimeValueView::Sequence(sequence) => sequence.len().ok()?,
                    _ => return None,
                };
                if len > (max_arguments as usize).saturating_sub(args.len()) {
                    return None;
                }
                for index in 0..len {
                    args.push(project(value, Some(index))?);
                }
            } else if let Some(name) = descriptor.name {
                named_args.push(NamedHostArg {
                    name: program.strings.get(name.index())?.clone(),
                    value: project(value, None)?,
                });
            } else {
                if args.len() == max_arguments as usize {
                    return None;
                }
                args.push(project(value, None)?);
            }
        }
        Some(HostTaskRequest::Custom {
            capability: HostCapabilityId(program.strings.get(self.capability.index())?.clone()),
            operation: program.strings.get(self.operation.index())?.clone(),
            manifest_contract: self.contract,
            args,
            named_args,
        })
    }
}

pub(super) struct PreparedHostCall {
    call: AwbcHostCallId,
    sequence: u64,
    following: u64,
    id: RuntimeHostCallId,
    mode: RuntimeHostCallMode,
    deterministic: bool,
    spec: TaskSpec,
}

pub(super) enum ActivationHostCall {
    Issue(Box<PreparedHostCall>),
    Reissue,
}

impl AwbcProductStepExecutor {
    fn pending_host_call_receipts(
        &self,
    ) -> impl Iterator<Item = AwbcProductPendingHostCallSnapshot> + '_ {
        self.pending_host_call
            .into_iter()
            .chain(
                self.child_fibers
                    .iter()
                    .filter_map(|child| child.pending_host_call),
            )
            .chain(
                self.dialogues
                    .active_frames()
                    .filter_map(|dialogue| dialogue.pending_activation_host_call),
            )
    }

    pub(crate) fn has_pending_host_calls(&self) -> bool {
        self.pending_host_call_receipts().next().is_some()
    }

    pub(crate) fn has_unanswered_host_calls(&self) -> bool {
        self.pending_host_call_receipts().any(|receipt| {
            self.queued_host_call_replies
                .binary_search_by_key(&receipt.sequence, |reply| reply.receipt.sequence)
                .ok()
                .is_none_or(|index| self.queued_host_call_replies[index].receipt != receipt)
        })
    }

    pub(crate) fn queue_host_call_results(
        &mut self,
        results: &mut Vec<RuntimeHostCallResult>,
    ) -> Result<(), AwbcProductStepBuildError> {
        if results.is_empty() {
            return Ok(());
        }
        let mut admission = self
            .admitted_program()
            .retained_value_admission(RuntimeSchemaLimits::engine_default());
        let total = results
            .len()
            .checked_add(self.queued_host_call_replies.len())
            .ok_or_else(|| reply_error("host-call reply count is exhausted"))?;
        self.admit_queued_host_call_replies(total, &mut admission)
            .map_err(reply_error)?;
        let mut receipts = BTreeMap::new();
        let limit = admission.work().limits().max_sequence_items as usize;
        for receipt in self.pending_host_call_receipts() {
            if receipts.len() == limit {
                return Err(reply_error(
                    "pending direct calls exceed the runtime collection limit",
                ));
            }
            let id = receipt.response_id(&self.program).ok_or_else(|| {
                reply_error("pending host call has no original response identity")
            })?;
            if receipts.insert(id, receipt).is_some() {
                return Err(reply_error("pending host calls share a response identity"));
            }
        }
        let mut seen = self
            .queued_host_call_replies
            .iter()
            .map(|reply| reply.receipt.sequence)
            .collect::<BTreeSet<_>>();
        let mut admitted = Vec::with_capacity(results.len());
        for result in results.iter() {
            let receipt = receipts
                .get(&result.id)
                .copied()
                .filter(|receipt| seen.insert(receipt.sequence))
                .ok_or_else(|| {
                    reply_error("host-call reply has no unique pending issued receipt")
                })?;
            let expected = self
                .program
                .host_calls
                .get(receipt.call.index())
                .and_then(|host| host.product_result(&self.program))
                .ok_or_else(|| reply_error("pending host call has no original result type"))?;
            admit_reply_outcome(
                result.outcome.as_ref().map(|value| value.value().into()),
                expected,
                &mut admission,
            )
            .map_err(reply_error)?;
            admitted.push(receipt);
        }
        self.queued_host_call_replies.extend(
            admitted
                .into_iter()
                .zip(std::mem::take(results))
                .map(|(receipt, result)| ProductHostCallReply {
                    receipt,
                    outcome: result.outcome,
                }),
        );
        self.queued_host_call_replies
            .sort_by_key(|reply| reply.receipt.sequence);
        Ok(())
    }

    pub(super) fn take_queued_host_call_results(
        &mut self,
        input: &mut Vec<RuntimeHostCallResult>,
    ) -> BTreeMap<RuntimeHostCallId, AwbcProductPendingHostCallSnapshot> {
        let mut admitted = BTreeMap::new();
        if self.queued_host_call_replies.is_empty() {
            return admitted;
        }
        let mut external = std::mem::take(input);
        for reply in std::mem::take(&mut self.queued_host_call_replies) {
            let id = reply
                .receipt
                .response_id(&self.program)
                .expect("a queued reply keeps its original admitted host call");
            admitted.insert(id.clone(), reply.receipt);
            input.push(RuntimeHostCallResult {
                id,
                outcome: reply.outcome,
            });
        }
        input.append(&mut external);
        admitted
    }

    pub(super) fn retain_unconsumed_host_call_results(
        &mut self,
        pending: BTreeMap<RuntimeHostCallId, AwbcProductPendingHostCallSnapshot>,
        mut results: Vec<RuntimeHostCallResult>,
    ) {
        if pending.is_empty() || results.is_empty() {
            return;
        }
        let still_pending = self
            .pending_host_call_receipts()
            .map(|receipt| receipt.sequence)
            .collect::<BTreeSet<_>>();
        for result in results.drain(..) {
            if let Some(&receipt) = pending.get(&result.id)
                && still_pending.contains(&receipt.sequence)
            {
                self.queued_host_call_replies.push(ProductHostCallReply {
                    receipt,
                    outcome: result.outcome,
                });
            }
        }
        self.queued_host_call_replies
            .sort_by_key(|reply| reply.receipt.sequence);
    }

    pub(super) fn admit_queued_host_call_replies(
        &self,
        total: usize,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), AwbcRuntimeValueSnapshotError> {
        let replies = &self.queued_host_call_replies;
        admission.validate_metadata_collection(total)?;
        if replies.is_empty() {
            return Ok(());
        }
        let receipts = self
            .pending_host_call_receipts()
            .map(|receipt| (receipt.sequence, receipt))
            .collect::<BTreeMap<_, _>>();
        for reply in replies {
            let receipt = &reply.receipt;
            let expected = receipts
                .get(&receipt.sequence)
                .filter(|issued| *issued == receipt)
                .and_then(|_| self.program.host_calls.get(receipt.call.index()))
                .and_then(|host| host.product_result(&self.program))
                .ok_or_else(|| AwbcRuntimeValueSnapshotError::Message {
                    message: "queued host-call reply no longer has its original receipt".into(),
                })?;
            admission.validate_metadata(receipt)?;
            admit_reply_outcome(
                reply.outcome.as_ref().map(|value| value.value().into()),
                expected,
                admission,
            )?;
        }
        Ok(())
    }

    pub(crate) fn inherit_host_call_sequence(&mut self, previous: &Self) {
        self.next_host_call_sequence = self
            .next_host_call_sequence
            .max(previous.next_host_call_sequence);
    }

    pub(super) fn issue_main_host_call(
        &mut self,
        call: AwbcHostCallId,
        output: &mut RuntimeStepOutput,
    ) -> Result<(), ProductStepError> {
        let Some(FiberSuspensionReason::HostCall { args, .. }) =
            self.fiber.suspension.as_ref().map(|state| &state.reason)
        else {
            return Err(ProductStepError::Internal(
                "host call has no suspended arguments".into(),
            ));
        };
        let prepared = self.prepare_host_call(call, args)?;
        let (pending, request) = self.commit_host_call(prepared, None)?;
        self.pending_host_call = Some(pending);
        output.requests.host_calls.push(request);
        Ok(())
    }

    pub(super) fn issue_deferred_host_call(
        &mut self,
        call: AwbcHostCallId,
        args: &[RuntimeValue],
        journal: &mut DeferredChildResumeJournal,
    ) -> Result<(AwbcProductPendingHostCallSnapshot, RuntimeHostCallRequest), ProductStepError>
    {
        let prepared = self.prepare_host_call(call, args)?;
        self.commit_host_call(prepared, Some(journal))
    }

    pub(super) fn prepare_host_call(
        &self,
        call: AwbcHostCallId,
        args: &[RuntimeValue],
    ) -> Result<PreparedHostCall, ProductStepError> {
        let invalid = || ProductStepError::Internal(format!("invalid AWBC host call {}", call.0));
        let host = self
            .program
            .host_calls
            .get(call.index())
            .ok_or_else(invalid)?;
        let public_id = self
            .program
            .strings
            .get(host.public_id.index())
            .ok_or_else(invalid)?;
        let result = host.product_result(&self.program).ok_or_else(invalid)?;
        let sequence = self.next_host_call_sequence;
        let following = sequence.checked_add(1).ok_or_else(|| {
            ProductStepError::Host("host-call issue sequence is exhausted".into())
        })?;
        let id = RuntimeHostCallId::for_issued_call(public_id, sequence);
        let limits = RuntimeSchemaLimits::engine_default();
        let mut admission = self.program.retained_value_admission(limits);
        admission
            .validate_metadata_collection(args.len())
            .map_err(host_error)?;
        for arg in args {
            admission.validate(arg).map_err(host_error)?;
            admission
                .validate_admitted_unrestricted_borrowed(arg.borrowed_value())
                .map_err(host_error)?;
        }
        let request = host
            .projected_request(
                &self.program,
                args,
                limits.max_sequence_items,
                |arg, child| {
                    let view = arg.live_view();
                    match child {
                        Some(index) => view.child_at(index),
                        None => Some(view),
                    }
                },
            )
            .ok_or_else(invalid)?;
        let spec = host
            .producer
            .instantiate_copy(&id, self.runtime_generation, result, request)
            .map_err(host_error)?;
        Ok(PreparedHostCall {
            call,
            sequence,
            following,
            id,
            mode: host.product_mode(),
            deterministic: host.deterministic,
            spec,
        })
    }

    fn commit_host_call(
        &mut self,
        prepared: PreparedHostCall,
        journal: Option<&mut DeferredChildResumeJournal>,
    ) -> Result<(AwbcProductPendingHostCallSnapshot, RuntimeHostCallRequest), ProductStepError>
    {
        if prepared.sequence != self.next_host_call_sequence {
            return Err(ProductStepError::Internal(
                "prepared host-call sequence changed before publication".into(),
            ));
        }
        let submission = if let Some(journal) = journal {
            let (submission, undo) = self
                .need_producers
                .ensure_provisional_task(prepared.spec)
                .map_err(host_error)?;
            journal
                .record_host_call_issue(undo.expect("a direct HostCall always starts a new task"));
            submission
        } else {
            self.need_producers
                .ensure_task(prepared.spec)
                .map_err(host_error)?
        };
        self.next_host_call_sequence = prepared.following;
        let pending = AwbcProductPendingHostCallSnapshot {
            call: prepared.call,
            sequence: prepared.sequence,
            correlation: submission.handle().correlation,
        };
        Ok((
            pending,
            RuntimeHostCallRequest::from_submission(
                prepared.id,
                submission,
                prepared.mode,
                prepared.deterministic,
            ),
        ))
    }

    pub(super) fn commit_activation_host_call(
        &mut self,
        transaction: &mut super::dialogue::ProductDialogueTransaction,
        host_call: ActivationHostCall,
    ) -> Result<RuntimeHostCallRequest, ProductStepError> {
        match host_call {
            ActivationHostCall::Issue(prepared) => {
                let (pending, request) = self.commit_host_call(*prepared, None)?;
                transaction.frame_mut().pending_activation_host_call = Some(pending);
                Ok(request)
            }
            ActivationHostCall::Reissue => transaction
                .frame()
                .pending_activation_host_call
                .and_then(|pending| self.issued_host_call(pending))
                .ok_or_else(|| {
                    crate::line_task::LineRuntimeError::InvalidActivationOperation.into()
                }),
        }
    }

    fn issued_host_call(
        &self,
        pending: AwbcProductPendingHostCallSnapshot,
    ) -> Option<RuntimeHostCallRequest> {
        let host = self.program.host_calls.get(pending.call.index())?;
        let id = pending.response_id(&self.program)?;
        let submission = self.need_producers.task_submission(pending.correlation)?;
        Some(RuntimeHostCallRequest::from_submission(
            id,
            submission,
            host.product_mode(),
            host.deterministic,
        ))
    }
}

fn host_error(error: impl std::fmt::Display) -> ProductStepError {
    ProductStepError::Host(error.to_string())
}

/// Claims the unique issued receipts of the main, deferred, and dialogue
/// fibers in a single restore. All arguments are borrowed from admitted frames.
pub(super) struct HostCallRestore<'a, 'image> {
    program: &'a AwbcProgram,
    receipts: &'a RetainedTaskReceiptIndex<'image, AwbcRuntimeValueSnapshot>,
    frontier: u64,
    generation: GenerationId,
    limits: RuntimeSchemaLimits,
    issued: BTreeMap<u64, (AwbcProductPendingHostCallSnapshot, RuntimeSemanticTypeId)>,
    correlations: BTreeSet<TaskCorrelation>,
}

impl<'a, 'image> HostCallRestore<'a, 'image> {
    pub(super) fn new(
        program: &'a AwbcProgram,
        receipts: &'a RetainedTaskReceiptIndex<'image, AwbcRuntimeValueSnapshot>,
        frontier: u64,
        generation: GenerationId,
        limits: RuntimeSchemaLimits,
    ) -> Self {
        Self {
            program,
            receipts,
            frontier,
            generation,
            limits,
            issued: BTreeMap::new(),
            correlations: BTreeSet::new(),
        }
    }

    pub(super) fn admit(
        &mut self,
        fiber: Option<&AwbcFiberStateSnapshot>,
        pending: Option<AwbcProductPendingHostCallSnapshot>,
    ) -> Result<(), AwbcProductStepBuildError> {
        let suspension = fiber.and_then(|fiber| fiber.suspension.as_ref());
        let invalid = || AwbcProductStepBuildError::RestoreSnapshot {
            message:
                "AWBC HostCall differs from its original suspension, issued receipt, or sequence"
                    .into(),
        };
        let (pending, call, args) = match (pending, suspension.map(|state| &state.reason)) {
            (Some(pending), Some(FiberSuspensionReason::HostCall { call, args, .. })) => {
                (pending, *call, args)
            }
            (None, Some(FiberSuspensionReason::HostCall { .. })) | (Some(_), _) => {
                return Err(invalid());
            }
            (None, _) => return Ok(()),
        };
        if pending.call != call
            || pending.sequence >= self.frontier
            || pending.correlation.generation > self.generation
            || self.issued.contains_key(&pending.sequence)
            || !self.correlations.insert(pending.correlation)
        {
            return Err(invalid());
        }
        let spec = self
            .receipts
            .task_spec(pending.correlation)
            .ok_or_else(invalid)?;
        let host = self
            .program
            .host_calls
            .get(call.index())
            .ok_or_else(invalid)?;
        let id = pending.response_id(self.program).ok_or_else(invalid)?;
        let result = host.product_result(self.program).ok_or_else(invalid)?;
        let expected = host
            .projected_request(
                self.program,
                args,
                self.limits.max_sequence_items,
                |arg, child| {
                    let view = arg.borrowed_view();
                    match child {
                        Some(index) => view.child_at(index),
                        None => Some(view),
                    }
                },
            )
            .ok_or_else(invalid)?;
        if !host
            .producer
            .matches_issued(&id, result, spec, self.limits.max_encoded_bytes)
            || !host
                .producer
                .issued_producer(
                    &id,
                    result,
                    &expected,
                    self.limits.max_encoded_bytes,
                    |view| *view,
                )
                .is_ok_and(|producer| producer == spec.producer)
        {
            return Err(invalid());
        }
        self.issued.insert(pending.sequence, (pending, result));
        Ok(())
    }

    pub(super) fn admit_replies(
        &self,
        replies: &[ProductHostCallReply<AwbcRuntimeValueSnapshot>],
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), AwbcProductStepBuildError> {
        admission
            .validate_metadata_collection(replies.len())
            .map_err(reply_error)?;
        let mut previous = None;
        for reply in replies {
            let sequence = reply.receipt.sequence;
            let (_, expected) = self
                .issued
                .get(&sequence)
                .filter(|(receipt, _)| *receipt == reply.receipt)
                .filter(|_| previous.is_none_or(|prior| prior < sequence))
                .ok_or_else(|| {
                    reply_error("saved host-call reply has no unique original receipt")
                })?;
            reply
                .admit_value(*expected, admission)
                .map_err(reply_error)?;
            previous = Some(sequence);
        }
        Ok(())
    }
}
