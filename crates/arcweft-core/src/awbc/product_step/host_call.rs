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
    RuntimeHostCallId, RuntimeHostCallMode, RuntimeHostCallRequest, RuntimeStepOutput,
};
use crate::task::{
    GenerationId, HostCapabilityId, HostTaskRequest, NamedHostArg, RetainedTaskReceiptIndex,
    TaskCorrelation, TaskSpec,
};
use crate::value::{AwbcRuntimeValueSnapshot, RuntimeStoredValue, RuntimeValue, RuntimeValueView};
use std::collections::BTreeSet;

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

    fn product_result(&self, program: &AwbcProgram) -> Option<RuntimeSemanticTypeId> {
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
    sequences: BTreeSet<u64>,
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
            sequences: BTreeSet::new(),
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
            || !self.sequences.insert(pending.sequence)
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
        Ok(())
    }
}
