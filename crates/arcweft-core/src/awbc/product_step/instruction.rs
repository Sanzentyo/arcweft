//! Execute a single main-fiber instruction and admit its effects before publication.
use super::{
    AwbcProductStepExecutor, ProductCheckpointTarget, ProductExecutionCheckpoint, ProductStepError,
    ProductVmHost, line, partition_drop_observation,
};
use crate::awbc::fiber::FiberTerminalValue;
use crate::awbc::vm::{VmExit, VmStepOptions, step_with_execution_resources};
use crate::pure::RuntimeCallBackend;
use crate::step::RuntimeStepOutput;
use crate::task::RuntimeNeedState;

impl AwbcProductStepExecutor {
    pub(super) fn step_main_vm(
        &mut self,
        need_states: &mut Vec<RuntimeNeedState>,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        replenish_budget: bool,
    ) -> usize {
        let before_owners = match self.published_flow_handle_owners(None) {
            Ok(owners) => owners,
            Err(error) => {
                self.fail_with_error(error, output);
                return 1;
            }
        };
        let checkpoint = match self.execution_checkpoint(ProductCheckpointTarget::Main) {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                self.fail_with_error(error, output);
                return 1;
            }
        };
        // Replenishment belongs to the first attempted VM transaction in this
        // slice, so custody refusal also restores the pre-slice budget. Later
        // instructions consume the same quantum without another replenishment.
        if replenish_budget {
            self.fiber.replenish_budget();
        }
        let mut candidate_stats = self.compact_pure_stats;
        let context = self.vm_execution_context();
        let mut host = ProductVmHost {
            backend: pure_backend,
            fallback_stats: &mut candidate_stats,
            context: &context,
        };
        let vm_result = step_with_execution_resources(
            &self.program,
            &mut self.fiber,
            VmStepOptions::SINGLE_INSTRUCTION,
            checkpoint.resources(&context, &mut self.presentation, &mut self.actions),
            &mut host,
        );
        match vm_result {
            Ok(mut vm_output) => {
                if let Err(error) = self.preflight_control_traps(&vm_output.observations) {
                    return self.fail_main_vm_step(checkpoint, error, output, vm_output.executed);
                }
                if let VmExit::Returned(value) = &mut vm_output.exit {
                    if value.is_none()
                        && matches!(
                            self.fiber.root,
                            crate::awbc::fiber::AwbcFiberRoot::Program(_)
                                | crate::awbc::fiber::AwbcFiberRoot::RootInitializer(_)
                        )
                    {
                        return self.fail_main_vm_step(
                            checkpoint,
                            ProductStepError::Internal(
                                "admitted program returned without its typed result".to_owned(),
                            ),
                            output,
                            vm_output.executed,
                        );
                    }
                    if let Some(value) = value.take() {
                        self.fiber.return_summary = Some(crate::value::runtime_value_label(&value));
                        self.fiber.terminal = Some(FiberTerminalValue::Returned(Some(value)));
                    }
                }
                let (mut drop_policy, mut observations) =
                    match partition_drop_observation(vm_output.observations) {
                        Ok(parts) => parts,
                        Err(error) => {
                            return self.fail_main_vm_step(
                                checkpoint,
                                error.into(),
                                output,
                                vm_output.executed,
                            );
                        }
                    };
                let mut defer_batch = line::empty_activation_batch(self);
                let prepared_defer = match self.prepare_flow_defer_step(
                    &self.fiber,
                    ProductCheckpointTarget::Main,
                    &mut observations,
                    &defer_batch,
                ) {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        return self.fail_main_vm_step(
                            checkpoint,
                            error,
                            output,
                            vm_output.executed,
                        );
                    }
                };
                let mut after_owners = match self.published_flow_handle_owners(None) {
                    Ok(owners) => owners,
                    Err(error) => {
                        return self.fail_main_vm_step(
                            checkpoint,
                            error,
                            output,
                            vm_output.executed,
                        );
                    }
                };
                if let Some(prepared) = &prepared_defer
                    && let Err(error) = prepared.project_custody(
                        self.facade_fiber.execution,
                        &self.fiber,
                        &mut after_owners,
                        &mut drop_policy,
                    )
                {
                    return self.fail_main_vm_step(checkpoint, error, output, vm_output.executed);
                }
                let drop_receipt = match self.dialogues.reconcile_parent_fiber(
                    self.facade_fiber.execution,
                    &before_owners,
                    &after_owners,
                    &drop_policy,
                ) {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        return self.fail_main_vm_step(
                            checkpoint,
                            error.into(),
                            output,
                            vm_output.executed,
                        );
                    }
                };
                if let Some(prepared) = prepared_defer
                    && let Some(spawn) = Self::commit_flow_defer_step(
                        &mut self.fiber,
                        prepared,
                        &mut self.flow_defer_frontier,
                    )
                {
                    spawn.commit(self, &mut defer_batch);
                }
                self.commit_line_task_commands(defer_batch, output);
                self.compact_pure_stats = candidate_stats;
                output
                    .requests
                    .line_commands
                    .extend(drop_receipt.into_commands());
                self.consume_observations(observations, output);
                match vm_output.exit {
                    VmExit::Suspended(_) => {
                        self.sync_facade();
                        self.initialize_suspension(need_states, output, pure_backend);
                    }
                    VmExit::Returned(value) => {
                        if matches!(
                            self.fiber.root,
                            crate::awbc::fiber::AwbcFiberRoot::RootInitializer(_)
                        ) {
                            if let Err(error) = self.complete_root_initializer(output) {
                                self.fail_with_error(error, output);
                            }
                            return usize::try_from(vm_output.executed).unwrap_or(usize::MAX);
                        }
                        let retained = match &self.fiber.terminal {
                            Some(FiberTerminalValue::Returned(value)) => value.as_ref(),
                            _ => None,
                        };
                        Self::record_return(retained.or(value.as_ref()), output);
                    }
                    VmExit::TaskReturned => self.fail_with_error(
                        ProductStepError::Internal("Program return escaped its task owner".into()),
                        output,
                    ),
                    VmExit::DialogueResultSelected(_) => self.fail_with_error(
                        ProductStepError::Internal(
                            "dialogue result selection escaped its line-task child".to_owned(),
                        ),
                        output,
                    ),
                    VmExit::Running
                    | VmExit::Cancelled
                    | VmExit::Trapped(_)
                    | VmExit::BudgetYield(_) => {}
                }
                usize::try_from(vm_output.executed).unwrap_or(usize::MAX)
            }
            Err(error) => {
                self.fail_main_vm_step(checkpoint, ProductStepError::Vm(error), output, 1)
            }
        }
    }

    fn fail_main_vm_step(
        &mut self,
        checkpoint: ProductExecutionCheckpoint,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
        executed: u64,
    ) -> usize {
        if let Err(restore_error) = checkpoint.restore(
            &mut self.fiber,
            &mut self.presentation,
            &mut self.actions,
            &self.program,
        ) {
            self.fail_with_error(ProductStepError::Fiber(restore_error), output);
        } else if error.is_execution_refusal() {
            // Custody refusal leaves the original continuation retryable. A
            // second terminal transition would repeat the refused unwind.
            self.record_error(error, output);
        } else {
            self.fail_with_error(error, output);
        }
        usize::try_from(executed).unwrap_or(usize::MAX)
    }
}
