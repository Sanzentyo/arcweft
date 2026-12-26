use super::{
    AwaitState, AwbcContentUnitId, AwbcFunctionId, AwbcHostCallId, AwbcProductExecutorStatus,
    AwbcProductStepExecutor, AwbcResumePointId, AwbcTrapCode, FiberAwaitTarget, FiberStatus,
    FiberSuspensionReason, FiberTerminalValue, FiberTrap, FlowExit, FlowFiberStatus, HostCallState,
    ProductStepError, RuntimeDiagnostic, RuntimeStepMode, RuntimeStepOptions, RuntimeStepOutput,
    RuntimeStepStopReason, runtime_value_label, source_diagnostic,
};

impl AwbcProductStepExecutor {
    pub(super) fn resume_at(
        &mut self,
        resume: AwbcResumePointId,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        match self.fiber.resume_at(&self.program, resume) {
            Ok(()) => true,
            Err(error) => {
                self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
                false
            }
        }
    }

    pub(super) fn fail_with_error(
        &mut self,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) {
        let trap = error.trap();
        self.record_error(error, output);
        self.terminate(trap, output, None);
    }

    pub(super) fn fail_with_trap(
        &mut self,
        code: AwbcTrapCode,
        message: String,
        source_map: Option<crate::awbc::schema::AwbcSourceMapId>,
        output: &mut RuntimeStepOutput,
    ) {
        let trap = FiberTrap {
            code,
            message: Some(message),
            source_map,
        };
        self.terminate_with_trap(trap, output);
    }

    pub(super) fn terminate_with_trap(&mut self, trap: FiberTrap, output: &mut RuntimeStepOutput) {
        let diagnostic = self.trap_diagnostic(&trap);
        self.terminate(trap, output, Some(diagnostic));
    }

    fn terminate(
        &mut self,
        trap: FiberTrap,
        output: &mut RuntimeStepOutput,
        diagnostic: Option<RuntimeDiagnostic>,
    ) {
        if self.fiber.has_exit_work() && !self.fiber.status.is_terminal() {
            if let Err(error) = self.fiber.validate_cleanup_inputs(&self.program) {
                self.record_error(error.into(), output);
                return;
            }
            if let Some(diagnostic) = diagnostic {
                Self::report_trap(diagnostic, output);
            }
            self.fiber.mark_trapped(trap);
            return;
        }
        if matches!(
            self.fiber.status,
            FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Trapped
        ) {
            return;
        }
        if let Err(error) = self
            .program
            .preflight_fiber_unwinds(self.presentation.as_ref(), std::iter::once(&self.fiber))
        {
            self.record_error(error.into(), output);
            return;
        }
        if !self.release_installed_await_many_for_trap(output) {
            return;
        }
        // Reconciliation changes the dialogue registry, not these admitted
        // grants or the bank queue. No fallible work remains before retirement.
        self.program
            .retire_fiber_scopes(&mut self.presentation, std::iter::once(&mut self.fiber))
            .expect("exclusive fiber and banks retain the unwind preflight");
        for cleanup in self
            .fiber
            .take_unwind_cleanups(&self.program)
            .expect("cleanup inventory was admitted before trap release")
        {
            self.emit_effect(cleanup.effect, &cleanup.args, output);
        }
        if let Some(diagnostic) = diagnostic {
            Self::report_trap(diagnostic, output);
        }
        self.fiber.mark_trapped(trap);
    }

    pub(super) fn record_error(&self, error: ProductStepError, output: &mut RuntimeStepOutput) {
        if let ProductStepError::ActivationTrap(trap) = error {
            self.record_trap(&trap, output);
        } else {
            output.diagnostics.push(error.into_diagnostic());
        }
    }

    fn trap_diagnostic(&self, trap: &FiberTrap) -> RuntimeDiagnostic {
        source_diagnostic(
            &self.program,
            trap.source_map,
            trap.code.category(),
            trap.diagnostic_message(),
        )
        .with_trap(trap.code)
    }

