//! One selected child step owns its rollback state through VM execution
//! and line admission. Only a committed step publishes its provisional output.
use super::{
    AwbcProductDialogueAbandonment, AwbcProductStepExecutor, DeferredChildResumeJournal,
    PendingHostCall, PreparedChildScopedDeferStep, PreparedProductScopedDeferCompletion,
    ProductCheckpointTarget, ProductChildFiber, ProductChildFiberOwner, ProductDeferredChildKind,
    ProductExecutionCheckpoint, ProductLineTaskExecutionBatch, ProductLineTaskFiberPhase,
    ProductRegistryOrigin, ProductScopedDeferParent, ProductStepError, ProductVmHost, checkpoint,
    dialogue, line, partition_drop_observation,
};
use crate::awbc::fiber::{FiberStatus, FiberSuspensionReason, FiberTerminalValue, FiberTrap};
use crate::awbc::schema::{AwbcContentUnitId, AwbcTrapCode};
use crate::awbc::vm::{VmExit, VmObservation, VmStepOptions, step_with_execution_resources};
use crate::effect::{RuntimePreparedRegistryMutation, RuntimeRegistryOwner};
use crate::line_task::RuntimeHandleDropAuthorization;
use crate::line_task::{
    ChildCancelPolicy, ChildJoinPolicy, LineRuntimeError, LineTaskExitPolicy, LineTaskWork,
    LineTaskWorkTag, ScopeExit,
};
use crate::plan::FlowEvent;
use crate::pure::RuntimeCallBackend;
use crate::runtime_id::RuntimeLineHandleToken;
use crate::step::RuntimePureCallStats;
use crate::step::{RuntimeStepInput, RuntimeStepOutput};
use crate::task::RuntimeNeedState;
use crate::value::RuntimeValue;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The execution checkpoint, journal and output are captured for the same
/// selected child. Restoring an input also restores the host call it answers.
struct ChildStepCheckpoint {
    execution: ProductExecutionCheckpoint,
    pending_host_call: Option<PendingHostCall>,
    resume: DeferredChildResumeJournal,
    staged: RuntimeStepOutput,
}

impl ChildStepCheckpoint {
    fn capture(
        executor: &AwbcProductStepExecutor,
        front: &ProductChildFiber,
        execution: ProductExecutionCheckpoint,
    ) -> Self {
        Self {
            execution,
            pending_host_call: front.pending_host_call,
            resume: DeferredChildResumeJournal::capture(executor),
            staged: RuntimeStepOutput::default(),
        }
    }

    fn commit_transfers(
        &mut self,
        executor: &mut AwbcProductStepExecutor,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
        child: &mut ProductChildFiber,
    ) {
        self.resume.commit_staged_need_ready(
            &mut executor.need_producers,
            need_states,
            &executor.program,
            &mut child.fiber,
        );
        self.resume
            .commit_staged_host_call(&mut input.host_call_results, child);
    }

    fn commit(self, executor: &mut AwbcProductStepExecutor, output: &mut RuntimeStepOutput) {
        self.resume.commit(executor, self.staged, output);
    }

    fn restore(
        mut self,
        executor: &mut AwbcProductStepExecutor,
        mut child: ProductChildFiber,
    ) -> Result<(), ProductStepError> {
        let ready = self.resume.restore_ready_values(&mut child.fiber);
        self.resume.rollback(executor);
        child.pending_host_call = self.pending_host_call;
        // Retain the live candidate on a cursor mismatch. An AwaitMany frame
        // may still be the only owner of the result. Its metadata alone
        // cannot recreate the inbound event.
        let restored = ready.and_then(|()| {
            let line = self.execution.take_line_presentation();
            let flow = self.execution.flow_presentation.take();
            self.execution.restore(
                &mut child.fiber,
                &mut executor.presentation,
                &mut executor.actions,
                &executor.program,
            )?;
            if let Some((activation, binding)) = line {
                executor
                    .dialogues
                    .restore_presentation_root(&activation, binding)?;
            }
            if let Some(flow) = flow {
                flow.restore(executor)?;
            }
            Ok(())
        });
        executor.child_fibers.push_front(child);
        restored
    }
}

/// The uncommitted outputs handed to dialogue admission after a child instruction.
struct LineChildStep {
    child: ProductChildFiber,
    checkpoint: ChildStepCheckpoint,
    content: AwbcContentUnitId,
    tag: LineTaskWorkTag,
    policy: LineTaskExitPolicy,
    phase: ProductLineTaskFiberPhase,
    deferred: Option<ProductDeferredChildKind>,
    before_handles: Option<BTreeSet<RuntimeLineHandleToken>>,
    drop_policy: RuntimeHandleDropAuthorization,
    observations: Vec<VmObservation>,
    candidate_stats: RuntimePureCallStats,
    terminal_unwind: Option<ScopeExit>,
    pending_registry_mutation: Option<(RuntimeRegistryOwner, RuntimePreparedRegistryMutation)>,
}

impl AwbcProductStepExecutor {
    fn commit_deferred_trap(
        &mut self,
        child: &mut ProductChildFiber,
        journal: &mut DeferredChildResumeJournal,
    ) -> Result<Option<VmExit>, crate::awbc::vm::VmError> {
        let Some(trap) = journal.staged_trap.take() else {
            return Ok(None);
        };
        let step = self
            .program
            .trap_fiber(&mut child.fiber, &mut self.presentation, trap)?;
        journal.record_default_drop_policy();
        // The completion owner reports the terminal metadata. The journal
        // retains only its cleanup work, as for the original non-VM failures.
        journal.record_deferred_observations(
            step.observations
                .into_iter()
                .filter(|observation| !matches!(observation, VmObservation::Trap(_))),
        );
        Ok(Some(step.exit))
    }

    fn rollback_selected_child_step(
        &mut self,
        child: ProductChildFiber,
        checkpoint: ChildStepCheckpoint,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        if let Err(error) = checkpoint.restore(self, child) {
            self.fail_with_error(error, output);
            return false;
        }
        true
    }

    fn reject_child_step(
        &mut self,
        child: ProductChildFiber,
        checkpoint: ChildStepCheckpoint,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) {
        if self.rollback_selected_child_step(child, checkpoint, output) {
            self.record_error(error, output);
        }
    }

