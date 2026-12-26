//! Native scope cleanup for fibers outside a dialogue activation.

use super::{
    NativeDeferInFlight, NativeDeferScopeOwner, NativeDeferSource, NativeLexicalDeferred,
    inspect_defer_captures, take_defer_captures,
};
use crate::engine::{
    Engine, FlowControlStackEntryKind, FlowFiberId, FlowFiberOwner, FlowFiberStatus,
    RuntimeStepOutput, code_cursor::NativeSourceOperation, dialogue::DialogueExecutionError,
};
use crate::entry::schema::value_encoding::ValueAdmissionOrigin;
use crate::line_task::{LineRuntimeError, RuntimeLineDeferredRegistration};
use crate::plan::{FlowOp, RuntimeDeferOwner};
use crate::pure::RuntimeCallBackend;
use crate::runtime_id::{RuntimeDeferRegistrationId, RuntimeDeferSiteId};
use crate::scope::ScopeExit;
use crate::value::{
    AwbcRuntimeValueSnapshotError, RuntimeEvalError, RuntimeExprKind, RuntimeLocalReadMode,
    RuntimeRetainedValueAdmission,
};

impl Engine {
    pub(in crate::engine) fn register_flow_defer(
        &mut self,
        source: NativeSourceOperation,
    ) -> Result<(), DialogueExecutionError> {
        let Some(FlowOp::RegisterDefer {
            site,
            outcome,
            captures,
            owner: RuntimeDeferOwner::CurrentScope,
        }) = source.operation(&self.plan)
        else {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        };
        let Some(FlowControlStackEntryKind::Scope { defers, .. }) = self
            .fiber
            .frame
            .control_stack
            .last()
            .map(|entry| &entry.kind)
        else {
            return Err(LineRuntimeError::InvalidActivationOperation.into());
        };
        if defers.exit.is_some() {
            return Err(LineRuntimeError::InvalidDeferredTransition.into());
        }
        let identity = self
            .flow_defer_frontier
            .prepare()
            .ok_or(LineRuntimeError::DeferRegistrationIdentityExhausted)?;
        let source = NativeDeferSource::Control(source);
        let borrowed = inspect_defer_captures(&self.plan, &self.fiber.frame.env, *site, captures)?;
        let admit = || -> Result<(), AwbcRuntimeValueSnapshotError> {
            let mut admission = RuntimeRetainedValueAdmission::for_program(
                self.fiber.frame.program.clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            );
            self.admit_live_retained_values(&mut admission)?;
            admission.validate_metadata_collection_append(defers.deferred.len())?;
            source.admit(
                &mut admission,
                NativeDeferScopeOwner::Control,
                *site,
                Some(*outcome),
            )?;
            RuntimeLineDeferredRegistration::<crate::value::RuntimeValue>::admit_retained_header(
                &mut admission,
                identity.id(),
                *site,
                *outcome,
                borrowed.len(),
            )?;
            for (capture, value) in captures.iter().zip(borrowed.iter().copied()) {
                let RuntimeExprKind::Local(read) = capture.kind() else {
                    unreachable!("admitted defer capture is a local");
                };
                // A move is already counted at its source slot. Only a copy
                // adds another value root to the retained execution.
                if read.mode() == RuntimeLocalReadMode::Copy {
                    admission.validate_owned_borrowed(value.into())?;
                }
            }
            admission.admit_composite(ValueAdmissionOrigin::Live, |owner, resources| {
                RuntimeLineDeferredRegistration::<crate::value::RuntimeValue>::admit_original_capture_views(
                    *site,
                    borrowed.iter().map(|value| value.view()),
                    ValueAdmissionOrigin::Live,
                    owner.expect("flow defer admission retains the original executable"),
                    resources,
                )
            })?;
            admission.finish_presentation_custody()
        };
        admit().map_err(|source| RuntimeEvalError::NativeWorkAdmission {
            source: Box::new(source),
        })?;
        let values = take_defer_captures(&mut self.fiber.frame.env, captures);
        let id = self.flow_defer_frontier.commit(identity);
        let Some(FlowControlStackEntryKind::Scope { defers, .. }) = self
            .fiber
            .frame
            .control_stack
            .last_mut()
            .map(|entry| &mut entry.kind)
        else {
            unreachable!("admitted defer scope remains selected")
        };
        defers.deferred.push(NativeLexicalDeferred {
            packet: RuntimeLineDeferredRegistration::new(id, *site, *outcome, values),
            source,
        });
        Ok(())
    }