    pub(super) fn record_trap(&self, trap: &FiberTrap, output: &mut RuntimeStepOutput) {
        Self::report_trap(self.trap_diagnostic(trap), output);
    }

    fn report_trap(diagnostic: RuntimeDiagnostic, output: &mut RuntimeStepOutput) {
        if !output.diagnostics.contains(&diagnostic) {
            output.diagnostics.push(diagnostic);
        }
    }

    pub(super) fn stop_reason(
        &self,
        options: RuntimeStepOptions,
        executed_ops: usize,
        output: &RuntimeStepOutput,
    ) -> RuntimeStepStopReason {
        if self.fiber.status == FiberStatus::Trapped && !self.fiber.has_exit_work() {
            return RuntimeStepStopReason::Failed;
        }
        if matches!(
            self.fiber.status,
            FiberStatus::Returned | FiberStatus::Cancelled
        ) && self.child_fibers.is_empty()
            && !self.root_has_pending_reduction()
        {
            return RuntimeStepStopReason::Done;
        }
        if matches!(
            self.fiber
                .suspension
                .as_ref()
                .map(|suspension| &suspension.reason),
            Some(FiberSuspensionReason::BudgetYield)
        ) || self.dialogue_activation_budget_exhausted()
        {
            return RuntimeStepStopReason::BudgetExhausted;
        }
        if (matches!(
            self.fiber.status,
            FiberStatus::Suspended | FiberStatus::Returned | FiberStatus::Cancelled
        ) || self.fiber.has_pending_deferred_cleanup())
            && !self.has_internal_work()
        {
            return if output.has_presentation_visible_output() || output.has_host_requests() {
                RuntimeStepStopReason::Output
            } else {
                RuntimeStepStopReason::Blocked
            };
        }
        if options.mode == RuntimeStepMode::Game && output.has_presentation_visible_output() {
            return RuntimeStepStopReason::Output;
        }
        if options.mode == RuntimeStepMode::OneOp && executed_ops > 0 {
            return RuntimeStepStopReason::OneOp;
        }
        if executed_ops >= options.budget.max_ops {
            return RuntimeStepStopReason::BudgetExhausted;
        }
        if output.has_host_requests() {
            RuntimeStepStopReason::Output
        } else {
            RuntimeStepStopReason::OneOp
        }
    }

    pub(super) fn should_return_to_host(
        &self,
        mode: RuntimeStepMode,
        output: &RuntimeStepOutput,
        executed_ops: usize,
    ) -> bool {
        if self.fiber.status == FiberStatus::Trapped {
            return true;
        }
        if matches!(
            self.fiber.status,
            FiberStatus::Returned | FiberStatus::Cancelled
        ) && self.child_fibers.is_empty()
            && !self.root_has_pending_reduction()
        {
            return true;
        }
        if matches!(
            self.fiber
                .suspension
                .as_ref()
                .map(|suspension| &suspension.reason),
            Some(FiberSuspensionReason::BudgetYield)
        ) || self.dialogue_activation_budget_exhausted()
        {
            return true;
        }
        if (matches!(
            self.fiber.status,
            FiberStatus::Suspended | FiberStatus::Returned | FiberStatus::Cancelled
        ) || self.fiber.has_pending_deferred_cleanup())
            && !self.has_internal_work()
        {
            return true;
        }
        match mode {
            RuntimeStepMode::OneOp => executed_ops > 0,
            RuntimeStepMode::Game => output.has_presentation_visible_output(),
            RuntimeStepMode::Drain | RuntimeStepMode::Server => false,
        }
    }

    pub(super) fn sync_facade(&mut self) {
        self.facade_fiber.frame.line_cursor =
            usize::try_from(self.fiber.line_cursor).unwrap_or(usize::MAX);
        self.facade_fiber.frame.status = self.effective_status();
    }

