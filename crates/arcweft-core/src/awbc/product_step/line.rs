use super::dialogue::ProductDialogueTransaction;
use super::{
    ActiveDialogue, AwbcLineTaskPlanView, ProductDialogueClosing, ProductDialogueClosingState,
    ProductDialoguePhase, ProductPendingLineOperation, ProductStepError,
};
use crate::awbc::fiber::{
    FiberCursor, FiberState, FiberTerminalValue, PreparedYieldedInstruction,
    PreparedYieldedRegisterWrite, runtime_value_matches_type,
};
use crate::awbc::schema::{
    AwbcChildJoinPolicy, AwbcContentUnitId, AwbcLineHandleSite, AwbcLineOperation,
    AwbcLineTaskGroupId, AwbcLineTaskNode, AwbcRegisterId, AwbcRuntimeTypeShape, AwbcTypeId,
};
use crate::awbc::vm::{VmExit, VmLineOperationArgument, VmObservation, VmStepOptions};
use crate::effect::RuntimeDropPolicy;
use crate::line_task::{
    ChildCancelPolicy, ChildJoinPolicy, LineRuntimeError, LineTaskActivation, LineTaskCommand,
    LineTaskLiveState, LineTaskReadyEvents, LineTaskScheduledCompletion, LineTaskWork,
    LineTaskWorkTag, RuntimeCueLease, RuntimeCueOrigin, RuntimeDialogueActivationState,
    RuntimeDialogueResultState, RuntimeHandleLeaseState, RuntimeHandleOwnerSlot,
    RuntimeHandleResource, RuntimeLineHandleLedger, RuntimePreparedLineCommands,
    RuntimePreparedScheduledPacketTake, RuntimeScheduledChildAdmissionProof,
    RuntimeScheduledCompletionStage, RuntimeScheduledState, RuntimeScopedDeferDecision,
    RuntimeStageActorLease, RuntimeVoiceLease, RuntimeVoiceLeaseAdmission,
    complete_live_line_task_work, progress_live_line_task_group,
};
use crate::pattern::{
    RuntimeOpaqueTypeAdmission, RuntimeOpaqueTypeOwner, RuntimeOpaqueTypeProducerId,
};
use crate::presentation::{
    RuntimeCommandQueue, RuntimeDialogueVoiceState, RuntimeLineHostOutcome,
    RuntimeStageCommandOutcome, RuntimeVoiceCommandOutcome,
};
use crate::pure::RuntimeCallBackend;
use crate::runtime_id::{
    DialogueActivationId, RuntimeFiberInstanceId, RuntimeLineHandleSiteId, RuntimeLineHandleToken,
};
use crate::time::LogicalDuration;
use crate::value::ownership::RuntimeOwnedSlotId;
use crate::value::{RuntimeHandleKind, RuntimeLocalBinding, RuntimeStoredValue, RuntimeValue};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

pub(super) struct ProductActivationProgress {
    /// A committed VM terminal transition retains its cleanup execution batch.
    pub(super) trap: Option<crate::awbc::fiber::FiberTrap>,
    pub(super) progressed: bool,
    /// Caller-budget charge for this committed activation operation.
    pub(super) executed_ops: usize,
    pub(super) presented: Option<crate::plan::FlowEvent>,
    pub(super) reducer: LineTaskActivation,
    pub(super) pure_stats: Option<crate::step::RuntimePureCallStats>,
    pub(super) execution: Option<super::ProductLineTaskExecutionBatch>,
    pub(super) host_call: Option<super::host_call::ActivationHostCall>,
    pub(super) host_result_take: Option<super::PreparedHostResultTake>,
}

pub(super) enum ProductPublicationProgress {
    Pending,
    Ready(PreparedDialoguePublication),
}

pub(super) struct PreparedDialoguePublication {
    receiver: super::dialogue::ProductDialogueReceiver,
    resume: crate::awbc::fiber::PreparedFiberResume,
    pattern: crate::awbc::vm::PreparedPatternBinding,
    presentation: ProductPresentationReceipt,
}

struct ProductPresentationReceipt {
    kept: Vec<crate::runtime_id::RuntimePresentationHandleToken>,
    discarded: Vec<crate::runtime_id::RuntimePresentationHandleToken>,
}

pub(super) enum ProductLineTaskCommit {
    Commands,
    Abandonment,
    Publication(PreparedDialoguePublication),
}

struct ProductLineSiteEvidence {
    runtime_site: RuntimeLineHandleSiteId,
    site: AwbcLineHandleSite,
    opaque_owner: RuntimeOpaqueTypeOwner,
}

struct ProductLineOperationContext<'a> {
    activation: DialogueActivationId,
    content: AwbcContentUnitId,
    elapsed_nanos: u64,
    voice: &'a mut RuntimeDialogueVoiceState,
    fiber: &'a mut FiberState,
    line: &'a mut RuntimeDialogueActivationState<AwbcTypeId>,
    work: Option<&'a LineTaskWorkTag>,
}

enum PreparedProductLineResult {
    Register {
        owner: RuntimeHandleOwnerSlot,
        write: PreparedYieldedRegisterWrite,
    },
    LineScope(PreparedYieldedInstruction),
}

impl PreparedProductLineResult {
    fn prepare(
        execution: crate::runtime_id::ExecutionInstanceId,
        fiber: &FiberState,
        cursor: FiberCursor,
        destination: Option<AwbcRegisterId>,
        work: Option<&LineTaskWorkTag>,
    ) -> Result<Self, ProductStepError> {
        match destination {
            Some(register) => Ok(Self::Register {
                owner: match work {
                    Some(work) => RuntimeHandleOwnerSlot::ChildScope(work.clone()),
                    None => RuntimeHandleOwnerSlot::ActivationLocal(activation_register_owner(
                        execution, fiber, register,
                    )?),
                },
                write: fiber.validate_yielded_register_write(cursor, register)?,
            }),
            None => Ok(Self::LineScope(fiber.validate_yielded_instruction(cursor)?)),
        }
    }

    fn owner(&self) -> RuntimeHandleOwnerSlot {
        match self {
            Self::Register { owner, .. } => owner.clone(),
            Self::LineScope(_) => RuntimeHandleOwnerSlot::LineScope,
        }
    }

    fn transfer_from_line_scope(
        &self,
        ledger: &mut RuntimeLineHandleLedger,
        token: &RuntimeLineHandleToken,
    ) -> Result<(), LineRuntimeError> {
        if let Self::Register { owner, .. } = self {
            ledger.transfer(token, &RuntimeHandleOwnerSlot::LineScope, owner.clone())?;
        }
        Ok(())
    }

    fn commit(self, fiber: &mut FiberState, value: RuntimeValue) {
        match self {
            Self::Register { write, .. } => {
                fiber.commit_yielded_register_write_prepared(write, value)
            }
            Self::LineScope(instruction) => fiber.commit_yielded_instruction_prepared(instruction),
        }
    }
}

/// Handle movement and command admission checked while the yielded VM
/// observation still owns its operand packet. No runtime value is copied.
struct PreparedActivationFiberReconciliation {
    ledger: RuntimeLineHandleLedger,
    commands: Option<RuntimePreparedLineCommands>,
    received_handles: Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>,
}

#[derive(Clone, Copy)]
enum ScopedDeferCaptureOwner<'a> {
    Activation(&'a DialogueActivationId),
    Child(&'a LineTaskWorkTag),
}

impl ScopedDeferCaptureOwner<'_> {
    fn activation(self) -> DialogueActivationId {
        match self {
            Self::Activation(activation) => *activation,
            Self::Child(tag) => *tag.activation_id(),
        }
    }
}

struct PreparedScopedDeferRegistration {
    owner: crate::awbc::fiber::AwbcFiberLexicalScopeId,
    instruction: crate::awbc::fiber::PreparedYieldedInstruction,
    registration: crate::scope::RuntimePreparedDeferredRegistration,
    registers: Vec<crate::awbc::schema::AwbcRegisterId>,
    tokens: BTreeSet<RuntimeLineHandleToken>,
    ledger: RuntimeLineHandleLedger,
    received: Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>,
}

pub(super) struct PreparedChildScopedDeferRegistration {
    scoped: PreparedScopedDeferRegistration,
}

impl PreparedScopedDeferRegistration {
    fn commit(
        self,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &mut FiberState,
        cursor: FiberCursor,
        site: crate::runtime_id::RuntimeDeferSiteId,
        outcome: crate::line_task::RuntimeDeferOutcomeFilter,
        captures: Vec<(crate::awbc::schema::AwbcRegisterId, RuntimeValue)>,
    ) -> Option<crate::line_task::PreparedRuntimeParentFiberReconciliation> {
        fiber.commit_yielded_instruction_prepared(self.instruction);
        let packet = line.commit_deferred_registration(
            site,
            outcome,
            captures.into_iter().map(|(_, value)| value).collect(),
            self.registration,
        );
        let (id, site, outcome, captures) = packet.into_parts();
        self.owner
            .active_scope_mut(fiber)
            .expect("admitted defer registration retains its lexical scope")
            .defers
            .push(crate::awbc::fiber::FiberDeferredRegistration {
                id,
                site,
                outcome,
                source: cursor,
                capture_registers: self.registers,
                captures,
            });
        line.commit_ledger(self.ledger);
        self.received
    }
}

impl PreparedChildScopedDeferRegistration {
    pub(super) fn take_received(
        &mut self,
    ) -> Option<crate::line_task::PreparedRuntimeParentFiberReconciliation> {
        self.scoped.received.take()
    }

    pub(super) fn commit(
        self,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &mut FiberState,
        observation: VmObservation,
    ) {
        let VmObservation::ScopedDeferRegistration {
            cursor,
            site,
            outcome,
            captures,
            ..
        } = observation
        else {
            unreachable!("admitted child defer retains its exact registration observation");
        };
        let received = self
            .scoped
            .commit(line, fiber, cursor, site, outcome, captures);
        debug_assert!(
            received.is_none(),
            "issuer receipt was staged before commit"
        );
    }
}

pub(super) struct PreparedLineChildSpawn {
    child_generation: u64,
    next_generation: u64,
    next_fiber_instance: crate::runtime_id::RuntimeIdCursor,
    fiber: crate::awbc::fiber::PreparedFunctionFiber,
}

impl PreparedLineChildSpawn {
    pub(super) fn capture_slots(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
    ) -> impl ExactSizeIterator<Item = RuntimeOwnedSlotId> + '_ {
        self.fiber.input_slots(execution)
    }
}

pub(super) struct PreparedScopedDeferUnwind {
    activation: DialogueActivationId,
    owner: crate::awbc::fiber::AwbcFiberLexicalScopeId,
    content: AwbcContentUnitId,
    exit: crate::line_task::ScopeExit,
    tokens: BTreeSet<RuntimeLineHandleToken>,
    ledger: crate::line_task::RuntimePreparedScopedDeferUnwind,
    spawn: Option<PreparedLineChildSpawn>,
    received: Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>,
}

impl PreparedScopedDeferUnwind {
    pub(super) fn take_received(
        &mut self,
    ) -> Option<crate::line_task::PreparedRuntimeParentFiberReconciliation> {
        self.received.take()
    }
}

#[derive(Clone, Copy)]
pub(super) struct ReservedLineRunIdentity {
    child_generation: u64,
    next_generation: u64,
    next_fiber_instance: crate::runtime_id::RuntimeIdCursor,
    fiber_instance: RuntimeFiberInstanceId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProductExistingChildAction {
    CancelAndJoin,
    UnwindAndJoin,
    MarkClosing,
    Detach,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExistingChildLocation {
    Executor,
    Batch,
}

pub(super) struct ScopedDeferFinish<'a> {
    pub(super) tag: &'a LineTaskWorkTag,
    pub(super) live: &'a BTreeSet<RuntimeLineHandleToken>,
}

enum PreparedLineRunSource {
    Shared,
    Scheduled(RuntimePreparedScheduledPacketTake),
}

struct PreparedLineRun {
    owner: super::ProductChildFiberOwner,
    source: PreparedLineRunSource,
    spawn: PreparedLineChildSpawn,
    cancelled_before_start: bool,
}

impl PreparedLineRun {
    fn identity(&self) -> ReservedLineRunIdentity {
        ReservedLineRunIdentity {
            child_generation: self.spawn.child_generation,
            next_generation: self.spawn.next_generation,
            next_fiber_instance: self.spawn.next_fiber_instance,
            fiber_instance: self.spawn.fiber.instance(),
        }
    }
}

struct PreparedExistingChildCancel {
    instance: RuntimeFiberInstanceId,
    location: ExistingChildLocation,
    scheduled: Option<(RuntimeLineHandleToken, RuntimeScheduledChildAdmissionProof)>,
}

pub(super) struct PreparedLineTaskCommands {
    commit: ProductLineTaskCommit,
    pub(super) terminal_abandonment: bool,
    line_task: Option<LineTaskLiveState>,
    scheduled: RuntimeScheduledCompletionStage,
    commands: RuntimePreparedLineCommands,
    runs: Vec<PreparedLineRun>,
    cancellations: Vec<PreparedExistingChildCancel>,
    executor_actions: BTreeMap<RuntimeFiberInstanceId, ProductExistingChildAction>,
    batch_actions: BTreeMap<RuntimeFiberInstanceId, ProductExistingChildAction>,
}

impl PreparedLineTaskCommands {
    pub(super) fn child_action(
        &self,
        instance: RuntimeFiberInstanceId,
    ) -> Option<ProductExistingChildAction> {
        self.executor_actions
            .get(&instance)
            .or_else(|| self.batch_actions.get(&instance))
            .copied()
    }

    pub(super) fn has_joined_run(&self, activation: &DialogueActivationId) -> bool {
        self.runs.iter().any(|run| {
            !run.cancelled_before_start
                && matches!(
                    &run.owner,
                    super::ProductChildFiberOwner::LineTask { tag, policy, .. }
                        if tag.activation_id() == activation && policy.join == ChildJoinPolicy::Join
                )
        })
    }
}

impl super::AwbcProductStepExecutor {
    pub(super) fn prepare_dialogue_publication(
        &self,
        transaction: &mut ProductDialogueTransaction,
        resume: crate::awbc::schema::AwbcResumePointId,
    ) -> Result<
        (
            ProductPublicationProgress,
            Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>,
        ),
        ProductStepError,
    > {
        let activation = transaction.activation().clone();
        let receiver = self.dialogue_receiver(activation)?;
        self.dialogues.preflight_receiver_edit(receiver)?;
        let parent = self
            .dialogue_receiver_fiber(receiver)
            .ok_or(crate::awbc::fiber::FiberStateError::InvalidDialogueReceiver { activation })?;
        let line_task = match &transaction.frame().phase {
            ProductDialoguePhase::Reducing { line_task, .. }
            | ProductDialoguePhase::Publishing { line_task, .. } => line_task.clone(),
            ProductDialoguePhase::Activating { .. } => {
                return Err(LineRuntimeError::ResultNotCommitted.into());
            }
            ProductDialoguePhase::Closing(_) | ProductDialoguePhase::Transitioning => {
                return Err(LineRuntimeError::InvalidResultTransition.into());
            }
        };
        if !line_task.is_closed() {
            return Err(LineRuntimeError::ResultNotCommitted.into());
        }
        if let Some(received) = self
            .dialogues
            .retire_line_registry(transaction, self.facade_fiber.execution)?
        {
            return Ok((ProductPublicationProgress::Pending, Some(received)));
        }
        let (frame, line) = transaction.parts_mut();
        let prepared_resume = parent.validate_resume_at(&self.program, resume)?;
        let (ty, value, begin) = match line.result() {
            RuntimeDialogueResultState::Committed { ty, value }
            | RuntimeDialogueResultState::Selected { ty, value, .. } => (*ty, value, true),
            RuntimeDialogueResultState::Publishing { ty, value } => (*ty, value, false),
            RuntimeDialogueResultState::Uncommitted
            | RuntimeDialogueResultState::Published
            | RuntimeDialogueResultState::Abandoned => {
                return Err(LineRuntimeError::ResultNotCommitted.into());
            }
        };
        if ty != frame.result.ty
            || !runtime_value_matches_type(&self.program, value, frame.result.ty, 0)
        {
            return Err(LineRuntimeError::ResultPatternOrTypeMismatch.into());
        }
        let prepared_pattern = crate::awbc::vm::prepare_pattern_binding(
            &self.program,
            parent,
            frame.result.pattern,
            value,
        )
        .map_err(|_| LineRuntimeError::ResultPatternOrTypeMismatch)?;
        let written_registers = prepared_pattern
            .registers()
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        let frame_instance = parent.active_frame()?.instance;
        let existing_owners = product_fiber_handle_owners(self.facade_fiber.execution, parent)?;
        if existing_owners.iter().any(|(token, owner)| {
            token.activation() == &activation
                || matches!(owner, RuntimeOwnedSlotId::AwbcRegister { fiber, frame, register, .. }
                    if *fiber == parent.instance
                        && *frame == frame_instance
                        && written_registers.contains(register))
        }) {
            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
        }
        let result_handles = unique_line_handles(value)?;
        let mut parent_owners = BTreeMap::new();
        for handle in &result_handles {
            if existing_owners.contains_key(handle.token()) {
                return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
            }
            let destination = prepared_pattern
                .resource_destination(&crate::value::ownership::RuntimeAffineResourceToken::Line(
                    handle.token().clone(),
                ))
                .map_err(|_| LineRuntimeError::ResultPatternOrTypeMismatch)?;
            if let Some(register) = destination {
                let owner = RuntimeOwnedSlotId::AwbcRegister {
                    execution: self.facade_fiber.execution,
                    fiber: parent.instance,
                    frame: frame_instance,
                    register,
                };
                parent_owners.insert(handle.token().clone(), owner);
            }
        }

        // A resumed publication can still hold returned captures whose
        // releases were already issued. Reapply the same close transaction.
        if begin || line.has_returned_scheduled_captures() {
            line.prepare_handle_unwind(&activation, true, &mut frame.voice)?;
        }
        if begin {
            line.begin_result_publication()?;
            if !matches!(frame.phase, ProductDialoguePhase::Reducing { .. }) {
                return Err(LineRuntimeError::InvalidActivationOperation.into());
            }
            frame.phase = ProductDialoguePhase::Publishing { line_task };
        }
        if line.has_pending_commands() {
            return Ok((ProductPublicationProgress::Pending, None));
        }
        let mut ledger = line.ledger().clone();
        let mut commands = RuntimeCommandQueue::new(activation.clone(), line.command_sequence());
        let mut emitted_command = false;
        let local_handles = || {
            result_handles
                .iter()
                .filter(|handle| handle.token().activation() == &activation)
        };
        for handle in local_handles() {
            if parent_owners.contains_key(handle.token()) {
                continue;
            }
            let lease = ledger
                .lease(handle.token())
                .ok_or(LineRuntimeError::UnknownHandle)?;
            if matches!(
                lease.state(),
                RuntimeHandleLeaseState::Released | RuntimeHandleLeaseState::Cancelling
            ) {
                continue;
            }
            let before_sequence = commands.next_sequence();
            ledger.drop_owned(
                handle.token(),
                &RuntimeHandleOwnerSlot::DialogueResult(handle.path().clone()),
                &mut commands,
            )?;
            emitted_command |= commands.next_sequence() != before_sequence;
        }
        if emitted_command {
            line.record_commands(&activation, commands)?;
        }
        line.commit_ledger(ledger);
        let (ready, received) = self.dialogues.inspect_received_result_publication(
            &activation,
            self.facade_fiber.execution,
            &result_handles,
            &parent_owners,
            !line.has_pending_commands(),
        )?;
        if !ready {
            return Ok((ProductPublicationProgress::Pending, received));
        }
        let mut ledger = line.ledger().clone();
        for handle in local_handles() {
            if let Some(destination) = parent_owners.get(handle.token()) {
                ledger.transfer(
                    handle.token(),
                    &RuntimeHandleOwnerSlot::DialogueResult(handle.path().clone()),
                    RuntimeHandleOwnerSlot::parent_fiber(self.facade_fiber.execution, *destination),
                )?;
            }
        }
        line.commit_ledger(ledger);
        if line.ledger().leases().values().any(|lease| {
            lease.state() != RuntimeHandleLeaseState::Released
                && !matches!(lease.owner(), RuntimeHandleOwnerSlot::ParentFiber { .. })
        }) {
            return Err(LineRuntimeError::UnownedLeaseAtPublish.into());
        }
        let mut presentation = ProductPresentationReceipt {
            kept: Vec::new(),
            discarded: Vec::new(),
        };
        for (token, destination) in prepared_pattern.resource_destinations() {
            if let crate::value::ownership::RuntimeAffineResourceToken::Presentation(token) = token
            {
                if destination.is_some() {
                    presentation.kept.push(token.clone());
                } else {
                    presentation.discarded.push(token.clone());
                }
            }
        }
        for register in prepared_pattern.registers() {
            for value in parent.active_frame()?.registers[register.index()].values() {
                for handle in value
                    .affine_handles()
                    .map_err(|error| ProductStepError::Internal(error.to_string()))?
                {
                    if let crate::value::ownership::RuntimeAffineHandle::Presentation {
                        token,
                        ..
                    } = handle
                    {
                        presentation.discarded.push(token);
                    }
                }
            }
        }
        Ok((
            ProductPublicationProgress::Ready(PreparedDialoguePublication {
                receiver,
                resume: prepared_resume,
                pattern: prepared_pattern,
                presentation,
            }),
            received,
        ))
    }

    pub(super) fn prepare_line_task_commands(
        &self,
        transaction: &mut ProductDialogueTransaction,
        activation: LineTaskActivation,
    ) -> Result<super::ProductLineTaskExecutionBatch, ProductStepError> {
        let mut batch = super::ProductLineTaskExecutionBatch {
            child_fibers: VecDeque::new(),
            existing_child_actions: BTreeMap::new(),
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
            next_generation: self.next_generation,
            next_fiber_instance: self.next_fiber_instance,
            observations: Vec::new(),
            pure_stats: None,
            line_task_activations: Vec::new(),
            line_task_baseline: None,
            line_task_reserved_runs: Vec::new(),
        };
        self.prepare_line_task_commands_from(transaction, activation, &mut batch)?;
        Ok(batch)
    }