    /// Runs one scope transition under the same checkpoint as the fiber's
    /// other operations. A child holds the sole packet until completion.
    pub(in crate::engine) fn step_flow_defer_scope(
        &mut self,
        output: &mut RuntimeStepOutput,
        backend: &mut impl RuntimeCallBackend,
    ) -> Result<bool, DialogueExecutionError> {
        if !self.fiber.owner.owns_flow_defers() {
            return Ok(false);
        }
        if !self.fiber.frame.scope_defer_exit_pending() {
            return Ok(false);
        }
        let terminal = matches!(
            self.fiber.frame.status,
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
        );
        let requested_exit = if matches!(self.fiber.frame.status, FlowFiberStatus::Failed(_)) {
            ScopeExit::Failed
        } else if self.fiber.program_cancellation_requested() {
            ScopeExit::Cancelled
        } else {
            ScopeExit::Completed
        };
        let Some(scope) = self.fiber.frame.control_stack.len().checked_sub(1) else {
            return Err(LineRuntimeError::InvalidDeferredTransition.into());
        };
        let (exit, prepared) = match &self.fiber.frame.control_stack[scope].kind {
            FlowControlStackEntryKind::Scope { defers, .. } => {
                if defers.inflight.is_some() {
                    return Ok(false);
                }
                let exit = defers.exit.unwrap_or(requested_exit);
                let prepared = defers
                    .deferred
                    .iter()
                    .rposition(|registration| registration.packet.outcome_filter().matches(exit))
                    .map(|index| {
                        (
                            index,
                            self.inspect_deferred_line_child(&defers.deferred[index].packet),
                        )
                    });
                (exit, prepared)
            }
            _ => (requested_exit, None),
        };
        let mut drained = None;
        if let FlowControlStackEntryKind::Scope { defers, .. } =
            &mut self.fiber.frame.control_stack[scope].kind
        {
            if let Some((index, prepared)) = prepared {
                defers.freeze_exit(exit);
                defers.deferred.truncate(index + 1);
                let NativeLexicalDeferred { packet, source } = defers
                    .deferred
                    .pop()
                    .expect("preflight selected one cleanup");
                let prepared = match prepared {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        // An unstartable cleanup fails once. Keep the exit filter
                        // and drain the remaining registrations before reporting it.
                        defers.record_first_failure(|| error.into());
                        return Ok(true);
                    }
                };
                let registration = packet.id();
                let site = packet.site();
                defers.inflight = Some(NativeDeferInFlight {
                    id: registration,
                    site,
                    source,
                });
                let next_fiber_id = prepared.next_fiber_id;
                let child = self.build_prepared_defer_child(
                    self.fiber.id,
                    self.fiber.frame.presentation_bank,
                    packet,
                    prepared,
                    FlowFiberOwner::FlowDefer {
                        scope,
                        registration,
                        site,
                    },
                );
                self.child_fibers.push_back(child);
                self.next_fiber_id = next_fiber_id;
                self.run_child_next = true;
                return Ok(true);
            }
            drained = Some(std::mem::replace(
                defers,
                super::NativeLexicalDeferScope::new(),
            ));
        }
        let failure = drained
            .as_ref()
            .and_then(|scope| scope.failure.as_deref())
            .cloned();
        if let Err(error) = self.complete_deferred_scope_step(terminal, failure, output, backend) {
            if let Some(drained) = drained
                && let Some(entry) = self.fiber.frame.control_stack.get_mut(scope)
                && let FlowControlStackEntryKind::Scope { defers, .. } = &mut entry.kind
            {
                *defers = drained;
            }
            return Err(error.into());
        }
        if !self.fiber.frame.scope_defer_exit_pending()
            && matches!(self.fiber.owner, FlowFiberOwner::Executor)
            && let FlowFiberStatus::Failed(diagnostic) = &self.fiber.frame.status
        {
            output.diagnostics.push(diagnostic.clone());
        }
        Ok(true)
    }

    pub(in crate::engine) fn complete_flow_defer_child(
        &mut self,
        parent: Option<FlowFiberId>,
        scope: usize,
        registration: RuntimeDeferRegistrationId,
        site: RuntimeDeferSiteId,
        failure: Option<crate::step::RuntimeDiagnostic>,
    ) -> Result<(), LineRuntimeError> {
        let parent = parent.ok_or(LineRuntimeError::InvalidDeferredTransition)?;
        let fiber = if self.fiber.id == parent {
            &mut self.fiber
        } else {
            self.child_fibers
                .iter_mut()
                .find(|fiber| fiber.id == parent)
                .ok_or(LineRuntimeError::InvalidDeferredTransition)?
        };
        if fiber.frame.control_stack.len().checked_sub(1) != Some(scope) {
            return Err(LineRuntimeError::InvalidDeferredTransition);
        }
        let FlowControlStackEntryKind::Scope { defers, .. } =
            &mut fiber.frame.control_stack[scope].kind
        else {
            return Err(LineRuntimeError::InvalidDeferredTransition);
        };
        if defers
            .inflight
            .as_ref()
            .is_none_or(|row| row.id != registration || row.site != site)
        {
            return Err(LineRuntimeError::InvalidDeferredTransition);
        }
        defers.inflight = None;
        if let Some(failure) = failure {
            defers.record_first_failure(|| failure);
        }
        Ok(())
    }
}