    pub(crate) fn effective_status(&self) -> FlowFiberStatus {
        match self.product_status() {
            AwbcProductExecutorStatus::Shared(status) => *status,
            AwbcProductExecutorStatus::WaitingMany(state) => {
                state
                    .base
                    .as_ref()
                    .map_or(FlowFiberStatus::Running, |base| {
                        FlowFiberStatus::WaitingMany(crate::engine::WaitingManyStatus::Observed(
                            crate::engine::AwaitManyProgress {
                                task: base.correlation().task_id,
                                completed: state
                                    .results
                                    .iter()
                                    .filter(|result| result.is_some())
                                    .count(),
                                total: state.items.len(),
                            },
                        ))
                    })
            }
        }
    }

    fn product_status(&self) -> AwbcProductExecutorStatus {
        if let Some(status) = self.foreground_dialogue_status() {
            return AwbcProductExecutorStatus::Shared(Box::new(status));
        }
        if self.fiber.has_exit_work() && self.fiber.status.is_terminal() {
            return AwbcProductExecutorStatus::Shared(Box::new(FlowFiberStatus::Running));
        }
        if ((!self.child_fibers.is_empty()
            && (self.fiber.status != FiberStatus::Suspended || self.has_internal_work()))
            || self.root_has_pending_reduction())
            && matches!(
                self.fiber.status,
                FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Suspended
            )
        {
            return AwbcProductExecutorStatus::Shared(Box::new(FlowFiberStatus::Running));
        }
        AwbcProductExecutorStatus::Shared(Box::new(match self.fiber.status {
            FiberStatus::Running => FlowFiberStatus::Running,
            FiberStatus::Returned => match self.fiber.terminal.as_ref() {
                Some(FiberTerminalValue::Returned(Some(value))) => {
                    FlowFiberStatus::Done(FlowExit::Return(runtime_value_label(value)))
                }
                Some(FiberTerminalValue::ReturnedTransferred) => self
                    .fiber
                    .return_summary
                    .as_ref()
                    .map_or(FlowFiberStatus::Done(FlowExit::Done), |value| {
                        FlowFiberStatus::Done(FlowExit::Return(value.clone()))
                    }),
                _ => FlowFiberStatus::Done(FlowExit::Done),
            },
            FiberStatus::Cancelled => FlowFiberStatus::Done(FlowExit::Done),
            FiberStatus::Trapped => match self.fiber.terminal.as_ref() {
                Some(FiberTerminalValue::Trapped(trap)) => {
                    FlowFiberStatus::Failed(self.trap_diagnostic(trap))
                }
                _ => FlowFiberStatus::Failed("AWBC fiber trapped".into()),
            },
            FiberStatus::Suspended => return self.product_suspension_status(),
        }))
    }

    fn product_suspension_status(&self) -> AwbcProductExecutorStatus {
        let Some(suspension) = self.fiber.suspension.as_ref() else {
            return AwbcProductExecutorStatus::Shared(Box::new(FlowFiberStatus::Running));
        };
        if let FiberSuspensionReason::AwaitMany(state) = &suspension.reason {
            return AwbcProductExecutorStatus::WaitingMany(state.clone());
        }
        AwbcProductExecutorStatus::Shared(Box::new(self.suspension_status()))
    }

    fn foreground_dialogue_status(&self) -> Option<FlowFiberStatus> {
        let activation = self.foreground_dialogue()?;
        let active = self.dialogues.active_frame_for(&activation)?;
        let phase = match &active.phase {
            super::ProductDialoguePhase::Activating { .. } => {
                crate::engine::DialogueRuntimePhase::Activating
            }
            super::ProductDialoguePhase::Reducing { .. } if active.can_accept_advance() => {
                // As on Native, a revealed line is still executing while its
                // joined children can make internal progress. The active frame
                // continues to own ingress for the already published reveal.
                if self.child_fibers.iter().any(|child| {
                    child.owner.joins_dialogue(&activation) && self.child_has_internal_work(child)
                }) {
                    return Some(FlowFiberStatus::Running);
                }
                crate::engine::DialogueRuntimePhase::Ready
            }
            super::ProductDialoguePhase::Reducing { .. }
            | super::ProductDialoguePhase::Closing(_) => {
                crate::engine::DialogueRuntimePhase::Closing
            }
            super::ProductDialoguePhase::Publishing { .. } => {
                crate::engine::DialogueRuntimePhase::Publishing
            }
            super::ProductDialoguePhase::Transitioning => {
                return Some(FlowFiberStatus::Failed(
                    "AWBC dialogue transition escaped its execution transaction".into(),
                ));
            }
        };
        Some(FlowFiberStatus::Dialogue(
            crate::engine::DialogueExecutionStatus::new(active.activation, phase),
        ))
    }

