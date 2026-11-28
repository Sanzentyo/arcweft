//! Product commits the exact yielded timeout instruction and its owned operands.

use super::{
    AwbcProductProgram, AwbcProductStepBuildError, AwbcProductStepExecutor, ProductStepError,
};
use crate::awbc::{fiber::FiberCursor, schema::AwbcInstruction};
use crate::entry::RuntimeSchemaLimits;
use crate::plan::RuntimeTaskPlanSealLimits;
use crate::runtime_id::RuntimePersistentFiberId;
use crate::step::RuntimeStepOutput;
use crate::task::{RuntimeNeedHandle, RuntimeTimeoutReload};
use crate::value::{RuntimeRetainedValueAdmission, RuntimeStoredValue, RuntimeValue};

impl AwbcProductStepExecutor {
    pub(super) fn local_need_has_unobserved_publication(&self, fiber: &super::FiberState) -> bool {
        use crate::awbc::fiber::{FiberAwaitTarget, FiberSuspensionReason};
        use crate::task::{RuntimeNeedPublicationCursor, TaskExecutionKind};
        let Some(FiberSuspensionReason::Await {
            target: FiberAwaitTarget::Need { need, .. },
            ..
        }) = fiber
            .suspension
            .as_ref()
            .map(|suspension| &suspension.reason)
        else {
            return false;
        };
        let correlation = need.correlation();
        let Some(launch) = self.need_producers.launch_for_correlation(&correlation) else {
            return false;
        };
        let Some(next) = launch.need_publication_cursor() else {
            return false;
        };
        if launch.execution_kind() != TaskExecutionKind::Program
            || !(launch.state().is_terminal()
                || matches!(next, RuntimeNeedPublicationCursor::Timeout(_)))
        {
            return false;
        }
        let waiter = RuntimePersistentFiberId::from_allocated(fiber.instance.get().get());
        self.need_publications
            .get(&(waiter, correlation))
            .is_none_or(|seen| next.compare_same_source(*seen) == Some(std::cmp::Ordering::Greater))
    }

    pub(crate) fn prepare_timeout_reload(
        &self,
        next: &AwbcProductProgram,
    ) -> Result<RuntimeTimeoutReload, AwbcProductStepBuildError> {
        self.need_producers
            .prepare_timeout_reload(self.program_arc(), next.task_source.as_ref(), || {
                self.program.program == next.program
            })
            .map_err(|error| AwbcProductStepBuildError::RestoreSnapshot {
                message: error.to_string(),
            })
    }

    pub(crate) fn commit_timeout_reload(&mut self, transaction: RuntimeTimeoutReload) {
        if std::sync::Arc::ptr_eq(&transaction.original, &self.program.program) {
            self.need_producers.commit_timeout_reload(transaction);
        }
    }

    pub(crate) fn cancel_need_timeouts(
        &mut self,
        target: &crate::task::RuntimeTaskCancelTarget,
    ) -> crate::task::RuntimeTaskCancelOutcome {
        self.need_producers.cancel_timeouts(target)
    }

    pub(super) fn commit_need_timeout(
        &mut self,
        cursor: FiberCursor,
        observed: RuntimePersistentFiberId,
        output: &mut RuntimeStepOutput,
    ) {
        if self.remaining_new_task_requests == 0 {
            self.fail_with_budget_error(
                "timeout construction exceeds this step's task quota".into(),
                output,
            );
            return;
        }
        if let Err(error) = self.construct_need_timeout(cursor, observed) {
            self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
            return;
        }
        self.remaining_new_task_requests -= 1;
    }

    fn construct_need_timeout(
        &mut self,
        cursor: FiberCursor,
        observed: RuntimePersistentFiberId,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.need_producers.preflight_timeout_launch()?;
        let (child_slot, fiber, generation) = if self.fiber.instance.get().get() == observed.get() {
            (None, &self.fiber, self.runtime_generation)
        } else {
            let (index, child) = self
                .child_fibers
                .iter()
                .enumerate()
                .find(|(_, child)| child.fiber.instance.get().get() == observed.get())
                .ok_or("timeout observes an unknown Product fiber")?;
            (Some(index), &child.fiber, child.runtime_generation)
        };
        let Some(AwbcInstruction::NeedTimeout {
            dst, source, after, ..
        }) = self.program.timeout_instruction(cursor)
        else {
            return Err("timeout cursor does not select its original instruction".into());
        };
        let write = fiber.validate_yielded_register_write(cursor, *dst)?;
        let program = self
            .program
            .task_source
            .as_ref()
            .ok_or("timeout has no original Source")?;
        let mut admission = RuntimeRetainedValueAdmission::for_program(
            program.program_owner(),
            RuntimeSchemaLimits::engine_default(),
        );
        let limits = RuntimeTaskPlanSealLimits::default();
        let mut meter = admission.task_source_meter(limits)?;
        let original = program.awbc_timeout_source(cursor, limits, &mut meter)?;
        let frame = fiber.active_frame()?;
        let input = frame.register(*source)?;
        let duration = frame.register(*after)?;
        let binding = frame.type_instantiation.as_deref();
        let spec = original.timeout_task_spec(
            program,
            generation,
            input,
            duration,
            binding,
            &mut admission,
        )?;
        let (RuntimeValue::NeedHandle(source_handle), RuntimeValue::Duration(limit)) =
            (input, duration)
        else {
            unreachable!("the original timeout operand admission proved both roles");
        };
        let transfer = frame.prepare_register_values(&self.program, &[*source, *after])?;
        let destination = self.program.frame_layouts[frame.layout.index()].slots[dst.index()].ty;
        let destination = self.program.runtime_types[destination.index()].semantic_identity();
        let value = self
            .need_producers
            .ensure_timeout_with_binding::<_, Box<dyn std::error::Error>>(
                spec,
                source_handle,
                *limit,
                |receipt| {
                    let value =
                        RuntimeValue::NeedHandle(RuntimeNeedHandle::try_from(receipt.clone())?);
                    admission.validate_owned_typed_borrowed_in_invocation(
                        value.borrowed_value(),
                        destination,
                        binding,
                    )?;
                    Ok(value)
                },
            )?;
        let fiber = match child_slot {
            None => &mut self.fiber,
            Some(index) => &mut self.child_fibers[index].fiber,
        };
        transfer.commit(
            fiber
                .active_frame_mut()
                .expect("prepared timeout retains its operand frame"),
        );
        fiber.commit_yielded_register_write_prepared(write, value);
        Ok(())
    }
}
