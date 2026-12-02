use super::work::{NativePendingWorkKind, NativeSourceRangeRole};
use super::{Engine, FlowFiber, FlowFiberStatus, FlowOp, NativeFlowExecutionFrame};
use crate::plan::RuntimePlan;

impl NativeFlowExecutionFrame {
    pub(super) fn original_operation_remainder<'a>(
        &self,
        plan: &'a RuntimePlan,
    ) -> Option<&'a [FlowOp]> {
        for work in &self.pending_ops {
            match &work.kind {
                NativePendingWorkKind::Source { position, role } => {
                    let operations = position.operations(plan)?;
                    if operations.is_empty() && *role != NativeSourceRangeRole::FunctionRoot {
                        continue;
                    }
                    return Some(operations);
                }
                NativePendingWorkKind::Resume(_) => return None,
            }
        }
        None
    }

    pub(super) fn normalize_pending_source_ranges(&mut self, plan: &RuntimePlan) {
        while self.pending_ops.front().is_some_and(|work| {
            matches!(&work.kind, NativePendingWorkKind::Source { position, role }
                if *role != NativeSourceRangeRole::FunctionRoot
                    && position.operations(plan).is_some_and(<[FlowOp]>::is_empty))
        }) {
            self.pending_ops.pop_front();
        }
    }

    /// A task return or Flow transfer waits until joined descendants drain.
    /// Returning to a caller continues the same task and does not join it.
    fn next_transition_completes_task(&self, plan: &RuntimePlan) -> bool {
        let returns_to_caller = self
            .active_function()
            .is_some_and(|frame| frame.continuation.returns_to_caller());
        for work in &self.pending_ops {
            match &work.kind {
                NativePendingWorkKind::Resume(_) => return false,
                NativePendingWorkKind::Source { position, role } => {
                    if let Some(operations) = position.operations(plan) {
                        if operations.is_empty() && *role != NativeSourceRangeRole::FunctionRoot {
                            continue;
                        }
                        return match operations.first() {
                            Some(FlowOp::Goto(_)) => true,
                            None | Some(FlowOp::Return(_) | FlowOp::ReturnExpr(_)) => {
                                !returns_to_caller
                            }
                            _ => false,
                        };
                    }
                    return !returns_to_caller && position.expression(plan).is_some();
                }
            }
        }
        !returns_to_caller
    }

    pub(super) fn function_root_position(&self) -> Option<&super::NativeCodeCursor> {
        match &self.pending_ops.front()?.kind {
            NativePendingWorkKind::Source {
                position,
                role: NativeSourceRangeRole::FunctionRoot,
            } => Some(position),
            _ => None,
        }
    }

    pub(super) fn function_root_position_mut(&mut self) -> Option<&mut super::NativeCodeCursor> {
        match &mut self.pending_ops.front_mut()?.kind {
            NativePendingWorkKind::Source {
                position,
                role: NativeSourceRangeRole::FunctionRoot,
            } => Some(position),
            _ => None,
        }
    }
}

impl Engine {
    /// Accepted Need publications and local Program results are internal work.
    /// A waiting fiber without either must not consume another source operation.
    pub(super) fn fiber_can_attempt_runtime_op(&self, fiber: &FlowFiber) -> bool {
        if let Some(pending) = &fiber.frame.pending_child_line_operation {
            return self
                .dialogue_activations
                .has_pending_line_outcome(pending.command());
        }
        !self.fiber_waits_for_lexical_defer(fiber)
            && !self.fiber_waits_for_join(fiber)
            && match fiber.frame.status {
                FlowFiberStatus::NeedWaiting(_)
                | FlowFiberStatus::ActionWaiting(_)
                | FlowFiberStatus::DurationWaiting(_)
                | FlowFiberStatus::WaitingMany(super::WaitingManyStatus::Program(_))
                | FlowFiberStatus::HostCall(_) => self.fiber_has_internal_work(fiber),
                _ => true,
            }
    }

    pub(super) fn fiber_waits_for_lexical_defer(&self, fiber: &FlowFiber) -> bool {
        let activation = fiber.owner.dialogue_activation();
        fiber
            .frame
            .control_stack
            .iter()
            .any(|entry| match &entry.kind {
                super::FlowControlStackEntryKind::Scope { defers, .. } => {
                    defers.inflight.is_some()
                        || (defers.exit.is_some()
                            && activation
                                .and_then(|id| self.dialogue_activations.active_line(id))
                                .is_some_and(|line| line.has_pending_commands()))
                }
                _ => false,
            })
    }

    pub(super) fn fiber_waits_for_join(&self, fiber: &FlowFiber) -> bool {
        let has_joined_work = self.has_joined_work_for(fiber.id);
        if fiber.program_cancellation_requested() {
            return has_joined_work;
        }
        if fiber.requests_scope_close() || !has_joined_work {
            return false;
        }
        match &fiber.frame.status {
            FlowFiberStatus::Running => fiber.frame.next_transition_completes_task(&self.plan),
            FlowFiberStatus::Choice(state) => state.selected_has_target(),
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_) => true,
            _ => false,
        }
    }

    /// Skip joined parents without consuming their code, rotating their frame,
    /// or charging a source operation. Suspended children retain their ordinary
    /// publication/input resumption path; closing owners still run cleanup.
    pub(super) fn next_child_fiber_index(&self) -> Option<usize> {
        self.child_fibers
            .iter()
            .position(|child| self.fiber_can_attempt_runtime_op(child))
    }
}