    fn suspension_status(&self) -> FlowFiberStatus {
        let Some(suspension) = self.fiber.suspension.as_ref() else {
            return FlowFiberStatus::Running;
        };
        match &suspension.reason {
            FiberSuspensionReason::ActionReceive { payload } => {
                FlowFiberStatus::ActionWaiting(crate::engine::ActionWaitingStatus::Observed {
                    payload: *payload,
                })
            }
            FiberSuspensionReason::DurationWait(wait) => FlowFiberStatus::DurationWaiting(*wait),
            FiberSuspensionReason::Dialogue { .. }
            | FiberSuspensionReason::DialogueActive { .. } => {
                self.foreground_dialogue_status().unwrap_or_else(|| {
                    FlowFiberStatus::Failed(
                        "AWBC dialogue suspension is missing its active typed owner".into(),
                    )
                })
            }
            FiberSuspensionReason::Choice { choice, .. } => self
                .active_choice
                .as_ref()
                .filter(|active| active.choice == *choice)
                .map_or_else(
                    || FlowFiberStatus::Failed("AWBC choice suspension has no presentation".into()),
                    |active| FlowFiberStatus::Choice(active.state.clone()),
                ),
            FiberSuspensionReason::Await {
                target:
                    FiberAwaitTarget::Need {
                        need, item_type, ..
                    },
                ..
            } => FlowFiberStatus::NeedWaiting(Box::new(AwaitState {
                source_context: crate::value::RuntimeScopeFunctionContext::Lexical,
                source: crate::engine::AwaitSource::Awbc(*item_type),
                handle: need.clone(),
                observed_through: self
                    .need_publications
                    .get(&(self.facade_fiber.persistent_id, need.correlation()))
                    .copied(),
                queued: std::collections::VecDeque::new(),
            })),
            FiberSuspensionReason::HostCall { call, .. } => self.host_call_status(*call),
            FiberSuspensionReason::ProgramFanout(_) => FlowFiberStatus::Failed(
                "Product Entry cannot own an internal Program Fanout controller".into(),
            ),
            FiberSuspensionReason::AwaitMany(_) | FiberSuspensionReason::BudgetYield => {
                FlowFiberStatus::Running
            }
        }
    }

    pub(super) fn host_call_status(&self, call: AwbcHostCallId) -> FlowFiberStatus {
        self.pending_host_call
            .filter(|pending| pending.call == call)
            .and_then(|pending| pending.response_id(&self.program))
            .map_or(FlowFiberStatus::Running, |id| {
                FlowFiberStatus::HostCall(HostCallState::observed(id))
            })
    }

    pub(super) fn content_public_id(&self, content: AwbcContentUnitId) -> String {
        self.program
            .content_units
            .get(content.index())
            .and_then(|content| self.program.strings.get(content.public_id.index()))
            .cloned()
            .unwrap_or_else(|| format!("awbc.content.{}", content.0))
    }

    pub(super) fn flow_identity_for_function(
        &self,
        function: AwbcFunctionId,
    ) -> Result<crate::plan::FlowRuntimeId, ProductStepError> {
        self.program
            .flow_identity(function)
            .cloned()
            .ok_or_else(|| {
                ProductStepError::Internal(format!(
                    "AWBC Flow function {} has no typed semantic binding",
                    function.0
                ))
            })
    }
}