    pub(super) fn prepare_line_task_commands_from(
        &self,
        transaction: &mut ProductDialogueTransaction,
        activation: LineTaskActivation,
        batch: &mut super::ProductLineTaskExecutionBatch,
    ) -> Result<(), ProductStepError> {
        let baseline = batch
            .line_task_baseline
            .clone()
            .unwrap_or_else(|| transaction.frame().line_task().cloned());
        let mut trial = LineTaskActivation::default();
        for staged in &batch.line_task_activations {
            trial.append(staged.clone());
        }
        trial.append(activation.clone());
        let preview = self.preflight_line_task_command_sequence(
            transaction,
            trial,
            batch,
            Some(&baseline),
            &batch.line_task_reserved_runs,
            true,
            ProductLineTaskCommit::Commands,
            None,
        )?;
        if preview.runs.len() < batch.line_task_reserved_runs.len() {
            return Err(ProductStepError::Internal(
                "line-task reservation preview removed a prior Run".to_owned(),
            ));
        }
        if let Some(last) = preview.runs.last()
            && preview.runs.len() > batch.line_task_reserved_runs.len()
        {
            batch.next_generation = last.spawn.next_generation;
            batch.next_fiber_instance = last.spawn.next_fiber_instance;
        }
        if let Some(line_task) = &preview.line_task {
            *transaction
                .frame_mut()
                .line_task_mut()
                .expect("preflighted line-task metadata remains present") = line_task.clone();
        }
        batch.line_task_baseline.get_or_insert(baseline);
        batch.line_task_activations.push(activation);
        batch.line_task_reserved_runs =
            preview.runs.iter().map(PreparedLineRun::identity).collect();
        Ok(())
    }

    pub(super) fn rollback_line_task_preview(
        &self,
        transaction: &mut ProductDialogueTransaction,
        batch: &mut super::ProductLineTaskExecutionBatch,
    ) {
        if let Some(Some(baseline)) = batch.line_task_baseline.take() {
            *transaction
                .frame_mut()
                .line_task_mut()
                .expect("previewed line-task metadata remains present") = baseline;
        }
        batch.line_task_activations.clear();
        batch.line_task_reserved_runs.clear();
        // Reserved identities are deliberately burned. Other staged child
        // owners may already use later IDs from this same batch.
    }

    fn preflight_existing_line_child_cancel(
        &self,
        line: &RuntimeDialogueActivationState<AwbcTypeId>,
        stage: &mut RuntimeScheduledCompletionStage,
        commands: &mut RuntimeCommandQueue,
        child: &super::ProductChildFiber,
        tag: &LineTaskWorkTag,
    ) -> Result<
        Option<(RuntimeLineHandleToken, RuntimeScheduledChildAdmissionProof)>,
        ProductStepError,
    > {
        let live = product_fiber_handle_tokens(self.facade_fiber.execution, &child.fiber)?;
        let Some(token) = tag.scheduled_token().cloned() else {
            line.stage_child_scope_finish(
                stage,
                commands,
                tag,
                &live,
                &BTreeSet::new(),
                RuntimeDropPolicy::Default,
            )?;
            return Ok(None);
        };
        let locals = line.scheduled_child_locals(&token)?;
        let values = child.fiber.function_argument_storage(&self.program)?;
        if locals.len() != values.len() {
            return Err(LineRuntimeError::InvalidScheduledCaptureGraph.into());
        }
        let references = locals
            .iter()
            .zip(values)
            .map(|(local, storage)| (*local, storage))
            .collect::<Vec<_>>();
        let mut returned = BTreeSet::new();
        for value in references.iter().flat_map(|(_, storage)| storage.values()) {
            returned.extend(
                unique_line_handles(value)?
                    .into_iter()
                    .map(|handle| handle.token().clone()),
            );
        }
        let proof = line.inspect_scheduled_child_binding_refs(
            &token,
            &references,
            RuntimeScheduledState::Cancelled,
        )?;
        line.stage_child_scope_finish(
            stage,
            commands,
            tag,
            &live,
            &returned,
            RuntimeDropPolicy::Default,
        )?;
        line.stage_scheduled_child_work_completion_refs(stage, &proof, &references, false, true)?;
        Ok(Some((token, proof)))
    }

    pub(super) fn preflight_line_task_commands(
        &self,
        transaction: &mut ProductDialogueTransaction,
        batch: &super::ProductLineTaskExecutionBatch,
        commit: ProductLineTaskCommit,
    ) -> Result<PreparedLineTaskCommands, ProductStepError> {
        self.preflight_line_task_commands_with_scoped_defer(transaction, batch, commit, None)
    }

    pub(super) fn preflight_line_task_commands_with_scoped_defer(
        &self,
        transaction: &mut ProductDialogueTransaction,
        batch: &super::ProductLineTaskExecutionBatch,
        commit: ProductLineTaskCommit,
        defer: Option<ScopedDeferFinish<'_>>,
    ) -> Result<PreparedLineTaskCommands, ProductStepError> {
        let mut activation = LineTaskActivation::default();
        for staged in &batch.line_task_activations {
            activation.append(staged.clone());
        }
        let prepared = self.preflight_line_task_command_sequence(
            transaction,
            activation,
            batch,
            batch.line_task_baseline.as_ref(),
            &batch.line_task_reserved_runs,
            false,
            commit,
            defer,
        )?;
        if prepared.runs.len() != batch.line_task_reserved_runs.len() {
            return Err(ProductStepError::Internal(
                "line-task final Run inventory disagrees with its reserved identities".to_owned(),
            ));
        }
        Ok(prepared)
    }

    fn preflight_line_task_command_sequence(
        &self,
        transaction: &mut ProductDialogueTransaction,
        activation: LineTaskActivation,
        batch: &super::ProductLineTaskExecutionBatch,
        baseline: Option<&Option<LineTaskLiveState>>,
        reserved_runs: &[ReservedLineRunIdentity],
        allow_new_runs: bool,
        commit: ProductLineTaskCommit,
        defer: Option<ScopedDeferFinish<'_>>,
    ) -> Result<PreparedLineTaskCommands, ProductStepError> {
        let content = transaction.frame().content;
        let mut line_task = baseline
            .cloned()
            .unwrap_or_else(|| transaction.frame().line_task().cloned());
        let mut scheduled = transaction.line().begin_scheduled_completion_stage();
        let mut host_commands = RuntimeCommandQueue::new(
            transaction.activation().clone(),
            transaction.line().command_sequence(),
        );
        if let Some(defer) = defer {
            transaction.line().stage_child_scope_finish(
                &mut scheduled,
                &mut host_commands,
                defer.tag,
                defer.live,
                &BTreeSet::new(),
                RuntimeDropPolicy::Default,
            )?;
        }
        let mut pending = VecDeque::from(activation.commands);
        let mut scheduled_completions = VecDeque::from(activation.scheduled_completions);
        let mut completed_tokens = BTreeSet::new();
        let mut started_tokens = BTreeSet::new();
        let mut runs = Vec::<PreparedLineRun>::new();
        let mut cancellations = Vec::<PreparedExistingChildCancel>::new();
        let mut executor_actions = batch.existing_child_actions.clone();
        let mut batch_actions = BTreeMap::new();
        let mut generation = batch.next_generation;
        let mut fiber_cursor = batch.next_fiber_instance;

        while let Some(completion) = scheduled_completions.pop_front() {
            if !completed_tokens.insert(completion.token().clone()) {
                return Err(LineRuntimeError::InvalidScheduledCaptureTransition.into());
            }
            transaction
                .line()
                .stage_unstarted_scheduled_completion(&mut scheduled, &completion)?;
        }
        while let Some(command) = pending.pop_front() {
            match command {
                LineTaskCommand::Run { tag, policy } => {
                    let view = self
                        .line_task_view(content)
                        .ok_or(LineRuntimeError::UnknownTaskGroup)?;
                    let function = view
                        .function_for(&tag)
                        .ok_or(LineRuntimeError::InvalidActivationOperation)?;
                    let (source, arguments) = if let Some(token) = tag.scheduled_token().cloned() {
                        if completed_tokens.contains(&token)
                            || !started_tokens.insert(token.clone())
                        {
                            return Err(LineRuntimeError::InvalidScheduledCaptureTransition.into());
                        }
                        let packet = transaction.line().scheduled_packet_for_child(&token)?;
                        let arguments = packet
                            .iter()
                            .map(|binding| &binding.value)
                            .collect::<Vec<_>>();
                        (
                            PreparedLineRunSource::Scheduled(
                                transaction.line().inspect_scheduled_packet_take(&token)?,
                            ),
                            arguments,
                        )
                    } else {
                        if transaction
                            .frame()
                            .task_inputs
                            .iter()
                            .any(|value| !value.ownership().permits_copy())
                        {
                            return Err(ProductStepError::Type(
                                "line-task shared input has no deep Copy proof".to_owned(),
                            ));
                        }
                        (
                            PreparedLineRunSource::Shared,
                            transaction.frame().task_inputs.iter().collect::<Vec<_>>(),
                        )
                    };
                    if policy.join == ChildJoinPolicy::Detached {
                        for value in &arguments {
                            if !unique_line_handles(value)?.is_empty() {
                                return Err(LineRuntimeError::DetachedAffineCapture.into());
                            }
                        }
                    }
                    let inputs = crate::awbc::fiber::validate_function_argument_value_refs(
                        &self.program,
                        function,
                        &arguments,
                    )
                    .map_err(|error| ProductStepError::Type(error.to_string()))?;
                    let identity = if let Some(identity) = reserved_runs.get(runs.len()).copied() {
                        identity
                    } else if allow_new_runs {
                        let next_generation = generation
                            .checked_add(1)
                            .ok_or(ProductStepError::ChildGenerationOverflow)?;
                        let mut next_fiber_instance = fiber_cursor;
                        let fiber_instance = next_fiber_instance
                            .take_next(crate::runtime_id::RuntimeIdNamespace::FiberInstance)
                            .map(RuntimeFiberInstanceId::from_allocated)?;
                        let identity = ReservedLineRunIdentity {
                            child_generation: generation,
                            next_generation,
                            next_fiber_instance,
                            fiber_instance,
                        };
                        generation = next_generation;
                        fiber_cursor = next_fiber_instance;
                        identity
                    } else {
                        return Err(ProductStepError::Internal(
                            "line-task Run has no pre-reserved child identity".to_owned(),
                        ));
                    };
                    let phase = if matches!(tag.work(), LineTaskWork::Node(_)) {
                        super::ProductLineTaskFiberPhase::Active
                    } else {
                        super::ProductLineTaskFiberPhase::Closing
                    };
                    runs.push(PreparedLineRun {
                        owner: super::ProductChildFiberOwner::LineTask {
                            content,
                            tag,
                            policy,
                            phase,
                        },
                        source,
                        spawn: PreparedLineChildSpawn {
                            child_generation: identity.child_generation,
                            next_generation: identity.next_generation,
                            next_fiber_instance: identity.next_fiber_instance,
                            fiber: inputs.prepare_fiber(
                                &self.program,
                                crate::awbc::fiber::AwbcFiberRoot::Function(function),
                                crate::awbc::fiber::FiberCreationContext::new(
                                    identity.fiber_instance,
                                    identity.child_generation,
                                    self.fiber.budget.quantum.max(1),
                                    crate::runtime_id::RuntimePresentationBankId::Dialogue {
                                        activation: transaction.frame().activation,
                                    },
                                ),
                            ),
                        },
                        cancelled_before_start: false,
                    });
                }
                LineTaskCommand::Cancel { tag } => {
                    let mut completed = Vec::new();
                    let mut unstarted_cancelled_tokens = Vec::new();
                    for (location, child) in self
                        .child_fibers
                        .iter()
                        .map(|child| (ExistingChildLocation::Executor, child))
                        .chain(
                            batch
                                .child_fibers
                                .iter()
                                .map(|child| (ExistingChildLocation::Batch, child)),
                        )
                    {
                        let super::ProductChildFiberOwner::LineTask {
                            content: child_content,
                            tag: child_tag,
                            policy,
                            ..
                        } = &child.owner
                        else {
                            continue;
                        };
                        if *child_content != content || child_tag != &tag {
                            continue;
                        }
                        let actions = match location {
                            ExistingChildLocation::Executor => &mut executor_actions,
                            ExistingChildLocation::Batch => &mut batch_actions,
                        };
                        let instance = child.fiber.instance;
                        if matches!(
                            actions.get(&instance),
                            Some(
                                ProductExistingChildAction::CancelAndJoin
                                    | ProductExistingChildAction::UnwindAndJoin
                                    | ProductExistingChildAction::Detach
                            )
                        ) {
                            continue;
                        }
                        match policy.cancel {
                            ChildCancelPolicy::CancelAndJoin => {
                                if child.pending_line_operation.is_some() {
                                    // The child remains the owner of its issued receipt
                                    // until it can settle the lease and unwind.
                                    actions
                                        .insert(instance, ProductExistingChildAction::MarkClosing);
                                    continue;
                                }
                                if child.fiber.has_exit_work() {
                                    actions.insert(
                                        instance,
                                        ProductExistingChildAction::UnwindAndJoin,
                                    );
                                    continue;
                                }
                                let scheduled_child = self.preflight_existing_line_child_cancel(
                                    transaction.line(),
                                    &mut scheduled,
                                    &mut host_commands,
                                    child,
                                    child_tag,
                                )?;
                                cancellations.push(PreparedExistingChildCancel {
                                    instance,
                                    location,
                                    scheduled: scheduled_child,
                                });
                                actions.insert(instance, ProductExistingChildAction::CancelAndJoin);
                                completed.push(child_tag.clone());
                            }
                            ChildCancelPolicy::Finish => {
                                actions.insert(instance, ProductExistingChildAction::MarkClosing);
                            }
                            ChildCancelPolicy::Detach => {
                                if child.pending_line_operation.is_some()
                                    || !product_fiber_handle_owners(
                                        self.facade_fiber.execution,
                                        &child.fiber,
                                    )?
                                    .is_empty()
                                {
                                    return Err(LineRuntimeError::DetachedAffineCapture.into());
                                }
                                actions.insert(instance, ProductExistingChildAction::Detach);
                            }
                        }
                    }
                    for run in &mut runs {
                        let super::ProductChildFiberOwner::LineTask {
                            content: run_content,
                            tag: run_tag,
                            policy,
                            phase,
                        } = &mut run.owner
                        else {
                            continue;
                        };
                        if *run_content != content || run_tag != &tag || run.cancelled_before_start
                        {
                            continue;
                        }
                        match policy.cancel {
                            ChildCancelPolicy::CancelAndJoin => {
                                run.cancelled_before_start = true;
                                if let Some(token) = run_tag.scheduled_token().cloned() {
                                    unstarted_cancelled_tokens.push(token);
                                }
                                completed.push(run_tag.clone());
                            }
                            ChildCancelPolicy::Finish => {
                                *phase = super::ProductLineTaskFiberPhase::Closing
                            }
                            ChildCancelPolicy::Detach => {
                                let values = match &run.source {
                                    PreparedLineRunSource::Shared => {
                                        transaction.frame().task_inputs.iter().collect::<Vec<_>>()
                                    }
                                    PreparedLineRunSource::Scheduled(_) => transaction
                                        .line()
                                        .scheduled_packet_for_child(
                                            run_tag
                                                .scheduled_token()
                                                .expect("scheduled run has token"),
                                        )?
                                        .iter()
                                        .map(|binding| &binding.value)
                                        .collect::<Vec<_>>(),
                                };
                                for value in values {
                                    if !unique_line_handles(value)?.is_empty() {
                                        return Err(LineRuntimeError::DetachedAffineCapture.into());
                                    }
                                }
                                run.owner = super::ProductChildFiberOwner::Independent;
                            }
                        }
                    }
                    for completed_tag in completed {
                        let view = self
                            .line_task_view(content)
                            .ok_or(LineRuntimeError::UnknownTaskGroup)?;
                        let state = line_task
                            .as_mut()
                            .ok_or(LineRuntimeError::InvalidActivationOperation)?;
                        let completion =
                            complete_live_line_task_work(&view, state, completed_tag, false)?;
                        pending.extend(completion.commands);
                        scheduled_completions.extend(completion.scheduled_completions);
                    }
                    for token in unstarted_cancelled_tokens {
                        if !scheduled_completions
                            .iter()
                            .any(|completion| completion.token() == &token)
                        {
                            scheduled_completions.push_back(LineTaskScheduledCompletion::new(
                                token,
                                crate::line_task::ScopeExit::Cancelled,
                            ));
                        }
                    }
                    while let Some(completion) = scheduled_completions.pop_front() {
                        if !completed_tokens.insert(completion.token().clone()) {
                            return Err(LineRuntimeError::InvalidScheduledCaptureTransition.into());
                        }
                        transaction
                            .line()
                            .stage_unstarted_scheduled_completion(&mut scheduled, &completion)?;
                    }
                }
            }
        }
        let activation = transaction.activation().clone();
        let commands = transaction
            .line_mut()
            .inspect_record_commands(&activation, &host_commands)?;
        // Existing and newly prepared children are admitted while the command
        // transaction remains reversible, before cancellation detaches one.
        for child in &self.child_fibers {
            child
                .owner
                .presentation_role()
                .validate_registration_bank(child.fiber.presentation_bank())
                .map_err(|error| crate::awbc::fiber::FiberStateError::Snapshot(error.into()))?;
            child.fiber.validate_cleanup_inputs(&self.program)?;
        }
        for child in &batch.child_fibers {
            child
                .owner
                .presentation_role()
                .validate_registration_bank(child.fiber.presentation_bank())
                .map_err(|error| crate::awbc::fiber::FiberStateError::Snapshot(error.into()))?;
            child.fiber.validate_cleanup_inputs(&self.program)?;
        }
        let order = cancellations
            .iter()
            .enumerate()
            .map(|(index, cancel)| (cancel.instance, index))
            .collect::<BTreeMap<_, _>>();
        let mut cancelled = self
            .child_fibers
            .iter()
            .filter(|child| {
                matches!(
                    executor_actions.get(&child.fiber.instance),
                    Some(
                        ProductExistingChildAction::CancelAndJoin
                            | ProductExistingChildAction::UnwindAndJoin
                    )
                )
            })
            .chain(batch.child_fibers.iter().filter(|child| {
                matches!(
                    batch_actions.get(&child.fiber.instance),
                    Some(
                        ProductExistingChildAction::CancelAndJoin
                            | ProductExistingChildAction::UnwindAndJoin
                    )
                )
            }))
            .map(|child| &child.fiber)
            .collect::<Vec<_>>();
        cancelled.sort_by_key(|fiber| order.get(&fiber.instance).copied().unwrap_or(order.len()));
        let mut prepared = PreparedLineTaskCommands {
            commit,
            terminal_abandonment: false,
            line_task,
            scheduled,
            commands,
            runs,
            cancellations,
            executor_actions,
            batch_actions,
        };
        prepared.terminal_abandonment =
            matches!(prepared.commit, ProductLineTaskCommit::Abandonment)
                && transaction.line().failure_close_ready()
                && !self.dialogues.has_pending_result_retirement(transaction)
                && !batch.has_joined_dialogue_work(
                    transaction.activation(),
                    &self.child_fibers,
                    &prepared,
                );
        if let ProductLineTaskCommit::Publication(publication) = &prepared.commit {
            let parent = self.dialogue_receiver_fiber(publication.receiver).ok_or(
                crate::awbc::fiber::FiberStateError::InvalidDialogueReceiver {
                    activation: *transaction.activation(),
                },
            )?;
            let mut targets = transaction
                .frame()
                .presentation_unwind_refs()
                .map_err(|error| crate::awbc::fiber::FiberStateError::Snapshot(error.into()))?;
            for fiber in cancelled {
                if matches!(
                    fiber.status,
                    crate::awbc::fiber::FiberStatus::Running
                        | crate::awbc::fiber::FiberStatus::Suspended
                ) {
                    fiber.validate_cleanup_inputs(&self.program)?;
                    targets.extend(fiber.presentation_unwind_scopes().map_err(|error| {
                        crate::awbc::fiber::FiberStateError::Snapshot(error.into())
                    })?);
                }
            }
            let receipt = &publication.presentation;
            let instance = parent.instance;
            if let Some(banks) = &self.presentation {
                banks
                    .preflight_scope_transition(
                        &crate::task::RuntimeProgramOwner::Awbc(self.program.program_arc()),
                        targets,
                        Some(crate::presentation::resources::PresentationScopeExit {
                            execution: crate::runtime_id::ExecutionInstanceId::from_allocated(
                                instance.get(),
                            ),
                            fiber: crate::runtime_id::RuntimePersistentFiberId::from_allocated(
                                instance.get().get(),
                            ),
                            scope: parent.active_frame()?.presentation_scope_ref(),
                        }),
                        &receipt.kept,
                        &receipt.discarded,
                    )
                    .map_err(|error| crate::awbc::fiber::FiberStateError::Snapshot(error.into()))?;
            } else if !targets.is_empty()
                || !receipt.kept.is_empty()
                || !receipt.discarded.is_empty()
            {
                return Err(crate::awbc::fiber::FiberStateError::Snapshot(
                    crate::presentation::RuntimePresentationError::MissingLedger.into(),
                )
                .into());
            }
        } else {
            let targets = if prepared.terminal_abandonment {
                transaction
                    .frame()
                    .presentation_unwind_refs()
                    .map_err(|error| crate::awbc::fiber::FiberStateError::Snapshot(error.into()))?
            } else {
                Vec::new()
            };
            self.program.preflight_presentation_unwinds(
                self.presentation.as_ref(),
                cancelled,
                targets,
            )?;
        }
        Ok(prepared)
    }