    fn fail_child_dialogue(
        &mut self,
        child: ProductChildFiber,
        checkpoint: ChildStepCheckpoint,
        transaction: dialogue::ProductDialogueTransaction,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        if !self.rollback_selected_child_step(child, checkpoint, output) {
            if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                self.fail_with_error(restore_error.into(), output);
            }
            return true;
        }
        self.begin_product_dialogue_failure(transaction, error, output)
    }

    fn rollback_child_line_preview(
        &mut self,
        child: ProductChildFiber,
        checkpoint: ChildStepCheckpoint,
        mut transaction: dialogue::ProductDialogueTransaction,
        mut batch: ProductLineTaskExecutionBatch,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) {
        self.rollback_line_task_preview(&mut transaction, &mut batch);
        let restored = self
            .dialogues
            .restore_transaction(transaction)
            .map_err(ProductStepError::from)
            .and_then(|()| checkpoint.restore(self, child));
        self.child_fibers.append(&mut batch.child_fibers);
        self.fail_with_error(restored.err().unwrap_or(error), output);
    }

    pub(super) fn step_next_child(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
    ) -> bool {
        // Poll each retained owner at most once before yielding. A blocked
        // front rotates through the existing transaction without hiding later
        // runnable work or charging a nonexistent operation. Children appended
        // by a progressing step are scheduled by the next caller-owned turn.
        let candidates = self.child_fibers.len();
        let already_trapped = self.fiber.status == FiberStatus::Trapped;
        let diagnostics_before = output.diagnostics.len();
        for _ in 0..candidates {
            if self.step_front_child(output, pure_backend, input, need_states) {
                return true;
            }
            if output.diagnostics.len() > diagnostics_before
                || (!already_trapped && self.fiber.status == FiberStatus::Trapped)
            {
                return false;
            }
        }
        false
    }

    fn step_front_child(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
    ) -> bool {
        if let Some(child) = self.child_fibers.front_mut()
            && matches!(
                child.fiber.root,
                crate::awbc::fiber::AwbcFiberRoot::RootReducer(_)
            )
            && matches!(
                child
                    .fiber
                    .suspension
                    .as_ref()
                    .map(|suspension| &suspension.reason),
                Some(FiberSuspensionReason::BudgetYield)
            )
            && let Err(error) = child.fiber.resume_budget_yield(&self.program)
        {
            self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
            return true;
        }
        let Some(front) = self.child_fibers.front() else {
            return false;
        };
        if front.pending_line_operation.is_some() {
            let child = self
                .child_fibers
                .pop_front()
                .expect("observed pending child");
            return self.step_pending_child_line_operation(child, output);
        }
        if front.fiber.has_pending_deferred_cleanup() {
            let child = self
                .child_fibers
                .pop_front()
                .expect("observed child remains queued");
            self.child_fibers.push_back(child);
            return false;
        }
        let cancel_program_child = front.program_cancellation_requested();
        if cancel_program_child && self.has_program_children(front.fiber.instance) {
            let child = self
                .child_fibers
                .pop_front()
                .expect("observed child remains queued");
            self.child_fibers.push_back(child);
            return false;
        }
        if cancel_program_child && let Some(activation) = front.fiber.dialogue_receiver() {
            let progressed = self.cancel_program_dialogue(activation, output);
            if !progressed {
                let child = self
                    .child_fibers
                    .pop_front()
                    .expect("Program receiver remains queued");
                self.child_fibers.push_back(child);
            }
            return progressed;
        }
        let cancel_child = cancel_program_child
            || (front.fiber.status == FiberStatus::Running
                && matches!(
                    &front.owner,
                    ProductChildFiberOwner::LineTask {
                        policy: LineTaskExitPolicy {
                            cancel: ChildCancelPolicy::CancelAndJoin,
                            ..
                        },
                        phase: ProductLineTaskFiberPhase::Closing,
                        ..
                    }
                ));
        if matches!(
            front.fiber.status,
            FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Trapped
        ) {
            if self.has_program_children(front.fiber.instance) {
                let child = self
                    .child_fibers
                    .pop_front()
                    .expect("observed child remains queued");
                self.child_fibers.push_back(child);
                return false;
            }
            if matches!(front.owner, ProductChildFiberOwner::Program { .. })
                && !front.fiber.has_exit_work()
            {
                let child = self
                    .child_fibers
                    .pop_front()
                    .expect("observed Program child remains queued");
                self.retire_program_child(child, output);
                return true;
            }
        }
        let deferred_owner = matches!(
            &front.owner,
            ProductChildFiberOwner::Deferred { .. }
                | ProductChildFiberOwner::ScopedDeferred { .. }
                | ProductChildFiberOwner::Program { .. }
                | ProductChildFiberOwner::FlowDeferred { .. }
        );
        let line_terminal =
            front.owner.line_activation().is_some() && front.fiber.status.is_terminal();
        if front.fiber.status != FiberStatus::Running
            && !line_terminal
            && !(deferred_owner
                && matches!(
                    front.fiber.status,
                    FiberStatus::Suspended
                        | FiberStatus::Returned
                        | FiberStatus::Cancelled
                        | FiberStatus::Trapped
                ))
        {
            if let Some(child) = self.child_fibers.pop_front() {
                self.child_fibers.push_back(child);
            }
            return false;
        }
        let execution = match self.execution_checkpoint(ProductCheckpointTarget::Child(0)) {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                if let crate::awbc::fiber::AwbcFiberRoot::RootReducer(entry) = front.fiber.root {
                    self.child_fibers.pop_front();
                    if let Err(root_error) = self.finish_root_reducer(
                        entry,
                        Err(crate::root::RootCallableEvaluationError::new(
                            error.to_string(),
                        )),
                        output,
                    ) {
                        self.fail_with_error(ProductStepError::Internal(root_error), output);
                    }
                }
                self.fail_with_error(error, output);
                return true;
            }
        };
        let registry_activation = front.owner.line_activation();
        let registry_origin = ProductRegistryOrigin::for_child(&front.owner);
        let mut registry_admission = if registry_origin.is_some()
            && (front.fiber.status == FiberStatus::Suspended
                || crate::awbc::vm::registry_instruction(&self.program, &front.fiber).is_some())
        {
            match self.retained_execution_admission(ProductCheckpointTarget::Child(0)) {
                Ok(admission) => Some(admission),
                Err(error) => {
                    self.fail_with_error(error, output);
                    return true;
                }
            }
        } else {
            None
        };
        let mut pending_registry_mutation = None;
        let mut checkpoint = ChildStepCheckpoint::capture(self, front, execution);
        let before_flow_owners = if registry_activation.is_none()
            || !matches!(
                front.fiber.suspension.as_ref(),
                Some(crate::awbc::fiber::FiberSuspension {
                    reason: crate::awbc::fiber::FiberSuspensionReason::Dialogue { .. },
                    ..
                })
            ) {
            match self.published_flow_handle_owners(None) {
                Ok(owners) => Some(owners),
                Err(error) => {
                    self.fail_with_error(error, output);
                    return true;
                }
            }
        } else {
            None
        };
        let Some(mut child) = self.child_fibers.pop_front() else {
            return false;
        };
        let owner = child.owner.clone();
        let before_handles: Option<BTreeSet<RuntimeLineHandleToken>> = match &owner {
            ProductChildFiberOwner::LineTask { .. }
            | ProductChildFiberOwner::Deferred { .. }
            | ProductChildFiberOwner::ScopedDeferred { .. } => {
                match line::product_fiber_handle_tokens(self.facade_fiber.execution, &child.fiber) {
                    Ok(handles) => Some(
                        handles
                            .into_iter()
                            .filter(|token| Some(*token.activation()) == registry_activation)
                            .collect(),
                    ),
                    Err(error) => {
                        if !self.rollback_selected_child_step(child, checkpoint, output) {
                            return true;
                        }
                        return match &owner {
                            ProductChildFiberOwner::LineTask { tag, .. } => {
                                self.begin_product_line_task_child_failure(tag, error, output)
                            }
                            ProductChildFiberOwner::Deferred { .. }
                            | ProductChildFiberOwner::ScopedDeferred { .. } => {
                                self.fail_with_error(error, output);
                                true
                            }
                            ProductChildFiberOwner::Independent
                            | ProductChildFiberOwner::Program { .. }
                            | ProductChildFiberOwner::FlowDeferred { .. } => unreachable!(),
                        };
                    }
                }
            }
            ProductChildFiberOwner::Independent
            | ProductChildFiberOwner::Program { .. }
            | ProductChildFiberOwner::FlowDeferred { .. } => None,
        };
        let mut skip_vm_instruction = false;
        if !cancel_child && child.fiber.status == FiberStatus::Suspended {
            let request_count = output.requests.host_calls.len()
                + output.requests.tasks.len()
                + output.requests.ensure_content.len();
            let resumed = self.resume_deferred_child_suspension(
                &mut child,
                need_states,
                &mut input.host_call_results,
                &mut checkpoint.staged,
                &mut checkpoint.resume,
                pure_backend,
            );
            if let Err(error) = &resumed {
                checkpoint
                    .resume
                    .stage_trap(error.trap_code(), error.to_string());
            }
            match resumed {
                _ if checkpoint.resume.has_staged_trap() => {}
                Ok(true)
                    if matches!(
                        child.fiber.status,
                        FiberStatus::Running | FiberStatus::Suspended
                    ) && (checkpoint.resume.has_owner_value_transfer()
                        || checkpoint.resume.has_staged_need_ready()
                        || checkpoint.resume.has_staged_host_call()) =>
                {
                    // Finish this resume as a zero-instruction child step so
                    // line/registry preflight can commit before the next VM
                    // instruction or a staged Need Ready payload transfer.
                    skip_vm_instruction = true;
                }
                Ok(true)
                    if matches!(
                        child.fiber.status,
                        FiberStatus::Cancelled | FiberStatus::Trapped | FiberStatus::Returned
                    ) => {}
                Ok(_) => {
                    self.child_fibers.push_back(child);
                    checkpoint.commit(self, output);
                    return output.requests.host_calls.len()
                        + output.requests.tasks.len()
                        + output.requests.ensure_content.len()
                        > request_count;
                }
                Err(_) => unreachable!("deferred resume errors stage a terminal request"),
            }
        }
        if let Err(error) = self.commit_deferred_trap(&mut child, &mut checkpoint.resume) {
            self.reject_child_step(child, checkpoint, ProductStepError::Vm(error), output);
            return false;
        }
        child.fiber.replenish_budget();
        let mut candidate_stats = self.compact_pure_stats;
        let vm_context = self.vm_execution_context();
        let mut host = ProductVmHost {
            backend: pure_backend,
            fallback_stats: &mut candidate_stats,
            context: &vm_context,
        };
        let terminal_unwind = if child.fiber.has_exit_work() {
            match child.fiber.status {
                FiberStatus::Returned => Some(ScopeExit::Completed),
                FiberStatus::Cancelled => Some(ScopeExit::Cancelled),
                FiberStatus::Trapped => Some(ScopeExit::Failed),
                _ => None,
            }
        } else {
            None
        };
        let terminal_exit = (terminal_unwind.is_none()
            && matches!(
                child.fiber.status,
                FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Trapped
            ))
        .then(|| crate::awbc::vm::terminal_exit(&mut child.fiber));
        let vm_result = if cancel_child {
            let cancelled = self
                .program
                .cancel_fiber(&mut child.fiber, &mut self.presentation);
            if cancelled.is_ok() {
                child.pending_host_call = None;
                checkpoint
                    .resume
                    .record_drop_policy(crate::effect::RuntimeDropPolicy::Cancel);
            }
            cancelled
        } else if skip_vm_instruction {
            Ok(crate::awbc::vm::VmStepOutput {
                executed: 0,
                exit: VmExit::Running,
                observations: Vec::new(),
            })
        } else {
            terminal_exit.map_or_else(
                || {
                    let mut validate_source;
                    let (registry_access, reached_flow_presentation, line_presentation) =
                        if crate::awbc::vm::uses_presentation_scope(&self.program, &child.fiber) {
                            let parent = ProductRegistryOrigin::presentation_flow(
                                registry_origin,
                                &self.program,
                                &child.fiber,
                                &self.dialogues,
                                &mut self.fiber,
                                &mut self.child_fibers,
                            )?;
                            if let Some(parent) = &parent
                                && crate::awbc::vm::promotes_to_parent_flow(&self.program, &child.fiber)
                            {
                                checkpoint.execution.flow_presentation = Some(
                                    checkpoint::ProductFlowPresentationCheckpoint::capture(parent)?,
                                );
                            }
                            let line = if let Some(activation) = registry_activation
                                && let Some(frame) = self.dialogues.active_frame_for(&activation)
                            {
                                if crate::awbc::vm::presentation_promotion_scope(&self.program, &child.fiber)
                                    == Some(arcweft_interaction_model::presentation::PresentationPromotionScope::Line)
                                {
                                    checkpoint.execution.capture_line_presentation(frame);
                                }
                                Some(self.dialogues.active_presentation_root(&activation)?)
                            } else {
                                None
                            };
                            (None, parent, line)
                        } else if let (Some(origin), Some(admission), Some(scope)) = (
                            registry_origin,
                            registry_admission.as_mut(),
                            crate::awbc::vm::registry_instruction(&self.program, &child.fiber),
                        ) {
                            let dialogues = &self.dialogues;
                            validate_source =
                        |handle: &crate::value::ownership::RuntimeAffineLineHandle| {
                            let activation =
                                registry_activation.ok_or(LineRuntimeError::WrongActivation)?;
                            if handle.token().activation() != &activation
                                || before_handles
                                    .as_ref()
                                    .is_none_or(|handles| !handles.contains(handle.token()))
                            {
                                return Err(LineRuntimeError::WrongOwner);
                            }
                            let tag = match &owner {
                                ProductChildFiberOwner::LineTask { tag, .. } => tag.clone(),
                                ProductChildFiberOwner::Deferred { registration, .. }
                                | ProductChildFiberOwner::ScopedDeferred { registration, .. } => {
                                    LineTaskWorkTag::activation(
                                        activation,
                                        LineTaskWork::Defer(*registration),
                                    )
                                }
                                _ => return Err(LineRuntimeError::WrongOwner),
                            };
                            let line = dialogues
                                .active_line_for(&activation)
                                .ok_or(LineRuntimeError::WrongActivation)?;
                            dialogues.validate_registry_handle(
                                &activation,
                                line.ledger(),
                                handle,
                                &crate::line_task::RuntimeHandleOwnerSlot::ChildScope(tag),
                            )
                        };
                            let missing =
                            crate::effect::RuntimeEffectMaterializeError::RegistryContextRequired;
                            let line = registry_activation
                                .map(|activation| {
                                    dialogues.active_line_for(&activation).ok_or(missing)
                                })
                                .transpose()?;
                            let (owner, rows) = origin.reached_registry(
                                &self.program,
                                &scope,
                                line,
                                dialogues,
                                &self.fiber,
                                self.child_fibers.iter(),
                            )?;
                            (Some(crate::awbc::vm::VmRegistryAccess {
                                owner,
                                rows,
                                admission,
                                validate_source: &mut validate_source,
                                pending: &mut pending_registry_mutation,
                            }), None, None)
                        } else {
                            (None, None, None)
                        };
                    let step = step_with_execution_resources(
                        &self.program,
                        &mut child.fiber,
                        VmStepOptions::SINGLE_INSTRUCTION,
crate::awbc::vm::VmExecutionResources {registry: registry_access, reached_flow_presentation, line_presentation, ..checkpoint.execution.resources(&vm_context, &mut self.presentation, &mut self.actions)},
&mut host,
                    )?;
                    if pending_registry_mutation.is_some()
                        && !step.completed_single_effect_instruction()
                    {
                        return Err(crate::awbc::fiber::FiberStateError::InvalidFrame.into());
                    }
                    Ok(step)
                },
                |exit| {
                    Ok(crate::awbc::vm::VmStepOutput {
                        executed: 0,
                        exit,
                        observations: Vec::new(),
                    })
                },
            )
        };
        let mut vm_output = match vm_result {
            Ok(vm_output) => vm_output,
            Err(error) => {
                let error = ProductStepError::Vm(error);
                if cancel_child
                    || pending_registry_mutation.is_some()
                    || error.is_execution_refusal()
                {
                    self.reject_child_step(child, checkpoint, error, output);
                    return false;
                }
                match &owner {
                    ProductChildFiberOwner::LineTask { tag, .. } => {
                        if !self.rollback_selected_child_step(child, checkpoint, output) {
                            return true;
                        }
                        return self.begin_product_line_task_child_failure(tag, error, output);
                    }
                    ProductChildFiberOwner::Independent
                        if !matches!(
                            child.fiber.root,
                            crate::awbc::fiber::AwbcFiberRoot::RootReducer(_)
                        ) =>
                    {
                        if !self.rollback_selected_child_step(child, checkpoint, output) {
                            return true;
                        }
                        self.fail_with_error(error, output);
                        return true;
                    }
                    ProductChildFiberOwner::Program { .. }
                    | ProductChildFiberOwner::Deferred { .. }
                    | ProductChildFiberOwner::ScopedDeferred { .. }
                    | ProductChildFiberOwner::FlowDeferred { .. }
                    | ProductChildFiberOwner::Independent => {
                        let trap = error.trap();
                        child.fiber.mark_trapped(trap.clone());
                        crate::awbc::vm::VmStepOutput {
                            executed: 0,
                            exit: VmExit::Trapped(trap),
                            observations: Vec::new(),
                        }
                    }
                }
            }
        };
        if let Some(index) = vm_output
            .observations
            .iter()
            .position(|observation| matches!(observation, VmObservation::ScopedDeferFailure(_)))
        {
            let VmObservation::ScopedDeferFailure(trap) = vm_output.observations.remove(index)
            else {
                unreachable!("selected scoped defer failure observation");
            };
            match self
                .program
                .trap_fiber(&mut child.fiber, &mut self.presentation, trap)
            {
                Ok(failed) => {
                    vm_output.exit = failed.exit;
                    vm_output.observations.extend(failed.observations);
                }
                Err(error) => {
                    self.reject_child_step(child, checkpoint, ProductStepError::Vm(error), output);
                    return false;
                }
            }
        }
        if owner.parent_reports_trap() {
            vm_output
                .observations
                .retain(|observation| !matches!(observation, VmObservation::Trap(_)));
        }
        if !skip_vm_instruction && deferred_owner && child.fiber.status == FiberStatus::Suspended {
            if let Err(error) = self.initialize_deferred_child_suspension(
                &mut child,
                &mut checkpoint.staged,
                pure_backend,
                &mut checkpoint.resume,
            ) {
                checkpoint
                    .resume
                    .stage_trap(error.trap_code(), error.to_string());
            }
            match self.commit_deferred_trap(&mut child, &mut checkpoint.resume) {
                Ok(Some(exit)) => vm_output.exit = exit,
                Ok(None) => {}
                Err(error) => {
                    self.reject_child_step(child, checkpoint, ProductStepError::Vm(error), output);
                    return false;
                }
            }
        }
        if let crate::awbc::fiber::AwbcFiberRoot::RootReducer(entry) = child.fiber.root {
            let returned = match &mut vm_output.exit {
                VmExit::Returned(value) => Some(value.take().ok_or_else(|| {
                    crate::root::RootCallableEvaluationError::new("Root reducer returned no value")
                })),
                VmExit::Trapped(trap) => Some(Err(crate::root::RootCallableEvaluationError::new(
                    trap.message
                        .clone()
                        .unwrap_or_else(|| "Root reducer trapped".into()),
                ))),
                VmExit::Running | VmExit::BudgetYield(_) => None,
                _ if matches!(
                    child
                        .fiber
                        .suspension
                        .as_ref()
                        .map(|suspension| &suspension.reason),
                    Some(FiberSuspensionReason::BudgetYield)
                ) =>
                {
                    None
                }
                _ => Some(Err(crate::root::RootCallableEvaluationError::new(
                    "pure Root reducer attempted to suspend",
                ))),
            };
            self.compact_pure_stats = candidate_stats;
            if let Some(returned) = returned {
                if let Err(error) = self.finish_root_reducer(entry, returned, output) {
                    self.fail_with_error(ProductStepError::Internal(error), output);
                }
            } else {
                self.child_fibers.push_front(child);
            }
            return true;
        }
        let program_returned = matches!(&vm_output.exit, VmExit::TaskReturned);
        if let VmExit::DialogueResultSelected(value) = vm_output.exit {
            // VmExit is the first-delivery owner. The child remains the sole
            // live carrier until result-selection admission moves it to the
            // dialogue line transaction below.
            child.fiber.terminal = Some(FiberTerminalValue::DialogueResultSelected(value));
        }
        let (drop_policy, mut observations) =
            match partition_drop_observation(vm_output.observations) {
                Ok(parts) => parts,
                Err(error) => match &owner {
                    ProductChildFiberOwner::LineTask { tag, .. } => {
                        if !self.rollback_selected_child_step(child, checkpoint, output) {
                            return true;
                        }
                        return self.begin_product_line_task_child_failure(
                            tag,
                            error.into(),
                            output,
                        );
                    }
                    ProductChildFiberOwner::Program { .. }
                    | ProductChildFiberOwner::Deferred { .. }
                    | ProductChildFiberOwner::ScopedDeferred { .. }
                    | ProductChildFiberOwner::FlowDeferred { .. } => {
                        child.fiber.mark_trapped(FiberTrap {
                            code: AwbcTrapCode::InternalInvariant,
                            message: Some(error.to_string()),
                            source_map: None,
                        });
                        (RuntimeHandleDropAuthorization::default(), Vec::new())
                    }
                    ProductChildFiberOwner::Independent => {
                        if !self.rollback_selected_child_step(child, checkpoint, output) {
                            return true;
                        }
                        self.fail_with_error(error.into(), output);
                        return true;
                    }
                },
            };
        let mut drop_policy = match checkpoint.resume.merge_drop_authorization(drop_policy) {
            Ok(policy) => policy,
            Err(error) => {
                if !self.rollback_selected_child_step(child, checkpoint, output) {
                    return true;
                }
                self.fail_with_error(error, output);
                return true;
            }
        };
        if matches!(&owner, ProductChildFiberOwner::FlowDeferred { .. })
            && let Some((registry_owner, write)) = &pending_registry_mutation
            && let Err(error) = self.reserve_reached_registry_mutation(
                registry_origin.expect("ordinary defer retains its actual parent"),
                *registry_owner,
                None,
                write,
            )
        {
            self.reject_child_step(child, checkpoint, error, output);
            return true;
        }
        if let Some(before_flow_owners) = before_flow_owners.as_ref()
            && !observations.iter().any(|observation| {
                matches!(
                    observation,
                    VmObservation::ScopedDeferRegistration { .. }
                        | VmObservation::ScopedDeferUnwind { .. }
                ) && owner.line_activation().is_some()
            })
        {
            let mut batch = line::empty_activation_batch(self);
            let prepared = match if owner.line_activation().is_none() {
                self.prepare_flow_defer_step(
                    &child.fiber,
                    ProductCheckpointTarget::Detached(&child),
                    &mut observations,
                    &batch,
                )
            } else {
                Ok(None)
            } {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.reject_child_step(child, checkpoint, error, output);
                    return true;
                }
            };
            let custody = (|| {
                let mut after = self.published_flow_handle_owners(Some(&child.fiber))?;
                if let Some(prepared) = &prepared {
                    prepared.project_custody(
                        self.facade_fiber.execution,
                        &child.fiber,
                        &mut after,
                        &mut drop_policy,
                    )?;
                }
                self.dialogues
                    .inspect_parent_fiber_reconciliation(
                        self.facade_fiber.execution,
                        before_flow_owners,
                        &after,
                        &drop_policy.for_tokens(|token| {
                            owner
                                .line_activation()
                                .is_none_or(|activation| token.activation() != &activation)
                        }),
                    )
                    .map_err(ProductStepError::from)
            })();
            let custody = match custody {
                Ok(custody) => custody,
                Err(error) => {
                    self.reject_child_step(child, checkpoint, error, output);
                    return true;
                }
            };
            if let Some(prepared) = prepared
                && let Some(spawn) = Self::commit_flow_defer_step(
                    &mut child.fiber,
                    prepared,
                    &mut self.flow_defer_frontier,
                )
            {
                spawn.commit(self, &mut batch);
            }
            checkpoint.staged.requests.line_commands.extend(
                self.dialogues
                    .commit_parent_fiber_reconciliation(custody)
                    .into_commands(),
            );
            self.commit_line_task_commands(batch, output);
        }
        if matches!(&owner, ProductChildFiberOwner::FlowDeferred { .. }) {
            if let Some((registry_owner, write)) = pending_registry_mutation {
                self.commit_reached_registry_mutation(
                    registry_origin.expect("ordinary defer retains its actual parent"),
                    registry_owner,
                    None,
                    write,
                );
            }
            checkpoint.commit_transfers(self, input, need_states, &mut child);
            checkpoint.commit(self, output);
            self.compact_pure_stats = candidate_stats;
            if child.fiber.status.is_terminal() && !child.fiber.has_exit_work() {
                if let Err(error) = self.finish_flow_defer_child(child) {
                    self.fail_with_error(error, output);
                }
            } else {
                self.child_fibers.push_back(child);
            }
            self.consume_observations(observations, output);
            return true;
        }
        if matches!(&owner, ProductChildFiberOwner::Program { .. }) {
            // Program children use the prepared Ready/Host-result transfer
            // without a dialogue transaction. Commit the payload and resume
            // before retaining the fiber; a cursor alone leaves Await stale.
            checkpoint.commit_transfers(self, input, need_states, &mut child);
            if program_returned {
                let value = child
                    .fiber
                    .return_summary
                    .clone()
                    .unwrap_or_else(|| crate::value::runtime_value_label(&RuntimeValue::Unit));
                output.flow_events.push(FlowEvent::Return { value });
            }
            checkpoint.commit(self, output);
            self.compact_pure_stats = candidate_stats;
            if child.fiber.status.is_terminal() && !child.fiber.has_exit_work() {
                self.retire_program_child(child, output);
            } else {
                self.child_fibers.push_back(child);
            }
            self.consume_observations(observations, output);
            return true;
        }
        if matches!(&owner, ProductChildFiberOwner::Independent) {
            if matches!(
                child.fiber.status,
                FiberStatus::Running | FiberStatus::Suspended
            ) {
                self.child_fibers.push_back(child);
            }
            checkpoint.commit(self, output);
            self.compact_pure_stats = candidate_stats;
            self.consume_observations(observations, output);
            return true;
        }
        let (content, tag, policy, phase, deferred) = match owner {
            ProductChildFiberOwner::LineTask {
                content,
                tag,
                policy,
                phase,
            } => (content, tag, policy, phase, None),
            ProductChildFiberOwner::Deferred {
                content,
                activation,
                registration,
                site,
            } => (
                content,
                LineTaskWorkTag::activation(activation, LineTaskWork::Defer(registration)),
                LineTaskExitPolicy::default(),
                ProductLineTaskFiberPhase::Active,
                Some(ProductDeferredChildKind::LineRoot {
                    activation,
                    registration,
                    site,
                }),
            ),
            ProductChildFiberOwner::ScopedDeferred {
                content,
                activation,
                owner,
                registration,
                site,
            } => (
                content,
                LineTaskWorkTag::activation(activation, LineTaskWork::Defer(registration)),
                LineTaskExitPolicy::default(),
                ProductLineTaskFiberPhase::Active,
                Some(ProductDeferredChildKind::Scoped {
                    activation,
                    owner,
                    registration,
                    site,
                }),
            ),
            ProductChildFiberOwner::Independent
            | ProductChildFiberOwner::Program { .. }
            | ProductChildFiberOwner::FlowDeferred { .. } => {
                self.fail_with_error(
                    crate::line_task::LineRuntimeError::InvalidActivationOperation.into(),
                    output,
                );
                return true;
            }
        };
        let step = LineChildStep {
            child,
            checkpoint,
            content,
            tag,
            policy,
            phase,
            deferred,
            before_handles,
            drop_policy,
            observations,
            candidate_stats,
            terminal_unwind,
            pending_registry_mutation,
        };
        self.admit_line_child_step(step, input, need_states, output)
    }

    fn admit_line_child_step(
        &mut self,
        step: LineChildStep,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let LineChildStep {
            mut child,
            mut checkpoint,
            before_handles,
            content,
            tag,
            policy,
            phase,
            deferred,
            drop_policy,
            mut observations,
            pending_registry_mutation,
            candidate_stats,
            terminal_unwind,
        } = step;
        if child.fiber.status == FiberStatus::Suspended && deferred.is_none() {
            if !self.rollback_selected_child_step(child, checkpoint, output) {
                return true;
            }
            return self.begin_product_line_task_child_failure(
                &tag,
                ProductStepError::Internal(
                    "AWBC line-task action suspended without an owned resume protocol".to_owned(),
                ),
                output,
            );
        }
        let mut transaction = match self.dialogues.begin_transaction(tag.activation_id()) {
            Ok(transaction) => transaction,
            Err(error) => {
                if !self.rollback_selected_child_step(child, checkpoint, output) {
                    return true;
                }
                self.fail_with_error(error.into(), output);
                return true;
            }
        };
        let after_handles =
            match line::product_fiber_handle_tokens(self.facade_fiber.execution, &child.fiber) {
                Ok(handles) => handles
                    .into_iter()
                    .filter(|token| token.activation() == tag.activation_id())
                    .collect(),
                Err(error) => {
                    return self.fail_child_dialogue(child, checkpoint, transaction, error, output);
                }
            };
        let Some(before_handles) = before_handles.as_ref() else {
            return self.fail_child_dialogue(
                child,
                checkpoint,
                transaction,
                LineRuntimeError::InvalidActivationOperation.into(),
                output,
            );
        };
        let mut scoped_unwind_batch = None;
        let line_operation = observations
            .iter()
            .position(|observation| matches!(observation, VmObservation::LineOperation { .. }));
        let admitted_step = (|| {
            if let Some(index) = line_operation {
                if child.fiber.status != FiberStatus::Running
                    || pending_registry_mutation.is_some()
                    || drop_policy.displaced_tokens().next().is_some()
                    || observations.iter().enumerate().any(|(other, observation)| {
                        other != index && !matches!(observation, VmObservation::Instruction { .. })
                    })
                {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                line::inspect_child_line_operation_operands(
                    &observations[index],
                    before_handles,
                    &after_handles,
                )?;
                return Ok(None);
            }
            if let Some(index) = observations.iter().position(|observation| {
                matches!(
                    observation,
                    VmObservation::ScopedDeferRegistration { .. }
                        | VmObservation::ScopedDeferUnwind { .. }
                )
            }) {
                if observations.iter().enumerate().any(|(other, observation)| {
                    other != index && !matches!(observation, VmObservation::Instruction { .. })
                }) {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                let observation = &observations[index];
                if (child.fiber.status != FiberStatus::Running && terminal_unwind.is_none())
                    || pending_registry_mutation.is_some()
                {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                let mut staged = match observation {
                    VmObservation::ScopedDeferRegistration { .. } => {
                        PreparedChildScopedDeferStep::Register(
                            self.inspect_child_scoped_defer_registration(
                                transaction.line(),
                                &tag,
                                &child.fiber,
                                observation,
                                before_handles,
                                &after_handles,
                                &drop_policy,
                            )?,
                        )
                    }
                    VmObservation::ScopedDeferUnwind { cursor, scope } => {
                        if before_handles != &after_handles
                            || drop_policy.displaced_tokens().next().is_some()
                        {
                            return Err(LineRuntimeError::InvalidDeferredTransition.into());
                        }
                        let batch = line::empty_activation_batch(self);
                        let unwind = self.inspect_scoped_defer_unwind(
                            tag.activation_id(),
                            content,
                            transaction.line_mut(),
                            &child.fiber,
                            *cursor,
                            *scope,
                            terminal_unwind.unwrap_or(ScopeExit::Completed),
                            &batch,
                        )?;
                        scoped_unwind_batch = Some(batch);
                        PreparedChildScopedDeferStep::Unwind(unwind)
                    }
                    _ => return Err(LineRuntimeError::InvalidActivationOperation.into()),
                };
                let received = match &mut staged {
                    PreparedChildScopedDeferStep::Register(prepared) => prepared.take_received(),
                    PreparedChildScopedDeferStep::Unwind(prepared) => prepared.take_received(),
                };
                transaction.stage_received_handles(received);
                return Ok(Some((index, staged)));
            }
            let line = transaction.line_mut();
            if let Some((owner, write)) = &pending_registry_mutation {
                self.reserve_reached_registry_mutation(
                    ProductRegistryOrigin::Dialogue(*tag.activation_id()),
                    *owner,
                    Some(line),
                    write,
                )?;
            }
            let change = pending_registry_mutation
                .as_ref()
                .map(|(_, write)| write.line_change())
                .transpose()
                .map_err(crate::awbc::fiber::FiberStateError::Snapshot)?
                .flatten();
            self.dialogues.reconcile_child_registry_step(
                &mut transaction,
                self.facade_fiber.execution,
                &tag,
                before_handles,
                &after_handles,
                &drop_policy,
                change.as_ref(),
            )?;
            Ok::<_, ProductStepError>(None)
        })();
        let scoped_step = match admitted_step {
            Ok(scoped) => scoped,
            Err(error) => {
                if let Some(index) = line_operation {
                    line::restore_owned_vm_observation(
                        &self.program,
                        &mut child.fiber,
                        observations.remove(index),
                    );
                }
                return self.fail_child_dialogue(child, checkpoint, transaction, error, output);
            }
        };

        if child.fiber.status == FiberStatus::Running
            || (child.fiber.status == FiberStatus::Suspended && deferred.is_some())
            || (child.fiber.status.is_terminal() && child.fiber.has_exit_work())
        {
            let proof = match self.dialogues.inspect_commit(&transaction) {
                Ok(proof) => proof,
                Err(error) => {
                    if let Some(index) = line_operation {
                        line::restore_owned_vm_observation(
                            &self.program,
                            &mut child.fiber,
                            observations.remove(index),
                        );
                    }
                    if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                        self.fail_with_error(restore_error.into(), output);
                        return true;
                    }
                    if !self.rollback_selected_child_step(child, checkpoint, output) {
                        return true;
                    }
                    self.fail_with_error(error.into(), output);
                    return true;
                }
            };
            if let Some(index) = line_operation
                && let Err(error) = self.execute_child_line_operation(
                    &mut transaction,
                    &mut child,
                    &tag,
                    observations.remove(index),
                )
            {
                return self.fail_child_dialogue(child, checkpoint, transaction, error, output);
            }
            checkpoint.commit_transfers(self, input, need_states, &mut child);
            if let Some((owner, write)) = pending_registry_mutation {
                self.commit_reached_registry_mutation(
                    ProductRegistryOrigin::Dialogue(*tag.activation_id()),
                    owner,
                    Some(transaction.line_mut()),
                    write,
                );
            }
            if let Some((index, scoped_step)) = scoped_step {
                let observation = observations.remove(index);
                match scoped_step {
                    PreparedChildScopedDeferStep::Register(registration) => {
                        registration.commit(transaction.line_mut(), &mut child.fiber, observation);
                    }
                    PreparedChildScopedDeferStep::Unwind(unwind) => {
                        let batch = scoped_unwind_batch
                            .as_mut()
                            .expect("preflight retained the child scoped defer batch");
                        self.commit_scoped_defer_unwind(
                            transaction.line_mut(),
                            &mut child.fiber,
                            batch,
                            unwind,
                        );
                    }
                }
            }
            let receipt = self.dialogues.commit_prepared(transaction, proof);
            self.child_fibers.push_back(child);
            checkpoint.commit(self, output);
            self.compact_pure_stats = candidate_stats;
            if let Some(batch) = scoped_unwind_batch {
                self.commit_line_task_commands(batch, output);
            }
            let commands = receipt.into_line().into_commands();
            output.requests.line_commands.extend(commands);
            self.consume_observations(observations, output);
            return true;
        }
        let failed = child.fiber.status == FiberStatus::Trapped;
        let cancelled = child.fiber.status == FiberStatus::Cancelled
            || phase == ProductLineTaskFiberPhase::Closing;
        let mut batch = ProductLineTaskExecutionBatch {
            child_fibers: VecDeque::new(),
            existing_child_actions: BTreeMap::new(),
            line_task_activations: Vec::new(),
            line_task_baseline: None,
            line_task_reserved_runs: Vec::new(),
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
            next_generation: self.next_generation,
            next_fiber_instance: self.next_fiber_instance,
            observations,
            pure_stats: Some(candidate_stats),
        };
        if let Some(deferred_kind) = deferred.clone() {
            let mut scoped_completion = None;
            let failure = match child.fiber.terminal.as_ref() {
                Some(FiberTerminalValue::Trapped(trap)) => Some(trap.clone()),
                Some(FiberTerminalValue::Cancelled) => Some(FiberTrap {
                    code: AwbcTrapCode::InternalInvariant,
                    message: Some("defer child was cancelled".to_owned()),
                    source_map: None,
                }),
                Some(FiberTerminalValue::Returned(_) | FiberTerminalValue::ReturnedTransferred) => {
                    None
                }
                Some(
                    FiberTerminalValue::DialogueResultSelected(_)
                    | FiberTerminalValue::DialogueResultTransferred,
                ) => Some(FiberTrap {
                    code: AwbcTrapCode::InternalInvariant,
                    message: Some("defer child selected a dialogue result".to_owned()),
                    source_map: None,
                }),
                None => Some(FiberTrap {
                    code: AwbcTrapCode::InternalInvariant,
                    message: Some("line-root defer child terminated without a value".to_owned()),
                    source_map: None,
                }),
            };
            match deferred_kind {
                ProductDeferredChildKind::LineRoot {
                    activation: deferred_activation,
                    registration,
                    site,
                } => {
                    if let Err(error) = transaction.line_mut().complete_deferred_child(
                        &deferred_activation,
                        registration,
                        site,
                        &after_handles,
                    ) {
                        if !self.rollback_selected_child_step(child, checkpoint, output) {
                            return true;
                        }
                        return self.begin_product_dialogue_failure(
                            transaction,
                            error.into(),
                            output,
                        );
                    }
                    if let Some(trap) = failure {
                        let reported = trap.clone();
                        let (transaction, batch) = match self.prepare_product_dialogue_abandonment(
                            transaction,
                            AwbcProductDialogueAbandonment::Failed(trap),
                            batch,
                        ) {
                            Ok(prepared) => prepared,
                            Err((transaction, batch, error)) => {
                                self.child_fibers.push_front(child);
                                self.fail_transaction_preflight_preserving_batch(
                                    transaction,
                                    batch,
                                    error,
                                    output,
                                );
                                return true;
                            }
                        };
                        checkpoint
                            .resume
                            .commit_staged_host_call(&mut input.host_call_results, &mut child);
                        checkpoint.commit(self, output);
                        self.record_trap(&reported, output);
                        return self.commit_product_dialogue_abandoned_close(
                            transaction,
                            batch,
                            output,
                        );
                    }
                }
                ProductDeferredChildKind::Scoped {
                    activation: deferred_activation,
                    owner,
                    registration,
                    site,
                } => {
                    let inflight = crate::awbc::fiber::FiberDeferredInFlight { registration, site };
                    let parent = transaction
                        .frame()
                        .activation_fiber()
                        .and_then(|fiber| owner.active_scope(fiber))
                        .map(|scope| (ProductScopedDeferParent::Activation, scope))
                        .or_else(|| {
                            self.child_fibers
                                .iter()
                                .find(|child| {
                                    child.fiber.instance == owner.fiber
                                        && child.owner.line_activation()
                                            == Some(deferred_activation)
                                })
                                .and_then(|child| owner.active_scope(&child.fiber))
                                .map(|scope| (ProductScopedDeferParent::Child, scope))
                        });
                    let Some((parent, _)) = parent.filter(|(_, scope)| {
                        scope.defer_exit.is_some() && scope.defer_inflight == Some(inflight)
                    }) else {
                        if !self.rollback_selected_child_step(child, checkpoint, output) {
                            return true;
                        }
                        return self.begin_product_dialogue_failure(
                            transaction,
                            LineRuntimeError::InvalidDeferredTransition.into(),
                            output,
                        );
                    };
                    scoped_completion = Some(PreparedProductScopedDeferCompletion {
                        parent,
                        owner,
                        failure,
                    });
                }
            }
            let prepared = match self.preflight_line_task_commands_with_scoped_defer(
                &mut transaction,
                &batch,
                line::ProductLineTaskCommit::Commands,
                scoped_completion.as_ref().map(|_| line::ScopedDeferFinish {
                    tag: &tag,
                    live: &after_handles,
                }),
            ) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.rollback_child_line_preview(
                        child,
                        checkpoint,
                        transaction,
                        batch,
                        error,
                        output,
                    );
                    return true;
                }
            };
            let proof = match self.dialogues.inspect_commit(&transaction) {
                Ok(proof) => proof,
                Err(error) => {
                    self.rollback_child_line_preview(
                        child,
                        checkpoint,
                        transaction,
                        batch,
                        error.into(),
                        output,
                    );
                    return true;
                }
            };
            checkpoint
                .resume
                .commit_staged_host_call(&mut input.host_call_results, &mut child);
            if let Some(completion) = scoped_completion {
                let fiber = match completion.parent {
                    ProductScopedDeferParent::Activation => {
                        transaction.frame_mut().activation_fiber_mut()
                    }
                    ProductScopedDeferParent::Child => self
                        .child_fibers
                        .iter_mut()
                        .find(|child| child.fiber.instance == completion.owner.fiber)
                        .map(|child| &mut child.fiber),
                }
                .expect("preflight retained the owning fiber");
                let scope = completion
                    .owner
                    .active_scope_mut(fiber)
                    .expect("preflight retained the exact lexical scope");
                scope.defer_inflight = None;
                if scope.defer_failure.is_none() {
                    scope.defer_failure = completion.failure;
                }
            }
            self.realize_line_task_commands(&mut transaction, &mut batch, prepared);
            let receipt = self.dialogues.commit_prepared(transaction, proof);
            checkpoint.commit(self, output);
            self.commit_line_task_commands(batch, output);
            output
                .requests
                .line_commands
                .extend(receipt.into_line().into_commands());
            return true;
        }
        let mut batch = match self.prepare_owned_line_task_completion(
            &mut transaction,
            content,
            tag,
            &mut child.fiber,
            failed,
            cancelled,
            policy.join == ChildJoinPolicy::Join,
            batch,
        ) {
            Ok(batch) => batch,
            Err(error) => {
                self.child_fibers.push_front(child);
                checkpoint.commit(self, output);
                return self.begin_product_dialogue_failure(transaction, error, output);
            }
        };
        if let Some(FiberTerminalValue::Trapped(trap)) = child.fiber.terminal.as_ref() {
            let trap = trap.clone();
            checkpoint.commit(self, output);
            self.record_trap(&trap, output);
            let (transaction, batch) = match self.prepare_product_dialogue_abandonment(
                transaction,
                AwbcProductDialogueAbandonment::Failed(trap),
                batch,
            ) {
                Ok(prepared) => prepared,
                Err((transaction, batch, error)) => {
                    self.child_fibers.push_front(child);
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        error,
                        output,
                    );
                    return true;
                }
            };
            return self.commit_product_dialogue_abandoned_close(transaction, batch, output);
        }
        let prepared = match self.preflight_line_task_commands(
            &mut transaction,
            &batch,
            line::ProductLineTaskCommit::Commands,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.rollback_line_task_preview(&mut transaction, &mut batch);
                if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                    self.child_fibers.push_front(child);
                    checkpoint.commit(self, output);
                    self.fail_with_error(restore_error.into(), output);
                    self.child_fibers.append(&mut batch.child_fibers);
                    return true;
                }
                self.child_fibers.push_front(child);
                checkpoint.commit(self, output);
                self.child_fibers.append(&mut batch.child_fibers);
                self.fail_with_error(error, output);
                return true;
            }
        };
        let proof = match self.dialogues.inspect_commit(&transaction) {
            Ok(proof) => proof,
            Err(error) => {
                self.rollback_line_task_preview(&mut transaction, &mut batch);
                if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                    self.child_fibers.push_front(child);
                    checkpoint.commit(self, output);
                    self.fail_with_error(restore_error.into(), output);
                    self.child_fibers.append(&mut batch.child_fibers);
                } else {
                    self.child_fibers.push_front(child);
                    checkpoint.commit(self, output);
                    self.child_fibers.append(&mut batch.child_fibers);
                    self.fail_with_error(error.into(), output);
                }
                return true;
            }
        };
        self.realize_line_task_commands(&mut transaction, &mut batch, prepared);
        let receipt = self.dialogues.commit_prepared(transaction, proof);
        checkpoint.commit(self, output);
        self.commit_line_task_commands(batch, output);
        let commands = receipt.into_line().into_commands();
        output.requests.line_commands.extend(commands);
        true
    }
}