    pub(super) fn realize_line_task_commands(
        &mut self,
        transaction: &mut ProductDialogueTransaction,
        batch: &mut super::ProductLineTaskExecutionBatch,
        mut prepared: PreparedLineTaskCommands,
    ) {
        // The same real contour is checked again under exclusive borrows, before
        // a command is recorded, a child is removed, or any grant is cleared.
        let mut parent_dialogue = match &prepared.commit {
            ProductLineTaskCommit::Publication(PreparedDialoguePublication {
                receiver: super::dialogue::ProductDialogueReceiver::Activation(id),
                ..
            }) => Some(
                self.dialogues
                    .begin_transaction(id)
                    .expect("preflighted publication receiver"),
            ),
            _ => None,
        };
        let order = prepared
            .cancellations
            .iter()
            .enumerate()
            .map(|(index, cancel)| (cancel.instance, index))
            .collect::<BTreeMap<_, _>>();
        let receiver_instance = match &prepared.commit {
            ProductLineTaskCommit::Publication(PreparedDialoguePublication {
                receiver:
                    super::dialogue::ProductDialogueReceiver::Fiber(instance)
                    | super::dialogue::ProductDialogueReceiver::LineChild { instance, .. },
                ..
            }) => Some(*instance),
            _ => None,
        };
        let mut ordinary_child_receiver = None;
        let mut cancelled = Vec::new();
        for child in &mut self.child_fibers {
            if Some(child.fiber.instance) == receiver_instance {
                let ProductLineTaskCommit::Publication(publication) = &prepared.commit else {
                    unreachable!()
                };
                assert_eq!(
                    child.owner.dialogue_receiver(child.fiber.instance),
                    publication.receiver
                );
                ordinary_child_receiver = Some(&mut child.fiber);
            } else if matches!(
                prepared.executor_actions.get(&child.fiber.instance),
                Some(
                    ProductExistingChildAction::CancelAndJoin
                        | ProductExistingChildAction::UnwindAndJoin
                )
            ) {
                cancelled.push(&mut child.fiber);
            }
        }
        for child in &mut batch.child_fibers {
            if matches!(
                prepared.batch_actions.get(&child.fiber.instance),
                Some(
                    ProductExistingChildAction::CancelAndJoin
                        | ProductExistingChildAction::UnwindAndJoin
                )
            ) {
                cancelled.push(&mut child.fiber);
            }
        }
        // Stable ordering also preserves the later commit queue's order for
        // actions already staged before this command sequence.
        cancelled.sort_by_key(|fiber| order.get(&fiber.instance).copied().unwrap_or(order.len()));
        if let ProductLineTaskCommit::Publication(publication) = &prepared.commit {
            let mut targets = transaction
                .frame_mut()
                .presentation_unwind_targets()
                .expect("preflighted original line contour");
            for fiber in cancelled {
                if matches!(
                    fiber.status,
                    crate::awbc::fiber::FiberStatus::Running
                        | crate::awbc::fiber::FiberStatus::Suspended
                ) {
                    targets.extend(
                        fiber
                            .presentation_unwind_scopes_mut()
                            .expect("preflighted actual cancellation contour"),
                    );
                }
            }
            let parent = match &mut parent_dialogue {
                Some(parent) => parent
                    .frame_mut()
                    .receiving_fiber_mut()
                    .expect("preflighted publication receiver"),
                None if receiver_instance == Some(self.fiber.instance) => &mut self.fiber,
                None => ordinary_child_receiver
                    .take()
                    .expect("preflighted ordinary publication receiver"),
            };
            let instance = parent.instance;
            let receipt = &publication.presentation;
            if let Some(banks) = self.presentation.as_mut() {
                banks
                    .transition_scope_contour(
                        &crate::task::RuntimeProgramOwner::Awbc(self.program.program_arc()),
                        targets,
                        Some(crate::presentation::resources::PresentationScopeExit {
                            execution: crate::runtime_id::ExecutionInstanceId::from_allocated(
                                instance.get(),
                            ),
                            fiber: crate::runtime_id::RuntimePersistentFiberId::from_allocated(
                                instance.get().get(),
                            ),
                            scope: parent
                                .active_frame_mut()
                                .expect("preflighted publication receiver")
                                .presentation_scope_target(),
                        }),
                        &receipt.kept,
                        &receipt.discarded,
                    )
                    .expect("complete cancellation and receipt transition was admitted together");
            } else {
                assert!(
                    targets.is_empty() && receipt.kept.is_empty() && receipt.discarded.is_empty()
                );
            }
        } else {
            let targets = if prepared.terminal_abandonment {
                transaction
                    .frame_mut()
                    .presentation_unwind_targets()
                    .expect("preflighted abandoned line contour")
            } else {
                Vec::new()
            };
            self.program
                .retire_presentation_scopes(&mut self.presentation, cancelled, targets)
                .expect("final command preflight retains the complete cancellation contour");
        }
        batch.line_task_activations.clear();
        transaction
            .line_mut()
            .record_commands_prepared(prepared.commands);
        for cancellation in prepared.cancellations {
            let children = match cancellation.location {
                ExistingChildLocation::Executor => &mut self.child_fibers,
                ExistingChildLocation::Batch => &mut batch.child_fibers,
            };
            let index = children
                .iter()
                .position(|child| child.fiber.instance == cancellation.instance)
                .expect("preflighted line child remains in its owner queue");
            let mut child = children
                .remove(index)
                .expect("preflighted line child has one owner");
            if let Some((token, proof)) = cancellation.scheduled {
                let locals = transaction
                    .line()
                    .scheduled_child_locals(&token)
                    .expect("preflighted scheduled child retains its local layout");
                let values = child
                    .fiber
                    .take_function_argument_storage(&self.program)
                    .expect("preflighted scheduled child retains its input frame");
                let bindings = locals
                    .into_vec()
                    .into_iter()
                    .zip(values)
                    .map(|(local, storage)| crate::value::RuntimeLocalSlot::new(local, storage))
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                transaction
                    .line_mut()
                    .admit_scheduled_child_bindings_prepared(proof, bindings);
            }
            batch.observations.extend(
                self.program
                    .cancel_fiber(&mut child.fiber, &mut self.presentation)
                    .expect("prepared line cancellation retains its admitted cleanup inventory")
                    .observations,
            );
            match cancellation.location {
                ExistingChildLocation::Executor => {
                    prepared.executor_actions.remove(&cancellation.instance);
                }
                ExistingChildLocation::Batch => {
                    prepared.batch_actions.remove(&cancellation.instance);
                }
            }
        }
        for run in prepared.runs {
            if run.cancelled_before_start {
                continue;
            }
            let args = match run.source {
                PreparedLineRunSource::Shared => transaction.frame().task_inputs.to_vec(),
                PreparedLineRunSource::Scheduled(packet) => transaction
                    .line_mut()
                    .take_scheduled_capture_packet_prepared(packet)
                    .into_vec()
                    .into_iter()
                    .map(|binding| binding.value)
                    .collect(),
            };
            let child = run.spawn.fiber.commit(args);
            batch.child_fibers.push_back(super::ProductChildFiber {
                owner: run.owner,
                fiber: child,
                runtime_generation: self.runtime_generation,
                pending_host_call: None,
                pending_line_operation: None,
            });
        }
        transaction
            .line_mut()
            .commit_scheduled_completion_stage(prepared.scheduled);
        if let Some(line_task) = prepared.line_task {
            *transaction
                .frame_mut()
                .line_task_mut()
                .expect("preflighted line-task phase remains present") = line_task;
        }
        for child in &mut batch.child_fibers {
            match prepared.batch_actions.remove(&child.fiber.instance) {
                Some(ProductExistingChildAction::MarkClosing) => {
                    let super::ProductChildFiberOwner::LineTask { phase, .. } = &mut child.owner
                    else {
                        unreachable!("preflighted child action names a line-task owner")
                    };
                    *phase = super::ProductLineTaskFiberPhase::Closing;
                }
                Some(ProductExistingChildAction::Detach) => {
                    child.owner = super::ProductChildFiberOwner::Independent;
                }
                Some(ProductExistingChildAction::UnwindAndJoin) => {
                    batch.observations.extend(
                        crate::awbc::vm::cancel_fiber(&self.program, &mut child.fiber)
                            .expect("preflighted cancellation retains its cleanup inventory")
                            .observations,
                    );
                }
                Some(ProductExistingChildAction::CancelAndJoin) => {
                    unreachable!("preflighted cancellation was consumed above")
                }
                None => {}
            }
        }
        assert!(
            prepared.batch_actions.is_empty(),
            "preflighted batch actions name existing staged children"
        );
        batch.existing_child_actions = prepared.executor_actions;
        if let ProductLineTaskCommit::Publication(publication) = prepared.commit {
            let parent = match &mut parent_dialogue {
                Some(parent) => parent
                    .frame_mut()
                    .receiving_fiber_mut()
                    .expect("preflighted publication receiver"),
                None => publication
                    .receiver
                    .flow_fiber_mut(&mut self.fiber, &mut self.child_fibers)
                    .expect("preflighted ordinary publication receiver"),
            };
            transaction
                .line_mut()
                .release_frame()
                .expect("published dialogue release was preflighted");
            let (_, value) = transaction
                .line_mut()
                .finish_result_publication()
                .expect("published result owner was preflighted");
            crate::awbc::vm::bind_pattern_owned_prepared(
                &self.program,
                parent,
                publication.pattern,
                value,
            );
            parent.resume_at_prepared(publication.resume);
            if let Some(parent) = parent_dialogue {
                self.dialogues.commit_receiver(parent);
            }
        }
    }

    pub(super) fn prepare_next_deferred_child(
        &self,
        transaction: &mut ProductDialogueTransaction,
        exit: crate::line_task::ScopeExit,
        batch: &mut super::ProductLineTaskExecutionBatch,
    ) -> Result<bool, ProductStepError> {
        let activation = transaction.activation().clone();
        if transaction.line().deferred_exit().is_none()
            && transaction.line().deferred_registrations().is_empty()
        {
            return Ok(false);
        }
        if transaction.line().has_blocking_commands() {
            return Ok(false);
        }
        if transaction.line().deferred_inflight().is_some() {
            return Ok(false);
        }
        let effective_exit = transaction.line().deferred_exit().unwrap_or(exit);
        let mut received_before = BTreeMap::new();
        let mut received_after = BTreeMap::new();
        let prepared_spawn = transaction
            .line()
            .deferred_registrations()
            .last()
            .filter(|registration| registration.outcome_filter().matches(effective_exit))
            .map(|registration| {
                let function = self
                    .program
                    .defer_sites
                    .get(registration.site().index())
                    .copied()
                    .ok_or(LineRuntimeError::UnknownDeferredSite {
                        site: registration.site(),
                    })?;
                batch.prepare_spawn(
                    self,
                    function,
                    crate::runtime_id::RuntimePresentationBankId::Dialogue { activation },
                    registration.captures(),
                )
            })
            .transpose()?;
        if let Some(packet) = transaction.line().deferred_registrations().last() {
            received_before =
                packet.received_handle_slots(self.facade_fiber.execution, &activation)?;
            if let Some(spawn) = &prepared_spawn {
                for (value, slot) in packet
                    .captures()
                    .iter()
                    .zip(spawn.capture_slots(self.facade_fiber.execution))
                {
                    for handle in unique_line_handles(value)? {
                        if handle.token().activation() != &activation
                            && received_after
                                .insert(handle.token().clone(), slot)
                                .is_some()
                        {
                            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                        }
                    }
                }
            }
        }
        let mut received_drops = crate::line_task::RuntimeHandleDropAuthorization::default();
        if prepared_spawn.is_none() {
            received_drops.authorize_tokens(received_before.keys().cloned())?;
        }
        let received = (!received_before.is_empty())
            .then(|| {
                self.dialogues.inspect_parent_fiber_reconciliation(
                    self.facade_fiber.execution,
                    &received_before,
                    &received_after,
                    &received_drops,
                )
            })
            .transpose()?;
        let prepared = transaction.line_mut().inspect_next_deferred_with(
            &activation,
            exit,
            |handle, registration, ordinal| {
                self.dialogues.inspect_received_defer_capture(
                    self.facade_fiber.execution,
                    handle,
                    RuntimeOwnedSlotId::LineDeferCapture {
                        execution: self.facade_fiber.execution,
                        activation,
                        registration,
                        ordinal,
                    },
                )
            },
        )?;
        transaction.stage_received_handles(received);
        let Some(step) = transaction
            .line_mut()
            .commit_next_deferred_prepared(prepared)
        else {
            return Ok(false);
        };
        match step {
            crate::line_task::RuntimeDeferUnwindStep::Skipped(_) => Ok(true),
            crate::line_task::RuntimeDeferUnwindStep::Run(registration) => {
                let (registration_id, site, _outcome, captures) = registration.into_parts();
                assert_eq!(
                    transaction.line().deferred_inflight(),
                    Some((registration_id, site)),
                    "prepared line-root defer retains its in-flight identity"
                );
                let content = transaction.frame().content;
                batch.spawn_prepared(
                    self,
                    super::ProductChildFiberOwner::Deferred {
                        content,
                        activation,
                        registration: registration_id,
                        site,
                    },
                    captures,
                    prepared_spawn.expect("Run registration had a preflighted child ABI"),
                );
                Ok(true)
            }
        }
    }

    pub(super) fn commit_line_task_commands(
        &mut self,
        mut batch: super::ProductLineTaskExecutionBatch,
        output: &mut crate::step::RuntimeStepOutput,
    ) {
        let mut index = 0;
        while index < self.child_fibers.len() {
            let instance = self.child_fibers[index].fiber.instance;
            match batch.existing_child_actions.remove(&instance) {
                Some(ProductExistingChildAction::CancelAndJoin) => {
                    let mut child = self
                        .child_fibers
                        .remove(index)
                        .expect("preflighted child action retains its exact instance");
                    batch.observations.extend(
                        self.program
                            .cancel_fiber(&mut child.fiber, &mut self.presentation)
                            .expect(
                                "prepared line cancellation retains its admitted cleanup inventory",
                            )
                            .observations,
                    );
                }
                Some(ProductExistingChildAction::MarkClosing) => {
                    let super::ProductChildFiberOwner::LineTask { phase, .. } =
                        &mut self.child_fibers[index].owner
                    else {
                        unreachable!("preflighted MarkClosing names a line-task child")
                    };
                    *phase = super::ProductLineTaskFiberPhase::Closing;
                    index += 1;
                }
                Some(ProductExistingChildAction::UnwindAndJoin) => {
                    let child = &mut self.child_fibers[index];
                    batch.observations.extend(
                        crate::awbc::vm::cancel_fiber(&self.program, &mut child.fiber)
                            .expect("preflighted cancellation retains its cleanup inventory")
                            .observations,
                    );
                    index += 1;
                }
                Some(ProductExistingChildAction::Detach) => {
                    self.child_fibers[index].owner = super::ProductChildFiberOwner::Independent;
                    index += 1;
                }
                None => index += 1,
            }
        }
        assert!(
            batch.existing_child_actions.is_empty(),
            "preflighted child actions must target existing fibers"
        );
        self.child_fibers.append(&mut batch.child_fibers);
        self.dialogue_effect_callback_activations = batch.dialogue_effect_callback_activations;
        self.next_generation = batch.next_generation;
        self.next_fiber_instance = batch.next_fiber_instance;
        if let Some(stats) = batch.pure_stats {
            self.compact_pure_stats = stats;
        }
        self.consume_observations(batch.observations, output);
    }

    #[cfg(test)]
    pub(super) fn step_dialogue_activation(
        &mut self,
        transaction: &mut ProductDialogueTransaction,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> Result<ProductActivationProgress, ProductStepError> {
        self.step_dialogue_activation_with_host_results(
            transaction,
            &mut Vec::new(),
            pure_backend,
            &mut super::ProductStepBudgets::default(),
        )
    }

    pub(super) fn step_dialogue_activation_with_host_results(
        &mut self,
        transaction: &mut ProductDialogueTransaction,
        host_results: &mut Vec<crate::step::RuntimeHostCallResult>,
        pure_backend: &mut impl RuntimeCallBackend,
        budgets: &mut super::ProductStepBudgets,
    ) -> Result<ProductActivationProgress, ProductStepError> {
        let activation = transaction.activation().clone();
        let outcomes = self.take_activation_line_outcomes(transaction.frame_mut());
        let has_pending_operation = matches!(
            transaction.frame().phase,
            ProductDialoguePhase::Activating {
                pending: Some(_),
                ..
            }
        );
        if has_pending_operation && self.resume_pending_line_operation(transaction, &outcomes)? {
            return Ok(ProductActivationProgress {
                trap: None,
                progressed: true,
                executed_ops: 1,
                presented: None,
                reducer: LineTaskActivation::default(),
                pure_stats: None,
                execution: None,
                host_call: None,
                host_result_take: None,
            });
        }
        let can_settle_commands = !outcomes.is_empty() && transaction.line().has_pending_commands();
        if !has_pending_operation
            && (can_settle_commands || transaction.line().has_blocking_commands())
        {
            if outcomes.is_empty() {
                return Ok(ProductActivationProgress {
                    trap: None,
                    progressed: false,
                    executed_ops: 0,
                    presented: None,
                    reducer: LineTaskActivation::default(),
                    pure_stats: None,
                    execution: None,
                    host_call: None,
                    host_result_take: None,
                });
            }
            let (frame, line) = transaction.parts_mut();
            let diagnostics =
                line.accept_runtime_outcomes_with_voice(&mut frame.voice, &outcomes)?;
            if let Some(error) = diagnostics.into_iter().next() {
                return Err(error.into());
            }
            settle_scoped_defer_releases(transaction, &mut self.child_fibers);
            return Ok(ProductActivationProgress {
                trap: None,
                progressed: true,
                executed_ops: 1,
                presented: None,
                reducer: LineTaskActivation::default(),
                pure_stats: None,
                execution: None,
                host_call: None,
                host_result_take: None,
            });
        }
        if !outcomes.is_empty() {
            return Err(LineRuntimeError::StaleCommandOutcome.into());
        }
        settle_scoped_defer_releases(transaction, &mut self.child_fibers);
        let mut host_result_take = None;
        let host_trap = if let Some(pending) = transaction.frame().pending_activation_host_call {
            let mut progress =
                self.resume_activation_host_call(transaction, pending, host_results)?;
            let Some(ticket) = progress.host_result_take.as_ref() else {
                return Ok(progress);
            };
            let super::PreparedHostResultTarget::Activation { outcome, .. } = &ticket.target else {
                unreachable!("activation resume issues only its own Host result ticket")
            };
            let Some(trap) = outcome.failure_trap() else {
                return Ok(progress);
            };
            host_result_take = progress.host_result_take.take();
            Some(trap)
        } else {
            None
        };
        let activation_returned_unit = matches!(
            &transaction.frame().phase,
            ProductDialoguePhase::Activating {
                fiber,
                pending: None,
            } if matches!(
                fiber.terminal.as_ref(),
                Some(FiberTerminalValue::Returned(None))
            )
        );
        if matches!(
            transaction.line().result(),
            RuntimeDialogueResultState::Committed { .. }
        ) || activation_returned_unit
        {
            return self.resume_activation_out(transaction);
        }
        let frame = transaction.frame();
        let owner_content = frame.content;
        let before = match &frame.phase {
            ProductDialoguePhase::Activating {
                fiber,
                pending: None,
            } => fiber,
            ProductDialoguePhase::Activating {
                pending: Some(_), ..
            }
            | ProductDialoguePhase::Reducing { .. }
            | ProductDialoguePhase::Publishing { .. }
            | ProductDialoguePhase::Closing(_)
            | ProductDialoguePhase::Transitioning => {
                return Ok(ProductActivationProgress {
                    trap: None,
                    progressed: false,
                    executed_ops: 0,
                    presented: None,
                    reducer: LineTaskActivation::default(),
                    pure_stats: None,
                    execution: None,
                    host_call: None,
                    host_result_take: None,
                });
            }
        };
        if before.has_inflight_defer() {
            return Ok(ProductActivationProgress {
                trap: None,
                progressed: false,
                executed_ops: 0,
                presented: None,
                reducer: LineTaskActivation::default(),
                pure_stats: None,
                execution: None,
                host_call: None,
                host_result_take: None,
            });
        }
        let before_owners = activation_fiber_handle_owners(
            self.facade_fiber.execution,
            &activation,
            before,
            transaction.line(),
        )?;
        let receives_handles = before_owners
            .values()
            .any(|owner| matches!(owner, RuntimeHandleOwnerSlot::ParentFiber { .. }));
        if receives_handles {
            self.dialogues.inspect_commit(transaction)?;
        }
        // Effect and cleanup observations do not yield at their source
        // instruction. An inert checkpoint retains the pre-step owner graph
        // until their complete ledger/materialization preflight commits.
        let effect_site = before.cursor;
        let effect_frame = before.active_frame()?.instance;
        let mut effect_checkpoint = Some(self.execution_checkpoint(
            super::checkpoint::ProductCheckpointTarget::Dialogue(transaction),
        )?);
        let registry_scope = crate::awbc::vm::registry_instruction(&self.program, before);
        let mut registry_admission = if registry_scope.is_some() {
            Some(self.retained_execution_admission(
                super::checkpoint::ProductCheckpointTarget::Dialogue(transaction),
            )?)
        } else {
            None
        };
        let mut pending_registry_mutation = None;
        let mut received_handles = None;
        let mut retained_line_root = None;
        let mut retained_flow_root = None;
        let (frame, line) = transaction.parts_mut();
        let phase = std::mem::replace(&mut frame.phase, ProductDialoguePhase::Transitioning);
        let ProductDialoguePhase::Activating {
            fiber,
            pending: None,
        } = phase
        else {
            unreachable!("borrowed activation phase was checked before taking its fiber")
        };
        let mut candidate = Some(fiber);
        let result: Result<ProductActivationProgress, ProductStepError> = (|| {
            if host_trap.is_none() {
                budgets.replenish_activation(
                    &activation,
                    candidate.as_mut().expect("activation fiber remains owned"),
                    &self.program,
                )?;
            }
            let mut candidate_stats = self.compact_pure_stats;
            let context = self.vm_execution_context();
            let mut host = super::ProductVmHost {
                backend: pure_backend,
                fallback_stats: &mut candidate_stats,
                context: &context,
            };
            let step = if let Some(trap) = host_trap {
                self.program.trap_fiber(
                    candidate.as_mut().expect("activation fiber remains owned"),
                    &mut self.presentation,
                    trap,
                )
            } else {
                let dialogues = &self.dialogues;
                let mut validate_source =
                    |handle: &crate::value::ownership::RuntimeAffineLineHandle| {
                        let source = before_owners
                            .get(handle.token())
                            .ok_or(LineRuntimeError::WrongOwner)?;
                        dialogues.validate_registry_handle(
                            &activation,
                            line.ledger(),
                            handle,
                            source,
                        )
                    };
                let origin = super::ProductRegistryOrigin::Dialogue(activation);
                let (registry_access, reached_flow_presentation) =
                    if crate::awbc::vm::uses_presentation_scope(
                        &self.program,
                        candidate.as_ref().expect("activation fiber remains owned"),
                    ) {
                        let fiber = candidate.as_ref().expect("activation fiber remains owned");
                        let parent = super::ProductRegistryOrigin::presentation_flow(
                            Some(origin),
                            &self.program,
                            fiber,
                            dialogues,
                            &mut self.fiber,
                            &mut self.child_fibers,
                        )?;
                        if let Some(parent) = &parent
                            && crate::awbc::vm::promotes_to_parent_flow(&self.program, fiber)
                        {
                            retained_flow_root = Some(
                                super::checkpoint::ProductFlowPresentationCheckpoint::capture(
                                    parent,
                                )?,
                            );
                        }
                        (None, parent)
                    } else if let Some((scope, admission)) =
                        registry_scope.as_ref().zip(registry_admission.as_mut())
                    {
                        let (owner, rows) = origin.reached_registry(
                            &self.program,
                            scope,
                            Some(line),
                            &self.dialogues,
                            &self.fiber,
                            self.child_fibers.iter(),
                        )?;
                        (
                            Some(crate::awbc::vm::VmRegistryAccess {
                                owner,
                                rows,
                                admission,
                                validate_source: &mut validate_source,
                                pending: &mut pending_registry_mutation,
                            }),
                            None,
                        )
                    } else {
                        (None, None)
                    };
                if crate::awbc::vm::presentation_promotion_scope(
                    &self.program,
                    candidate.as_ref().expect("activation fiber remains owned"),
                ) == Some(
                    arcweft_interaction_model::presentation::PresentationPromotionScope::Line,
                ) {
                    retained_line_root = Some(frame.presentation_root.clone());
                }
                let line_presentation = crate::awbc::vm::uses_presentation_scope(
                    &self.program,
                    candidate.as_ref().expect("activation fiber remains owned"),
                )
                .then(|| frame.presentation_root_target())
                .transpose()
                .map_err(crate::awbc::vm::VmError::from)?;
                crate::awbc::vm::step_with_execution_resources(
                    &self.program,
                    candidate.as_mut().expect("activation fiber remains owned"),
                    VmStepOptions {
                        max_instructions: 1,
                    },
                    crate::awbc::vm::VmExecutionResources {
                        context: Some(&context),
                        presentation: Some(&mut self.presentation),
                        actions: Some(&mut self.actions),
                        registry: registry_access,
                        reached_flow_presentation,
                        line_presentation,
                        presentation_custody: effect_checkpoint.as_ref().and_then(
                            super::checkpoint::ProductExecutionCheckpoint::presentation_custody,
                        ),
                        instruction: effect_checkpoint
                            .as_ref()
                            .map(super::checkpoint::ProductExecutionCheckpoint::instruction),
                    },
                    &mut host,
                )
            };
            let step = match step {
                Ok(step) => step,
                Err(error) => {
                    effect_checkpoint
                        .take()
                        .expect("activation step retained its checkpoint")
                        .restore(
                            candidate.as_mut().expect("activation fiber remains owned"),
                            &mut self.presentation,
                            &mut self.actions,
                            &self.program,
                        )
                        .expect("accepted activation checkpoint restores in its original program");
                    return Err(ProductStepError::Vm(error));
                }
            };

            if let Some((owner, write)) = pending_registry_mutation.as_ref() {
                if !step.completed_single_effect_instruction() {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                self.reserve_reached_registry_mutation(
                    super::ProductRegistryOrigin::Dialogue(activation),
                    *owner,
                    Some(line),
                    write,
                )?;
            }

            let mut owned_observation = None;
            let mut line_defer_observation = None;
            let mut scoped_defer_observation = None;
            let mut scoped_unwind_observation = None;
            let mut scoped_failure = None;
            let mut activation_effects = Vec::new();
            let mut drops = crate::line_task::RuntimeHandleDropAuthorization::default();
            let scoped_control = step
                .observations
                .iter()
                .filter(|observation| {
                    matches!(
                        observation,
                        VmObservation::ScopedDeferRegistration { .. }
                            | VmObservation::ScopedDeferUnwind { .. }
                    )
                })
                .count();
            let collected = (|| -> Result<(), ProductStepError> {
                // A scoped control instruction only transfers its one packet.
                // Its prepared ledger and issuer receipt cover that complete
                // transition; it cannot compose with another effect or drop.
                if scoped_control != 0
                    && (scoped_control != 1
                        || pending_registry_mutation.is_some()
                        || step.observations.iter().any(|observation| {
                            !matches!(
                                observation,
                                VmObservation::Instruction { .. }
                                    | VmObservation::ScopedDeferRegistration { .. }
                                    | VmObservation::ScopedDeferUnwind { .. }
                            )
                        }))
                {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                for observation in step.observations {
                    match observation {
                        VmObservation::Instruction { .. } => {}
                        VmObservation::Drop { policy } => {
                            drops.set_boundary(Some(policy))?;
                        }
                        VmObservation::DiscardedLineHandles(tokens) => {
                            drops.authorize_tokens(tokens)?
                        }
                        VmObservation::LineOperation { .. }
                        | VmObservation::DialogueResult { .. } => {
                            if owned_observation.replace(observation).is_some() {
                                return Err(LineRuntimeError::InvalidActivationOperation.into());
                            }
                        }
                        VmObservation::LineDeferRegistration { .. } => {
                            if line_defer_observation.replace(observation).is_some() {
                                return Err(LineRuntimeError::InvalidActivationOperation.into());
                            }
                        }
                        VmObservation::ScopedDeferRegistration { .. } => {
                            if scoped_defer_observation.replace(observation).is_some() {
                                return Err(LineRuntimeError::InvalidActivationOperation.into());
                            }
                        }
                        VmObservation::ScopedDeferUnwind { .. } => {
                            if scoped_unwind_observation.replace(observation).is_some() {
                                return Err(LineRuntimeError::InvalidActivationOperation.into());
                            }
                        }
                        VmObservation::ScopedDeferFailure(trap) => {
                            if scoped_failure.replace(trap).is_some() {
                                return Err(LineRuntimeError::InvalidActivationOperation.into());
                            }
                        }
                        VmObservation::Effect { .. } => activation_effects.push(observation),
                        // VmExit carries the terminal trap. Keep its admitted
                        // unwind and cleanup batch through failure-close setup.
                        VmObservation::Trap(_) => {}
                        _ => return Err(LineRuntimeError::InvalidActivationOperation.into()),
                    }
                }
                Ok(())
            })();
            if let Err(error) = collected {
                drop(owned_observation.take());
                drop(line_defer_observation.take());
                drop(scoped_defer_observation.take());
                drop(scoped_unwind_observation.take());
                drop(std::mem::take(&mut activation_effects));
                effect_checkpoint
                    .take()
                    .expect("activation step retained its checkpoint")
                    .restore(
                        candidate.as_mut().expect("activation fiber remains owned"),
                        &mut self.presentation,
                        &mut self.actions,
                        &self.program,
                    )
                    .expect("accepted activation checkpoint restores in its original program");
                return Err(error);
            }

            if !activation_effects.is_empty()
                && (line_defer_observation.is_some()
                    || scoped_defer_observation.is_some()
                    || scoped_unwind_observation.is_some()
                    || owned_observation.is_some())
            {
                drop(activation_effects);
                effect_checkpoint
                    .take()
                    .expect("effect-producing step retained its checkpoint")
                    .restore(
                        candidate.as_mut().expect("activation fiber remains owned"),
                        &mut self.presentation,
                        &mut self.actions,
                        &self.program,
                    )
                    .expect("accepted activation checkpoint restores in its original program");
                return Err(LineRuntimeError::InvalidActivationOperation.into());
            }

            let deferred_tokens = match line_defer_observation {
                Some(VmObservation::LineDeferRegistration {
                    cursor,
                    site,
                    outcome,
                    mut captures,
                }) => match self.register_line_root_defer(
                    &activation,
                    line,
                    candidate.as_mut().expect("activation fiber remains owned"),
                    cursor,
                    site,
                    outcome,
                    &mut captures,
                ) {
                    Ok(tokens) => tokens,
                    Err(error) => {
                        restore_observed_operands(
                            &self.program,
                            candidate.as_mut().expect("activation fiber remains owned"),
                            cursor,
                            captures,
                        );
                        return Err(error);
                    }
                },
                Some(_) => return Err(LineRuntimeError::InvalidActivationOperation.into()),
                None => BTreeSet::new(),
            };
            match scoped_defer_observation {
                Some(VmObservation::ScopedDeferRegistration {
                    cursor,
                    scope,
                    site,
                    outcome,
                    mut captures,
                }) => {
                    match self.register_scoped_defer(
                        &activation,
                        line,
                        candidate.as_mut().expect("activation fiber remains owned"),
                        cursor,
                        scope,
                        site,
                        outcome,
                        &mut captures,
                    ) {
                        Ok(received) => received_handles = received,
                        Err(error) => {
                            restore_observed_operands(
                                &self.program,
                                candidate.as_mut().expect("activation fiber remains owned"),
                                cursor,
                                captures,
                            );
                            return Err(error);
                        }
                    }
                }
                Some(_) => return Err(LineRuntimeError::InvalidActivationOperation.into()),
                None => {}
            }
            let mut execution = match scoped_unwind_observation {
                Some(VmObservation::ScopedDeferUnwind { cursor, scope }) => {
                    let mut batch = super::ProductLineTaskExecutionBatch {
                        child_fibers: VecDeque::new(),
                        existing_child_actions: BTreeMap::new(),
                        line_task_activations: Vec::new(),
                        line_task_baseline: None,
                        line_task_reserved_runs: Vec::new(),
                        dialogue_effect_callback_activations: self
                            .dialogue_effect_callback_activations
                            .clone(),
                        next_generation: self.next_generation,
                        next_fiber_instance: self.next_fiber_instance,
                        observations: Vec::new(),
                        pure_stats: None,
                    };
                    received_handles = self.prepare_scoped_defer_unwind(
                        &activation,
                        owner_content,
                        line,
                        candidate.as_mut().expect("activation fiber remains owned"),
                        cursor,
                        scope,
                        crate::line_task::ScopeExit::Completed,
                        &mut batch,
                    )?;
                    Some(batch)
                }
                Some(_) => return Err(LineRuntimeError::InvalidActivationOperation.into()),
                None => None,
            };
            let schedule_observation = matches!(
                owned_observation.as_ref(),
                Some(VmObservation::LineOperation { operation, .. })
                    if matches!(
                        self.program.line_operations.get(operation.index()),
                        Some(AwbcLineOperation::Schedule { .. })
                    )
            );
            let composed_observation = schedule_observation
                || matches!(
                    owned_observation.as_ref(),
                    Some(VmObservation::DialogueResult { .. })
                );
            let registry_change = pending_registry_mutation
                .as_ref()
                .map(|(_, mutation)| mutation.line_change())
                .transpose()
                .map_err(crate::awbc::fiber::FiberStateError::Snapshot)?
                .flatten();
            let mut reconciliation = if scoped_control != 0 {
                None
            } else {
                let inspected = self.inspect_activation_fiber_reconciliation(
                    &activation,
                    line,
                    &before_owners,
                    candidate.as_ref().expect("activation fiber remains owned"),
                    owned_observation.as_ref(),
                    (!activation_effects.is_empty()).then_some((
                        effect_site,
                        effect_frame,
                        activation_effects.as_slice(),
                    )),
                    &drops,
                    &deferred_tokens,
                    registry_change.as_ref(),
                );
                Some(
                    match inspected.and_then(|prepared| {
                        if schedule_observation && prepared.received_handles.is_some() {
                            return Err(LineRuntimeError::InvalidActivationOperation.into());
                        }
                        Ok(prepared)
                    }) {
                        Ok(prepared) => prepared,
                        Err(error) => {
                            if receives_handles || !activation_effects.is_empty() {
                                drop(std::mem::take(&mut activation_effects));
                                drop(owned_observation.take());
                                effect_checkpoint
                            .take()
                            .expect("effect-producing step retained its checkpoint")
                            .restore(
                                candidate.as_mut().expect("activation fiber remains owned"),
                                &mut self.presentation,
                                &mut self.actions,
                                &self.program,
                            )
                            .expect(
                                "accepted activation checkpoint restores in its original program",
                            );
                            } else if let Some(observation) = owned_observation.take() {
                                restore_owned_vm_observation(
                                    &self.program,
                                    candidate.as_mut().expect("activation fiber remains owned"),
                                    observation,
                                );
                            }
                            return Err(error);
                        }
                    },
                )
            };
            if !composed_observation && scoped_control == 0 {
                received_handles = Self::commit_activation_fiber_reconciliation(
                    line,
                    reconciliation
                        .take()
                        .expect("inspected activation reconciliation"),
                );
            }
            if !activation_effects.is_empty() {
                let batch = execution.get_or_insert_with(|| empty_activation_batch(self));
                batch.observations.extend(activation_effects);
            }
            if let Some(trap) = scoped_failure {
                if let Some(observation) = owned_observation.take() {
                    restore_owned_vm_observation(
                        &self.program,
                        candidate.as_mut().expect("activation fiber remains owned"),
                        observation,
                    );
                }
                return Err(ProductStepError::ActivationTrap(trap));
            }
            match owned_observation {
                Some(VmObservation::LineOperation {
                    cursor,
                    dst,
                    operation,
                    mut args,
                }) => {
                    let pending_operation = self.execute_product_line_operation(
                        ProductLineOperationContext {
                            activation,
                            content: frame.content,
                            elapsed_nanos: frame.elapsed_nanos,
                            voice: &mut frame.voice,
                            fiber: candidate.as_mut().expect("activation fiber remains owned"),
                            line,
                            work: None,
                        },
                        cursor,
                        dst,
                        operation,
                        &mut args,
                        reconciliation.take(),
                    );
                    let pending_operation = match pending_operation {
                        Ok(pending) => pending,
                        Err(error) => {
                            restore_owned_vm_observation(
                                &self.program,
                                candidate.as_mut().expect("activation fiber remains owned"),
                                VmObservation::LineOperation {
                                    cursor,
                                    dst,
                                    operation,
                                    args,
                                },
                            );
                            return Err(error);
                        }
                    };
                    let progressed = pending_operation.is_none();
                    let executed_ops = usize::from(step.executed > 0);
                    frame.phase = ProductDialoguePhase::Activating {
                        fiber: candidate.take().expect("activation fiber remains owned"),
                        pending: pending_operation,
                    };
                    Ok(ProductActivationProgress {
                        trap: None,
                        progressed,
                        executed_ops,
                        presented: None,
                        reducer: LineTaskActivation::default(),
                        pure_stats: Some(candidate_stats),
                        execution: None,
                        host_call: None,
                        host_result_take: None,
                    })
                }
                Some(VmObservation::DialogueResult {
                    cursor,
                    source_register,
                    source,
                }) => {
                    let mut source = Some(source);
                    let received_result_handles = reconciliation
                        .as_mut()
                        .and_then(|prepared| prepared.received_handles.take());
                    let progress = self.commit_product_dialogue_result(
                        &activation,
                        frame,
                        line,
                        candidate.as_mut().expect("activation fiber remains owned"),
                        cursor,
                        source_register,
                        &mut source,
                        reconciliation.take(),
                    );
                    let mut progress = match progress {
                        Ok(progress) => progress,
                        Err(error) => {
                            restore_observed_operands(
                                &self.program,
                                candidate.as_mut().expect("activation fiber remains owned"),
                                cursor,
                                vec![(
                                    source_register,
                                    source.expect("failed result preflight retains observation"),
                                )],
                            );
                            return Err(error);
                        }
                    };
                    received_handles = received_result_handles;
                    progress.pure_stats = Some(candidate_stats);
                    Ok(progress)
                }
                Some(_) => unreachable!("owned observation variants are exhaustive"),
                None => match step.exit {
                    VmExit::Running | VmExit::BudgetYield(_) => {
                        frame.phase = ProductDialoguePhase::Activating {
                            fiber: candidate.take().expect("activation fiber remains owned"),
                            pending: None,
                        };
                        Ok(ProductActivationProgress {
                            trap: None,
                            progressed: true,
                            executed_ops: usize::from(step.executed > 0),
                            presented: None,
                            reducer: LineTaskActivation::default(),
                            pure_stats: Some(candidate_stats),
                            execution,
                            host_call: None,
                            host_result_take: None,
                        })
                    }
                    VmExit::Returned(None) => {
                        frame.phase = ProductDialoguePhase::Activating {
                            fiber: candidate.take().expect("activation fiber remains owned"),
                            pending: None,
                        };
                        Ok(ProductActivationProgress {
                            trap: None,
                            progressed: true,
                            executed_ops: 1,
                            presented: None,
                            reducer: LineTaskActivation::default(),
                            pure_stats: Some(candidate_stats),
                            execution,
                            host_call: None,
                            host_result_take: None,
                        })
                    }
                    VmExit::Returned(Some(_)) => Err(LineRuntimeError::ResultNotCommitted.into()),
                    VmExit::TaskReturned => Err(ProductStepError::Internal(
                        "line activation returned through a Program task owner".to_owned(),
                    )),
                    VmExit::DialogueResultSelected(_) => Err(ProductStepError::ActivationTrap(
                        crate::awbc::fiber::FiberTrap {
                            code: crate::awbc::schema::AwbcTrapCode::InternalInvariant,
                            message: Some(
                                "line activation selected a result outside its line-task child"
                                    .to_owned(),
                            ),
                            source_map: None,
                        },
                    )),
                    VmExit::Cancelled => Err(ProductStepError::ActivationTrap(
                        crate::awbc::fiber::FiberTrap {
                            code: crate::awbc::schema::AwbcTrapCode::InternalInvariant,
                            message: Some("line activation was cancelled".to_owned()),
                            source_map: None,
                        },
                    )),
                    VmExit::Trapped(trap) => {
                        frame.phase = ProductDialoguePhase::Activating {
                            fiber: candidate.take().expect("activation fiber remains owned"),
                            pending: None,
                        };
                        Ok(ProductActivationProgress {
                            // Host receipt publication remains its own charged
                            // operation. The next activation turn enters the
                            // existing failure-close path, as before.
                            trap: host_result_take.is_none().then_some(trap),
                            progressed: true,
                            executed_ops: usize::from(
                                step.executed > 0 || host_result_take.is_some(),
                            ),
                            presented: None,
                            reducer: LineTaskActivation::default(),
                            pure_stats: Some(candidate_stats),
                            execution,
                            host_call: None,
                            host_result_take,
                        })
                    }
                    VmExit::Suspended(notice)
                        if matches!(
                            notice.kind,
                            crate::awbc::fiber::FiberSuspensionKind::DurationWait
                                | crate::awbc::fiber::FiberSuspensionKind::Dialogue
                        ) =>
                    {
                        frame.phase = ProductDialoguePhase::Activating {
                            fiber: candidate.take().expect("activation fiber remains owned"),
                            pending: None,
                        };
                        Ok(ProductActivationProgress {
                            trap: None,
                            progressed: notice.kind
                                == crate::awbc::fiber::FiberSuspensionKind::Dialogue,
                            executed_ops: usize::from(step.executed > 0),
                            presented: None,
                            reducer: LineTaskActivation::default(),
                            pure_stats: Some(candidate_stats),
                            execution,
                            host_call: None,
                            host_result_take: None,
                        })
                    }
                    VmExit::Suspended(notice)
                        if notice.kind == crate::awbc::fiber::FiberSuspensionKind::HostCall =>
                    {
                        let Some(crate::awbc::fiber::FiberSuspension {
                            reason:
                                crate::awbc::fiber::FiberSuspensionReason::HostCall {
                                    call, args, ..
                                },
                            ..
                        }) = candidate
                            .as_ref()
                            .expect("activation fiber remains owned")
                            .suspension
                            .as_ref()
                        else {
                            return Err(ProductStepError::Internal(
                                "HostCall notice has no original suspended argument owner".into(),
                            ));
                        };
                        let prepared = self.prepare_host_call(*call, args)?;
                        frame.phase = ProductDialoguePhase::Activating {
                            fiber: candidate.take().expect("activation fiber remains owned"),
                            pending: None,
                        };
                        Ok(ProductActivationProgress {
                            trap: None,
                            progressed: false,
                            executed_ops: usize::from(step.executed > 0),
                            presented: None,
                            reducer: LineTaskActivation::default(),
                            pure_stats: Some(candidate_stats),
                            execution: None,
                            host_call: Some(super::host_call::ActivationHostCall::Issue(Box::new(
                                prepared,
                            ))),
                            host_result_take: None,
                        })
                    }
                    VmExit::Suspended(reason) => Err(ProductStepError::Internal(format!(
                        "line activation suspended outside a supported host call: {reason:?}"
                    ))),
                },
            }
        })();
        if result.is_err() && (retained_line_root.is_some() || retained_flow_root.is_some()) {
            if let Some(checkpoint) = effect_checkpoint.take() {
                checkpoint
                    .restore(
                        candidate
                            .as_mut()
                            .expect("failed promotion retains its activation fiber"),
                        &mut self.presentation,
                        &mut self.actions,
                        &self.program,
                    )
                    .expect("accepted activation checkpoint restores in its original program");
            }
            if let Some(binding) = retained_line_root {
                frame.presentation_root = binding;
            }
            if let Some(flow) = retained_flow_root {
                flow.restore(self)
                    .expect("reached Flow frame remains owned during activation rollback");
            }
        }
        if let Some((owner, write)) = pending_registry_mutation {
            if result.is_ok() {
                self.commit_reached_registry_mutation(
                    super::ProductRegistryOrigin::Dialogue(activation),
                    owner,
                    Some(line),
                    write,
                );
            } else if let Some(checkpoint) = effect_checkpoint {
                checkpoint
                    .restore(
                        candidate
                            .as_mut()
                            .expect("failed registry instruction retains the selected fiber"),
                        &mut self.presentation,
                        &mut self.actions,
                        &self.program,
                    )
                    .expect("accepted activation checkpoint restores in its original program");
            }
        }
        if let Some(fiber) = candidate.take() {
            frame.phase = ProductDialoguePhase::Activating {
                fiber,
                pending: None,
            };
        }
        transaction.stage_received_handles(received_handles);
        result
    }

    fn resume_activation_host_call(
        &mut self,
        transaction: &mut ProductDialogueTransaction,
        pending: super::PendingHostCall,
        host_results: &mut Vec<crate::step::RuntimeHostCallResult>,
    ) -> Result<ProductActivationProgress, ProductStepError> {
        let activation = transaction.activation().clone();
        let (frame, _) = transaction.parts_mut();
        let (fiber, resume, destination) = match &mut frame.phase {
            ProductDialoguePhase::Activating {
                fiber,
                pending: None,
            } => {
                let (resume, destination) = {
                    let suspension = fiber
                        .suspension
                        .as_ref()
                        .ok_or(LineRuntimeError::InvalidActivationOperation)?;
                    let crate::awbc::fiber::FiberSuspensionReason::HostCall {
                        call,
                        destination,
                        ..
                    } = &suspension.reason
                    else {
                        return Err(LineRuntimeError::InvalidActivationOperation.into());
                    };
                    if *call != pending.call {
                        return Err(LineRuntimeError::InvalidActivationOperation.into());
                    }
                    let crate::awbc::fiber::FiberResumeTarget::Declared(resume) = suspension.resume
                    else {
                        return Err(LineRuntimeError::InvalidActivationOperation.into());
                    };
                    (resume, *destination)
                };
                (fiber, resume, destination)
            }
            _ => return Err(LineRuntimeError::InvalidActivationOperation.into()),
        };
        let id = pending
            .response_id(&self.program)
            .ok_or(LineRuntimeError::InvalidActivationOperation)?;
        let Some(index) = host_results.iter().position(|result| result.id == id) else {
            return Ok(ProductActivationProgress {
                trap: None,
                progressed: false,
                executed_ops: 0,
                presented: None,
                reducer: LineTaskActivation::default(),
                pure_stats: None,
                execution: None,
                host_call: Some(super::host_call::ActivationHostCall::Reissue),
                host_result_take: None,
            });
        };
        let outcome = match &host_results[index].outcome {
            Err(error) => super::PreparedHostResultOutcome::Failed {
                kind: error.kind,
                message: error.message.clone(),
            },
            Ok(value) => {
                let host = self
                    .program
                    .host_calls
                    .get(pending.call.index())
                    .ok_or(LineRuntimeError::InvalidActivationOperation)?;
                if !host.accepts_product_result(&self.program, value.value(), destination.is_some())
                {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                let prepared_resume = fiber.validate_resume_at(&self.program, resume)?;
                if let Some(destination) = destination {
                    let frame = fiber.active_frame()?;
                    if !frame
                        .registers
                        .get(destination.index())
                        .is_some_and(crate::value::RuntimePlaceStorage::is_vacant)
                    {
                        return Err(LineRuntimeError::InvalidActivationOperation.into());
                    }
                }
                super::PreparedHostResultOutcome::Ready {
                    destination,
                    resume: prepared_resume,
                }
            }
        };
        Ok(ProductActivationProgress {
            trap: None,
            progressed: true,
            executed_ops: 1,
            presented: None,
            reducer: LineTaskActivation::default(),
            pure_stats: None,
            execution: None,
            host_call: None,
            host_result_take: Some(super::PreparedHostResultTake {
                result_id: id,
                result_index: index,
                target: super::PreparedHostResultTarget::Activation {
                    activation,
                    call: pending.call,
                    outcome,
                },
            }),
        })
    }

    /// Final, owner-moving activation host-result publication. The caller has
    /// already inspected the complete dialogue transaction and command batch;
    /// no fallible check remains after the exact input row leaves the pool.
    pub(super) fn commit_activation_host_result(
        &mut self,
        transaction: &mut ProductDialogueTransaction,
        host_results: &mut Vec<crate::step::RuntimeHostCallResult>,
        prepared: super::PreparedHostResultTake,
    ) {
        let super::PreparedHostResultTake {
            result_id,
            result_index,
            target:
                super::PreparedHostResultTarget::Activation {
                    activation,
                    call,
                    outcome,
                },
        } = prepared
        else {
            unreachable!("activation commit requires an activation host-result ticket")
        };
        assert_eq!(transaction.activation(), &activation);
        let (frame, _) = transaction.parts_mut();
        let pending = frame
            .pending_activation_host_call
            .as_ref()
            .expect("prepared activation retains its pending host call");
        assert_eq!(
            pending.response_id(&self.program).as_ref(),
            Some(&result_id)
        );
        assert_eq!(pending.call, call);
        assert_eq!(host_results[result_index].id, result_id);
        let ProductDialoguePhase::Activating {
            fiber,
            pending: None,
        } = &mut frame.phase
        else {
            unreachable!("prepared activation retains its suspended fiber")
        };
        if let Some(expected) = outcome.failure_trap() {
            assert!(
                matches!(fiber.terminal.as_ref(), Some(crate::awbc::fiber::FiberTerminalValue::Trapped(actual)) if actual == &expected),
                "Host failure was admitted and unwound before consuming its receipt"
            );
        }
        let result = host_results.remove(result_index);
        match (outcome, result.outcome) {
            (
                super::PreparedHostResultOutcome::Ready {
                    destination,
                    resume,
                },
                Ok(value),
            ) => {
                if let Some(destination) = destination {
                    fiber
                        .active_frame_mut()
                        .expect("prepared activation frame remains active")
                        .set_register(destination, value.into_value())
                        .expect("prepared activation destination remains available");
                }
                fiber.resume_at_prepared(resume);
            }
            (super::PreparedHostResultOutcome::Failed { .. }, Err(_)) => {}
            _ => unreachable!("prepared activation result retains its checked outcome"),
        }
        frame.pending_activation_host_call = None;
    }

    fn execute_product_line_operation(
        &self,
        context: ProductLineOperationContext<'_>,
        cursor: FiberCursor,
        destination: Option<AwbcRegisterId>,
        operation_id: crate::awbc::schema::AwbcLineOperationId,
        args: &mut Vec<VmLineOperationArgument>,
        reconciliation: Option<PreparedActivationFiberReconciliation>,
    ) -> Result<Option<ProductPendingLineOperation>, ProductStepError> {
        let ProductLineOperationContext {
            ref activation,
            content,
            elapsed_nanos,
            voice,
            fiber,
            line,
            work,
        } = context;
        let operation = self
            .program
            .line_operations
            .get(operation_id.index())
            .cloned()
            .ok_or(LineRuntimeError::InvalidActivationOperation)?;
        let group = self
            .dialogue_group(content)
            .ok_or(LineRuntimeError::MissingTaskGroup)?;
        if operation.group() != group {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        }
        let evidence = product_line_site_evidence(&self.program, group, &operation)?;
        let result = PreparedProductLineResult::prepare(
            self.facade_fiber.execution,
            fiber,
            cursor,
            destination,
            work,
        )?;
        match operation {
            AwbcLineOperation::AcquireActor {
                character, scope, ..
            } => {
                if !args.is_empty()
                    || evidence.site.kind != RuntimeHandleKind::StageActor
                    || evidence.site.character.as_ref() != Some(&character)
                    || evidence.site.scheduled_child.is_some()
                {
                    return Err(LineRuntimeError::InvalidHandleSite.into());
                }
                let mut ledger = line.ledger().clone();
                let value = RuntimeValue::Opaque(ledger.issue_exact(
                    activation,
                    evidence.runtime_site,
                    RuntimeHandleKind::StageActor,
                    &evidence.opaque_owner,
                    RuntimeHandleResource::StageActor(RuntimeStageActorLease::new(
                        character.clone(),
                    )),
                    RuntimeHandleOwnerSlot::LineScope,
                )?);
                let token = RuntimeLineHandleLedger::token_from_value(&value)?;
                let mut commands =
                    RuntimeCommandQueue::new(activation.clone(), line.command_sequence());
                let command = commands.push_acquire_actor(token.clone(), character, scope)?;
                line.record_commands(activation, commands)?;
                line.commit_ledger(ledger);
                Ok(Some(ProductPendingLineOperation::AcquireActor {
                    cursor,
                    destination,
                    command,
                    value,
                    token,
                }))
            }
            AwbcLineOperation::Schedule {
                child, captures, ..
            } => {
                let PreparedActivationFiberReconciliation {
                    mut ledger,
                    commands,
                    received_handles: _,
                } = match (work, reconciliation) {
                    (None, Some(reconciliation)) => reconciliation,
                    (Some(_), None) => PreparedActivationFiberReconciliation {
                        ledger: line.ledger().clone(),
                        commands: None,
                        received_handles: None,
                    },
                    _ => return Err(LineRuntimeError::InvalidScheduledCaptureOwner.into()),
                };
                let Some((
                    VmLineOperationArgument::OwnedValue {
                        value: RuntimeValue::Duration(delay),
                        ..
                    },
                    capture_args,
                )) = args.split_first()
                else {
                    return Err(LineRuntimeError::InvalidCueDelay.into());
                };
                if capture_args.len() != captures.len()
                    || evidence.site.kind != RuntimeHandleKind::Cue
                    || evidence.site.character.is_some()
                    || evidence.site.scheduled_child != Some(child)
                {
                    return Err(LineRuntimeError::InvalidHandleSite.into());
                }
                let deadline = LogicalDuration::from_nanos(elapsed_nanos)
                    .checked_add(*delay)
                    .ok_or(LineRuntimeError::CueDeadlineOverflow)?;
                let view = self
                    .line_task_view(content)
                    .ok_or(LineRuntimeError::UnknownTaskGroup)?;
                let local_child = view
                    .global_node_to_local(child)
                    .ok_or(LineRuntimeError::InvalidScheduledCaptureOwner)?;
                let node = self
                    .program
                    .line_task_nodes
                    .get(child.index())
                    .ok_or(LineRuntimeError::InvalidScheduledCaptureOwner)?;
                let AwbcLineTaskNode::Child { scope, join, .. } = node else {
                    return Err(LineRuntimeError::InvalidScheduledCaptureOwner.into());
                };
                let local_scope = view
                    .global_node_to_local(*scope)
                    .ok_or(LineRuntimeError::InvalidScheduledCaptureOwner)?;
                let join = match join {
                    AwbcChildJoinPolicy::Join => ChildJoinPolicy::Join,
                    AwbcChildJoinPolicy::Detached => ChildJoinPolicy::Detached,
                };
                let mut captured_tokens = BTreeSet::new();
                let mut captured_registers = BTreeSet::new();
                let mut capture_transfers = Vec::new();
                let mut capture_locals = Vec::with_capacity(captures.len());
                let observed_frame = fiber.active_frame()?.instance;
                for (ordinal, (capture, argument)) in captures.iter().zip(capture_args).enumerate()
                {
                    let VmLineOperationArgument::OwnedValue { register, value } = argument else {
                        return Err(LineRuntimeError::InvalidScheduledCaptureOwner.into());
                    };
                    if !captured_registers.insert(*register)
                        || !runtime_value_matches_type(&self.program, value, capture.ty, 0)
                    {
                        return Err(LineRuntimeError::InvalidScheduledCaptureOwner.into());
                    }
                    capture_locals.push(capture.local);
                    let expected = if let Some(work) = work {
                        RuntimeHandleOwnerSlot::ChildScope(work.clone())
                    } else {
                        RuntimeHandleOwnerSlot::ActivationLocal(
                            RuntimeOwnedSlotId::AwbcLineObservationArg {
                                execution: self.facade_fiber.execution,
                                fiber: fiber.instance,
                                frame: observed_frame,
                                site: cursor,
                                ordinal: u32::try_from(ordinal + 1)
                                    .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?,
                            },
                        )
                    };
                    for handle in unique_line_handles(value)? {
                        if !captured_tokens.insert(handle.token().clone()) {
                            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                        }
                        if join == ChildJoinPolicy::Detached {
                            return Err(LineRuntimeError::DetachedAffineCapture.into());
                        }
                        capture_transfers.push((handle.token().clone(), expected.clone()));
                    }
                }
                let value = RuntimeValue::Opaque(ledger.issue_exact(
                    activation,
                    evidence.runtime_site,
                    RuntimeHandleKind::Cue,
                    &evidence.opaque_owner,
                    RuntimeHandleResource::Cue(RuntimeCueLease::new(RuntimeCueOrigin::Scheduled {
                        child: local_child,
                        deadline,
                    })),
                    result.owner(),
                )?);
                let token = RuntimeLineHandleLedger::token_from_value(&value)?;
                let work = LineTaskWorkTag::scheduled(token.clone(), local_scope);
                for (captured, expected) in capture_transfers {
                    ledger.transfer(
                        &captured,
                        &expected,
                        RuntimeHandleOwnerSlot::ChildScope(work.clone()),
                    )?;
                }
                let schedule =
                    line.inspect_schedule(&token, local_child, &work, deadline, &capture_locals)?;
                let captured_values = captures
                    .into_iter()
                    .zip(std::mem::take(args).into_iter().skip(1))
                    .map(|(capture, argument)| {
                        let VmLineOperationArgument::OwnedValue { value, .. } = argument else {
                            unreachable!("preflighted Schedule capture remains owned")
                        };
                        RuntimeLocalBinding {
                            local: capture.local,
                            value,
                        }
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                if let Some(commands) = commands {
                    line.record_commands_prepared(commands);
                }
                line.schedule_prepared(schedule, captured_values);
                result.commit(fiber, value);
                line.commit_ledger(ledger);
                Ok(None)
            }
            AwbcLineOperation::ActorLook { character, .. } => {
                let [
                    VmLineOperationArgument::BorrowedRegister(actor_register),
                    VmLineOperationArgument::OwnedValue {
                        value: look_value, ..
                    },
                    VmLineOperationArgument::OwnedValue {
                        value: RuntimeValue::Duration(crossfade),
                        ..
                    },
                ] = args.as_slice()
                else {
                    return Err(LineRuntimeError::InvalidCrossfade.into());
                };
                let actor = fiber.active_frame()?.register(*actor_register)?;
                if evidence.site.kind != RuntimeHandleKind::Cue
                    || evidence.site.character.as_ref() != Some(&character)
                    || evidence.site.scheduled_child.is_some()
                {
                    return Err(LineRuntimeError::InvalidHandleSite.into());
                }
                let actor_token = self.dialogues.borrow_stage_actor(
                    self.facade_fiber.execution,
                    activation,
                    line.ledger(),
                    actor.view(),
                    activation_register_owner(self.facade_fiber.execution, fiber, *actor_register)?,
                    &character,
                    work,
                )?;
                let look = crate::character_nominal::RuntimeCharacterLookSourceAuthority::decode_program_value(
                    crate::program_types::RuntimeProgramTypes::Awbc(&self.program),
                    &character,
                    look_value,
                ).map_err(|_| LineRuntimeError::WrongLookOwner)?;
                let mut ledger = line.ledger().clone();
                let value = RuntimeValue::Opaque(ledger.issue_exact(
                    activation,
                    evidence.runtime_site,
                    RuntimeHandleKind::Cue,
                    &evidence.opaque_owner,
                    RuntimeHandleResource::Cue(RuntimeCueLease::new(RuntimeCueOrigin::StageLook {
                        actor: Box::new(actor_token.clone()),
                        character: character.clone(),
                    })),
                    RuntimeHandleOwnerSlot::LineScope,
                )?);
                let token = RuntimeLineHandleLedger::token_from_value(&value)?;
                let mut commands =
                    RuntimeCommandQueue::new(activation.clone(), line.command_sequence());
                let command = commands.push_set_character_look(
                    token.clone(),
                    actor_token,
                    character,
                    look,
                    *crossfade,
                )?;
                line.record_commands(activation, commands)?;
                line.commit_ledger(ledger);
                Ok(Some(ProductPendingLineOperation::ActorLook {
                    cursor,
                    destination,
                    command,
                    value,
                    token,
                }))
            }
            AwbcLineOperation::VoiceHandle { .. } => {
                match line.ledger().prepare_voice_lease(voice)? {
                    RuntimeVoiceLeaseAdmission::Issue(lease) => {
                        let mut ledger = line.ledger().clone();
                        let value = RuntimeValue::Opaque(ledger.issue_exact(
                            activation,
                            evidence.runtime_site,
                            RuntimeHandleKind::Voice,
                            &evidence.opaque_owner,
                            RuntimeHandleResource::Voice(lease),
                            result.owner(),
                        )?);
                        result.commit(fiber, value);
                        line.commit_ledger(ledger);
                        Ok(None)
                    }
                    RuntimeVoiceLeaseAdmission::Start(ticket) => {
                        let mut commands =
                            RuntimeCommandQueue::new(activation.clone(), line.command_sequence());
                        let command = commands.push_start_voice(ticket)?;
                        line.record_commands(activation, commands)?;
                        Ok(Some(ProductPendingLineOperation::StartVoice {
                            cursor,
                            destination,
                            command,
                            site: operation_id_to_site(&self.program, operation_id)?,
                        }))
                    }
                }
            }
        }
    }

    fn register_line_root_defer(
        &self,
        activation: &DialogueActivationId,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &mut FiberState,
        cursor: FiberCursor,
        site: crate::runtime_id::RuntimeDeferSiteId,
        outcome: crate::line_task::RuntimeDeferOutcomeFilter,
        captures: &mut Vec<(crate::awbc::schema::AwbcRegisterId, RuntimeValue)>,
    ) -> Result<BTreeSet<crate::runtime_id::RuntimeLineHandleToken>, ProductStepError> {
        line.can_register_deferred()?;
        let target_id = self
            .program
            .defer_sites
            .get(site.index())
            .copied()
            .ok_or(LineRuntimeError::UnknownDeferredSite { site })?;
        let target = self
            .program
            .functions
            .get(target_id.index())
            .ok_or(LineRuntimeError::UnknownDeferredSite { site })?;
        let signature = self
            .program
            .signatures
            .get(target.signature.index())
            .ok_or(LineRuntimeError::UnknownDeferredSite { site })?;
        if signature.params.len() != captures.len()
            || !signature.result.is_some_and(|result| {
                matches!(
                    self.program
                        .runtime_types
                        .get(result.index())
                        .map(crate::awbc::schema::AwbcRuntimeType::shape),
                    Some(crate::awbc::schema::AwbcRuntimeTypeShape::Unit)
                )
            })
        {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        }
        let frame = fiber.active_frame()?;
        let mut capture_registers = BTreeSet::new();
        let mut deferred_tokens = BTreeSet::new();
        for ((register, value), expected) in captures.iter().zip(&signature.params) {
            if !capture_registers.insert(*register)
                || !crate::awbc::fiber::runtime_value_matches_type(
                    &self.program,
                    value,
                    *expected,
                    0,
                )
            {
                return Err(LineRuntimeError::InvalidActivationOperation.into());
            }
            if !frame
                .registers
                .get(register.index())
                .is_some_and(crate::value::RuntimePlaceStorage::is_vacant)
            {
                return Err(LineRuntimeError::InvalidActivationOperation.into());
            }
            for handle in unique_line_handles(value)? {
                if !deferred_tokens.insert(handle.token().clone()) {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                }
                let owner =
                    activation_register_owner(self.facade_fiber.execution, fiber, *register)?;
                if handle.token().activation() != activation {
                    self.dialogues.inspect_received_defer_capture(
                        self.facade_fiber.execution,
                        &handle,
                        owner,
                    )?;
                    continue;
                }
                let lease = line
                    .ledger()
                    .lease(handle.token())
                    .ok_or(LineRuntimeError::UnknownHandle)?;
                if lease.owner() != &RuntimeHandleOwnerSlot::ActivationLocal(owner) {
                    return Err(LineRuntimeError::WrongOwner.into());
                }
            }
        }
        let capture_values = captures.iter().map(|(_, value)| value).collect::<Vec<_>>();
        let prepared =
            line.inspect_deferred_registration_with(&capture_values, |handle, ordinal| {
                let slot = activation_register_owner(
                    self.facade_fiber.execution,
                    fiber,
                    captures[ordinal].0,
                )
                .map_err(|_| LineRuntimeError::InvalidActivationOperation)?;
                self.dialogues.inspect_received_defer_capture(
                    self.facade_fiber.execution,
                    handle,
                    slot,
                )
            })?;
        let yielded = fiber.validate_yielded_instruction(cursor)?;
        fiber.commit_yielded_instruction_prepared(yielded);
        line.register_deferred_prepared(
            site,
            outcome,
            std::mem::take(captures)
                .into_iter()
                .map(|(_, value)| value)
                .collect(),
            prepared,
        );
        Ok(deferred_tokens)
    }

    fn register_scoped_defer(
        &self,
        activation: &DialogueActivationId,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &mut FiberState,
        cursor: FiberCursor,
        scope_id: Option<crate::awbc::schema::AwbcScopeId>,
        site: crate::runtime_id::RuntimeDeferSiteId,
        outcome: crate::line_task::RuntimeDeferOutcomeFilter,
        captures: &mut Vec<(crate::awbc::schema::AwbcRegisterId, RuntimeValue)>,
    ) -> Result<Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>, ProductStepError>
    {
        let prepared = self.inspect_scoped_defer_registration(
            ScopedDeferCaptureOwner::Activation(activation),
            line,
            fiber,
            cursor,
            scope_id,
            site,
            outcome,
            captures,
        )?;
        Ok(prepared.commit(line, fiber, cursor, site, outcome, std::mem::take(captures)))
    }

    fn inspect_scoped_defer_registration(
        &self,
        owner: ScopedDeferCaptureOwner<'_>,
        line: &RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &FiberState,
        cursor: FiberCursor,
        scope_id: Option<crate::awbc::schema::AwbcScopeId>,
        site: crate::runtime_id::RuntimeDeferSiteId,
        outcome: crate::line_task::RuntimeDeferOutcomeFilter,
        captures: &[(crate::awbc::schema::AwbcRegisterId, RuntimeValue)],
    ) -> Result<PreparedScopedDeferRegistration, ProductStepError> {
        let frame = fiber.active_frame()?;
        let scope_owner = crate::awbc::fiber::AwbcFiberLexicalScopeId {
            fiber: fiber.instance,
            frame: frame.instance,
            scope: scope_id,
        };
        let scope = scope_owner
            .active_scope(fiber)
            .ok_or(LineRuntimeError::InvalidActivationOperation)?;
        if scope.defer_exit.is_some() || scope.defer_inflight.is_some() {
            return Err(LineRuntimeError::InvalidDeferredTransition.into());
        }
        let instruction = fiber.validate_yielded_instruction(cursor)?;
        crate::awbc::fiber::FiberDeferredRegistration::validate_registration_inputs(
            &self.program,
            frame,
            cursor,
            site,
            outcome,
            captures,
        )?;
        let capture_registers = captures
            .iter()
            .map(|(register, _)| *register)
            .collect::<Vec<_>>();
        let mut capture_tokens = BTreeSet::new();
        let mut received_before = BTreeMap::new();
        let mut received_after = BTreeMap::new();
        let capture_values = captures.iter().map(|(_, value)| value).collect::<Vec<_>>();
        let registration =
            line.inspect_deferred_registration_with(&capture_values, |handle, ordinal| {
                let source = activation_register_owner(
                    self.facade_fiber.execution,
                    fiber,
                    captures[ordinal].0,
                )
                .map_err(|_| LineRuntimeError::InvalidActivationOperation)?;
                self.dialogues.inspect_received_defer_capture(
                    self.facade_fiber.execution,
                    handle,
                    source,
                )
            })?;
        let mut ledger = line.ledger().clone();
        for (ordinal, (register, value)) in captures.iter().enumerate() {
            if !frame
                .registers
                .get(register.index())
                .is_some_and(crate::value::RuntimePlaceStorage::is_vacant)
            {
                return Err(LineRuntimeError::InvalidActivationOperation.into());
            }
            let handles = unique_line_handles(value)?;
            for handle in handles {
                if handle.token().activation() != &owner.activation() {
                    let source =
                        activation_register_owner(self.facade_fiber.execution, fiber, *register)?;
                    let destination = RuntimeOwnedSlotId::AwbcDeferCapture {
                        execution: self.facade_fiber.execution,
                        fiber: scope_owner.fiber,
                        frame: scope_owner.frame,
                        scope: scope_owner.scope,
                        registration: registration.id(),
                        ordinal: u32::try_from(ordinal)
                            .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?,
                    };
                    if received_before
                        .insert(handle.token().clone(), source)
                        .is_some()
                        || received_after
                            .insert(handle.token().clone(), destination)
                            .is_some()
                    {
                        return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                    }
                    continue;
                }
                if !capture_tokens.insert(handle.token().clone()) {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                }
                let expected = match owner {
                    ScopedDeferCaptureOwner::Activation(_) => {
                        RuntimeHandleOwnerSlot::ActivationLocal(activation_register_owner(
                            self.facade_fiber.execution,
                            fiber,
                            *register,
                        )?)
                    }
                    ScopedDeferCaptureOwner::Child(tag) => {
                        RuntimeHandleOwnerSlot::ChildScope(tag.clone())
                    }
                };
                let lease = ledger
                    .lease(handle.token())
                    .ok_or(LineRuntimeError::UnknownHandle)?;
                if lease.owner() != &expected {
                    return Err(LineRuntimeError::WrongOwner.into());
                }
                ledger.transfer(
                    handle.token(),
                    &expected,
                    RuntimeHandleOwnerSlot::ScopedDefer(registration.id()),
                )?;
            }
        }
        let received = if received_before.is_empty() {
            None
        } else {
            Some(self.dialogues.inspect_parent_fiber_reconciliation(
                self.facade_fiber.execution,
                &received_before,
                &received_after,
                &Default::default(),
            )?)
        };
        Ok(PreparedScopedDeferRegistration {
            owner: scope_owner,
            instruction,
            registration,
            registers: capture_registers,
            tokens: capture_tokens,
            ledger,
            received,
        })
    }

    pub(super) fn inspect_child_scoped_defer_registration(
        &self,
        line: &RuntimeDialogueActivationState<AwbcTypeId>,
        tag: &LineTaskWorkTag,
        fiber: &FiberState,
        observation: &VmObservation,
        before: &BTreeSet<RuntimeLineHandleToken>,
        after: &BTreeSet<RuntimeLineHandleToken>,
        drops: &crate::line_task::RuntimeHandleDropAuthorization,
    ) -> Result<PreparedChildScopedDeferRegistration, ProductStepError> {
        let VmObservation::ScopedDeferRegistration {
            cursor,
            scope,
            site,
            outcome,
            captures,
        } = observation
        else {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        };
        let scoped = self.inspect_scoped_defer_registration(
            ScopedDeferCaptureOwner::Child(tag),
            line,
            fiber,
            *cursor,
            *scope,
            *site,
            *outcome,
            captures,
        )?;
        if !after.is_disjoint(&scoped.tokens)
            || after.len() + scoped.tokens.len() != before.len()
            || !after.is_subset(before)
            || !scoped.tokens.is_subset(before)
        {
            return Err(LineRuntimeError::UnexpectedChildHandleOccurrence.into());
        }
        if drops.displaced_tokens().next().is_some() {
            return Err(LineRuntimeError::UnjournaledHandleDrop.into());
        }
        let source = RuntimeHandleOwnerSlot::ChildScope(tag.clone());
        for token in before {
            if token.activation() != tag.activation_id() {
                return Err(LineRuntimeError::WrongActivation.into());
            }
            if line
                .ledger()
                .lease(token)
                .ok_or(LineRuntimeError::UnknownHandle)?
                .owner()
                != &source
            {
                return Err(LineRuntimeError::WrongOwner.into());
            }
        }
        Ok(PreparedChildScopedDeferRegistration { scoped })
    }

    fn prepare_scoped_defer_unwind(
        &self,
        activation: &DialogueActivationId,
        owner_content: AwbcContentUnitId,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &mut FiberState,
        cursor: FiberCursor,
        scope_id: Option<crate::awbc::schema::AwbcScopeId>,
        requested_exit: crate::line_task::ScopeExit,
        batch: &mut super::ProductLineTaskExecutionBatch,
    ) -> Result<Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>, ProductStepError>
    {
        let mut prepared = self.inspect_scoped_defer_unwind(
            activation,
            owner_content,
            line,
            fiber,
            cursor,
            scope_id,
            requested_exit,
            batch,
        )?;
        let received = prepared.take_received();
        self.commit_scoped_defer_unwind(line, fiber, batch, prepared);
        Ok(received)
    }

    pub(super) fn inspect_scoped_defer_unwind(
        &self,
        activation: &DialogueActivationId,
        owner_content: AwbcContentUnitId,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &FiberState,
        cursor: FiberCursor,
        scope_id: Option<crate::awbc::schema::AwbcScopeId>,
        requested_exit: crate::line_task::ScopeExit,
        batch: &super::ProductLineTaskExecutionBatch,
    ) -> Result<PreparedScopedDeferUnwind, ProductStepError> {
        if fiber.cursor != cursor {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        }
        let owner = crate::awbc::fiber::AwbcFiberLexicalScopeId {
            fiber: fiber.instance,
            frame: fiber.active_frame()?.instance,
            scope: scope_id,
        };
        let scope = owner
            .active_scope(fiber)
            .ok_or(LineRuntimeError::InvalidActivationOperation)?;
        let deferred = scope
            .defers
            .last()
            .filter(|_| scope.defer_inflight.is_none() && scope.defer_releasing.is_empty())
            .ok_or(LineRuntimeError::InvalidDeferredTransition)?;
        let exit = scope.defer_exit.unwrap_or(requested_exit);
        let mut tokens = BTreeSet::new();
        for capture in &deferred.captures {
            for handle in unique_line_handles(capture)? {
                if !tokens.insert(handle.token().clone()) {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                }
            }
        }
        let ledger = line.inspect_scoped_defer_unwind_with(
            activation,
            deferred.id,
            deferred.outcome,
            &deferred.captures,
            exit,
            |handle, registration, ordinal| {
                self.dialogues.inspect_received_defer_capture(
                    self.facade_fiber.execution,
                    handle,
                    RuntimeOwnedSlotId::AwbcDeferCapture {
                        execution: self.facade_fiber.execution,
                        fiber: owner.fiber,
                        frame: owner.frame,
                        scope: owner.scope,
                        registration,
                        ordinal,
                    },
                )
            },
        )?;
        let spawn = if ledger.decision() == RuntimeScopedDeferDecision::Run {
            let function = self
                .program
                .defer_sites
                .get(deferred.site.index())
                .copied()
                .ok_or(LineRuntimeError::UnknownDeferredSite {
                    site: deferred.site,
                })?;
            Some(batch.prepare_spawn(
                self,
                function,
                crate::runtime_id::RuntimePresentationBankId::Dialogue {
                    activation: *activation,
                },
                &deferred.captures,
            )?)
        } else {
            None
        };
        let mut before = BTreeMap::new();
        let mut after = BTreeMap::new();
        let mut drops = crate::line_task::RuntimeHandleDropAuthorization::default();
        let destination_slots = spawn.as_ref().map(|spawn| {
            spawn
                .capture_slots(self.facade_fiber.execution)
                .collect::<Vec<_>>()
        });
        for (ordinal, capture) in deferred.captures.iter().enumerate() {
            let source = RuntimeOwnedSlotId::AwbcDeferCapture {
                execution: self.facade_fiber.execution,
                fiber: owner.fiber,
                frame: owner.frame,
                scope: owner.scope,
                registration: deferred.id,
                ordinal: u32::try_from(ordinal).map_err(|_| LineRuntimeError::OwnedSlotOverflow)?,
            };
            for handle in unique_line_handles(capture)? {
                if handle.token().activation() == activation {
                    continue;
                }
                if before.insert(handle.token().clone(), source).is_some() {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                }
                if let Some(slots) = &destination_slots {
                    after.insert(handle.token().clone(), slots[ordinal]);
                } else {
                    drops.authorize_tokens(std::iter::once(handle.token().clone()))?;
                }
            }
        }
        let received = if before.is_empty() {
            None
        } else {
            Some(self.dialogues.inspect_parent_fiber_reconciliation(
                self.facade_fiber.execution,
                &before,
                &after,
                &drops,
            )?)
        };
        Ok(PreparedScopedDeferUnwind {
            activation: *activation,
            owner,
            content: owner_content,
            exit,
            tokens,
            ledger,
            spawn,
            received,
        })
    }

    pub(super) fn commit_scoped_defer_unwind(
        &self,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &mut FiberState,
        batch: &mut super::ProductLineTaskExecutionBatch,
        prepared: PreparedScopedDeferUnwind,
    ) -> BTreeSet<RuntimeLineHandleToken> {
        let PreparedScopedDeferUnwind {
            activation,
            owner,
            content,
            exit,
            tokens,
            ledger,
            spawn,
            received,
        } = prepared;
        debug_assert!(
            received.is_none(),
            "issuer receipt was staged before commit"
        );
        let decision = ledger.decision();
        line.commit_scoped_defer_unwind(ledger);
        let scope = owner
            .active_scope_mut(fiber)
            .expect("checked scoped defer retained its lexical scope");
        scope.defer_exit = Some(exit);
        let deferred = scope
            .defers
            .pop()
            .expect("checked scoped defer retained its owner packet");
        let id = deferred.id;
        let site = deferred.site;
        match decision {
            RuntimeScopedDeferDecision::Skipped => {
                let releasing = tokens
                    .iter()
                    .filter(|token| {
                        line.ledger().lease(token).is_some_and(|lease| {
                            lease.owner() == &RuntimeHandleOwnerSlot::RetiringScopedDefer(id)
                        })
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                if !releasing.is_empty() {
                    scope
                        .defer_releasing
                        .push(crate::awbc::fiber::FiberDeferredRelease {
                            registration: id,
                            site,
                            tokens: releasing,
                        });
                }
            }
            RuntimeScopedDeferDecision::Run => {
                batch.spawn_prepared(
                    self,
                    super::ProductChildFiberOwner::ScopedDeferred {
                        content,
                        activation,
                        owner,
                        registration: id,
                        site,
                    },
                    deferred.captures,
                    spawn.expect("run child was preflighted"),
                );
                scope.defer_inflight = Some(crate::awbc::fiber::FiberDeferredInFlight {
                    registration: id,
                    site,
                });
            }
        }
        tokens
    }

    pub(super) fn take_activation_line_outcomes(
        &self,
        frame: &mut ActiveDialogue,
    ) -> Vec<RuntimeLineHostOutcome> {
        let activating_command = match &frame.phase {
            ProductDialoguePhase::Activating { pending, .. }
            | ProductDialoguePhase::Closing(super::ProductDialogueClosing {
                state: super::ProductDialogueClosingState::Activation { pending, .. },
                ..
            }) => pending.as_ref().map(ProductPendingLineOperation::command),
            _ => None,
        };
        let mut selected_activation_outcome = false;
        let (retained, activation) = std::mem::take(&mut frame.pending_line_outcomes)
            .into_iter()
            .partition(|outcome| {
                if let Some(activating_command) = activating_command {
                    return outcome.command() != activating_command
                        || std::mem::replace(&mut selected_activation_outcome, true);
                }
                self.child_fibers.iter().any(|fiber| {
                    fiber
                        .pending_line_operation
                        .as_ref()
                        .is_some_and(|pending| pending.command() == outcome.command())
                })
            });
        frame.pending_line_outcomes = retained;
        activation
    }

    pub(super) fn execute_child_line_operation(
        &self,
        transaction: &mut ProductDialogueTransaction,
        child: &mut super::ProductChildFiber,
        work: &LineTaskWorkTag,
        observation: VmObservation,
    ) -> Result<(), ProductStepError> {
        let VmObservation::LineOperation {
            cursor,
            dst,
            operation,
            mut args,
        } = observation
        else {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        };
        let activation = *transaction.activation();
        let (frame, line) = transaction.parts_mut();
        match self.execute_product_line_operation(
            ProductLineOperationContext {
                activation,
                content: frame.content,
                elapsed_nanos: frame.elapsed_nanos,
                voice: &mut frame.voice,
                fiber: &mut child.fiber,
                line,
                work: Some(work),
            },
            cursor,
            dst,
            operation,
            &mut args,
            None,
        ) {
            Ok(pending) => {
                child.pending_line_operation = pending;
                Ok(())
            }
            Err(error) => {
                restore_owned_vm_observation(
                    &self.program,
                    &mut child.fiber,
                    VmObservation::LineOperation {
                        cursor,
                        dst,
                        operation,
                        args,
                    },
                );
                Err(error)
            }
        }
    }

    pub(super) fn step_pending_child_line_operation(
        &mut self,
        mut child: super::ProductChildFiber,
        output: &mut crate::step::RuntimeStepOutput,
    ) -> bool {
        let work = match &child.owner {
            super::ProductChildFiberOwner::LineTask { tag, .. } => tag.clone(),
            super::ProductChildFiberOwner::Deferred {
                activation,
                registration,
                ..
            }
            | super::ProductChildFiberOwner::ScopedDeferred {
                activation,
                registration,
                ..
            } => LineTaskWorkTag::activation(*activation, LineTaskWork::Defer(*registration)),
            _ => {
                self.fail_with_error(LineRuntimeError::InvalidActivationOperation.into(), output);
                return true;
            }
        };
        let activation = *work.activation_id();
        let mut transaction = match self.dialogues.begin_transaction(&activation) {
            Ok(transaction) => transaction,
            Err(error) => {
                self.child_fibers.push_back(child);
                self.fail_with_error(error.into(), output);
                return true;
            }
        };
        let command = child
            .pending_line_operation
            .as_ref()
            .expect("observed child operation")
            .command();
        let position = transaction.frame().pending_line_outcome_position(command);
        let Some(position) = position else {
            self.child_fibers.push_back(child);
            if let Err(error) = self.dialogues.restore_transaction(transaction) {
                self.fail_with_error(error.into(), output);
                return true;
            }
            return false;
        };
        let proof = match self.dialogues.inspect_commit(&transaction) {
            Ok(proof) => proof,
            Err(error) => {
                self.child_fibers.push_back(child);
                let error = self
                    .dialogues
                    .restore_transaction(transaction)
                    .err()
                    .unwrap_or(error);
                self.fail_with_error(error.into(), output);
                return true;
            }
        };
        let (frame, line) = transaction.parts_mut();
        let outcome = frame.pending_line_outcomes.remove(position);
        let result = self.resume_line_operation(
            ProductLineOperationContext {
                activation,
                content: frame.content,
                elapsed_nanos: frame.elapsed_nanos,
                voice: &mut frame.voice,
                fiber: &mut child.fiber,
                line,
                work: Some(&work),
            },
            &mut child.pending_line_operation,
            std::slice::from_ref(&outcome),
        );
        self.child_fibers.push_back(child);
        match result {
            Ok(progressed) => {
                let receipt = self.dialogues.commit_prepared(transaction, proof);
                output
                    .requests
                    .line_commands
                    .extend(receipt.into_line().into_commands());
                progressed
            }
            Err(error) => self.begin_product_dialogue_failure(transaction, error, output),
        }
    }

    pub(super) fn resume_pending_line_operation(
        &self,
        transaction: &mut ProductDialogueTransaction,
        outcomes: &[RuntimeLineHostOutcome],
    ) -> Result<bool, ProductStepError> {
        let activation = *transaction.activation();
        let (frame, line) = transaction.parts_mut();
        let (fiber, pending) = match &mut frame.phase {
            ProductDialoguePhase::Activating { fiber, pending }
            | ProductDialoguePhase::Closing(super::ProductDialogueClosing {
                state: super::ProductDialogueClosingState::Activation { fiber, pending },
                ..
            }) => (fiber, pending),
            _ if outcomes.is_empty() => return Ok(false),
            _ => return Err(LineRuntimeError::StaleCommandOutcome.into()),
        };
        self.resume_line_operation(
            ProductLineOperationContext {
                activation,
                content: frame.content,
                elapsed_nanos: frame.elapsed_nanos,
                voice: &mut frame.voice,
                fiber,
                line,
                work: None,
            },
            pending,
            outcomes,
        )
    }

    fn resume_line_operation(
        &self,
        context: ProductLineOperationContext<'_>,
        pending: &mut Option<ProductPendingLineOperation>,
        outcomes: &[RuntimeLineHostOutcome],
    ) -> Result<bool, ProductStepError> {
        let ProductLineOperationContext {
            activation,
            content,
            voice,
            fiber,
            line,
            work,
            ..
        } = context;
        let Some(operation) = pending.as_ref() else {
            return if outcomes.is_empty() {
                Ok(false)
            } else {
                Err(LineRuntimeError::UnknownCommandOutcome.into())
            };
        };
        if outcomes.is_empty() {
            return Ok(false);
        }
        let command = match operation {
            ProductPendingLineOperation::AcquireActor { command, .. }
            | ProductPendingLineOperation::ActorLook { command, .. }
            | ProductPendingLineOperation::StartVoice { command, .. } => command,
        };
        let mut pending_outcome = None;
        let mut unrelated = Vec::new();
        for outcome in outcomes {
            if outcome.command() == command {
                if pending_outcome.replace(outcome).is_some() {
                    return Err(LineRuntimeError::DuplicateCommandOutcome.into());
                }
            } else {
                unrelated.push(outcome.clone());
            }
        }
        let (mut stage, diagnostics) = line.stage_runtime_outcomes(&unrelated)?;
        if let Some(error) = diagnostics.into_iter().next() {
            return Err(error.into());
        }
        let Some(outcome) = pending_outcome else {
            line.commit_runtime_outcomes(stage);
            return Ok(false);
        };
        line.with_staged_outcomes(&stage, |staged| {
            require_pending_command(&activation, staged, command, outcome)
        })?;

        match (operation, outcome) {
            (
                ProductPendingLineOperation::AcquireActor {
                    cursor,
                    destination,
                    command,
                    token,
                    ..
                },
                RuntimeLineHostOutcome::Stage(RuntimeStageCommandOutcome::Acquired {
                    actor, ..
                }),
            ) if actor == token => {
                let result = PreparedProductLineResult::prepare(
                    self.facade_fiber.execution,
                    fiber,
                    *cursor,
                    *destination,
                    work,
                )?;
                stage.consume_issued_command(command)?;
                stage.ledger_mut().set_state(
                    token,
                    RuntimeHandleLeaseState::Allocating,
                    RuntimeHandleLeaseState::Active,
                )?;
                result.transfer_from_line_scope(stage.ledger_mut(), token)?;
                let Some(ProductPendingLineOperation::AcquireActor { value, .. }) = pending.take()
                else {
                    unreachable!("preflight retained the pending AcquireActor owner packet")
                };
                line.commit_runtime_outcomes(stage);
                result.commit(fiber, value);
                Ok(true)
            }
            (
                ProductPendingLineOperation::ActorLook {
                    cursor,
                    destination,
                    token,
                    ..
                },
                RuntimeLineHostOutcome::Stage(RuntimeStageCommandOutcome::Accepted { cue, .. }),
            ) if cue == token => {
                let result = PreparedProductLineResult::prepare(
                    self.facade_fiber.execution,
                    fiber,
                    *cursor,
                    *destination,
                    work,
                )?;
                stage.ledger_mut().set_state(
                    token,
                    RuntimeHandleLeaseState::Pending,
                    RuntimeHandleLeaseState::Running,
                )?;
                result.transfer_from_line_scope(stage.ledger_mut(), token)?;
                let Some(ProductPendingLineOperation::ActorLook { value, .. }) = pending.take()
                else {
                    unreachable!("preflight retained the pending ActorLook owner packet")
                };
                line.commit_runtime_outcomes(stage);
                result.commit(fiber, value);
                Ok(true)
            }
            (
                ProductPendingLineOperation::AcquireActor { command, token, .. },
                RuntimeLineHostOutcome::Stage(RuntimeStageCommandOutcome::Rejected {
                    code, ..
                }),
            ) => {
                stage.consume_issued_command(command)?;
                stage.ledger_mut().set_state(
                    token,
                    RuntimeHandleLeaseState::Allocating,
                    RuntimeHandleLeaseState::Failed,
                )?;
                stage.ledger_mut().set_state(
                    token,
                    RuntimeHandleLeaseState::Failed,
                    RuntimeHandleLeaseState::Released,
                )?;
                line.commit_runtime_outcomes(stage);
                pending.take();
                Err(LineRuntimeError::StageCommandRejected { code: *code }.into())
            }
            (
                ProductPendingLineOperation::ActorLook { command, token, .. },
                RuntimeLineHostOutcome::Stage(RuntimeStageCommandOutcome::Rejected {
                    code, ..
                }),
            ) => {
                stage.consume_issued_command(command)?;
                stage.ledger_mut().set_state(
                    token,
                    RuntimeHandleLeaseState::Pending,
                    RuntimeHandleLeaseState::Failed,
                )?;
                stage.ledger_mut().set_state(
                    token,
                    RuntimeHandleLeaseState::Failed,
                    RuntimeHandleLeaseState::Released,
                )?;
                line.commit_runtime_outcomes(stage);
                pending.take();
                Err(LineRuntimeError::StageCommandRejected { code: *code }.into())
            }
            (
                ProductPendingLineOperation::StartVoice {
                    cursor,
                    destination,
                    command,
                    site,
                },
                RuntimeLineHostOutcome::Voice(RuntimeVoiceCommandOutcome::Started {
                    session, ..
                }),
            ) => {
                let group = self
                    .dialogue_group(content)
                    .ok_or(LineRuntimeError::MissingTaskGroup)?;
                let operation = AwbcLineOperation::VoiceHandle {
                    group,
                    site: *site,
                    result_type: self
                        .program
                        .line_task_groups
                        .get(group.index())
                        .and_then(|group| group.handle_sites.get(site.index()))
                        .map(|site| site.result_type)
                        .ok_or(LineRuntimeError::InvalidHandleSite)?,
                };
                let evidence = product_line_site_evidence(&self.program, group, &operation)?;
                let ordinal = stage.ledger().next_voice_lease_ordinal()?;
                let result = PreparedProductLineResult::prepare(
                    self.facade_fiber.execution,
                    fiber,
                    *cursor,
                    *destination,
                    work,
                )?;
                stage.consume_issued_command(command)?;
                let value = RuntimeValue::Opaque(stage.ledger_mut().issue_exact(
                    &activation,
                    evidence.runtime_site,
                    RuntimeHandleKind::Voice,
                    &evidence.opaque_owner,
                    RuntimeHandleResource::Voice(RuntimeVoiceLease::new(
                        session.clone(),
                        ordinal,
                        true,
                    )),
                    result.owner(),
                )?);
                line.commit_runtime_outcomes(stage);
                *voice = RuntimeDialogueVoiceState::Ready(session.clone());
                pending.take();
                result.commit(fiber, value);
                Ok(true)
            }
            (
                ProductPendingLineOperation::StartVoice { command, .. },
                RuntimeLineHostOutcome::Voice(RuntimeVoiceCommandOutcome::Rejected {
                    failure, ..
                }),
            ) => {
                stage.consume_issued_command(command)?;
                line.commit_runtime_outcomes(stage);
                *voice = RuntimeDialogueVoiceState::Failed(failure.clone());
                pending.take();
                Err(LineRuntimeError::VoiceStartRejected {
                    failure: failure.clone(),
                }
                .into())
            }
            _ => Err(LineRuntimeError::StageOutcomeMismatch.into()),
        }
    }

    fn commit_product_dialogue_result(
        &self,
        activation: &DialogueActivationId,
        frame: &mut ActiveDialogue,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        fiber: &mut FiberState,
        cursor: FiberCursor,
        _source_register: crate::awbc::schema::AwbcRegisterId,
        source: &mut Option<RuntimeValue>,
        reconciliation: Option<PreparedActivationFiberReconciliation>,
    ) -> Result<ProductActivationProgress, ProductStepError> {
        let Some(reconciliation) = reconciliation else {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        };
        let PreparedActivationFiberReconciliation {
            mut ledger,
            commands,
            received_handles: _,
        } = reconciliation;
        let source_value = source
            .as_ref()
            .ok_or(LineRuntimeError::InvalidActivationOperation)?;
        let group_id = self
            .dialogue_group(frame.content)
            .ok_or(LineRuntimeError::MissingTaskGroup)?;
        let group = self
            .program
            .line_task_groups
            .get(group_id.index())
            .ok_or(LineRuntimeError::UnknownTaskGroup)?;
        if group.result_type != frame.result.ty
            || !runtime_value_matches_type(&self.program, source_value, group.result_type, 0)
        {
            return Err(LineRuntimeError::ResultPatternOrTypeMismatch.into());
        }
        if !matches!(line.result(), RuntimeDialogueResultState::Uncommitted) {
            return Err(LineRuntimeError::ResultAlreadyCommitted.into());
        }
        let yielded = fiber.validate_yielded_instruction(cursor)?;
        let expected = RuntimeHandleOwnerSlot::ActivationLocal(
            RuntimeOwnedSlotId::AwbcDialogueResultObservation {
                execution: self.facade_fiber.execution,
                fiber: fiber.instance,
                frame: fiber.active_frame()?.instance,
                site: cursor,
            },
        );
        for handle in unique_line_handles(source_value)?
            .into_iter()
            .filter(|handle| handle.token().activation() == activation)
        {
            let lease = ledger
                .lease(handle.token())
                .ok_or(LineRuntimeError::UnknownHandle)?;
            if lease.owner() != &expected || lease.resource().kind() != handle.kind() {
                return Err(LineRuntimeError::WrongOwner.into());
            }
            ledger.transfer(
                handle.token(),
                &expected,
                RuntimeHandleOwnerSlot::DialogueResult(handle.path().clone()),
            )?;
        }
        if let Some(commands) = commands {
            line.record_commands_prepared(commands);
        }
        line.commit_ledger(ledger);
        line.commit_result(
            group.result_type,
            source
                .take()
                .expect("preflighted result observation retains its value"),
        )
        .expect("result was preflighted as uncommitted");
        fiber.commit_yielded_instruction_prepared(yielded);
        Ok(ProductActivationProgress {
            trap: None,
            progressed: true,
            executed_ops: 1,
            presented: None,
            reducer: LineTaskActivation::default(),
            pure_stats: None,
            execution: None,
            host_call: None,
            host_result_take: None,
        })
    }

    fn resume_activation_out(
        &mut self,
        transaction: &mut ProductDialogueTransaction,
    ) -> Result<ProductActivationProgress, ProductStepError> {
        let activation = transaction.activation().clone();
        let (frame, line) = transaction.parts_mut();
        let owner_content = frame.content;
        let fiber = match &mut frame.phase {
            ProductDialoguePhase::Activating {
                fiber,
                pending: None,
            } => fiber,
            _ => return Err(LineRuntimeError::InvalidActivationOperation.into()),
        };
        if fiber.has_inflight_defer() {
            return Ok(ProductActivationProgress {
                trap: None,
                progressed: false,
                executed_ops: 0,
                presented: None,
                reducer: LineTaskActivation::default(),
                pure_stats: None,
                execution: None,
                host_call: None,
                host_result_take: None,
            });
        }
        if let Some(scope) = fiber.active_frame()?.scopes.last() {
            let scope_id = scope.id;
            let before_owners = activation_fiber_handle_owners(
                self.facade_fiber.execution,
                &activation,
                fiber,
                line,
            )?;
            if !scope.deferred.defers.is_empty() {
                let mut batch = empty_activation_batch(self);
                let cursor = fiber.cursor;
                let received = self.prepare_scoped_defer_unwind(
                    &activation,
                    owner_content,
                    line,
                    fiber,
                    cursor,
                    Some(scope_id),
                    crate::line_task::ScopeExit::Completed,
                    &mut batch,
                )?;
                transaction.stage_received_handles(received);
                return Ok(ProductActivationProgress {
                    trap: None,
                    progressed: true,
                    executed_ops: 1,
                    presented: None,
                    reducer: LineTaskActivation::default(),
                    pure_stats: Some(self.compact_pure_stats),
                    execution: Some(batch),
                    host_call: None,
                    host_result_take: None,
                });
            }
            if !scope.deferred.defer_releasing.is_empty() {
                return Err(LineRuntimeError::InvalidDeferredTransition.into());
            }

            let (cleanups, failure) = fiber.pop_exiting_scope(&self.program, Some(scope_id))?;
            let mut batch = empty_activation_batch(self);
            for cleanup in cleanups.into_iter().rev() {
                batch.observations.push(VmObservation::Effect {
                    effect: cleanup.effect,
                    args: cleanup.args,
                });
            }
            let received = self.reconcile_activation_fiber_ownership(
                &activation,
                line,
                &before_owners,
                fiber,
                None,
                &crate::line_task::RuntimeHandleDropAuthorization::at_boundary(Some(
                    crate::effect::RuntimeDropPolicy::Default,
                )),
                &BTreeSet::new(),
            )?;
            transaction.stage_received_handles(received);
            if let Some(trap) = failure {
                return Err(ProductStepError::ActivationTrap(trap));
            }
            return Ok(ProductActivationProgress {
                trap: None,
                progressed: true,
                executed_ops: 1,
                presented: None,
                reducer: LineTaskActivation::default(),
                pure_stats: Some(self.compact_pure_stats),
                execution: (!batch.observations.is_empty()).then_some(batch),
                host_call: None,
                host_result_take: None,
            });
        }

        self.start_product_dialogue_after_activation(&activation, frame, line)
    }

    pub(super) fn unwind_abandoned_activation_scope(
        &self,
        transaction: &mut ProductDialogueTransaction,
        batch: &mut super::ProductLineTaskExecutionBatch,
        exit: crate::line_task::ScopeExit,
    ) -> Result<(bool, Option<crate::awbc::fiber::FiberTrap>), ProductStepError> {
        let activation = transaction.activation().clone();
        let (frame, line) = transaction.parts_mut();
        let owner_content = frame.content;
        let fiber = match &mut frame.phase {
            ProductDialoguePhase::Closing(super::ProductDialogueClosing {
                state: super::ProductDialogueClosingState::Activation { fiber, .. },
                ..
            }) => fiber,
            ProductDialoguePhase::Activating { .. }
            | ProductDialoguePhase::Reducing { .. }
            | ProductDialoguePhase::Publishing { .. }
            | ProductDialoguePhase::Transitioning
            | ProductDialoguePhase::Closing(super::ProductDialogueClosing {
                state: super::ProductDialogueClosingState::LineTask { .. },
                ..
            }) => return Ok((false, None)),
        };
        let Some(scope) = fiber.active_frame()?.scopes.last() else {
            return Ok((false, None));
        };
        let scope_id = scope.id;
        let before_owners =
            activation_fiber_handle_owners(self.facade_fiber.execution, &activation, fiber, line)?;
        if scope.deferred.defer_inflight.is_some() {
            return Ok((true, None));
        }
        if !scope.deferred.defers.is_empty() {
            let exit = scope.deferred.defer_exit.unwrap_or(exit);
            let cursor = fiber.cursor;
            let received = self.prepare_scoped_defer_unwind(
                &activation,
                owner_content,
                line,
                fiber,
                cursor,
                Some(scope_id),
                exit,
                batch,
            )?;
            transaction.stage_received_handles(received);
            return Ok((true, None));
        }
        if !scope.deferred.defer_releasing.is_empty() {
            if line.has_pending_commands() {
                return Ok((true, None));
            }
            return Err(LineRuntimeError::InvalidDeferredTransition.into());
        }
        let (cleanups, failure) = fiber.pop_exiting_scope(&self.program, Some(scope_id))?;
        for cleanup in cleanups.into_iter().rev() {
            batch.observations.push(VmObservation::Effect {
                effect: cleanup.effect,
                args: cleanup.args,
            });
        }
        let received = self.reconcile_activation_fiber_ownership(
            &activation,
            line,
            &before_owners,
            fiber,
            None,
            &crate::line_task::RuntimeHandleDropAuthorization::at_boundary(Some(
                crate::effect::RuntimeDropPolicy::Default,
            )),
            &BTreeSet::new(),
        )?;
        transaction.stage_received_handles(received);
        Ok((true, failure))
    }

    fn start_product_dialogue_after_activation(
        &mut self,
        activation: &DialogueActivationId,
        frame: &mut ActiveDialogue,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
    ) -> Result<ProductActivationProgress, ProductStepError> {
        let group_id = self
            .dialogue_group(frame.content)
            .ok_or(LineRuntimeError::MissingTaskGroup)?;
        let group = self
            .program
            .line_task_groups
            .get(group_id.index())
            .ok_or(LineRuntimeError::UnknownTaskGroup)?;
        let view = AwbcLineTaskPlanView::new(&self.program, group)
            .ok_or(LineRuntimeError::UnknownTaskGroup)?;
        match line.result() {
            RuntimeDialogueResultState::Committed { ty, value } => {
                if *ty != group.result_type
                    || *ty != frame.result.ty
                    || !runtime_value_matches_type(&self.program, value, *ty, 0)
                {
                    return Err(LineRuntimeError::ResultPatternOrTypeMismatch.into());
                }
            }
            RuntimeDialogueResultState::Uncommitted => {
                if group.result_type != frame.result.ty {
                    return Err(LineRuntimeError::ResultPatternOrTypeMismatch.into());
                }
                if !view.has_mark_result_selector() {
                    return Err(LineRuntimeError::ResultNotCommitted.into());
                }
            }
            RuntimeDialogueResultState::Selected { .. }
            | RuntimeDialogueResultState::Publishing { .. }
            | RuntimeDialogueResultState::Published
            | RuntimeDialogueResultState::Abandoned => {
                return Err(LineRuntimeError::ResultNotCommitted.into());
            }
        }
        if line.start_automatic_voice(activation, &mut frame.voice)? {
            return Ok(ProductActivationProgress {
                trap: None,
                progressed: true,
                executed_ops: 1,
                presented: None,
                reducer: LineTaskActivation::default(),
                pure_stats: None,
                execution: None,
                host_call: None,
                host_result_take: None,
            });
        }
        let mut line_task = LineTaskLiveState::new(&view, activation.clone());
        let elapsed = LogicalDuration::from_nanos(frame.elapsed_nanos);
        line.advance_schedules(elapsed, &mut line_task)?;
        let reducer = progress_live_line_task_group(
            &view,
            elapsed,
            LineTaskReadyEvents::new(&BTreeSet::new()),
            &mut line_task,
        )?;
        let exports = match &frame.phase {
            ProductDialoguePhase::Activating {
                fiber,
                pending: None,
            } => group
                .shared_inputs
                .iter()
                .map(|export| {
                    let value = fiber.active_frame()?.register(export.register)?;
                    if !value.ownership().permits_copy() {
                        return Err(LineRuntimeError::AffineGroupCapture.into());
                    }
                    if !runtime_value_matches_type(&self.program, value, export.ty, 0) {
                        return Err(LineRuntimeError::InvalidScheduledCaptureGraph.into());
                    }
                    Ok(value.clone())
                })
                .collect::<Result<Vec<_>, ProductStepError>>()?,
            _ => return Err(LineRuntimeError::InvalidActivationOperation.into()),
        };
        if frame.activation_fiber().is_some_and(|fiber| {
            fiber.presentation_scope_bindings().next().is_some()
                && !fiber.retains_line_presentation_root()
        }) {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        }
        let event = build_dialogue_line_event(
            &self.program,
            *activation,
            &frame.line,
            frame.content,
            &frame.target,
            &frame.values,
        )?;
        let ProductDialoguePhase::Activating {
            fiber,
            pending: None,
        } = &mut frame.phase
        else {
            unreachable!("the original activation supplied the line's inputs");
        };
        let sources = fiber
            .presentation_unwind_scopes_mut()
            .map_err(crate::awbc::vm::VmError::from)?;
        if !sources.is_empty() {
            let program = crate::task::RuntimeProgramOwner::Awbc(self.program.program_arc());
            let destination =
                ActiveDialogue::line_presentation_target(*activation, &mut frame.presentation_root)
                    .map_err(crate::awbc::vm::VmError::from)?;
            self.presentation
                .as_mut()
                .ok_or(crate::presentation::RuntimePresentationError::MissingLedger)
                .and_then(|banks| banks.transfer_scope_contour(&program, sources, destination))
                .map_err(crate::awbc::vm::VmError::from)?;
        }
        frame.task_inputs = exports.into_boxed_slice();
        frame.phase = ProductDialoguePhase::Reducing { line_task };
        Ok(ProductActivationProgress {
            trap: None,
            progressed: true,
            executed_ops: 1,
            presented: Some(event),
            reducer,
            pure_stats: None,
            execution: None,
            host_call: None,
            host_result_take: None,
        })
    }

    fn reconcile_activation_fiber_ownership(
        &self,
        activation: &DialogueActivationId,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        before: &BTreeMap<RuntimeLineHandleToken, RuntimeHandleOwnerSlot>,
        fiber: &FiberState,
        observation: Option<&VmObservation>,
        drops: &crate::line_task::RuntimeHandleDropAuthorization,
        deferred_tokens: &BTreeSet<crate::runtime_id::RuntimeLineHandleToken>,
    ) -> Result<Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>, ProductStepError>
    {
        let prepared = self.inspect_activation_fiber_reconciliation(
            activation,
            line,
            before,
            fiber,
            observation,
            None,
            drops,
            deferred_tokens,
            None,
        )?;
        Ok(Self::commit_activation_fiber_reconciliation(line, prepared))
    }

    fn commit_activation_fiber_reconciliation(
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        prepared: PreparedActivationFiberReconciliation,
    ) -> Option<crate::line_task::PreparedRuntimeParentFiberReconciliation> {
        if let Some(commands) = prepared.commands {
            line.record_commands_prepared(commands);
        }
        line.commit_ledger(prepared.ledger);
        prepared.received_handles
    }

    fn inspect_activation_fiber_reconciliation(
        &self,
        activation: &DialogueActivationId,
        line: &mut RuntimeDialogueActivationState<AwbcTypeId>,
        before: &BTreeMap<RuntimeLineHandleToken, RuntimeHandleOwnerSlot>,
        fiber: &FiberState,
        observation: Option<&VmObservation>,
        effect_observations: Option<(
            FiberCursor,
            crate::runtime_id::RuntimeFrameInstanceId,
            &[VmObservation],
        )>,
        drops: &crate::line_task::RuntimeHandleDropAuthorization,
        deferred_tokens: &BTreeSet<crate::runtime_id::RuntimeLineHandleToken>,
        registry_change: Option<&crate::effect::RuntimeRegistryLineChange<'_>>,
    ) -> Result<PreparedActivationFiberReconciliation, ProductStepError> {
        let mut after =
            activation_fiber_handle_owners(self.facade_fiber.execution, activation, fiber, line)?;
        if let Some(VmObservation::LineOperation { cursor, args, .. }) = observation {
            let frame = fiber.active_frame()?.instance;
            for (ordinal, argument) in args.iter().enumerate() {
                let VmLineOperationArgument::OwnedValue { value, .. } = argument else {
                    continue;
                };
                let owner = RuntimeHandleOwnerSlot::ActivationLocal(
                    RuntimeOwnedSlotId::AwbcLineObservationArg {
                        execution: self.facade_fiber.execution,
                        fiber: fiber.instance,
                        frame,
                        site: *cursor,
                        ordinal: u32::try_from(ordinal)
                            .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?,
                    },
                );
                for handle in unique_line_handles(value)? {
                    if handle.token().activation() != activation
                        || after
                            .insert(handle.token().clone(), owner.clone())
                            .is_some()
                    {
                        return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                    }
                }
            }
        }
        let result_handles =
            if let Some(VmObservation::DialogueResult { cursor, source, .. }) = observation {
                let owner = RuntimeHandleOwnerSlot::ActivationLocal(
                    RuntimeOwnedSlotId::AwbcDialogueResultObservation {
                        execution: self.facade_fiber.execution,
                        fiber: fiber.instance,
                        frame: fiber.active_frame()?.instance,
                        site: *cursor,
                    },
                );
                let handles = unique_line_handles(source)?;
                for handle in handles
                    .iter()
                    .filter(|handle| handle.token().activation() == activation)
                {
                    if after
                        .insert(handle.token().clone(), owner.clone())
                        .is_some()
                    {
                        return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                    }
                }
                Some(handles)
            } else {
                None
            };
        let mut effect_handles = Vec::new();
        if let Some((site, frame, effects)) = effect_observations {
            for (effect_ordinal, observation) in effects.iter().enumerate() {
                let VmObservation::Effect { args, .. } = observation else {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                };
                let effect_ordinal = u32::try_from(effect_ordinal)
                    .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
                for (arg_ordinal, value) in args.iter().enumerate() {
                    let arg_ordinal = u32::try_from(arg_ordinal)
                        .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
                    let owner = RuntimeHandleOwnerSlot::ActivationLocal(
                        RuntimeOwnedSlotId::AwbcEffectObservationArg {
                            execution: self.facade_fiber.execution,
                            fiber: fiber.instance,
                            frame,
                            site,
                            effect_ordinal,
                            arg_ordinal,
                        },
                    );
                    for handle in unique_line_handles(value)? {
                        if handle.token().activation() != activation
                            || after
                                .insert(handle.token().clone(), owner.clone())
                                .is_some()
                        {
                            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                        }
                        effect_handles.push((handle.token().clone(), owner.clone()));
                    }
                }
            }
        }
        let (mut registry_before, mut registry_drops);
        let (before, drops) = if let Some(change) = registry_change {
            registry_before = before.clone();
            registry_drops = drops.clone();
            change.merge_receiver_custody(
                *activation,
                &mut registry_before,
                &mut after,
                &mut registry_drops,
                |handle, source| {
                    self.dialogues.validate_registry_handle(
                        activation,
                        line.ledger(),
                        handle,
                        source,
                    )
                },
            )?;
            (&registry_before, &registry_drops)
        } else {
            (before, drops)
        };
        drops.validate_removed(
            |token| before.contains_key(token),
            |token| after.contains_key(token),
        )?;
        let received_handles = self.dialogues.inspect_received_fiber_reconciliation(
            self.facade_fiber.execution,
            before,
            &after,
            drops,
            result_handles
                .as_deref()
                .map(|handles| (activation, handles)),
        )?;
        let mut ledger = line.ledger().clone();
        let mut commands = RuntimeCommandQueue::new(activation.clone(), line.command_sequence());
        let mut emitted_command = false;
        let tokens = before
            .keys()
            .chain(after.keys())
            .filter(|token| token.activation() == activation)
            .cloned()
            .collect::<BTreeSet<_>>();
        for token in tokens {
            match (before.get(&token), after.get(&token)) {
                (Some(source), Some(destination)) if source != destination => {
                    ledger.transfer(&token, source, destination.clone())?;
                }
                (Some(source), None) => {
                    if deferred_tokens.contains(&token) {
                        ledger.transfer(&token, source, RuntimeHandleOwnerSlot::LineScope)?;
                        continue;
                    }
                    let policy = drops
                        .policy_for(&token)
                        .ok_or(LineRuntimeError::UnjournaledHandleDrop)?;
                    let before_sequence = commands.next_sequence();
                    ledger.drop_owned_with_policy(&token, source, policy, &mut commands)?;
                    emitted_command |= commands.next_sequence() != before_sequence;
                }
                (None, Some(_)) => return Err(LineRuntimeError::UnknownHandle.into()),
                (Some(_), Some(_)) | (None, None) => {}
            }
        }
        for (token, owner) in effect_handles {
            let before_sequence = commands.next_sequence();
            ledger.drop_owned_with_policy(
                &token,
                &owner,
                crate::effect::RuntimeDropPolicy::Default,
                &mut commands,
            )?;
            emitted_command |= commands.next_sequence() != before_sequence;
        }
        let commands = emitted_command
            .then(|| line.inspect_record_commands(activation, &commands))
            .transpose()?;
        Ok(PreparedActivationFiberReconciliation {
            ledger,
            commands,
            received_handles,
        })
    }
}

impl super::ProductLineTaskExecutionBatch {
    pub(super) fn prepare_spawn(
        &self,
        executor: &super::AwbcProductStepExecutor,
        function: crate::awbc::schema::AwbcFunctionId,
        bank: crate::runtime_id::RuntimePresentationBankId,
        args: &[RuntimeValue],
    ) -> Result<PreparedLineChildSpawn, ProductStepError> {
        self.prepare_spawn_with_admission(executor, function, bank, args, |_, _| Ok(()))
    }

    pub(super) fn prepare_spawn_with_admission(
        &self,
        executor: &super::AwbcProductStepExecutor,
        function: crate::awbc::schema::AwbcFunctionId,
        bank: crate::runtime_id::RuntimePresentationBankId,
        args: &[RuntimeValue],
        admit: impl FnOnce(
            crate::runtime_id::RuntimeFiberInstanceId,
            &crate::awbc::fiber::PreparedFunctionInputBinding,
        ) -> Result<(), ProductStepError>,
    ) -> Result<PreparedLineChildSpawn, ProductStepError> {
        let next_generation = self
            .next_generation
            .checked_add(1)
            .ok_or(ProductStepError::ChildGenerationOverflow)?;
        let mut next_fiber_instance = self.next_fiber_instance;
        let fiber_instance = next_fiber_instance
            .take_next(crate::runtime_id::RuntimeIdNamespace::FiberInstance)
            .map(crate::runtime_id::RuntimeFiberInstanceId::from_allocated)?;
        let inputs = crate::awbc::fiber::validate_function_argument_values(
            &executor.program,
            function,
            args,
        )
        .map_err(|error| ProductStepError::Type(error.to_string()))?;
        admit(fiber_instance, &inputs)?;
        Ok(PreparedLineChildSpawn {
            child_generation: self.next_generation,
            next_generation,
            next_fiber_instance,
            fiber: inputs.prepare_fiber(
                &executor.program,
                crate::awbc::fiber::AwbcFiberRoot::Function(function),
                crate::awbc::fiber::FiberCreationContext::new(
                    fiber_instance,
                    self.next_generation,
                    executor.fiber.budget.quantum.max(1),
                    bank,
                ),
            ),
        })
    }

    pub(super) fn spawn_prepared(
        &mut self,
        executor: &super::AwbcProductStepExecutor,
        owner: super::ProductChildFiberOwner,
        args: Vec<RuntimeValue>,
        prepared: PreparedLineChildSpawn,
    ) {
        let child = prepared.fiber.commit(args);
        self.next_generation = prepared.next_generation;
        self.next_fiber_instance = prepared.next_fiber_instance;
        self.child_fibers.push_back(super::ProductChildFiber {
            owner,
            fiber: child,
            runtime_generation: executor.runtime_generation,
            pending_host_call: None,
            pending_line_operation: None,
        });
    }
}

fn product_line_site_evidence(
    program: &crate::awbc::schema::AwbcProgram,
    group_id: AwbcLineTaskGroupId,
    operation: &AwbcLineOperation,
) -> Result<ProductLineSiteEvidence, ProductStepError> {
    let group = program
        .line_task_groups
        .get(group_id.index())
        .ok_or(LineRuntimeError::UnknownTaskGroup)?;
    let site_id = operation.site();
    let site = group
        .handle_sites
        .get(site_id.index())
        .cloned()
        .ok_or(LineRuntimeError::InvalidHandleSite)?;
    if site.result_type != operation.result_type() {
        return Err(LineRuntimeError::InvalidHandleSite.into());
    }
    let ty = program
        .runtime_types
        .get(site.result_type.index())
        .ok_or(LineRuntimeError::WrongOpaqueProducer)?;
    let AwbcRuntimeTypeShape::Opaque {
        producer,
        admission,
        value_class,
        persistence,
        ..
    } = ty.shape()
    else {
        return Err(LineRuntimeError::WrongOpaqueProducer.into());
    };
    if *admission != RuntimeOpaqueTypeAdmission::ExactIdentity {
        return Err(LineRuntimeError::WrongOpaqueProducer.into());
    }
    let producer = program
        .strings
        .get(producer.index())
        .ok_or(LineRuntimeError::WrongOpaqueProducer)?;
    let producer = RuntimeOpaqueTypeProducerId::try_new(producer.clone())
        .map_err(|_| LineRuntimeError::WrongOpaqueProducer)?;
    Ok(ProductLineSiteEvidence {
        runtime_site: RuntimeLineHandleSiteId::from_zero_based(site_id.0),
        site,
        opaque_owner: RuntimeOpaqueTypeOwner::with_admission(
            producer,
            ty.semantic_identity(),
            *admission,
            *value_class,
            *persistence,
        ),
    })
}

fn operation_id_to_site(
    program: &crate::awbc::schema::AwbcProgram,
    operation: crate::awbc::schema::AwbcLineOperationId,
) -> Result<crate::awbc::schema::AwbcLineHandleSiteId, ProductStepError> {
    program
        .line_operations
        .get(operation.index())
        .map(AwbcLineOperation::site)
        .ok_or_else(|| LineRuntimeError::InvalidActivationOperation.into())
}

fn activation_register_owner(
    execution: crate::runtime_id::ExecutionInstanceId,
    fiber: &FiberState,
    register: crate::awbc::schema::AwbcRegisterId,
) -> Result<RuntimeOwnedSlotId, ProductStepError> {
    let frame = fiber
        .active_frame()
        .map_err(|error| ProductStepError::Internal(error.to_string()))?;
    Ok(RuntimeOwnedSlotId::AwbcRegister {
        execution,
        fiber: fiber.instance,
        frame: frame.instance,
        register,
    })
}

fn awbc_formatter_handle_owners<V: RuntimeStoredValue, O, N, B, R, G>(
    execution: crate::runtime_id::ExecutionInstanceId,
    fiber: &FiberState<V, O, N, B, R, G>,
) -> Result<BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId>, ProductStepError> {
    let mut owners = BTreeMap::new();
    fiber.visit_formatter_operand_values(
        |value_frame, site, ordinal, value| -> Result<(), ProductStepError> {
            let ordinal =
                u32::try_from(ordinal).map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
            let owner = RuntimeOwnedSlotId::AwbcFormatOperand {
                execution,
                fiber: fiber.instance,
                frame: value_frame,
                site,
                ordinal,
            };
            for handle in unique_line_handles_in_view(value.borrowed_view())? {
                if owners.insert(handle.token().clone(), owner).is_some() {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                }
            }
            Ok(())
        },
    )?;
    Ok(owners)
}

pub(super) fn settle_scoped_defer_releases(
    transaction: &mut ProductDialogueTransaction,
    children: &mut VecDeque<super::ProductChildFiber>,
) {
    let activation = *transaction.activation();
    let (frame, line) = transaction.parts_mut();
    let ledger = line.ledger();
    if let Some(fiber) = frame.activation_fiber_mut() {
        settle_fiber_scoped_defer_releases(fiber, ledger);
    }
    for child in children {
        if child.owner.line_activation() == Some(activation) {
            settle_fiber_scoped_defer_releases(&mut child.fiber, ledger);
        }
    }
}

fn settle_fiber_scoped_defer_releases(fiber: &mut FiberState, ledger: &RuntimeLineHandleLedger) {
    for (_, scope) in fiber
        .frames
        .iter_mut()
        .flat_map(|frame| frame.deferred_scopes_mut())
    {
        scope.defer_releasing.retain_mut(|release| {
            release.tokens.retain(|token| {
                ledger.lease(token).is_some_and(|lease| {
                    lease.owner()
                        == &RuntimeHandleOwnerSlot::RetiringScopedDefer(release.registration)
                })
            });
            !release.tokens.is_empty()
        });
    }
}

pub(super) fn empty_activation_batch(
    executor: &super::AwbcProductStepExecutor,
) -> super::ProductLineTaskExecutionBatch {
    super::ProductLineTaskExecutionBatch {
        child_fibers: VecDeque::new(),
        existing_child_actions: BTreeMap::new(),
        line_task_activations: Vec::new(),
        line_task_baseline: None,
        line_task_reserved_runs: Vec::new(),
        dialogue_effect_callback_activations: executor.dialogue_effect_callback_activations.clone(),
        next_generation: executor.next_generation,
        next_fiber_instance: executor.next_fiber_instance,
        observations: Vec::new(),
        pure_stats: None,
    }
}

fn restore_observed_operands(
    program: &crate::awbc::schema::AwbcProgram,
    fiber: &mut FiberState,
    cursor: FiberCursor,
    operands: Vec<(crate::awbc::schema::AwbcRegisterId, RuntimeValue)>,
) {
    if operands.is_empty() {
        return;
    }
    let borrowed = operands
        .iter()
        .map(|(register, value)| (*register, value))
        .collect::<Vec<_>>();
    let prepared = fiber
        .inspect_yielded_operand_restore(program, cursor, &borrowed)
        .expect("VM yielded observation retains its exact vacant operand registers");
    fiber.restore_yielded_operands_prepared(program, prepared, operands);
}

pub(super) fn restore_owned_vm_observation(
    program: &crate::awbc::schema::AwbcProgram,
    fiber: &mut FiberState,
    observation: VmObservation,
) {
    match observation {
        VmObservation::LineOperation { cursor, args, .. } => {
            let operands = args
                .into_iter()
                .filter_map(|argument| match argument {
                    VmLineOperationArgument::OwnedValue { register, value } => {
                        Some((register, value))
                    }
                    VmLineOperationArgument::BorrowedRegister(_) => None,
                })
                .collect();
            restore_observed_operands(program, fiber, cursor, operands);
        }
        VmObservation::DialogueResult {
            cursor,
            source_register,
            source,
        } => restore_observed_operands(program, fiber, cursor, vec![(source_register, source)]),
        _ => {}
    }
}

pub(super) fn inspect_child_line_operation_operands(
    observation: &VmObservation,
    before: &BTreeSet<RuntimeLineHandleToken>,
    after: &BTreeSet<RuntimeLineHandleToken>,
) -> Result<(), ProductStepError> {
    let VmObservation::LineOperation { args, .. } = observation else {
        return Err(LineRuntimeError::InvalidActivationOperation.into());
    };
    let mut transferred = BTreeSet::new();
    for argument in args {
        if let VmLineOperationArgument::OwnedValue { value, .. } = argument {
            for handle in unique_line_handles(value)? {
                if !transferred.insert(handle.token().clone()) {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                }
            }
        }
    }
    if !after.is_subset(before) || !before.difference(after).eq(transferred.iter()) {
        return Err(LineRuntimeError::InvalidScheduledCaptureOwner.into());
    }
    Ok(())
}

fn activation_fiber_handle_owners(
    execution: crate::runtime_id::ExecutionInstanceId,
    activation: &DialogueActivationId,
    fiber: &FiberState,
    line: &RuntimeDialogueActivationState<AwbcTypeId>,
) -> Result<BTreeMap<RuntimeLineHandleToken, RuntimeHandleOwnerSlot>, ProductStepError> {
    let mut owners = physical_fiber_line_handle_slots(execution, fiber)?
        .into_iter()
        .map(|(token, slot)| {
            let owner = match slot {
                RuntimeOwnedSlotId::AwbcDeferCapture { registration, .. }
                    if token.activation() == activation =>
                {
                    RuntimeHandleOwnerSlot::ScopedDefer(registration)
                }
                _ => RuntimeHandleOwnerSlot::in_dialogue_fiber(execution, activation, &token, slot),
            };
            (token, owner)
        })
        .collect::<BTreeMap<_, _>>();
    for (token, slot) in line.received_defer_slots(execution, activation)? {
        if owners
            .insert(token, RuntimeHandleOwnerSlot::parent_fiber(execution, slot))
            .is_some()
        {
            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
        }
    }
    Ok(owners)
}

/// The same physical slots back live reconciliation and inert admission.
pub(super) fn physical_fiber_line_handle_slots<
    V: RuntimeStoredValue,
    O: RuntimeStoredValue,
    N,
    B,
    R,
    G,
>(
    execution: crate::runtime_id::ExecutionInstanceId,
    fiber: &FiberState<V, O, N, B, R, G>,
) -> Result<BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId>, ProductStepError> {
    let mut owners = awbc_formatter_handle_owners(execution, fiber)?;
    for frame in fiber.retained_frames() {
        for (index, value) in frame
            .registers
            .iter()
            .enumerate()
            .flat_map(|(index, storage)| storage.values().map(move |value| (index, value)))
        {
            let register = u32::try_from(index)
                .map(crate::awbc::schema::AwbcRegisterId)
                .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
            let owner = RuntimeOwnedSlotId::AwbcRegister {
                execution,
                fiber: fiber.instance,
                frame: frame.instance,
                register,
            };
            for handle in unique_line_handles_in_view(value.borrowed_view())? {
                if owners.insert(handle.token().clone(), owner).is_some() {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                }
            }
        }
        for (token, owner) in awbc_cleanup_handle_owners(execution, fiber.instance, frame)? {
            if owners.insert(token, owner).is_some() {
                return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
            }
        }
        for (scope, deferred) in frame.deferred_scopes() {
            for packet in &deferred.defers {
                for (ordinal, capture) in packet.captures.iter().enumerate() {
                    let owner = RuntimeOwnedSlotId::AwbcDeferCapture {
                        execution,
                        fiber: fiber.instance,
                        frame: frame.instance,
                        scope,
                        registration: packet.id,
                        ordinal: u32::try_from(ordinal)
                            .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?,
                    };
                    for handle in unique_line_handles_in_view(capture.borrowed_view())? {
                        if owners.insert(handle.token().clone(), owner).is_some() {
                            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                        }
                    }
                }
            }
        }
    }
    if let Some(crate::awbc::fiber::FiberSuspension {
        reason:
            crate::awbc::fiber::FiberSuspensionReason::Dialogue {
                target,
                content,
                values,
                effects,
                line_task_captures,
                ..
            },
        ..
    }) = &fiber.suspension
    {
        use crate::value::ownership::RuntimeDialogueOperand;
        let frame = fiber.active_frame()?.instance;
        let mut insert =
            |operand, value: crate::value::RuntimeValueView<'_>| -> Result<(), ProductStepError> {
                let owner = RuntimeOwnedSlotId::AwbcDialogueOperand {
                    execution,
                    fiber: fiber.instance,
                    frame,
                    content: *content,
                    operand,
                };
                for handle in unique_line_handles_in_view(value)? {
                    if owners.insert(handle.token().clone(), owner).is_some() {
                        return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
                    }
                }
                Ok(())
            };
        insert(RuntimeDialogueOperand::Target, target.borrowed_view())?;
        for binding in values.iter() {
            insert(
                RuntimeDialogueOperand::Value { slot: binding.slot },
                binding.value.borrowed_view(),
            )?;
        }
        for effect in effects.iter() {
            for (ordinal, value) in effect.captures.iter().enumerate() {
                insert(
                    RuntimeDialogueOperand::EffectCapture {
                        site: effect.site,
                        ordinal: u32::try_from(ordinal)
                            .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?,
                    },
                    value.borrowed_view(),
                )?;
            }
        }
        for (ordinal, value) in line_task_captures.iter().enumerate() {
            insert(
                RuntimeDialogueOperand::InitialInput {
                    ordinal: u32::try_from(ordinal)
                        .map_err(|_| LineRuntimeError::OwnedSlotOverflow)?,
                },
                value.borrowed_view(),
            )?;
        }
    }
    Ok(owners)
}

pub(super) fn product_fiber_handle_owners<
    V: RuntimeStoredValue,
    O: RuntimeStoredValue,
    N,
    B,
    R,
    G,
>(
    execution: crate::runtime_id::ExecutionInstanceId,
    fiber: &FiberState<V, O, N, B, R, G>,
) -> Result<BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId>, ProductStepError> {
    let mut owners = physical_fiber_line_handle_slots(execution, fiber)?;
    if let Some(FiberTerminalValue::Returned(Some(value))) = &fiber.terminal
        && matches!(fiber.root, crate::awbc::fiber::AwbcFiberRoot::Program(_))
    {
        let owner = RuntimeOwnedSlotId::ProgramResult {
            execution,
            fiber: crate::runtime_id::RuntimePersistentFiberId::from_allocated(
                fiber.instance.get().get(),
            ),
        };
        for handle in unique_line_handles_in_view(value.borrowed_view())? {
            if owners.insert(handle.token().clone(), owner).is_some() {
                return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
            }
        }
    }
    for (token, owner) in awbc_await_many_handle_owners(execution, fiber)? {
        if owners.insert(token, owner).is_some() {
            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
        }
    }
    Ok(owners)
}

/// Predicts the parent handle graph after one AwaitMany suspension releases
/// its item and result slots. Pattern-bound result handles can then be added
/// at their checked destination registers before ledger preflight.
pub(super) fn without_await_many_slots(
    before: &BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId>,
    fiber: RuntimeFiberInstanceId,
    plan: crate::awbc::schema::AwbcTaskPlanId,
) -> BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId> {
    let mut after = before.clone();
    after.retain(|_, owner| {
        !matches!(
            owner,
            RuntimeOwnedSlotId::AwbcAwaitManyItem { fiber: owner_fiber, plan: owner_plan, .. }
                | RuntimeOwnedSlotId::AwbcAwaitManyResult { fiber: owner_fiber, plan: owner_plan, .. }
                if *owner_fiber == fiber && *owner_plan == plan
        )
    });
    after
}

fn awbc_await_many_handle_owners<V: RuntimeStoredValue, O, N, B, R, G>(
    execution: crate::runtime_id::ExecutionInstanceId,
    fiber: &FiberState<V, O, N, B, R, G>,
) -> Result<Vec<(RuntimeLineHandleToken, RuntimeOwnedSlotId)>, ProductStepError> {
    let Some(reason) = fiber
        .suspension
        .as_ref()
        .map(|suspension| &suspension.reason)
    else {
        return Ok(Vec::new());
    };
    let (plan, count, results) = match reason {
        crate::awbc::fiber::FiberSuspensionReason::AwaitMany(state) => {
            (state.plan, state.items.len(), &state.results)
        }
        crate::awbc::fiber::FiberSuspensionReason::ProgramFanout(state) => {
            (state.plan, state.items.len(), &state.results)
        }
        _ => return Ok(Vec::new()),
    };
    let frame = fiber.active_frame()?.instance;
    let mut owners = Vec::new();
    for index in 0..count {
        let value = match reason {
            crate::awbc::fiber::FiberSuspensionReason::AwaitMany(state) => {
                Some(&state.items[index])
            }
            crate::awbc::fiber::FiberSuspensionReason::ProgramFanout(state) => {
                state.items[index].as_ref()
            }
            _ => unreachable!("one fanout state was selected before value traversal"),
        };
        let Some(value) = value else { continue };
        let index = u32::try_from(index).map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
        let owner = RuntimeOwnedSlotId::AwbcAwaitManyItem {
            execution,
            fiber: fiber.instance,
            frame,
            plan,
            index,
        };
        owners.extend(
            unique_line_handles_in_view(value.borrowed_view())?
                .into_iter()
                .map(|handle| (handle.token().clone(), owner)),
        );
    }
    for (index, value) in results.iter().enumerate() {
        let Some(value) = value else {
            continue;
        };
        let index = u32::try_from(index).map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
        let owner = RuntimeOwnedSlotId::AwbcAwaitManyResult {
            execution,
            fiber: fiber.instance,
            frame,
            plan,
            index,
        };
        owners.extend(
            unique_line_handles_in_view(value.borrowed_view())?
                .into_iter()
                .map(|handle| (handle.token().clone(), owner)),
        );
    }
    Ok(owners)
}

fn awbc_cleanup_handle_owners<V: RuntimeStoredValue, B, R, G>(
    execution: crate::runtime_id::ExecutionInstanceId,
    fiber: RuntimeFiberInstanceId,
    frame: &crate::awbc::fiber::FiberFrame<V, B, R, G>,
) -> Result<Vec<(RuntimeLineHandleToken, RuntimeOwnedSlotId)>, ProductStepError> {
    let mut owners = Vec::new();
    for (scope, cleanups) in std::iter::once((None, frame.root_cleanups.as_slice())).chain(
        frame
            .scopes
            .iter()
            .map(|scope| (Some(scope.id), scope.cleanups.as_slice())),
    ) {
        for (cleanup_ordinal, cleanup) in cleanups.iter().enumerate() {
            let cleanup_ordinal =
                u32::try_from(cleanup_ordinal).map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
            for (arg_ordinal, value) in cleanup.args.iter().enumerate() {
                let arg_ordinal =
                    u32::try_from(arg_ordinal).map_err(|_| LineRuntimeError::OwnedSlotOverflow)?;
                let owner = RuntimeOwnedSlotId::AwbcCleanupArg {
                    execution,
                    fiber,
                    frame: frame.instance,
                    scope,
                    cleanup_ordinal,
                    arg_ordinal,
                };
                owners.extend(
                    unique_line_handles_in_view(value.borrowed_view())?
                        .into_iter()
                        .map(|handle| (handle.token().clone(), owner)),
                );
            }
        }
    }
    Ok(owners)
}

pub(super) fn product_fiber_handle_tokens(
    execution: crate::runtime_id::ExecutionInstanceId,
    fiber: &FiberState,
) -> Result<BTreeSet<RuntimeLineHandleToken>, ProductStepError> {
    let mut tokens = product_fiber_handle_owners(execution, fiber)?
        .into_keys()
        .collect::<BTreeSet<_>>();
    if let Some(FiberTerminalValue::DialogueResultSelected(value)) = fiber.terminal.as_ref() {
        for handle in unique_line_handles(value)? {
            if !tokens.insert(handle.token().clone()) {
                return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
            }
        }
    }
    Ok(tokens)
}

pub(super) fn unique_line_handles(
    value: &RuntimeValue,
) -> Result<Vec<crate::value::ownership::RuntimeAffineLineHandle>, ProductStepError> {
    unique_line_handles_view(value.live_view())
}

pub(super) fn unique_line_handles_view(
    value: crate::value::LiveRuntimeValueView<'_>,
) -> Result<Vec<crate::value::ownership::RuntimeAffineLineHandle>, ProductStepError> {
    unique_line_handles_in_view(value.inspect())
}

fn unique_line_handles_in_view(
    value: crate::value::RuntimeValueView<'_>,
) -> Result<Vec<crate::value::ownership::RuntimeAffineLineHandle>, ProductStepError> {
    let handles = value
        .line_handle_projection()
        .map_err(|_| LineRuntimeError::InvalidHandlePayload)?;
    let mut unique = BTreeSet::new();
    for handle in &handles {
        if !unique.insert(handle.token().clone()) {
            return Err(LineRuntimeError::DuplicateHandleOccurrence.into());
        }
    }
    Ok(handles)
}

fn require_pending_command(
    activation: &DialogueActivationId,
    line: &RuntimeDialogueActivationState<AwbcTypeId>,
    command: &crate::presentation::RuntimeLineCommandId,
    outcome: &RuntimeLineHostOutcome,
) -> Result<(), ProductStepError> {
    if command.activation() != activation || outcome.command() != command {
        return Err(LineRuntimeError::StaleCommandOutcome.into());
    }
    if line.issued_command(command).is_none() {
        return Err(if line.is_resolved(command) {
            LineRuntimeError::DuplicateCommandOutcome
        } else {
            LineRuntimeError::UnknownCommandOutcome
        }
        .into());
    }
    Ok(())
}

fn build_dialogue_line_event(
    program: &crate::awbc::schema::AwbcProgram,
    activation: DialogueActivationId,
    line: &crate::plan::RuntimeLineId,
    content: crate::awbc::schema::AwbcContentUnitId,
    target: &crate::value::RuntimeOpaqueValue,
    values: &[crate::plan::RuntimeDialogueValueBinding],
) -> Result<crate::plan::FlowEvent, LineRuntimeError> {
    let template = program
        .content_units
        .get(content.index())
        .ok_or(LineRuntimeError::UnknownContentPlan)?
        .template;
    Ok(crate::plan::FlowEvent::DialogueLine {
        activation,
        line: line.clone(),
        template,
        target: target.clone(),
        values: values.to_vec().into_boxed_slice(),
    })
}

#[cfg(test)]
mod tests {
    use super::build_dialogue_line_event;
    use crate::awbc::schema::{AwbcContentUnit, AwbcContentUnitId, AwbcProgram};
    use crate::entry::RuntimeDialogueContentTemplateDigest;
    use crate::pattern::{RuntimeOpaqueTypeOwner, RuntimeSemanticTypeId};
    use crate::runtime_id::{
        DialogueActivationId, RuntimeDialogueContentPlanId, RuntimeDialogueContentTemplateId,
        RuntimePersistentFiberId,
    };
    use crate::value::{
        RuntimeCharacterDialogueProducerId, RuntimeOpaquePersistence, RuntimeOpaqueValue,
        RuntimeOpaqueValueClass, RuntimeValue,
    };
    use std::num::NonZeroU32;

    #[test]
    fn awbc_dialogue_line_event_keeps_the_exact_opaque_target() {
        let content = AwbcContentUnitId(0);
        let template = RuntimeDialogueContentTemplateId::from_zero_based(0)
            .expect("fixture template identity");
        let program = AwbcProgram {
            content_templates: vec![crate::awbc::schema::AwbcDialogueContentTemplate {
                id: template,
                digest: RuntimeDialogueContentTemplateDigest::ZERO,
                slots: Vec::new(),
                effects: Vec::new(),
            }],
            content_units: vec![AwbcContentUnit {
                public_id: crate::awbc::schema::AwbcStringId(0),
                template,
                marks: Vec::new(),
                effect_site_count: 0,
                line_task_group: None,
                display: None,
                source: None,
                resources: Vec::new(),
            }],
            ..AwbcProgram::default()
        };
        let activation = DialogueActivationId::new(
            crate::effect::RuntimeArtifactFingerprint::try_from_bytes([0x61; 32])
                .expect("fixture artifact"),
            RuntimePersistentFiberId::from_allocated(7),
            RuntimeDialogueContentPlanId::from_accepted_ordinal(NonZeroU32::MIN),
            0,
        );
        let line = crate::plan::RuntimeLineId::from_runtime_line_value("line.target")
            .expect("fixture line identity");
        let owner = RuntimeOpaqueTypeOwner::exact_with(
            RuntimeCharacterDialogueProducerId::get(),
            RuntimeSemanticTypeId::from_bytes([0x62; 32]),
            RuntimeOpaqueValueClass::Plain,
            RuntimeOpaquePersistence::ConstantAndSnapshot,
        );
        let target =
            RuntimeOpaqueValue::new_exact(&owner, RuntimeValue::String("alice".to_owned()));

        let event =
            build_dialogue_line_event(&program, activation.clone(), &line, content, &target, &[])
                .expect("line event uses accepted content");

        assert_eq!(
            event,
            crate::plan::FlowEvent::DialogueLine {
                activation,
                line,
                template,
                target: target.clone(),
                values: Box::new([]),
            }
        );
    }
}
