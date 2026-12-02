use super::super::host_call::NativeHostCallContinuation;
#[cfg(test)]
use crate::effect::RuntimeDropPolicy;
use crate::engine::DialogueRuntimePhase;
pub(crate) use crate::engine::defer::NativeLexicalDeferScope as DialogueActivationScope;
use crate::line_task::{
    LineRuntimeError, LineTaskLiveSnapshot, LineTaskLiveState, LineTaskReducerView,
    RuntimeDialogueAbandonedCommitProof, RuntimeDialogueActivationRegistry,
    RuntimeDialogueActivationState, RuntimeDialogueActivationTransaction,
    RuntimeDialogueCommitProof, RuntimeDialogueCommitReceipt, RuntimeDialoguePublishedCommitProof,
    RuntimeHandleDropReceipt, RuntimeLineHandleLedger, ScopeExit,
};
use crate::pattern::RuntimePattern;
use crate::presentation::RuntimeLineHostOutcome;
use crate::runtime_id::{
    DialogueActivationId, RuntimeLineHandleToken, RuntimeLocalDeclarationId, RuntimePlanTypeId,
};
use crate::step::{RuntimeDialogueContentEvent, RuntimeDialogueContentEventKind};
use crate::time::LogicalDuration;
use crate::value::ownership::RuntimeOwnedSlotId;
use crate::value::{RuntimeLocalBinding, RuntimeValue, RuntimeValueView};
use arcweft_character::id::CharacterId;
use std::collections::BTreeMap;
use thiserror::Error;

mod admission;

#[derive(Clone, Debug, Error, PartialEq)]
#[error("dialogue ingress rejected: {source}")]
pub(in crate::engine) struct DialogueIngressError {
    activation: Option<DialogueActivationId>,
    #[source]
    source: LineRuntimeError,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::engine) struct DialogueIngressReceipt {
    diagnostics: Vec<LineRuntimeError>,
}

impl DialogueIngressReceipt {
    pub(in crate::engine) fn into_diagnostics(self) -> Vec<LineRuntimeError> {
        self.diagnostics
    }
}

impl DialogueIngressError {
    pub(in crate::engine) const fn activation(&self) -> Option<&DialogueActivationId> {
        self.activation.as_ref()
    }

    pub(in crate::engine) fn into_source(self) -> LineRuntimeError {
        self.source
    }

    fn for_activation(activation: &DialogueActivationId, source: LineRuntimeError) -> Self {
        Self {
            activation: Some(activation.clone()),
            source,
        }
    }
}

/// Suspended dialogue line awaiting explicit host progression.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: crate::value::InertRuntimeValueStorage, O: crate::value::InertRuntimeValueStorage, C: crate::value::InertRuntimeValueStorage, E: serde::Serialize, R: serde::Serialize",
        deserialize = "V: crate::value::InertRuntimeValueStorage, O: crate::value::InertRuntimeValueStorage, C: crate::value::InertRuntimeValueStorage, E: serde::Deserialize<'de>, R: serde::Deserialize<'de>"
    )
)]
pub(crate) struct DialogueActivationFrame<
    V = RuntimeValue,
    O = crate::value::RuntimeOpaqueValue,
    C = crate::value::RuntimeCallableValue,
    E = super::super::NativeFlowExecutionFrame,
    R = LineTaskLiveState,
> {
    pub(in crate::engine) parent: super::super::FlowFiberId,
    pub(in crate::engine) line: crate::plan::RuntimeLineId,
    pub(in crate::engine) content: crate::runtime_id::RuntimeDialogueContentPlanId,
    pub(in crate::engine) target: Option<O>,
    pub(in crate::engine) task_group: crate::runtime_id::RuntimeLineTaskGroupId,
    /// Copyable external and activation-local inputs for unscheduled line work.
    pub(in crate::engine) task_inputs: Box<[RuntimeLocalBinding<V>]>,
    /// The same execution frame used by ordinary fibers. The parent continuation
    /// and this frame never own each other's bindings or invocation stack.
    pub(in crate::engine) execution: E,
    pub(in crate::engine) line_task: DialogueLineTaskState<R>,
    /// Logical time accumulated while this line has been active.
    pub(in crate::engine) elapsed: crate::time::LogicalDuration,
    pub(in crate::engine) phase: DialogueRuntimePhase,
    pub(in crate::engine) origin: DialogueOrigin,
    pub(in crate::engine) voice: crate::presentation::RuntimeDialogueVoiceState,
    pub(in crate::engine) values: Box<[crate::plan::RuntimeDialogueValueBinding<V>]>,
    /// Exact callback closures captured when this dialogue content was
    /// activated. Reveal selects these rows by effect site; it never scans
    /// ordinary value slots for a callback.
    pub(in crate::engine) effect_callbacks:
        Box<[crate::value::RuntimeDialogueContentEffectBinding<C>]>,
    pub(in crate::engine) activation_pc: usize,
    /// An `out` has staged the line result and exited the line-plan
    /// continuation. Only active lexical scopes may still unwind before reveal.
    pub(in crate::engine) exiting_for_result: bool,
    /// Pre-reveal lexical scopes, retained with the activation transaction
    /// across host commands and deferred-child suspension.
    pub(in crate::engine) scopes: Vec<DialogueActivationScope<V>>,
    pub(in crate::engine) pending_scope_result:
        Option<super::scope::PendingActivationScopeResult<V>>,
    pub(in crate::engine) pending_line_operation: Option<PendingLineOperation<V>>,
    pub(in crate::engine) pending_host_call: Option<NativeHostCallContinuation>,
    pub(in crate::engine) failure: Option<String>,
}

/// The reached Dialogue operation owns the result binder for the life of the
/// activation. Codec input can name an operation, never provide a pattern.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) enum DialogueOrigin {
    Operation(super::super::NativeSourceOperation),
    #[cfg(test)]
    Fixture(crate::plan::RuntimeDialogueResultTarget),
}

impl serde::Serialize for DialogueOrigin {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Operation(source) => source.serialize(serializer),
            #[cfg(test)]
            Self::Fixture(_) => Err(serde::ser::Error::custom(
                "fixture has no original Dialogue",
            )),
        }
    }
}

impl<'de> serde::Deserialize<'de> for DialogueOrigin {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        super::super::NativeSourceOperation::deserialize(deserializer).map(Self::Operation)
    }
}

impl DialogueOrigin {
    fn result_target<'a>(
        &'a self,
        plan: &'a crate::plan::RuntimePlan,
        content: crate::runtime_id::RuntimeDialogueContentPlanId,
    ) -> Result<&'a crate::plan::RuntimeDialogueResultTarget, LineRuntimeError> {
        let source = match self {
            Self::Operation(source) => source,
            #[cfg(test)]
            Self::Fixture(target) => return Ok(target),
        };
        match source.operation(plan) {
            Some(crate::plan::FlowOp::Dialogue {
                content: original,
                result,
                ..
            }) if *original == content => Ok(result),
            _ => Err(LineRuntimeError::InvalidActivationOperation),
        }
    }
}

type NativeDialogueBindingRollbackImage =
    RuntimeLocalBinding<crate::value::AwbcRuntimeValueSnapshot>;
type NativeDialogueValueRollbackImage =
    crate::plan::RuntimeDialogueValueBinding<crate::value::AwbcRuntimeValueSnapshot>;
type NativeDialogueScopeRollbackImage =
    DialogueActivationScope<crate::value::AwbcRuntimeValueSnapshot>;
type NativePendingLineOperationRollbackImage =
    PendingLineOperation<crate::value::AwbcRuntimeValueSnapshot>;
type NativeDialogueActivationFrameRollbackImage = DialogueActivationFrame<
    crate::value::AwbcRuntimeValueSnapshot,
    crate::value::AwbcRuntimeValueSnapshot,
    crate::value::AwbcRuntimeValueSnapshot,
    super::super::NativeFlowExecutionFrameRollbackImage<()>,
    LineTaskLiveSnapshot,
>;
type NativeEngineDialogueFrameRollbackImage =
    EngineDialogueActivationFrame<NativeDialogueActivationFrameRollbackImage>;

impl<V, O, C, E, R> DialogueActivationFrame<V, O, C, E, R> {
    pub(in crate::engine) fn result_target<'a>(
        &'a self,
        plan: &'a crate::plan::RuntimePlan,
    ) -> Result<&'a crate::plan::RuntimeDialogueResultTarget, LineRuntimeError> {
        self.origin.result_target(plan, self.content)
    }

    pub(in crate::engine) fn activation_operation<'a>(
        &self,
        plan: &'a crate::plan::RuntimePlan,
    ) -> Option<&'a crate::plan::FlowOp> {
        plan.line_task_groups()
            .get(self.task_group.index())?
            .activation_ops()
            .get(self.activation_pc)
    }

    pub(in crate::engine) fn activation_source(
        &self,
        plan: &crate::plan::RuntimePlan,
    ) -> Option<super::super::NativeSourceOperation> {
        use crate::plan::code::{RuntimeCodeOwner, RuntimeLineCodeBody};
        super::super::NativeCodeCursor::root(
            plan,
            RuntimeCodeOwner::LineTask {
                group: self.task_group,
                body: RuntimeLineCodeBody::Activation,
            },
        )?
        .source_operation_at_offset(plan, self.activation_pc)
    }

    pub(in crate::engine) fn scope_result_handle_slots(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        activation: &DialogueActivationId,
    ) -> Result<BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId>, LineRuntimeError>
    where
        V: crate::value::RuntimeStoredValue,
    {
        let mut slots = BTreeMap::new();
        if let Some(pending) = &self.pending_scope_result {
            for handle in pending
                .value
                .borrowed_view()
                .line_handle_projection()
                .map_err(|_| LineRuntimeError::InvalidHandlePayload)?
            {
                let slot = RuntimeOwnedSlotId::NativeDialogueScopeResult {
                    execution,
                    activation: *activation,
                };
                if slots.insert(handle.token().clone(), slot).is_some() {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence);
                }
            }
        }
        Ok(slots)
    }

    pub(in crate::engine) fn received_scoped_defer_slots(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        activation: &DialogueActivationId,
    ) -> Result<BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId>, LineRuntimeError>
    where
        V: crate::value::RuntimeStoredValue,
    {
        let mut slots = BTreeMap::new();
        for scope in &self.scopes {
            for deferred in &scope.deferred {
                for (token, slot) in deferred
                    .packet
                    .received_handle_slots(execution, activation)?
                {
                    if slots.insert(token, slot).is_some() {
                        return Err(LineRuntimeError::DuplicateHandleOccurrence);
                    }
                }
            }
        }
        Ok(slots)
    }

    fn admit_scoped_defer_registrations<L>(
        &self,
        line: &RuntimeDialogueActivationState<RuntimePlanTypeId, L>,
    ) -> Result<(), LineRuntimeError> {
        let ids = self.scopes.iter().flat_map(|scope| scope.ids());
        line.admit_restored_scoped_defer_registrations(ids)
    }

    fn validate_parent(
        &self,
        activation: &DialogueActivationId,
        next_fiber_id: u64,
    ) -> Result<(), crate::line_task::RuntimeDialogueRegistrySnapshotError> {
        if self.parent.0 >= next_fiber_id
            || !self.parent.matches_persistent(activation.owner_fiber())
        {
            return Err(
                crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame {
                    message: "dialogue parent fiber differs from its allocated activation owner"
                        .into(),
                },
            );
        }
        Ok(())
    }

    fn admit_line_state<L>(
        &self,
        activation: &DialogueActivationId,
        line: &RuntimeDialogueActivationState<RuntimePlanTypeId, L>,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> Result<(), crate::line_task::RuntimeDialogueRegistrySnapshotError>
    where
        R: LineTaskReducerView + serde::Serialize,
    {
        self.admit_pending_line_command(activation, line, admission)?;
        use crate::line_task::RuntimeDialogueResultState;
        if let RuntimeDialogueResultState::Committed { ty, .. }
        | RuntimeDialogueResultState::Selected { ty, .. }
        | RuntimeDialogueResultState::Publishing { ty, .. } = line.result()
        {
            let Some(crate::task::RuntimeProgramOwner::Plan(plan)) = admission.program_owner()
            else {
                return Err(LineRuntimeError::InvalidRestoredResultState.into());
            };
            if self.result_target(plan)?.ty() != *ty {
                return Err(LineRuntimeError::InvalidRestoredResultState.into());
            }
        }
        let DialogueLineTaskState::Live(reducer) = &self.line_task else {
            return Ok(());
        };
        let invalid =
            |message: &str| crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame {
                message: message.to_owned(),
            };
        let owner = admission
            .program_owner()
            .cloned()
            .ok_or_else(|| invalid("native reducer requires its original program"))?;
        let crate::task::RuntimeProgramOwner::Plan(plan) = owner else {
            return Err(invalid(
                "native reducer requires its original Plan executable",
            ));
        };
        admission.validate_metadata(&(self.content, self.task_group.index()))?;
        if activation.content() != self.content {
            return Err(invalid(
                "native reducer frame content differs from its activation",
            ));
        }
        let content = plan
            .dialogue_content()
            .get(self.content)
            .ok_or_else(|| invalid("native reducer content is absent from its original program"))?;
        if content.line_task_group() != Some(self.task_group) {
            return Err(invalid(
                "native reducer group differs from its original content",
            ));
        }
        let group = plan
            .line_task_groups()
            .get(self.task_group.index())
            .ok_or_else(|| invalid("native reducer group is absent from its original program"))?;
        admission.validate_metadata(reducer)?;
        crate::line_task::admit_reducer_for_plan(group, reducer)?;
        line.restore_admit_reducer(activation, group, reducer)?;
        Ok(())
    }
}

impl Clone for NativeDialogueActivationFrameRollbackImage {
    fn clone(&self) -> Self {
        Self {
            parent: self.parent,
            line: self.line.clone(),
            content: self.content,
            target: self.target.clone(),
            task_group: self.task_group,
            task_inputs: self.task_inputs.clone(),
            execution: self.execution.clone(),
            line_task: self.line_task.clone(),
            elapsed: self.elapsed,
            phase: self.phase,
            origin: self.origin.clone(),
            voice: self.voice.clone(),
            values: self.values.clone(),
            effect_callbacks: self.effect_callbacks.clone(),
            activation_pc: self.activation_pc,
            exiting_for_result: self.exiting_for_result,
            scopes: self.scopes.clone(),
            pending_scope_result: self.pending_scope_result.clone(),
            pending_line_operation: self.pending_line_operation.clone(),
            pending_host_call: self.pending_host_call.clone(),
            failure: self.failure.clone(),
        }
    }
}

impl Clone for NativeEngineDialogueFrameRollbackImage {
    fn clone(&self) -> Self {
        Self {
            frame: self.frame.clone(),
            inbox: self.inbox.clone(),
        }
    }
}

impl Clone for NativePendingLineOperationRollbackImage {
    fn clone(&self) -> Self {
        match self {
            Self::AcquireActor {
                command,
                value,
                token,
            } => Self::AcquireActor {
                command: command.clone(),
                value: value.clone(),
                token: token.clone(),
            },
            Self::ActorLook {
                command,
                value,
                token,
            } => Self::ActorLook {
                command: command.clone(),
                value: value.clone(),
                token: token.clone(),
            },
            Self::StartVoice { command } => Self::StartVoice {
                command: command.clone(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DialogueActivationStoreRollbackImage {
    registry: crate::line_task::RuntimeDialogueRegistrySaveSnapshot<
        NativeEngineDialogueFrameRollbackImage,
        RuntimePlanTypeId,
    >,
    /// Private rollback restores these active rows to the execution stack.
    /// The frames themselves appear only once, in their registry rows.
    inline_order: Box<[DialogueActivationId]>,
}

impl DialogueActivationStoreRollbackImage {
    pub(in crate::engine) fn published_lease(
        &self,
        token: &RuntimeLineHandleToken,
    ) -> Option<&crate::line_task::RuntimeHandleLease> {
        self.registry.published_lease(token)
    }

    pub(in crate::engine) fn admit_inline_order(
        &self,
        fiber: crate::runtime_id::RuntimePersistentFiberId,
        limits: crate::entry::RuntimeSchemaLimits,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> Result<(), String> {
        let order = &self.inline_order;
        if !order.is_empty() && !limits.permits_depth(order.len()) {
            return Err("native inline dialogue stack exceeds the retained depth limit".into());
        }
        admission
            .validate_metadata_collection(order.len())
            .map_err(|error| error.to_string())?;
        let mut seen = std::collections::BTreeSet::new();
        for activation in order {
            admission
                .validate_metadata(activation)
                .map_err(|error| error.to_string())?;
            if activation.owner_fiber() != fiber
                || self.registry.active_line(activation).is_none()
                || !seen.insert(*activation)
            {
                return Err("native inline dialogue stack differs from its active owners".into());
            }
        }
        Ok(())
    }

    pub(in crate::engine) fn admit_values(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
        expected_deferred_children: &BTreeMap<
            DialogueActivationId,
            (
                crate::runtime_id::RuntimeDeferRegistrationId,
                crate::runtime_id::RuntimeDeferSiteId,
            ),
        >,
        execution_for_parent: impl Fn(
            super::super::FlowFiberId,
        ) -> Option<crate::runtime_id::ExecutionInstanceId>,
        parent_cancels_program: impl Fn(super::super::FlowFiberId, &DialogueActivationId) -> bool,
        child_borrows_actor: impl Fn(
            &crate::presentation::RuntimeLineCommandId,
            &RuntimeLineHandleToken,
            RuntimeOwnedSlotId,
        ) -> bool,
        mut admit_waits: impl FnMut(
            &super::super::NativeFlowExecutionFrameRollbackImage<()>,
            Option<&NativeHostCallContinuation>,
        ) -> Result<(), crate::value::AwbcRuntimeValueSnapshotError>,
    ) -> Result<(), crate::line_task::RuntimeDialogueRegistrySnapshotError> {
        use crate::plan::{FlowOp, RuntimeLineOperation};
        use crate::task::RuntimeProgramOwner;
        use crate::value::RuntimeHandleKind;

        let owner = admission.program_owner().cloned();
        let Some(RuntimeProgramOwner::Plan(plan)) = &owner else {
            return Err(LineRuntimeError::InvalidRestoredResultState.into());
        };
        self.registry.admit_retained(
            admission,
            expected_deferred_children,
            |active, command, token, slot| {
                if child_borrows_actor(command, token, slot) {
                    return true;
                }
                let frame = &active.frame;
                let Some(PendingLineOperation::ActorLook {
                    command: pending, ..
                }) = &frame.pending_line_operation
                else {
                    return false;
                };
                let Some(FlowOp::LineOperation {
                    operation: RuntimeLineOperation::ActorLook { actor, .. },
                    ..
                }) = frame.activation_operation(plan)
                else {
                    return false;
                };
                pending == command
                    && execution_for_parent(frame.parent).is_some_and(|execution| {
                        slot == RuntimeOwnedSlotId::native_dialogue_local(
                            execution,
                            *command.activation(),
                            actor.local(),
                        )
                    })
                    && frame
                        .execution
                        .env
                        .get_stored(actor.local())
                        .is_some_and(|value| {
                            RuntimeLineHandleLedger::decode_affine_handle(
                                value.view(),
                                RuntimeHandleKind::StageActor,
                            )
                            .is_ok_and(|borrowed| &borrowed == token)
                        })
            },
            |_, active, value, retired| {
                let result = active.frame.result_target(plan)?;
                for token in retired {
                    let destinations = crate::pattern::runtime_pattern_handle_destinations_view(
                        result.pattern(),
                        value,
                        token,
                    )
                    .map_err(|_| LineRuntimeError::InvalidRestoredResultState)?;
                    if !destinations.is_empty() {
                        return Err(LineRuntimeError::InvalidRestoredResultState);
                    }
                }
                Ok(())
            },
        )?;
        self.registry.try_visit_active(|activation, active, line| {
            admission.validate_metadata(&active.inbox)?;
            RuntimeLineHostOutcome::admit_queue(&active.inbox.line_outcomes, activation)?;
            line.admit_voice_state(activation, &active.frame.voice)?;
            active.inbox.validate_input_actions(
                activation,
                active.frame.phase,
                &active.frame.line_task,
            )?;
            active.frame.admit_scoped_defer_registrations(line)?;
            if matches!(&active.frame.line_task, DialogueLineTaskState::Live(reducer) if reducer.program_owner_cancelled())
                && (active.frame.phase != DialogueRuntimePhase::Closing || !parent_cancels_program(active.frame.parent, activation))
            {
                return Err(crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame {
                    message: "cancelled dialogue has no cancelling original Program receiver".into(),
                });
            }
            active.frame.admit_line_state(activation, line, admission)
        })?;
        self.registry.try_visit_active(|_, active, _| {
            active
                .frame
                .admit_frame_roots(
                    admission,
                    active.frame.execution.env.function_instantiation(),
                    |frame, admission| {
                        frame.admit_detached_dialogue_values(admission)?;
                        admit_waits(frame, active.frame.pending_host_call.as_ref())
                    },
                )
                .map_err(Into::into)
        })
    }

    pub(in crate::engine) fn validate_parent_allocations(
        &self,
        next_fiber_id: u64,
    ) -> Result<(), String> {
        self.registry
            .try_visit_active(|activation, active, _| {
                if active.frame.execution.presentation_bank
                    != (crate::runtime_id::RuntimePresentationBankId::Dialogue {
                        activation: *activation,
                    })
                {
                    return Err(
                        crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame {
                            message: "dialogue presentation bank differs from its activation"
                                .into(),
                        },
                    );
                }
                active.frame.validate_parent(activation, next_fiber_id)
            })
            .map_err(|error| error.to_string())
    }

    pub(crate) fn active_line(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<&crate::line_task::AwbcRuntimeDialogueActivationSnapshot<RuntimePlanTypeId>> {
        self.registry.active_line(activation)
    }

    pub(in crate::engine) fn pending_activation_line_command(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<&crate::presentation::RuntimeLineCommandId> {
        self.registry
            .active_frame(activation)?
            .frame
            .pending_line_operation
            .as_ref()
            .map(PendingLineOperation::command)
    }

    pub(in crate::engine) fn active_defer_state(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<
        crate::engine::defer::NativeReachedLineDefers<'_, crate::value::AwbcRuntimeValueSnapshot>,
    > {
        let mut reached = None;
        self.registry
            .try_visit_active(|id, active, line| {
                if id == activation {
                    reached = Some((line, active.frame.scopes.as_slice()));
                }
                Ok::<(), std::convert::Infallible>(())
            })
            .expect("borrowing active dialogue defer state is infallible");
        reached
    }
}

fn inert_dialogue_value(
    value: &RuntimeValue,
    owner: &crate::task::RuntimeProgramOwner,
) -> Result<crate::value::AwbcRuntimeValueSnapshot, String> {
    crate::value::AwbcRuntimeValueSnapshot::from_admitted_runtime_value(value, owner)
        .map_err(|error| error.to_string())
}

fn live_dialogue_value(
    image: crate::value::AwbcRuntimeValueSnapshot,
    owner: &crate::task::RuntimeProgramOwner,
) -> Result<RuntimeValue, String> {
    image
        .into_admitted_runtime_value(owner)
        .map_err(|error| error.to_string())
}

impl NativeDialogueBindingRollbackImage {
    fn from_live(
        binding: &RuntimeLocalBinding,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        Ok(Self {
            local: binding.local,
            value: inert_dialogue_value(&binding.value, owner)?,
        })
    }

    fn into_live(
        self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<RuntimeLocalBinding, String> {
        Ok(RuntimeLocalBinding {
            local: self.local,
            value: live_dialogue_value(self.value, owner)?,
        })
    }
}

impl NativePendingLineOperationRollbackImage {
    pub(in crate::engine) fn from_live(
        pending: &PendingLineOperation,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        Ok(match pending {
            PendingLineOperation::AcquireActor {
                command,
                value,
                token,
            } => Self::AcquireActor {
                command: command.clone(),
                value: inert_dialogue_value(value, owner)?,
                token: token.clone(),
            },
            PendingLineOperation::ActorLook {
                command,
                value,
                token,
            } => Self::ActorLook {
                command: command.clone(),
                value: inert_dialogue_value(value, owner)?,
                token: token.clone(),
            },
            PendingLineOperation::StartVoice { command } => Self::StartVoice {
                command: command.clone(),
            },
        })
    }

    pub(in crate::engine) fn into_live(
        self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<PendingLineOperation, String> {
        Ok(match self {
            Self::AcquireActor {
                command,
                value,
                token,
            } => PendingLineOperation::AcquireActor {
                command,
                value: live_dialogue_value(value, owner)?,
                token,
            },
            Self::ActorLook {
                command,
                value,
                token,
            } => PendingLineOperation::ActorLook {
                command,
                value: live_dialogue_value(value, owner)?,
                token,
            },
            Self::StartVoice { command } => PendingLineOperation::StartVoice { command },
        })
    }
}

impl DialogueActivationFrame {
    fn snapshot_admitted(
        &self,
        execution: &super::super::NativeFlowExecutionFrame,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<NativeDialogueActivationFrameRollbackImage, String> {
        Ok(NativeDialogueActivationFrameRollbackImage {
            parent: self.parent,
            line: self.line.clone(),
            content: self.content,
            target: self
                .target
                .as_ref()
                .map(|target| {
                    crate::value::AwbcRuntimeValueSnapshot::from_admitted_opaque(target, owner)
                        .map_err(|error| error.to_string())
                })
                .transpose()?,
            task_group: self.task_group,
            task_inputs: self
                .task_inputs
                .iter()
                .map(|binding| NativeDialogueBindingRollbackImage::from_live(binding, owner))
                .collect::<Result<_, String>>()?,
            execution: execution.snapshot_detached_with_admitted_values(owner)?,
            line_task: match &self.line_task {
                DialogueLineTaskState::NotStarted => DialogueLineTaskState::NotStarted,
                DialogueLineTaskState::Live(state) => DialogueLineTaskState::Live(state.snapshot()),
                DialogueLineTaskState::Closed(exit) => DialogueLineTaskState::Closed(*exit),
            },
            elapsed: self.elapsed,
            phase: self.phase,
            origin: self.origin.clone(),
            voice: self.voice.clone(),
            values: self
                .values
                .iter()
                .map(|binding| {
                    Ok(NativeDialogueValueRollbackImage {
                        slot: binding.slot,
                        role: binding.role,
                        value: inert_dialogue_value(&binding.value, owner)?,
                    })
                })
                .collect::<Result<_, String>>()?,
            effect_callbacks: self
                .effect_callbacks
                .iter()
                .map(|binding| {
                    Ok(crate::value::RuntimeDialogueContentEffectBinding::new(
                        binding.site(),
                        crate::value::AwbcRuntimeValueSnapshot::from_admitted_callable(
                            binding.callback(),
                            owner,
                        )
                        .map_err(|error| error.to_string())?,
                    ))
                })
                .collect::<Result<_, String>>()?,
            activation_pc: self.activation_pc,
            exiting_for_result: self.exiting_for_result,
            scopes: self
                .scopes
                .iter()
                .map(|scope| NativeDialogueScopeRollbackImage::from_live(scope, owner))
                .collect::<Result<_, String>>()?,
            pending_scope_result: self
                .pending_scope_result
                .as_ref()
                .map(|pending| {
                    Ok::<_, String>(super::scope::PendingActivationScopeResult {
                        operation: pending.operation,
                        scope_depth: pending.scope_depth,
                        value: inert_dialogue_value(&pending.value, owner)?,
                    })
                })
                .transpose()?,
            pending_line_operation: self
                .pending_line_operation
                .as_ref()
                .map(|pending| NativePendingLineOperationRollbackImage::from_live(pending, owner))
                .transpose()?,
            pending_host_call: self.pending_host_call.clone(),
            failure: self.failure.clone(),
        })
    }

    fn from_admitted_rollback_image(
        image: NativeDialogueActivationFrameRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        let target = image
            .target
            .map(|saved| {
                let RuntimeValue::Opaque(value) = live_dialogue_value(saved, owner)? else {
                    return Err("dialogue rollback target is not opaque".to_owned());
                };
                Ok(value)
            })
            .transpose()?;
        Ok(Self {
            parent: image.parent,
            line: image.line,
            content: image.content,
            target,
            task_group: image.task_group,
            task_inputs: image
                .task_inputs
                .into_iter()
                .map(|binding| binding.into_live(owner))
                .collect::<Result<Vec<_>, String>>()?
                .into_boxed_slice(),
            execution: super::super::NativeFlowExecutionFrame::from_image_with_admitted_values(
                image.execution.bind_program(owner.clone()),
                owner,
            )?,
            line_task: match image.line_task {
                DialogueLineTaskState::NotStarted => DialogueLineTaskState::NotStarted,
                DialogueLineTaskState::Live(state) => {
                    DialogueLineTaskState::Live(LineTaskLiveState::from_admitted_snapshot(state))
                }
                DialogueLineTaskState::Closed(exit) => DialogueLineTaskState::Closed(exit),
            },
            elapsed: image.elapsed,
            phase: image.phase,
            origin: image.origin,
            voice: image.voice,
            values: image
                .values
                .into_iter()
                .map(|binding| {
                    Ok(crate::plan::RuntimeDialogueValueBinding {
                        slot: binding.slot,
                        role: binding.role,
                        value: live_dialogue_value(binding.value, owner)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?
                .into_boxed_slice(),
            effect_callbacks: image
                .effect_callbacks
                .into_iter()
                .map(|binding| {
                    let (site, saved) = binding.into_parts();
                    let RuntimeValue::Callable(callback) = live_dialogue_value(saved, owner)?
                    else {
                        return Err("dialogue rollback callback is not callable".to_owned());
                    };
                    Ok(crate::value::RuntimeDialogueContentEffectBinding::new(
                        site, callback,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?
                .into_boxed_slice(),
            activation_pc: image.activation_pc,
            exiting_for_result: image.exiting_for_result,
            scopes: image
                .scopes
                .into_iter()
                .map(|scope| scope.into_live(owner))
                .collect::<Result<_, String>>()?,
            pending_scope_result: image
                .pending_scope_result
                .map(|pending| {
                    Ok::<_, String>(super::scope::PendingActivationScopeResult {
                        operation: pending.operation,
                        scope_depth: pending.scope_depth,
                        value: live_dialogue_value(pending.value, owner)?,
                    })
                })
                .transpose()?,
            pending_line_operation: image
                .pending_line_operation
                .map(|pending| pending.into_live(owner))
                .transpose()?,
            pending_host_call: image.pending_host_call,
            failure: image.failure,
        })
    }
}

impl DialogueActivationFrame {
    pub(in crate::engine) fn task_inputs_for_reveal(
        &self,
        shared: &[RuntimeLocalDeclarationId],
    ) -> Result<Box<[RuntimeLocalBinding]>, LineRuntimeError> {
        let mut inputs = Vec::with_capacity(shared.len());
        for local in shared {
            let value = self
                .execution
                .env
                .get(*local)
                .ok_or(LineRuntimeError::UnknownOwnedLocal { local: *local })?;
            if !value.ownership().permits_copy() {
                return Err(LineRuntimeError::AffineGroupCapture);
            }
            inputs.push(RuntimeLocalBinding {
                local: *local,
                value: value.clone(),
            });
        }
        Ok(inputs.into_boxed_slice())
    }
}

/// Durable step ingress owned by one activation until its executor phase can
/// consume each channel exactly once.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct DialogueStepInbox {
    content_events: Vec<RuntimeDialogueContentEventKind>,
    input_actions: Vec<crate::step::RuntimeDialogueInputActionEvent>,
    line_outcomes: Vec<crate::presentation::RuntimeLineHostOutcome>,
    advance: bool,
}

impl DialogueStepInbox {
    fn validate_input_actions(
        &self,
        activation: &DialogueActivationId,
        phase: DialogueRuntimePhase,
        line_task: &DialogueLineTaskState<impl LineTaskReducerView>,
    ) -> Result<(), LineRuntimeError> {
        if self.input_actions.is_empty() {
            return Ok(());
        }
        if self
            .input_actions
            .iter()
            .any(|event| event.activation() != activation)
        {
            return Err(LineRuntimeError::WrongActivation);
        }
        let DialogueLineTaskState::Live(live) = line_task else {
            return Err(LineRuntimeError::DialogueIngressNotReady {
                activation: *activation,
            });
        };
        if phase != DialogueRuntimePhase::Ready {
            return Err(LineRuntimeError::DialogueIngressNotReady {
                activation: *activation,
            });
        }
        live.inspect_input_action_events(self.input_actions.iter())?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum DialogueLineTaskState<R = LineTaskLiveState> {
    NotStarted,
    Live(R),
    Closed(ScopeExit),
}

impl DialogueLineTaskState {
    pub(in crate::engine) fn closed_exit(&self) -> Option<ScopeExit> {
        match self {
            Self::NotStarted => None,
            Self::Live(task) => task.closed_exit(),
            Self::Closed(exit) => Some(*exit),
        }
    }
}

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound = "V: crate::value::InertRuntimeValueStorage"
)]
pub(crate) enum PendingLineOperation<V = RuntimeValue> {
    AcquireActor {
        command: crate::presentation::RuntimeLineCommandId,
        value: V,
        token: crate::runtime_id::RuntimeLineHandleToken,
    },
    ActorLook {
        command: crate::presentation::RuntimeLineCommandId,
        value: V,
        token: crate::runtime_id::RuntimeLineHandleToken,
    },
    StartVoice {
        command: crate::presentation::RuntimeLineCommandId,
    },
}

impl<V> PendingLineOperation<V> {
    pub(in crate::engine) fn declaration<'a>(
        &self,
        operation: Option<&'a crate::plan::FlowOp>,
    ) -> Option<(
        Option<&'a RuntimePattern>,
        &'a crate::plan::RuntimeLineOperation,
    )> {
        use crate::plan::{FlowOp, RuntimeLineOperation};
        let FlowOp::LineOperation { binding, operation } = operation? else {
            return None;
        };
        match (self, operation) {
            (Self::AcquireActor { .. }, RuntimeLineOperation::AcquireActor { .. })
            | (Self::ActorLook { .. }, RuntimeLineOperation::ActorLook { .. })
            | (Self::StartVoice { .. }, RuntimeLineOperation::VoiceHandle { .. }) => {
                Some((binding.as_ref(), operation))
            }
            _ => None,
        }
    }

    pub(in crate::engine) const fn command(&self) -> &crate::presentation::RuntimeLineCommandId {
        match self {
            Self::AcquireActor { command, .. }
            | Self::ActorLook { command, .. }
            | Self::StartVoice { command } => command,
        }
    }

    pub(in crate::engine) fn matches_issued(
        &self,
        operation: &crate::plan::RuntimeLineOperation,
        issued: &crate::presentation::RuntimeLineHostCommand,
    ) -> bool {
        use crate::plan::RuntimeLineOperation;
        use crate::presentation::{
            RuntimeLineHostCommand as Host, RuntimeStageCommand as Stage,
            RuntimeVoiceCommand as Voice,
        };
        if self.command() != issued.command() {
            return false;
        }
        match (self, operation, issued) {
            (
                Self::AcquireActor { token, .. },
                RuntimeLineOperation::AcquireActor {
                    site,
                    character,
                    scope,
                },
                Host::Stage(Stage::AcquireActor {
                    actor,
                    character: actual,
                    scope: actual_scope,
                    ..
                }),
            ) => {
                token == actor
                    && token.activation() == issued.command().activation()
                    && token.site() == *site
                    && character == actual
                    && scope == actual_scope
            }
            (
                Self::ActorLook { token, .. },
                RuntimeLineOperation::ActorLook {
                    site, character, ..
                },
                Host::Stage(Stage::SetCharacterLook {
                    cue,
                    character: actual,
                    ..
                }),
            ) => {
                token == cue
                    && token.activation() == issued.command().activation()
                    && token.site() == *site
                    && character == actual
            }
            (
                Self::StartVoice { .. },
                RuntimeLineOperation::VoiceHandle { .. },
                Host::Voice(Voice::StartDialogueVoice { .. }),
            ) => true,
            _ => false,
        }
    }
}

/// Sole engine execution owner of dialogue frames and their line-runtime
/// transaction state. Fiber suspension retains only the activation identity
/// and its published execution phase, never the activation's values.
#[derive(Debug, Default, PartialEq)]
pub struct DialogueActivationStore {
    registry: RuntimeDialogueActivationRegistry<EngineDialogueActivationFrame, RuntimePlanTypeId>,
    pub(in crate::engine) inline_stack: Vec<DialogueActivationTransaction>,
}

impl DialogueActivationStore {
    pub(in crate::engine) fn pending_voice_commands(
        &self,
    ) -> Vec<crate::presentation::RuntimeLineHostCommand> {
        self.registry
            .pending_host_commands()
            .filter(|command| {
                matches!(
                    command,
                    crate::presentation::RuntimeLineHostCommand::Voice(_)
                )
            })
            .cloned()
            .collect()
    }

    pub(in crate::engine) fn pending_stage_commands(
        &self,
    ) -> Vec<crate::presentation::RuntimeStageCommand> {
        self.registry
            .pending_host_commands()
            .filter_map(|command| match command {
                crate::presentation::RuntimeLineHostCommand::Stage(stage) => Some(stage.clone()),
                crate::presentation::RuntimeLineHostCommand::Voice(_) => None,
            })
            .collect()
    }

    pub(in crate::engine) fn stage_actor_leases(
        &self,
    ) -> impl Iterator<Item = &crate::line_task::RuntimeHandleLease> {
        self.registry.stage_actor_leases()
    }

    pub(in crate::engine) fn queued_stage_outcomes(
        &self,
    ) -> impl Iterator<Item = &crate::presentation::RuntimeStageCommandOutcome> {
        self.registry
            .active_frames()
            .flat_map(|frame| &frame.inbox.line_outcomes)
            .filter_map(RuntimeLineHostOutcome::as_stage)
    }

    pub(in crate::engine) fn active_presentation_frame(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<(
        super::super::FlowFiberId,
        &super::super::NativeFlowExecutionFrame,
    )> {
        let frame = &self.registry.active_frame(activation)?.frame;
        (frame.execution.presentation_bank
            == crate::runtime_id::RuntimePresentationBankId::Dialogue {
                activation: *activation,
            })
        .then_some((frame.parent, &frame.execution))
    }

    pub(in crate::engine) fn active_presentation_frame_mut(
        &mut self,
        activation: &DialogueActivationId,
    ) -> Option<&mut super::super::NativeFlowExecutionFrame> {
        self.active_presentation_frame(activation)?;
        Some(&mut self.registry.active_frame_mut(activation)?.frame.execution)
    }

    pub(in crate::engine) fn inspect_received_defer_capture(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        handle: &crate::value::ownership::RuntimeAffineLineHandle,
        slot: RuntimeOwnedSlotId,
    ) -> Result<(), LineRuntimeError> {
        self.registry
            .inspect_received_defer_capture(execution, handle, slot)
    }
    pub(in crate::engine) fn extend_received_frame_handle_owners(
        &self,
        execution_for_parent: impl Fn(
            super::super::FlowFiberId,
        ) -> Option<crate::runtime_id::ExecutionInstanceId>,
        owners: &mut BTreeMap<RuntimeLineHandleToken, RuntimeOwnedSlotId>,
    ) -> Result<(), LineRuntimeError> {
        self.registry.try_visit_active(|activation, active, line| {
            let execution = execution_for_parent(active.frame.parent)
                .ok_or(LineRuntimeError::InvalidActivationOperation)?;
            for (token, slot) in line.received_defer_slots(execution, activation)? {
                if owners.insert(token, slot).is_some() {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence);
                }
            }
            for (token, slot) in active
                .frame
                .received_scoped_defer_slots(execution, activation)?
            {
                if owners.insert(token, slot).is_some() {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence);
                }
            }
            for (local, value) in active.frame.execution.env.bindings() {
                let slot = active.frame.execution.owned_local_slot(execution, local);
                for handle in value
                    .view()
                    .line_handle_projection()
                    .map_err(|_| LineRuntimeError::InvalidHandlePayload)?
                {
                    if handle.token().activation() != activation
                        && owners.insert(handle.token().clone(), slot).is_some()
                    {
                        return Err(LineRuntimeError::DuplicateHandleOccurrence);
                    }
                }
            }
            for (token, slot) in active
                .frame
                .scope_result_handle_slots(execution, activation)?
            {
                if token.activation() != activation && owners.insert(token, slot).is_some() {
                    return Err(LineRuntimeError::DuplicateHandleOccurrence);
                }
            }
            Ok(())
        })
    }
    pub(in crate::engine) fn published_lease(
        &self,
        token: &RuntimeLineHandleToken,
    ) -> Option<&crate::line_task::RuntimeHandleLease> {
        self.registry.published_lease(token)
    }

    pub(in crate::engine) fn validate_parent_allocations(
        &self,
        next_fiber_id: u64,
    ) -> Result<(), String> {
        self.registry
            .try_visit_active(|activation, active, _| {
                if active.frame.execution.presentation_bank
                    != (crate::runtime_id::RuntimePresentationBankId::Dialogue {
                        activation: *activation,
                    })
                {
                    return Err(
                        crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame {
                            message: "dialogue presentation bank differs from its activation"
                                .into(),
                        },
                    );
                }
                active.frame.validate_parent(activation, next_fiber_id)
            })
            .map_err(|error| error.to_string())
    }

    pub(crate) fn into_published(
        self,
    ) -> Result<crate::line_task::RuntimePublishedDialogueRegistry, (Self, LineRuntimeError)> {
        let Self {
            registry,
            inline_stack,
        } = self;
        registry.into_published().map_err(|(registry, reason)| {
            (
                Self {
                    registry,
                    inline_stack,
                },
                reason,
            )
        })
    }
    pub(crate) fn from_published(
        custody: crate::line_task::RuntimePublishedDialogueRegistry,
    ) -> Self {
        Self {
            registry: custody.into_registry(),
            inline_stack: Vec::new(),
        }
    }

    pub(crate) fn inspect_commit_transaction(
        &self,
        transaction: &DialogueActivationTransaction,
    ) -> Result<RuntimeDialogueCommitProof, LineRuntimeError> {
        if transaction.disposition.is_some() {
            return Err(LineRuntimeError::UnexpectedTerminalDisposition);
        }
        self.registry.inspect_commit(&transaction.inner)
    }

    pub(crate) fn commit_prepared(
        &mut self,
        transaction: DialogueActivationTransaction,
        proof: RuntimeDialogueCommitProof,
    ) -> DialogueCommitReceipt {
        assert!(transaction.disposition.is_none());
        DialogueCommitReceipt {
            line: self
                .registry
                .commit_prepared(transaction.inner, proof)
                .into_line(),
        }
    }

    pub(crate) fn restore_rejected_transaction(
        &mut self,
        transaction: DialogueActivationTransaction,
    ) -> Result<(), LineRuntimeError> {
        assert!(
            !matches!(
                transaction.disposition,
                Some(DialogueCommitDisposition::Published { .. })
            ),
            "published bindings require their prepared owning commit"
        );
        self.registry.restore_transaction(transaction.inner)
    }

    pub(crate) fn inspect_terminal_transaction(
        &self,
        transaction: &DialogueActivationTransaction,
    ) -> Result<RuntimeDialogueAbandonedCommitProof, LineRuntimeError> {
        if !matches!(
            transaction.disposition.as_ref(),
            Some(DialogueCommitDisposition::Failed { .. } | DialogueCommitDisposition::Cancelled)
        ) {
            return Err(LineRuntimeError::TerminalDispositionMismatch);
        }
        self.registry.inspect_abandoned(&transaction.inner)
    }

    pub(crate) fn commit_terminal_prepared(
        &mut self,
        mut transaction: DialogueActivationTransaction,
        proof: RuntimeDialogueAbandonedCommitProof,
    ) -> DialogueTerminalReceipt {
        let disposition = transaction
            .disposition
            .take()
            .expect("prepared failure close has one disposition");
        let line = self
            .registry
            .commit_abandoned_prepared(transaction.inner, proof)
            .into_line();
        DialogueTerminalReceipt { line, disposition }
    }

    pub(crate) fn inspect_published_transaction(
        &self,
        transaction: &DialogueActivationTransaction,
    ) -> Result<RuntimeDialoguePublishedCommitProof, LineRuntimeError> {
        if transaction.disposition.is_some() {
            return Err(LineRuntimeError::UnexpectedTerminalDisposition);
        }
        self.registry.inspect_published(&transaction.inner)
    }

    pub(crate) fn commit_published_prepared(
        &mut self,
        mut transaction: DialogueActivationTransaction,
        proof: RuntimeDialoguePublishedCommitProof,
    ) -> DialogueTerminalReceipt {
        let disposition = transaction
            .disposition
            .take()
            .expect("prepared publication has one disposition");
        assert!(matches!(
            disposition,
            DialogueCommitDisposition::Published { .. }
        ));
        let line = self
            .registry
            .commit_published_prepared(transaction.inner, proof)
            .into_line();
        DialogueTerminalReceipt { line, disposition }
    }

    /// Derived from the sole admitted frame and command/defer ledger. This
    /// query stores no second execution phase and never consumes ingress.
    pub(crate) fn has_internal_work(
        &self,
        activation: &DialogueActivationId,
        joined_work: bool,
    ) -> bool {
        let Some(active) = self.registry.active_frame(activation) else {
            return false;
        };
        let Some(line) = self.registry.active_line(activation) else {
            return false;
        };
        let frame = &active.frame;
        // Admitted ingress is work for this exact activation even while its
        // receiving fiber is a Line child. Waiting for its reducer to close
        // before polling would leave the queued advance or host outcome idle.
        if active.inbox.advance
            || !active.inbox.content_events.is_empty()
            || !active.inbox.input_actions.is_empty()
            || !active.inbox.line_outcomes.is_empty()
        {
            return true;
        }
        if line.has_blocking_commands()
            || line.deferred_inflight().is_some()
            || frame.scopes.iter().any(|scope| scope.inflight.is_some())
        {
            return false;
        }
        match frame.phase {
            DialogueRuntimePhase::Activating => {
                frame.pending_line_operation.is_none()
                    && frame.pending_host_call.is_none()
                    && !matches!(
                        frame.execution.status,
                        super::super::FlowFiberStatus::DurationWaiting(_)
                    )
            }
            DialogueRuntimePhase::Ready => {
                !joined_work
                    && matches!(
                        &frame.line_task,
                        DialogueLineTaskState::Live(task) if task.is_closed()
                    )
            }
            DialogueRuntimePhase::Closing | DialogueRuntimePhase::Publishing => {
                !joined_work
                    && !self
                        .registry
                        .has_pending_received_result_retirement(activation)
            }
        }
    }

    pub(in crate::engine) fn has_pending_line_outcome(
        &self,
        command: &crate::presentation::RuntimeLineCommandId,
    ) -> bool {
        self.registry
            .active_frame(command.activation())
            .is_some_and(|active| {
                active
                    .inbox
                    .line_outcomes
                    .iter()
                    .any(|outcome| outcome.command() == command)
            })
    }

    pub(in crate::engine) fn active_task_group(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<crate::runtime_id::RuntimeLineTaskGroupId> {
        Some(self.registry.active_frame(activation)?.frame.task_group)
    }

    pub(in crate::engine) fn active_parent(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<super::super::FlowFiberId> {
        Some(self.registry.active_frame(activation)?.frame.parent)
    }

    pub(crate) fn active_line(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<&RuntimeDialogueActivationState<RuntimePlanTypeId>> {
        self.registry.active_line(activation)
    }

    pub(in crate::engine) fn active_defer_state(
        &self,
        activation: &DialogueActivationId,
    ) -> Option<crate::engine::defer::NativeReachedLineDefers<'_, RuntimeValue>> {
        let frame = &self.registry.active_frame(activation)?.frame;
        Some((self.registry.active_line(activation)?, &frame.scopes))
    }

    fn admit_contour<'a>(
        &'a self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
        transactions: impl ExactSizeIterator<Item = &'a DialogueActivationTransaction>,
        executing_frame: impl Fn(
            &DialogueActivationId,
        ) -> Option<&'a super::super::NativeFlowExecutionFrame>,
    ) -> Result<
        crate::line_task::RuntimeDialogueRetainedContour<
            'a,
            EngineDialogueActivationFrame,
            RuntimePlanTypeId,
        >,
        crate::line_task::RuntimeDialogueRegistrySnapshotError,
    > {
        let contour = self.registry.retained_contour(
            transactions.map(|transaction| &transaction.inner),
            admission,
        )?;
        contour.admit_retained(admission)?;
        contour.try_visit_active(|activation, active, line| {
            admission.validate_metadata(&active.inbox)?;
            RuntimeLineHostOutcome::admit_queue(&active.inbox.line_outcomes, activation)?;
            line.admit_voice_state(activation, &active.frame.voice)?;
            active.inbox.validate_input_actions(
                activation,
                active.frame.phase,
                &active.frame.line_task,
            )?;
            active.frame.admit_scoped_defer_registrations(line)?;
            active.frame.admit_line_state(activation, line, admission)
        })?;
        contour.try_visit_active(|activation, active, _| {
            active.frame.admit_frame_roots(
                admission,
                executing_frame(activation)
                    .unwrap_or(&active.frame.execution)
                    .env
                    .function_instantiation(),
                |frame, admission| {
                    let frame = executing_frame(activation).unwrap_or(frame);
                    frame.admit_owned_values(admission, None)
                },
            )
        })?;
        Ok(contour)
    }

    pub(in crate::engine) fn admit_live_with_inline_execution(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
        inline: super::InlineDialogueExecution<'_>,
    ) -> Result<(), crate::line_task::RuntimeDialogueRegistrySnapshotError> {
        self.admit_contour(admission, inline.stack.iter(), |activation| {
            inline.frame_for(activation)
        })?;
        Ok(())
    }

    pub(in crate::engine) fn inert_rollback_image(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
        inline: Option<super::InlineDialogueExecution<'_>>,
        transaction: Option<&DialogueActivationTransaction>,
    ) -> Result<DialogueActivationStoreRollbackImage, String> {
        let stack = inline.map_or(&[][..], |inline| inline.stack);
        let execution_for = |activation: &DialogueActivationId| {
            inline.and_then(|inline| inline.frame_for(activation))
        };
        admission
            .validate_metadata_collection(stack.len())
            .map_err(|error| error.to_string())?;
        for row in stack {
            admission
                .validate_metadata(row.activation())
                .map_err(|error| error.to_string())?;
        }
        let transactions = (0..stack.len() + usize::from(transaction.is_some())).map(|index| {
            stack
                .get(index)
                .or(transaction)
                .expect("existing dialogue transaction")
        });
        let contour = self
            .admit_contour(admission, transactions, execution_for)
            .map_err(|error| error.to_string())?;
        admission
            .finish_presentation_custody()
            .map_err(|error| error.to_string())?;
        let registry = contour
            .snapshot_admitted(Some(owner), |activation, active| {
                let execution = execution_for(activation).unwrap_or(&active.frame.execution);
                Ok(NativeEngineDialogueFrameRollbackImage {
                    frame: active
                        .frame
                        .snapshot_admitted(execution, owner)
                        .map_err(|message| {
                            crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame {
                                message,
                            }
                        })?,
                    inbox: active.inbox.clone(),
                })
            })
            .map_err(|error| error.to_string())?;
        Ok(DialogueActivationStoreRollbackImage {
            registry,
            inline_order: stack.iter().map(|row| *row.activation()).collect(),
        })
    }

    pub(in crate::engine) fn from_admitted_rollback_image(
        image: DialogueActivationStoreRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<(Self, Box<[DialogueActivationId]>), String> {
        let registry = RuntimeDialogueActivationRegistry::from_admitted_save_snapshot(
            image.registry,
            owner,
            |_, active, _| {
                Ok(EngineDialogueActivationFrame {
                    frame: DialogueActivationFrame::from_admitted_rollback_image(
                        active.frame,
                        owner,
                    )
                    .map_err(|message| {
                        crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame { message }
                    })?,
                    inbox: active.inbox,
                })
            },
        )
        .map_err(|error| error.to_string())?;
        Ok((
            Self {
                registry,
                inline_stack: Vec::new(),
            },
            image.inline_order,
        ))
    }
}

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct EngineDialogueActivationFrame<F = DialogueActivationFrame> {
    frame: F,
    inbox: DialogueStepInbox,
}

/// Opaque optimistic transaction over one complete dialogue activation.
/// The key and revision cannot be mixed with another frame or line component.
#[derive(Debug, PartialEq)]
pub(crate) struct DialogueActivationTransaction {
    inner: RuntimeDialogueActivationTransaction<EngineDialogueActivationFrame, RuntimePlanTypeId>,
    disposition: Option<DialogueCommitDisposition>,
    result_arrivals: BTreeMap<
        crate::runtime_id::RuntimeLineHandleToken,
        crate::value::ownership::RuntimeOwnedSlotId,
    >,
}

#[derive(Debug, PartialEq)]
pub(crate) enum DialogueCommitDisposition {
    Published {
        bindings: Vec<crate::value::RuntimeLocalBinding>,
        arrivals: BTreeMap<
            crate::runtime_id::RuntimeLineHandleToken,
            crate::value::ownership::RuntimeOwnedSlotId,
        >,
    },
    Failed {
        message: String,
    },
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DialogueCommitReceipt {
    line: RuntimeDialogueCommitReceipt,
}

#[derive(Debug, PartialEq)]
pub(crate) struct DialogueTerminalReceipt {
    line: RuntimeDialogueCommitReceipt,
    disposition: DialogueCommitDisposition,
}

impl DialogueActivationTransaction {
    pub(in crate::engine) fn validate_parent_allocation(
        &self,
        next_fiber_id: u64,
    ) -> Result<(), String> {
        self.validate_execution_parent(&self.frame().execution, next_fiber_id)
    }

    pub(super) fn validate_execution_parent(
        &self,
        execution: &super::super::NativeFlowExecutionFrame,
        next_fiber_id: u64,
    ) -> Result<(), String> {
        let activation = *self.activation();
        if execution.presentation_bank
            != (crate::runtime_id::RuntimePresentationBankId::Dialogue { activation })
        {
            return Err("dialogue presentation bank differs from its activation".into());
        }
        self.frame()
            .validate_parent(&activation, next_fiber_id)
            .map_err(|error| error.to_string())
    }

    #[must_use]
    pub(crate) const fn activation(&self) -> &DialogueActivationId {
        self.inner.activation()
    }

    #[must_use]
    pub(crate) const fn frame(&self) -> &DialogueActivationFrame {
        &self.inner.frame().frame
    }

    pub(crate) const fn frame_mut(&mut self) -> &mut DialogueActivationFrame {
        &mut self.inner.frame_mut().frame
    }

    #[must_use]
    pub(crate) const fn line(&self) -> &RuntimeDialogueActivationState<RuntimePlanTypeId> {
        self.inner.line()
    }

    pub(crate) const fn line_mut(
        &mut self,
    ) -> &mut RuntimeDialogueActivationState<RuntimePlanTypeId> {
        self.inner.line_mut()
    }

    pub(crate) fn parts_mut(
        &mut self,
    ) -> (
        &mut DialogueActivationFrame,
        &mut RuntimeDialogueActivationState<RuntimePlanTypeId>,
    ) {
        let (frame, line) = self.inner.parts_mut();
        (&mut frame.frame, line)
    }

    pub(in crate::engine) fn stage_received_handles(
        &mut self,
        prepared: Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>,
    ) {
        self.inner.stage_received_handles(prepared);
    }

    pub(super) fn record_result_arrivals(
        &mut self,
        arrivals: BTreeMap<
            crate::runtime_id::RuntimeLineHandleToken,
            crate::value::ownership::RuntimeOwnedSlotId,
        >,
    ) {
        assert!(
            self.result_arrivals.is_empty(),
            "one inline publication per instruction"
        );
        self.result_arrivals = arrivals;
    }

    pub(super) fn take_result_arrivals(
        &mut self,
    ) -> BTreeMap<
        crate::runtime_id::RuntimeLineHandleToken,
        crate::value::ownership::RuntimeOwnedSlotId,
    > {
        std::mem::take(&mut self.result_arrivals)
    }

    pub(crate) fn stage_disposition(
        &mut self,
        disposition: DialogueCommitDisposition,
    ) -> Result<(), LineRuntimeError> {
        if self.disposition.is_some() {
            return Err(LineRuntimeError::InvalidResultTransition);
        }
        self.disposition = Some(disposition);
        Ok(())
    }

    pub(crate) fn take_line_outcomes(
        &mut self,
        mut child_owns: impl FnMut(&crate::presentation::RuntimeLineCommandId) -> bool,
    ) -> Vec<crate::presentation::RuntimeLineHostOutcome> {
        let inbox = &mut self.inner.frame_mut().inbox.line_outcomes;
        let (retained, accepted) = std::mem::take(inbox)
            .into_iter()
            .partition(|outcome| child_owns(outcome.command()));
        *inbox = retained;
        accepted
    }

    pub(in crate::engine) fn take_line_outcome(
        &mut self,
        command: &crate::presentation::RuntimeLineCommandId,
    ) -> Option<crate::presentation::RuntimeLineHostOutcome> {
        let inbox = &mut self.inner.frame_mut().inbox.line_outcomes;
        let index = inbox
            .iter()
            .position(|outcome| outcome.command() == command)?;
        Some(inbox.remove(index))
    }

    pub(crate) fn take_content_events(&mut self) -> Vec<RuntimeDialogueContentEventKind> {
        std::mem::take(&mut self.inner.frame_mut().inbox.content_events)
    }

    pub(crate) fn take_input_actions(
        &mut self,
    ) -> Vec<crate::step::RuntimeDialogueInputActionEvent> {
        std::mem::take(&mut self.inner.frame_mut().inbox.input_actions)
    }

    pub(crate) fn take_advance(&mut self) -> bool {
        std::mem::take(&mut self.inner.frame_mut().inbox.advance)
    }
}

impl DialogueCommitReceipt {
    pub(crate) fn into_line(self) -> RuntimeDialogueCommitReceipt {
        self.line
    }
}

impl DialogueTerminalReceipt {
    pub(crate) fn into_parts(self) -> (RuntimeDialogueCommitReceipt, DialogueCommitDisposition) {
        (self.line, self.disposition)
    }
}

impl DialogueActivationStore {
    pub(crate) fn inspect_begin(
        &self,
        activation: &DialogueActivationId,
    ) -> Result<(), LineRuntimeError> {
        self.registry.inspect_begin(activation)
    }

    pub(crate) fn begin(
        &mut self,
        activation: DialogueActivationId,
        mut frame: DialogueActivationFrame,
    ) -> Result<(), LineRuntimeError> {
        frame.execution.presentation_bank =
            crate::runtime_id::RuntimePresentationBankId::Dialogue { activation };
        self.registry.begin(
            activation,
            EngineDialogueActivationFrame {
                frame,
                inbox: DialogueStepInbox::default(),
            },
        )
    }

    pub(crate) fn begin_transaction(
        &mut self,
        activation: &DialogueActivationId,
    ) -> Result<DialogueActivationTransaction, LineRuntimeError> {
        Ok(DialogueActivationTransaction {
            inner: self.registry.begin_transaction(activation)?,
            disposition: None,
            result_arrivals: BTreeMap::new(),
        })
    }

    /// Atomically latches every dialogue-owned input channel before root or
    /// scheduler execution. Only activations that existed at step ingress
    /// receive this step's logical duration.
    pub(in crate::engine) fn latch_step_input(
        &mut self,
        dt: LogicalDuration,
        content_events: &[RuntimeDialogueContentEvent],
        advances: &[DialogueActivationId],
        input_actions: &[crate::step::RuntimeDialogueInputActionEvent],
        line_outcomes: &[crate::presentation::RuntimeLineHostOutcome],
    ) -> Result<DialogueIngressReceipt, DialogueIngressError> {
        let published = self
            .registry
            .stage_published_outcomes(line_outcomes)
            .map_err(|source| DialogueIngressError {
                activation: None,
                source,
            })?;
        let mut revision_steps = BTreeMap::<DialogueActivationId, u64>::new();
        for activation in self.registry.active_ids() {
            let frame = self
                .registry
                .active_frame(&activation)
                .expect("active id has frame");
            if frame.frame.phase == DialogueRuntimePhase::Ready
                && frame.frame.elapsed.checked_add(dt).is_none()
            {
                return Err(DialogueIngressError::for_activation(
                    &activation,
                    LineRuntimeError::DialogueElapsedOverflow,
                ));
            }
            *revision_steps.entry(activation).or_default() += 1;
        }
        let mut seen_events = Vec::new();
        for event in content_events {
            let activation = event.activation();
            let frame = self.registry.active_frame(activation).ok_or_else(|| {
                DialogueIngressError::for_activation(
                    activation,
                    LineRuntimeError::DialogueIngressNotReady {
                        activation: activation.clone(),
                    },
                )
            })?;
            if frame.frame.phase != DialogueRuntimePhase::Ready {
                return Err(DialogueIngressError::for_activation(
                    activation,
                    LineRuntimeError::DialogueIngressNotReady {
                        activation: activation.clone(),
                    },
                ));
            }
            let kind = event.kind();
            if frame.inbox.content_events.contains(&kind)
                || seen_events.contains(&(activation.clone(), kind))
            {
                return Err(DialogueIngressError::for_activation(
                    activation,
                    LineRuntimeError::DuplicateContentEvent { event: kind },
                ));
            }
            seen_events.push((activation.clone(), kind));
            *revision_steps.entry(activation.clone()).or_default() += 1;
        }
        let mut seen_advances = Vec::new();
        for activation in advances {
            let frame = self.registry.active_frame(activation).ok_or_else(|| {
                DialogueIngressError::for_activation(
                    activation,
                    LineRuntimeError::DialogueIngressNotReady {
                        activation: activation.clone(),
                    },
                )
            })?;
            if frame.frame.phase != DialogueRuntimePhase::Ready {
                return Err(DialogueIngressError::for_activation(
                    activation,
                    LineRuntimeError::DialogueIngressNotReady {
                        activation: activation.clone(),
                    },
                ));
            }
            if frame.inbox.advance || seen_advances.contains(activation) {
                return Err(DialogueIngressError::for_activation(
                    activation,
                    LineRuntimeError::DuplicateDialogueAdvance {
                        activation: activation.clone(),
                    },
                ));
            }
            seen_advances.push(activation.clone());
            *revision_steps.entry(activation.clone()).or_default() += 1;
        }
        if !crate::entry::RuntimeSchemaLimits::engine_default()
            .permits_sequence_items(input_actions.len())
        {
            return Err(DialogueIngressError {
                activation: None,
                source: LineRuntimeError::InputActionHistoryLimitExceeded,
            });
        }
        let mut borrowed_action_packets = BTreeMap::<
            DialogueActivationId,
            Vec<&crate::step::RuntimeDialogueInputActionEvent>,
        >::new();
        for event in input_actions {
            borrowed_action_packets
                .entry(*event.activation())
                .or_default()
                .push(event);
        }
        let mut action_packets = BTreeMap::new();
        for (activation, events) in borrowed_action_packets {
            let active = self
                .registry
                .active_frame(&activation)
                .filter(|active| active.frame.phase == DialogueRuntimePhase::Ready)
                .ok_or_else(|| {
                    DialogueIngressError::for_activation(
                        &activation,
                        LineRuntimeError::DialogueIngressNotReady { activation },
                    )
                })?;
            let DialogueLineTaskState::Live(live) = &active.frame.line_task else {
                return Err(DialogueIngressError::for_activation(
                    &activation,
                    LineRuntimeError::DialogueIngressNotReady { activation },
                ));
            };
            let prepared = live
                .inspect_input_action_events(active.inbox.input_actions.iter().chain(events))
                .map_err(|source| DialogueIngressError::for_activation(&activation, source))?;
            action_packets.insert(activation, prepared.into_pending_events());
            *revision_steps.entry(activation).or_default() += 1;
        }
        let mut latest_outcomes = BTreeMap::new();
        for outcome in line_outcomes {
            let command = outcome.command();
            if self.registry.is_published(command.activation()) {
                continue;
            }
            let frame = self
                .registry
                .active_frame(command.activation())
                .ok_or_else(|| {
                    DialogueIngressError::for_activation(
                        command.activation(),
                        LineRuntimeError::UnknownActivationLedger,
                    )
                })?;
            outcome
                .admit_after_queued(&frame.inbox.line_outcomes, &mut latest_outcomes)
                .map_err(|source| {
                    DialogueIngressError::for_activation(command.activation(), source)
                })?;
            *revision_steps
                .entry(command.activation().clone())
                .or_default() += 1;
        }
        for (activation, steps) in revision_steps {
            let revision = self
                .registry
                .active_revision(&activation)
                .expect("preflight active revision");
            if revision.checked_add(steps).is_none() {
                return Err(DialogueIngressError::for_activation(
                    &activation,
                    LineRuntimeError::ActivationTransactionRevisionOverflow,
                ));
            }
        }
        let next = self;
        let mut receipt = DialogueIngressReceipt::default();
        for activation in next.registry.active_ids() {
            let mut transaction = next
                .begin_transaction(&activation)
                .map_err(|source| DialogueIngressError::for_activation(&activation, source))?;
            transaction
                .frame_mut()
                .execution
                .status
                .advance_duration_wait(dt);
            if transaction.frame().phase == DialogueRuntimePhase::Ready {
                transaction.frame_mut().elapsed =
                    transaction.frame().elapsed.checked_add(dt).ok_or_else(|| {
                        DialogueIngressError::for_activation(
                            &activation,
                            LineRuntimeError::DialogueElapsedOverflow,
                        )
                    })?;
            }
            next.commit_transaction(transaction)
                .map_err(|source| DialogueIngressError::for_activation(&activation, source))?;
        }
        for event in content_events {
            let mut transaction = next
                .ready_transaction(event.activation())
                .map_err(|source| {
                    DialogueIngressError::for_activation(event.activation(), source)
                })?;
            let kind = event.kind();
            if transaction
                .inner
                .frame()
                .inbox
                .content_events
                .contains(&kind)
            {
                return Err(DialogueIngressError::for_activation(
                    event.activation(),
                    LineRuntimeError::DuplicateContentEvent { event: kind },
                ));
            }
            transaction
                .inner
                .frame_mut()
                .inbox
                .content_events
                .push(kind);
            next.commit_transaction(transaction).map_err(|source| {
                DialogueIngressError::for_activation(event.activation(), source)
            })?;
        }
        for advance in advances {
            let mut transaction = next
                .ready_transaction(advance)
                .map_err(|source| DialogueIngressError::for_activation(advance, source))?;
            if transaction.inner.frame().inbox.advance {
                return Err(DialogueIngressError::for_activation(
                    advance,
                    LineRuntimeError::DuplicateDialogueAdvance {
                        activation: advance.clone(),
                    },
                ));
            }
            transaction.inner.frame_mut().inbox.advance = true;
            next.commit_transaction(transaction)
                .map_err(|source| DialogueIngressError::for_activation(advance, source))?;
        }
        for (activation, events) in action_packets {
            let mut transaction = next
                .ready_transaction(&activation)
                .map_err(|source| DialogueIngressError::for_activation(&activation, source))?;
            transaction.inner.frame_mut().inbox.input_actions = events;
            next.commit_transaction(transaction)
                .map_err(|source| DialogueIngressError::for_activation(&activation, source))?;
        }
        for outcome in line_outcomes {
            let command = outcome.command();
            if next.registry.is_published(command.activation()) {
                continue;
            }
            let mut transaction =
                next.begin_transaction(command.activation())
                    .map_err(|source| {
                        DialogueIngressError::for_activation(command.activation(), source)
                    })?;
            transaction
                .inner
                .frame_mut()
                .inbox
                .line_outcomes
                .push(outcome.clone());
            next.commit_transaction(transaction).map_err(|source| {
                DialogueIngressError::for_activation(command.activation(), source)
            })?;
        }
        receipt
            .diagnostics
            .extend(next.registry.commit_published_outcomes(published));
        Ok(receipt)
    }

    pub(in crate::engine) fn reconcile_parent_fiber(
        &mut self,
        execution: crate::runtime_id::ExecutionInstanceId,
        before: &BTreeMap<crate::runtime_id::RuntimeLineHandleToken, RuntimeOwnedSlotId>,
        after: &BTreeMap<crate::runtime_id::RuntimeLineHandleToken, RuntimeOwnedSlotId>,
        drops: &crate::line_task::RuntimeHandleDropAuthorization,
    ) -> Result<RuntimeHandleDropReceipt, LineRuntimeError> {
        self.registry
            .reconcile_parent_fiber(execution, before, after, drops)
    }

    pub(in crate::engine) fn inspect_parent_fiber_reconciliation(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        before: &BTreeMap<crate::runtime_id::RuntimeLineHandleToken, RuntimeOwnedSlotId>,
        after: &BTreeMap<crate::runtime_id::RuntimeLineHandleToken, RuntimeOwnedSlotId>,
        drops: &crate::line_task::RuntimeHandleDropAuthorization,
    ) -> Result<crate::line_task::PreparedRuntimeParentFiberReconciliation, LineRuntimeError> {
        self.registry
            .inspect_parent_fiber_reconciliation(execution, before, after, drops)
    }

    pub(super) fn borrow_stage_actor(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        activation: &DialogueActivationId,
        local: &RuntimeLineHandleLedger,
        actor: RuntimeValueView<'_>,
        slot: RuntimeOwnedSlotId,
        character: &CharacterId,
        work: Option<&crate::line_task::LineTaskWorkTag>,
    ) -> Result<RuntimeLineHandleToken, LineRuntimeError> {
        self.registry
            .borrow_stage_actor(execution, activation, local, actor, slot, character, work)
    }

    pub(super) fn inspect_received_fiber_reconciliation(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        before: &BTreeMap<
            crate::runtime_id::RuntimeLineHandleToken,
            crate::line_task::RuntimeHandleOwnerSlot,
        >,
        after: &BTreeMap<
            crate::runtime_id::RuntimeLineHandleToken,
            crate::line_task::RuntimeHandleOwnerSlot,
        >,
        drops: &crate::line_task::RuntimeHandleDropAuthorization,
        arrivals: Option<
            &BTreeMap<
                crate::runtime_id::RuntimeLineHandleToken,
                crate::value::ownership::RuntimeOwnedSlotId,
            >,
        >,
        result: Option<(
            &DialogueActivationId,
            &[crate::value::ownership::RuntimeAffineLineHandle],
        )>,
    ) -> Result<Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>, LineRuntimeError>
    {
        self.registry.inspect_received_fiber_reconciliation(
            execution, before, after, drops, arrivals, result,
        )
    }

    pub(super) fn prepare_result_abandonment(
        &self,
        transaction: &mut DialogueActivationTransaction,
    ) -> Result<bool, LineRuntimeError> {
        self.registry
            .prepare_result_abandonment(&mut transaction.inner)
    }

    pub(in crate::engine) fn validate_registry_handle(
        &self,
        activation: &DialogueActivationId,
        ledger: &crate::line_task::RuntimeLineHandleLedger,
        handle: &crate::value::ownership::RuntimeAffineLineHandle,
        source: &crate::line_task::RuntimeHandleOwnerSlot,
    ) -> Result<(), LineRuntimeError> {
        self.registry
            .validate_registry_handle(activation, ledger, handle, source)
    }

    pub(in crate::engine) fn reconcile_child_registry_step(
        &self,
        transaction: &mut DialogueActivationTransaction,
        execution: crate::runtime_id::ExecutionInstanceId,
        tag: &crate::line_task::LineTaskWorkTag,
        before: &std::collections::BTreeSet<crate::runtime_id::RuntimeLineHandleToken>,
        after: &std::collections::BTreeSet<crate::runtime_id::RuntimeLineHandleToken>,
        drops: &crate::line_task::RuntimeHandleDropAuthorization,
        change: Option<&crate::effect::RuntimeRegistryLineChange<'_>>,
    ) -> Result<(), LineRuntimeError> {
        self.registry.reconcile_child_registry_step(
            &mut transaction.inner,
            execution,
            tag,
            before,
            after,
            drops,
            change,
        )
    }

    pub(super) fn retire_line_registry(
        &self,
        transaction: &mut DialogueActivationTransaction,
        execution: crate::runtime_id::ExecutionInstanceId,
    ) -> Result<Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>, LineRuntimeError>
    {
        self.registry
            .retire_line_registry(&mut transaction.inner, execution)
    }

    pub(super) fn has_staged_result_retirement(
        &self,
        transaction: &DialogueActivationTransaction,
    ) -> bool {
        self.registry
            .has_staged_or_pending_received_result_retirement(&transaction.inner)
    }

    pub(super) fn inspect_received_result_publication(
        &self,
        activation: &DialogueActivationId,
        execution: crate::runtime_id::ExecutionInstanceId,
        slot_execution: crate::runtime_id::ExecutionInstanceId,
        handles: &[crate::value::ownership::RuntimeAffineLineHandle],
        destinations: &BTreeMap<
            crate::runtime_id::RuntimeLineHandleToken,
            crate::value::ownership::RuntimeOwnedSlotId,
        >,
        line_ready: bool,
    ) -> Result<
        (
            bool,
            Option<crate::line_task::PreparedRuntimeParentFiberReconciliation>,
        ),
        LineRuntimeError,
    > {
        self.registry.inspect_received_result_publication(
            activation,
            execution,
            slot_execution,
            handles,
            destinations,
            line_ready,
        )
    }

    pub(crate) fn commit_transaction(
        &mut self,
        transaction: DialogueActivationTransaction,
    ) -> Result<DialogueCommitReceipt, LineRuntimeError> {
        assert!(
            transaction.disposition.is_none(),
            "ordinary dialogue commit cannot discard a terminal disposition"
        );
        Ok(DialogueCommitReceipt {
            line: self.registry.commit(transaction.inner)?.into_line(),
        })
    }

    fn ready_transaction(
        &mut self,
        activation: &DialogueActivationId,
    ) -> Result<DialogueActivationTransaction, LineRuntimeError> {
        if self
            .registry
            .active_frame(activation)
            .is_none_or(|frame| frame.frame.phase != DialogueRuntimePhase::Ready)
        {
            Err(LineRuntimeError::DialogueIngressNotReady {
                activation: activation.clone(),
            })
        } else {
            self.begin_transaction(activation)
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::pattern::RuntimePatternKind;
    use crate::pattern::{RuntimeOpaqueTypeOwner, RuntimeSemanticTypeId};
    use crate::runtime_id::{
        ExecutionInstanceId, RuntimeDialogueContentPlanId, RuntimeDialogueEffectSiteId,
        RuntimeLineHandleSiteId, RuntimeLineTaskGroupId, RuntimeLocalSlotId,
        RuntimePersistentFiberId, RuntimePlanTypeId,
    };
    use crate::value::ownership::{RuntimeOwnedSlotId, RuntimeValuePath};
    use crate::value::{
        RuntimeHandleKind, RuntimeOpaquePersistence, RuntimeOpaqueValue, RuntimeOpaqueValueClass,
    };
    use std::num::{NonZeroU32, NonZeroU64};

    fn activation(occurrence: u64) -> DialogueActivationId {
        DialogueActivationId::new(
            crate::effect::RuntimeArtifactFingerprint::try_from_bytes([0x3d; 32])
                .expect("fixture artifact"),
            RuntimePersistentFiberId::from_allocated(1),
            RuntimeDialogueContentPlanId::from_accepted_ordinal(NonZeroU32::MIN),
            occurrence,
        )
    }

    fn test_program() -> crate::task::RuntimeProgramOwner {
        crate::task::RuntimeProgramOwner::Plan(std::sync::Arc::new(
            crate::plan::RuntimePlanBuilder::new().finish().unwrap(),
        ))
    }

    pub(in crate::engine::dialogue) fn declare_original_dialogue(
        builder: &mut crate::plan::RuntimePlanBuilder,
        content: crate::plan::RuntimeDialogueContentPlanSeedId,
    ) -> crate::plan::RuntimeFunctionDefinitionIdentity {
        use crate::pattern::RuntimeOpaqueTypeAdmission;
        use crate::plan::*;
        use crate::value::{RuntimeCharacterDialogueProducerId, RuntimeValue};

        let result_type = RuntimeSemanticTypeId::from_bytes([1; 32]);
        let target_type = RuntimeSemanticTypeId::from_bytes([0x79; 32]);
        let producer = RuntimeCharacterDialogueProducerId::get();
        builder
            .admit_type_batch(
                [RuntimePlanTypeSeed::new(
                    target_type,
                    RuntimePlanTypeProjection::Opaque {
                        producer: producer.clone(),
                        admission: RuntimeOpaqueTypeAdmission::ExactIdentity,
                        value_class: RuntimeOpaqueValueClass::Plain,
                        persistence: RuntimeOpaquePersistence::ConstantAndSnapshot,
                        arguments: Box::new([]),
                    },
                )],
                [],
            )
            .unwrap();
        let definition = RuntimeFunctionDefinitionIdentity::from_accepted_identity([0xab; 32]);
        let declaration = builder
            .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
                definition,
                role: RuntimeFunctionSemanticRole::Effect,
                function_type: None,
                inputs: Box::default(),
                result: result_type,
                body_kind: RuntimeFunctionSiteBodyKind::Executable,
                effects: RuntimeEffectSet::empty(),
            })
            .unwrap();
        builder
            .define_function_site_seed(
                &declaration,
                RuntimeFunctionSiteBodySeed::Executable(RuntimeExecutableBodySeed {
                    effects: RuntimeEffectSet::empty(),
                    ops: Box::new([
                        RuntimeFlowOpSeed::Dialogue {
                            target: RuntimeExprSeed::new(
                                target_type,
                                RuntimeExprSeedKind::Value(RuntimeValue::Opaque(
                                    RuntimeOpaqueValue::new_exact(
                                        &RuntimeOpaqueTypeOwner::exact(producer, target_type),
                                        RuntimeValue::Unit,
                                    ),
                                )),
                            ),
                            content,
                            result: RuntimeDialogueResultTargetSeed::discard(result_type),
                        },
                        RuntimeFlowOpSeed::Noop,
                    ]),
                }),
            )
            .unwrap();
        definition
    }

    #[test]
    fn dialogue_origin_roundtrips_only_the_reached_operation() {
        use crate::engine::NativeCodeCursor;
        use crate::plan::*;

        let (mut builder, content) = crate::plan::body_semantic::content_root_builder_fixture();
        let definition = declare_original_dialogue(&mut builder, content);
        let plan = builder.finish().unwrap();
        let (function_id, function) = plan
            .function_sites()
            .iter_with_ids()
            .find(|(_, site)| site.definition() == definition)
            .unwrap();
        let RuntimeFunctionSiteBody::Executable(body) = function.body() else {
            panic!("original executable body")
        };
        let FlowOp::Dialogue {
            content, result, ..
        } = &body.ops()[0]
        else {
            panic!("original Dialogue operation")
        };
        let cursor =
            NativeCodeCursor::root(&plan, RuntimeCodeOwner::Function(function_id)).unwrap();
        let origin =
            DialogueOrigin::Operation(cursor.source_operation_at_offset(&plan, 0).unwrap());
        let encoded = serde_json::to_value(&origin).unwrap();
        let decoded: DialogueOrigin = serde_json::from_value(encoded.clone()).unwrap();
        assert!(std::ptr::eq(
            decoded.result_target(&plan, *content).unwrap(),
            result
        ));
        assert!(
            decoded
                .result_target(
                    &plan,
                    RuntimeDialogueContentPlanId::from_accepted_ordinal(
                        NonZeroU32::new(2).unwrap()
                    )
                )
                .is_err()
        );
        let wrong = DialogueOrigin::Operation(cursor.source_operation_at_offset(&plan, 1).unwrap());
        assert!(wrong.result_target(&plan, *content).is_err());
        let mut forged_pattern = encoded;
        forged_pattern["pattern"] = serde_json::json!({"Discard": {}});
        assert!(serde_json::from_value::<DialogueOrigin>(forged_pattern).is_err());
    }

    fn frame(
        program: crate::task::RuntimeProgramOwner,
        phase: DialogueRuntimePhase,
    ) -> DialogueActivationFrame {
        let ty = RuntimePlanTypeId::from_accepted_ordinal(NonZeroU32::MIN);
        DialogueActivationFrame {
            parent: crate::engine::FlowFiberId::default(),
            line: crate::plan::RuntimeLineId::from_runtime_line_value("line.fixture")
                .expect("line identity"),
            content: RuntimeDialogueContentPlanId::from_accepted_ordinal(NonZeroU32::MIN),
            target: Some(RuntimeOpaqueValue::new_exact(
                &RuntimeOpaqueTypeOwner::exact(
                    crate::value::RuntimeCharacterDialogueProducerId::get(),
                    RuntimeSemanticTypeId::from_bytes([0x47; 32]),
                ),
                crate::value::RuntimeValue::Unit,
            )),
            task_group: RuntimeLineTaskGroupId::from_zero_based(0).expect("task group"),
            task_inputs: Box::default(),
            execution: crate::engine::NativeFlowExecutionFrame::running(
                program,
                crate::value::RuntimeEnv::default(),
            ),
            line_task: DialogueLineTaskState::NotStarted,
            elapsed: LogicalDuration::default(),
            phase,
            origin: DialogueOrigin::Fixture(crate::plan::RuntimeDialogueResultTarget::new(
                ty,
                RuntimePattern::from_admitted_parts(ty, RuntimePatternKind::Discard),
            )),
            voice: crate::presentation::RuntimeDialogueVoiceState::Absent,
            values: Box::default(),
            effect_callbacks: Box::default(),
            activation_pc: 0,
            exiting_for_result: false,
            scopes: Vec::new(),
            pending_scope_result: None,
            pending_line_operation: None,
            pending_host_call: None,
            failure: None,
        }
    }

    #[test]
    fn dialogue_parent_must_match_the_activations_issuing_fiber() {
        let store = |parent| {
            let mut frame = frame(test_program(), DialogueRuntimePhase::Ready);
            frame.parent = super::super::super::FlowFiberId::from_executor_ordinal(parent);
            let mut store = DialogueActivationStore::default();
            store.begin(activation(1), frame).unwrap();
            store
        };
        let original = store(0);
        original.validate_parent_allocations(1).unwrap();
        assert!(original.validate_parent_allocations(0).is_err());

        let foreign = store(1);
        let before = foreign.registry.active_ids();
        assert!(foreign.validate_parent_allocations(2).is_err());
        assert_eq!(foreign.registry.active_ids(), before);
        assert!(foreign.registry.active_frame(&activation(1)).is_some());
    }

    #[test]
    fn rollback_admits_every_native_reducer_before_projecting_any_frame_value() {
        let owner = crate::task::RuntimeProgramOwner::Plan(std::sync::Arc::new(
            crate::plan::RuntimePlanBuilder::new().finish().unwrap(),
        ));
        // This input exceeds the actual snapshot depth policy. The later
        // reducer's original content/group correspondence must reject before
        // capture projects any value from this earlier frame.
        let mut first = frame(owner.clone(), DialogueRuntimePhase::Ready);
        let mut deep = RuntimeValue::Unit;
        for _ in 0..=crate::entry::RuntimeSchemaLimits::engine_default().max_depth {
            deep = RuntimeValue::Tuple(vec![deep]);
        }
        first.task_inputs = vec![RuntimeLocalBinding {
            local: RuntimeLocalDeclarationId::from_accepted_ordinal(NonZeroU32::MIN),
            value: deep,
        }]
        .into_boxed_slice();
        let mut first_admission = crate::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        let first_value_error = first
            .admit_frame_roots(
                &mut first_admission,
                first.execution.env.function_instantiation(),
                |frame, admission| frame.admit_owned_values(admission, None),
            )
            .unwrap_err()
            .to_string();
        let mut second = frame(owner.clone(), DialogueRuntimePhase::Ready);
        let group = crate::line_task::LineTaskGroup::new(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([73; 32]),
            crate::plan::RuntimeEffectSet::empty(),
            Box::new([]),
            Box::new([]),
            Box::new([]),
            RuntimePlanTypeId::from_accepted_ordinal(NonZeroU32::MIN),
            Box::new([]),
            crate::runtime_id::RuntimeLineTaskNodeId::from_zero_based(0).unwrap(),
            vec![crate::line_task::LineTaskNode::Action(Box::new([]))].into_boxed_slice(),
            Box::new([]),
            crate::line_task::LineTaskCleanup::default(),
        );
        second.line_task =
            DialogueLineTaskState::Live(LineTaskLiveState::new(&group, activation(2)));
        second.content =
            RuntimeDialogueContentPlanId::from_accepted_ordinal(NonZeroU32::new(2).unwrap());
        let mut admission = crate::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        assert!(matches!(
            second.admit_line_state(&activation(2), &RuntimeDialogueActivationState::new(), &mut admission),
            Err(crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame { message })
                if message == "native reducer frame content differs from its activation"
        ));
        second.content = activation(2).content();
        let mut store = DialogueActivationStore::default();
        for (id, frame) in [(activation(1), first), (activation(2), second)] {
            store
                .registry
                .begin(
                    id,
                    EngineDialogueActivationFrame {
                        frame,
                        inbox: DialogueStepInbox::default(),
                    },
                )
                .unwrap();
        }
        let before = store.registry.active_ids();
        let mut admission = crate::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        let error = store
            .inert_rollback_image(&owner, &mut admission, None, None)
            .unwrap_err();
        assert_eq!(
            error,
            crate::line_task::RuntimeDialogueRegistrySnapshotError::Frame {
                message: "native reducer content is absent from its original program".to_owned(),
            }
            .to_string(),
        );
        assert_ne!(error, first_value_error);
        assert_eq!(store.registry.active_ids(), before);
        assert!(store.registry.active_frame(&activation(1)).is_some());
        assert!(store.registry.active_frame(&activation(2)).is_some());
    }

    fn stage_actor_owner() -> RuntimeOpaqueTypeOwner {
        RuntimeOpaqueTypeOwner::exact_with(
            RuntimeHandleKind::StageActor
                .try_producer()
                .expect("stage actor producer"),
            RuntimeSemanticTypeId::from_bytes([0x51; 32]),
            RuntimeOpaqueValueClass::AffineHandle(RuntimeHandleKind::StageActor),
            RuntimeOpaquePersistence::SnapshotOnly,
        )
    }

    #[test]
    fn reveal_task_inputs_keep_external_order_and_reject_affine_exports() {
        let external = RuntimeLocalDeclarationId::from_accepted_ordinal(NonZeroU32::MIN);
        let export = RuntimeLocalDeclarationId::from_accepted_ordinal(
            NonZeroU32::new(2).expect("nonzero local"),
        );
        let mut state = frame(test_program(), DialogueRuntimePhase::Activating);
        state.execution.env.set(external, RuntimeValue::Unit);
        state.execution.env.set(export, RuntimeValue::Bool(true));
        let inputs = state
            .task_inputs_for_reveal(&[external, export])
            .expect("copyable activation local is available to line work");
        assert_eq!(
            inputs.iter().map(|row| row.local).collect::<Vec<_>>(),
            [external, export]
        );
        assert_eq!(inputs[1].value, RuntimeValue::Bool(true));

        state.execution.env.set(
            export,
            RuntimeValue::Opaque(RuntimeOpaqueValue::new_exact(
                &stage_actor_owner(),
                RuntimeValue::Unit,
            )),
        );
        assert_eq!(
            state.task_inputs_for_reveal(&[external, export]),
            Err(LineRuntimeError::AffineGroupCapture),
        );
    }

    fn publish_stage_actor(
        store: &mut DialogueActivationStore,
        id: &DialogueActivationId,
    ) -> (RuntimeValue, ExecutionInstanceId) {
        let ty = RuntimePlanTypeId::from_accepted_ordinal(NonZeroU32::MIN);
        let character = arcweft_character::id::CharacterId::try_new("character.fixture")
            .expect("fixture character");
        let site = crate::line_task::RuntimeLineHandleSite::new(
            RuntimeLineHandleSiteId::from_zero_based(0),
            0,
            crate::line_task::RuntimeLineHandleSiteKind::StageActor,
            ty,
            Some(character.clone()),
            None,
            stage_actor_owner(),
        )
        .expect("stage actor site");
        store
            .begin(
                id.clone(),
                frame(test_program(), DialogueRuntimePhase::Publishing),
            )
            .expect("activation");
        let mut transaction = store.begin_transaction(id).expect("transaction");
        let mut ledger = crate::line_task::RuntimeLineHandleLedger::default();
        let opaque = ledger
            .issue(
                id,
                &site,
                crate::line_task::RuntimeHandleResource::StageActor(
                    crate::line_task::RuntimeStageActorLease::new(character),
                ),
                crate::line_task::RuntimeHandleOwnerSlot::DialogueResult(RuntimeValuePath::root()),
            )
            .expect("issued handle");
        let value = RuntimeValue::Opaque(opaque);
        let token = crate::line_task::RuntimeLineHandleLedger::token_from_value(&value)
            .expect("handle token");
        ledger
            .set_state(
                &token,
                crate::line_task::RuntimeHandleLeaseState::Allocating,
                crate::line_task::RuntimeHandleLeaseState::Active,
            )
            .expect("active actor");
        let execution = ExecutionInstanceId::from_allocated(NonZeroU64::new(17).expect("nonzero"));
        ledger
            .transfer(
                &token,
                &crate::line_task::RuntimeHandleOwnerSlot::DialogueResult(RuntimeValuePath::root()),
                crate::line_task::RuntimeHandleOwnerSlot::parent_fiber(
                    execution,
                    RuntimeOwnedSlotId::EnvironmentLocal {
                        execution,
                        local: RuntimeLocalSlotId::from_allocated(
                            NonZeroU64::new(23).expect("nonzero"),
                        ),
                    },
                ),
            )
            .expect("parent transfer");
        transaction.line_mut().commit_ledger(ledger);
        transaction
            .line_mut()
            .commit_result(ty, value)
            .expect("result");
        transaction
            .line_mut()
            .begin_result_publication()
            .expect("publishing");
        let proof = store
            .inspect_published_transaction(&transaction)
            .expect("publication proof");
        let (_, value) = transaction
            .line_mut()
            .finish_result_publication()
            .expect("published");
        transaction
            .line_mut()
            .release_frame()
            .expect("frame release");
        transaction
            .stage_disposition(DialogueCommitDisposition::Published {
                bindings: Vec::new(),
                arrivals: BTreeMap::new(),
            })
            .expect("disposition");
        store.commit_published_prepared(transaction, proof);
        (value, execution)
    }

    fn published_registry_snapshot(
        store: &DialogueActivationStore,
    ) -> crate::line_task::RuntimeDialogueRegistrySaveSnapshot<(), RuntimePlanTypeId> {
        store
            .registry
            .to_save_snapshot(|_| panic!("published fixture has no active frame"))
            .expect("published metadata snapshot")
    }

    #[test]
    fn duplicate_begin_preserves_the_live_activation() {
        let id = activation(0);
        let mut store = DialogueActivationStore::default();
        store
            .begin(
                id.clone(),
                frame(test_program(), DialogueRuntimePhase::Activating),
            )
            .expect("first activation");
        let before = store.begin_transaction(&id).expect("live transaction");

        assert_eq!(
            store.begin(
                id.clone(),
                frame(test_program(), DialogueRuntimePhase::Ready)
            ),
            Err(LineRuntimeError::DuplicateActivationLedger)
        );
        assert_eq!(
            store.begin_transaction(&id),
            Err(LineRuntimeError::StaleActivationTransaction)
        );
        store
            .commit_transaction(before)
            .expect("first owner commits");
        assert_eq!(
            store
                .begin_transaction(&id)
                .expect("preserved")
                .frame()
                .phase,
            DialogueRuntimePhase::Activating
        );
    }

    #[test]
    fn in_flight_transaction_excludes_a_second_owner() {
        let id = activation(1);
        let mut store = DialogueActivationStore::default();
        store
            .begin(
                id.clone(),
                frame(test_program(), DialogueRuntimePhase::Activating),
            )
            .expect("activation");
        let first = store.begin_transaction(&id).expect("first");
        assert_eq!(
            store.begin_transaction(&id),
            Err(LineRuntimeError::StaleActivationTransaction)
        );
        store.commit_transaction(first).expect("first commit");
        let next = store.begin_transaction(&id).expect("next sole owner");
        store.commit_transaction(next).expect("next commit");
    }

    #[test]
    fn input_action_ingress_is_atomic_retained_and_consumed_once() {
        use crate::step::RuntimeDialogueInputActionEvent;
        use arcweft_interaction_model::input::{InputActionId, InputEpoch, InputSequence};
        let id = activation(2);
        let group = crate::line_task::LineTaskGroup::new(
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity([79; 32]),
            crate::plan::RuntimeEffectSet::empty(),
            Box::new([]),
            Box::new([]),
            Box::new([]),
            RuntimePlanTypeId::from_accepted_ordinal(NonZeroU32::MIN),
            Box::new([]),
            crate::runtime_id::RuntimeLineTaskNodeId::from_zero_based(0).unwrap(),
            vec![crate::line_task::LineTaskNode::Action(Box::new([]))].into_boxed_slice(),
            Box::new([]),
            crate::line_task::LineTaskCleanup::default(),
        );
        let mut ready = frame(test_program(), DialogueRuntimePhase::Ready);
        ready.line_task = DialogueLineTaskState::Live(LineTaskLiveState::new(&group, id));
        let mut store = DialogueActivationStore::default();
        store.begin(id, ready).unwrap();
        let event = RuntimeDialogueInputActionEvent::new(
            id,
            InputActionId::new("SkipLine").unwrap(),
            InputEpoch::new(1),
            InputSequence::new(1),
        );
        let before_revision = store.registry.active_revision(&id).unwrap();
        assert!(!store.has_internal_work(&id, false));
        let oversized =
            vec![
                event.clone();
                crate::entry::RuntimeSchemaLimits::engine_default().max_sequence_items as usize + 1
            ];
        assert!(matches!(
            store.latch_step_input(LogicalDuration::from_nanos(7), &[], &[], &oversized, &[]),
            Err(DialogueIngressError {
                source: LineRuntimeError::InputActionHistoryLimitExceeded,
                ..
            })
        ));
        assert_eq!(store.registry.active_revision(&id), Some(before_revision));
        assert_eq!(
            store.registry.active_frame(&id).unwrap().frame.elapsed,
            LogicalDuration::default()
        );
        assert_eq!(
            store.registry.active_frame(&id).unwrap().inbox,
            DialogueStepInbox::default()
        );
        assert!(matches!(
            store.latch_step_input(
                LogicalDuration::from_nanos(7),
                &[],
                &[],
                &[event.clone(), event.clone()],
                &[]
            ),
            Err(DialogueIngressError {
                source: LineRuntimeError::DuplicateInputActionEvent { .. },
                ..
            })
        ));
        assert_eq!(store.registry.active_revision(&id), Some(before_revision));
        assert_eq!(
            store.registry.active_frame(&id).unwrap().frame.elapsed,
            LogicalDuration::default()
        );
        assert_eq!(
            store.registry.active_frame(&id).unwrap().inbox,
            DialogueStepInbox::default()
        );
        store
            .latch_step_input(
                LogicalDuration::from_nanos(7),
                &[],
                &[],
                std::slice::from_ref(&event),
                &[],
            )
            .unwrap();
        assert!(store.has_internal_work(&id, false));
        let active = store.registry.active_frame(&id).unwrap();
        active
            .inbox
            .validate_input_actions(&id, active.frame.phase, &active.frame.line_task)
            .unwrap();
        let mut forged = active.inbox.clone();
        forged.input_actions[0] = RuntimeDialogueInputActionEvent::new(
            activation(3),
            event.action().clone(),
            event.epoch(),
            event.sequence(),
        );
        assert!(matches!(
            forged.validate_input_actions(&id, active.frame.phase, &active.frame.line_task),
            Err(LineRuntimeError::WrongActivation)
        ));
        let queued_revision = store.registry.active_revision(&id).unwrap();
        assert!(matches!(
            store.latch_step_input(
                LogicalDuration::from_nanos(9),
                &[],
                &[],
                std::slice::from_ref(&event),
                &[]
            ),
            Err(DialogueIngressError {
                source: LineRuntimeError::DuplicateInputActionEvent { .. },
                ..
            })
        ));
        assert_eq!(store.registry.active_revision(&id), Some(queued_revision));
        let mut transaction = store.begin_transaction(&id).unwrap();
        assert_eq!(transaction.frame().elapsed, LogicalDuration::from_nanos(7));
        let events = transaction.take_input_actions();
        assert_eq!(events, [event.clone()]);
        assert_eq!(transaction.take_input_actions(), []);
        let DialogueLineTaskState::Live(live) = &mut transaction.frame_mut().line_task else {
            unreachable!()
        };
        assert_eq!(
            live.accept_input_action_events(&events).unwrap(),
            [event.action().clone()]
        );
        store.commit_transaction(transaction).unwrap();
        assert!(!store.has_internal_work(&id, false));
        let consumed_revision = store.registry.active_revision(&id).unwrap();
        assert!(matches!(
            store.latch_step_input(LogicalDuration::from_nanos(9), &[], &[], &[event], &[]),
            Err(DialogueIngressError {
                source: LineRuntimeError::ConsumedInputActionEvent { .. },
                ..
            })
        ));
        assert_eq!(store.registry.active_revision(&id), Some(consumed_revision));
        assert_eq!(
            store.registry.active_frame(&id).unwrap().frame.elapsed,
            LogicalDuration::from_nanos(7)
        );
    }

    #[test]
    fn ingress_is_atomic_durable_and_step_scoped() {
        let id = activation(2);
        let site = RuntimeDialogueEffectSiteId::from_zero_based(0).expect("effect site");
        let event = RuntimeDialogueContentEvent::new(
            id.clone(),
            RuntimeDialogueContentEventKind::Effect(site),
        );
        let mut store = DialogueActivationStore::default();
        store
            .begin(
                id.clone(),
                frame(test_program(), DialogueRuntimePhase::Ready),
            )
            .expect("activation");
        store
            .latch_step_input(
                LogicalDuration::from_nanos(7),
                std::slice::from_ref(&event),
                &[],
                &[],
                &[],
            )
            .expect("first ingress");
        assert!(matches!(
            store.latch_step_input(LogicalDuration::from_nanos(9), &[event], &[], &[], &[]),
            Err(DialogueIngressError {
                source: LineRuntimeError::DuplicateContentEvent { .. },
                ..
            })
        ));
        let mut transaction = store.begin_transaction(&id).expect("transaction");
        assert_eq!(transaction.frame().elapsed, LogicalDuration::from_nanos(7));
        assert_eq!(
            transaction.take_content_events(),
            vec![RuntimeDialogueContentEventKind::Effect(site)]
        );
        store
            .commit_transaction(transaction)
            .expect("consume ingress");
        assert_eq!(
            store
                .begin_transaction(&id)
                .expect("committed")
                .frame()
                .elapsed,
            LogicalDuration::from_nanos(7)
        );
    }

    #[test]
    fn activation_created_after_ingress_does_not_receive_elapsed_time() {
        let id = activation(3);
        let mut store = DialogueActivationStore::default();
        store
            .latch_step_input(LogicalDuration::from_nanos(11), &[], &[], &[], &[])
            .expect("empty ingress");
        store
            .begin(
                id.clone(),
                frame(test_program(), DialogueRuntimePhase::Ready),
            )
            .expect("activation");
        assert_eq!(
            store
                .begin_transaction(&id)
                .expect("transaction")
                .frame()
                .elapsed,
            LogicalDuration::default()
        );
    }

    #[test]
    fn terminal_preflight_preserves_the_owner_for_matching_disposition() {
        let id = activation(4);
        let mut store = DialogueActivationStore::default();
        store
            .begin(
                id.clone(),
                frame(test_program(), DialogueRuntimePhase::Closing),
            )
            .expect("activation");
        let mut mismatch = store.begin_transaction(&id).expect("mismatch");
        mismatch.line_mut().abandon().expect("abandon");
        mismatch
            .stage_disposition(DialogueCommitDisposition::Published {
                bindings: Vec::new(),
                arrivals: BTreeMap::new(),
            })
            .expect("stage mismatch");
        assert!(matches!(
            store.inspect_terminal_transaction(&mismatch),
            Err(LineRuntimeError::TerminalDispositionMismatch)
        ));
        mismatch.disposition = None;
        let failure = super::super::DialogueExecutionError::Line(
            LineRuntimeError::InvalidActivationOperation,
        );
        let message = failure.to_string();
        mismatch.frame_mut().failure = Some(message.clone());
        mismatch
            .stage_disposition(DialogueCommitDisposition::Failed { message })
            .expect("stage failure");
        let proof = store
            .inspect_terminal_transaction(&mismatch)
            .expect("terminal proof");
        mismatch.line_mut().release_frame().expect("release frame");
        let _ = store.commit_terminal_prepared(mismatch, proof);
        assert_eq!(
            store.begin_transaction(&id),
            Err(LineRuntimeError::UnknownActivationLedger)
        );
    }

    #[test]
    fn published_parent_drop_issues_and_correlates_release_before_removal() {
        let id = activation(5);
        let mut store = DialogueActivationStore::default();
        let (value, execution) = publish_stage_actor(&mut store, &id);
        let token = crate::line_task::RuntimeLineHandleLedger::token_from_value(&value)
            .expect("published token");
        let source = RuntimeOwnedSlotId::EnvironmentLocal {
            execution,
            local: RuntimeLocalSlotId::from_allocated(NonZeroU64::new(23).expect("nonzero")),
        };
        let before = BTreeMap::from([(token, source)]);

        let before_wrong_owner = published_registry_snapshot(&store);
        assert_eq!(
            store.reconcile_parent_fiber(
                ExecutionInstanceId::from_allocated(NonZeroU64::new(18).expect("nonzero")),
                &before,
                &BTreeMap::new(),
                &crate::line_task::RuntimeHandleDropAuthorization::at_boundary(Some(
                    RuntimeDropPolicy::Default
                )),
            ),
            Err(LineRuntimeError::WrongOwner)
        );
        assert_eq!(published_registry_snapshot(&store), before_wrong_owner);

        let commands = store
            .reconcile_parent_fiber(
                execution,
                &before,
                &BTreeMap::new(),
                &crate::line_task::RuntimeHandleDropAuthorization::at_boundary(Some(
                    RuntimeDropPolicy::Default,
                )),
            )
            .expect("parent drop")
            .into_commands();
        let [
            crate::presentation::RuntimeLineHostCommand::Stage(
                crate::presentation::RuntimeStageCommand::ReleaseActor { command, actor },
            ),
        ] = commands.as_slice()
        else {
            panic!("expected one typed actor release");
        };
        assert_eq!(command.activation(), &id);
        assert_eq!(actor.activation(), &id);
        assert_eq!(
            store.begin_transaction(&id),
            Err(LineRuntimeError::ActivationFrameReleased)
        );

        let before_mismatch = published_registry_snapshot(&store);
        let mismatch = crate::presentation::RuntimeLineHostOutcome::Stage(
            crate::presentation::RuntimeStageCommandOutcome::Acquired {
                command: command.clone(),
                actor: actor.clone(),
            },
        );
        assert!(matches!(
            store.latch_step_input(LogicalDuration::default(), &[], &[], &[], &[mismatch]),
            Err(DialogueIngressError {
                source: LineRuntimeError::StageOutcomeMismatch,
                ..
            })
        ));
        assert_eq!(published_registry_snapshot(&store), before_mismatch);

        let released = crate::presentation::RuntimeLineHostOutcome::Stage(
            crate::presentation::RuntimeStageCommandOutcome::ReleasedActor {
                command: command.clone(),
                actor: actor.clone(),
            },
        );
        assert_eq!(
            store
                .latch_step_input(LogicalDuration::default(), &[], &[], &[], &[released])
                .expect("release outcome")
                .into_diagnostics(),
            Vec::new()
        );
        assert_eq!(
            store.begin_transaction(&id),
            Err(LineRuntimeError::UnknownActivationLedger)
        );
    }

    #[test]
    fn parent_fiber_reconciliation_is_exact_and_noop_does_not_advance_registry() {
        let id = activation(6);
        let mut store = DialogueActivationStore::default();
        let (value, execution) = publish_stage_actor(&mut store, &id);
        let token = crate::line_task::RuntimeLineHandleLedger::token_from_value(&value)
            .expect("published token");
        let source = RuntimeOwnedSlotId::EnvironmentLocal {
            execution,
            local: RuntimeLocalSlotId::from_allocated(NonZeroU64::new(23).expect("nonzero")),
        };
        let before = BTreeMap::from([(token.clone(), source)]);

        let unchanged = published_registry_snapshot(&store);
        assert!(
            store
                .reconcile_parent_fiber(execution, &before, &before, &Default::default())
                .expect("no-op reconciliation")
                .into_commands()
                .is_empty()
        );
        assert_eq!(published_registry_snapshot(&store), unchanged);

        let forged = BTreeMap::from([(
            token.clone(),
            RuntimeOwnedSlotId::EnvironmentLocal {
                execution,
                local: RuntimeLocalSlotId::from_allocated(NonZeroU64::new(99).expect("nonzero")),
            },
        )]);
        assert_eq!(
            store.reconcile_parent_fiber(execution, &forged, &forged, &Default::default()),
            Err(LineRuntimeError::WrongOwner)
        );
        assert_eq!(published_registry_snapshot(&store), unchanged);

        assert_eq!(
            store.reconcile_parent_fiber(execution, &before, &BTreeMap::new(), &Default::default()),
            Err(LineRuntimeError::UnjournaledHandleDrop)
        );
        assert_eq!(published_registry_snapshot(&store), unchanged);

        let destination = RuntimeOwnedSlotId::EnvironmentLocal {
            execution,
            local: RuntimeLocalSlotId::from_allocated(NonZeroU64::new(24).expect("nonzero")),
        };
        let after = BTreeMap::from([(token.clone(), destination)]);
        assert!(
            store
                .reconcile_parent_fiber(execution, &before, &after, &Default::default())
                .expect("exact parent move")
                .into_commands()
                .is_empty()
        );
        let moved = published_registry_snapshot(&store);
        assert_eq!(
            store.reconcile_parent_fiber(
                execution,
                &before,
                &BTreeMap::new(),
                &crate::line_task::RuntimeHandleDropAuthorization::at_boundary(Some(
                    RuntimeDropPolicy::Default
                )),
            ),
            Err(LineRuntimeError::WrongOwner)
        );
        assert_eq!(published_registry_snapshot(&store), moved);
    }

    #[test]
    fn received_handle_reexport_and_sibling_drop_publish_together() {
        use crate::line_task::{RuntimeHandleDropAuthorization, RuntimeHandleOwnerSlot};

        let mut store = DialogueActivationStore::default();
        let (export, execution) = publish_stage_actor(&mut store, &activation(54));
        let (discard, _) = publish_stage_actor(&mut store, &activation(55));
        let handles = export.affine_line_handles().unwrap();
        let export_token = handles[0].token();
        let discard_token = crate::line_task::RuntimeLineHandleLedger::token_from_value(&discard)
            .expect("published token");
        let receiver = activation(56);
        let source = RuntimeHandleOwnerSlot::parent_fiber(
            execution,
            RuntimeOwnedSlotId::EnvironmentLocal {
                execution,
                local: RuntimeLocalSlotId::from_allocated(NonZeroU64::new(23).unwrap()),
            },
        );
        let before = BTreeMap::from([
            (export_token.clone(), source.clone()),
            (discard_token.clone(), source),
        ]);
        let after = BTreeMap::new();
        let unchanged = published_registry_snapshot(&store);
        assert!(matches!(
            store.inspect_received_fiber_reconciliation(
                execution,
                &before,
                &after,
                &RuntimeHandleDropAuthorization::default(),
                None,
                Some((&receiver, &handles)),
            ),
            Err(LineRuntimeError::UnjournaledHandleDrop)
        ));
        assert_eq!(published_registry_snapshot(&store), unchanged);

        let mut drops = RuntimeHandleDropAuthorization::default();
        let discarded = crate::value::ownership::RuntimeDisplacedHandles::inspect([&discard])
            .expect("the discarded value has its original handle");
        drops.authorize_tokens(discarded.line).unwrap();
        let prepared = store
            .inspect_received_fiber_reconciliation(
                execution,
                &before,
                &after,
                &drops,
                None,
                Some((&receiver, &handles)),
            )
            .unwrap()
            .unwrap();
        assert_eq!(published_registry_snapshot(&store), unchanged);
        let commands = store
            .registry
            .commit_parent_fiber_reconciliation(prepared)
            .into_commands();
        let [
            crate::presentation::RuntimeLineHostCommand::Stage(
                crate::presentation::RuntimeStageCommand::ReleaseActor { actor, .. },
            ),
        ] = commands.as_slice()
        else {
            panic!("the authorized sibling emits one release");
        };
        assert_eq!(actor, &discard_token);
        let destination = RuntimeOwnedSlotId::EnvironmentLocal {
            execution,
            local: RuntimeLocalSlotId::from_allocated(NonZeroU64::new(24).unwrap()),
        };
        let (ready, publication) = store
            .inspect_received_result_publication(
                &receiver,
                execution,
                execution,
                &handles,
                &BTreeMap::from([(export_token.clone(), destination)]),
                true,
            )
            .unwrap();
        assert!(ready && publication.is_some());
    }

    #[test]
    fn registry_capture_requires_the_original_handle_source_slot() {
        use crate::effect::{
            RuntimeRegistryOwner, RuntimeRegistryWriteSource, RuntimeScopeRegistry,
        };
        use crate::line_task::RuntimeHandleOwnerSlot;
        use crate::plan::{RuntimePlanBuilder, RuntimePlanTypeProjection, RuntimePlanTypeSeed};
        use crate::value::AwbcRuntimeValueSnapshotError;

        let owner = stage_actor_owner();
        let ty = owner.semantic_identity();
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [RuntimePlanTypeSeed::new(
                    ty,
                    RuntimePlanTypeProjection::Opaque {
                        producer: owner.producer().clone(),
                        admission: owner.admission(),
                        value_class: owner.value_class(),
                        persistence: owner.persistence(),
                        arguments: Box::new([]),
                    },
                )],
                [],
            )
            .unwrap();
        let program =
            crate::task::RuntimeProgramOwner::Plan(std::sync::Arc::new(builder.finish().unwrap()));
        let mut store = DialogueActivationStore::default();
        let (value, execution) = publish_stage_actor(&mut store, &activation(57));
        let receiver = activation(58);
        let line = RuntimeDialogueActivationState::<RuntimePlanTypeId>::new();
        let key = arcweft_id::LifetimeRegistryKey::new(
            arcweft_id::LifetimeScopeKind::Line,
            Box::new([arcweft_id::DeclarationName::try_new("actor").unwrap()]),
        );
        let rows = RuntimeScopeRegistry::default();
        for (ordinal, allowed) in [(99, false), (23, true)] {
            let mut admission = crate::value::RuntimeRetainedValueAdmission::for_program(
                program.clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            );
            let before = RuntimeHandleOwnerSlot::parent_fiber(
                execution,
                RuntimeOwnedSlotId::EnvironmentLocal {
                    execution,
                    local: RuntimeLocalSlotId::from_allocated(NonZeroU64::new(ordinal).unwrap()),
                },
            );
            let mut validate = |handle: &crate::value::ownership::RuntimeAffineLineHandle| {
                store.validate_registry_handle(&receiver, line.ledger(), handle, &before)
            };
            let captured = rows
                .prepare_write(
                    RuntimeRegistryOwner::Dialogue(receiver),
                    &key,
                    ty,
                    None,
                    RuntimeRegistryWriteSource::NativeLine {
                        activation: receiver,
                    },
                    &mut admission,
                )
                .unwrap()
                .capture_checked(&value, Some(&mut validate));
            if allowed {
                assert!(captured.is_ok());
            } else {
                let error = captured
                    .err()
                    .expect("a different physical slot is rejected before capture");
                assert_eq!(
                    error,
                    AwbcRuntimeValueSnapshotError::RegistrySourceCustody(Box::new(
                        LineRuntimeError::WrongOwner
                    ))
                );
                assert_eq!(admission.validate(&RuntimeValue::Unit), Err(error));
            }
            assert!(rows.is_empty());
        }
    }

    #[test]
    fn partial_record_replacement_drops_only_remaining_handles() {
        let mut store = DialogueActivationStore::default();
        let (remaining, execution) = publish_stage_actor(&mut store, &activation(51));
        let (moved, _) = publish_stage_actor(&mut store, &activation(52));
        let (new, _) = publish_stage_actor(&mut store, &activation(53));
        let token = |value: &RuntimeValue| {
            crate::line_task::RuntimeLineHandleLedger::token_from_value(value).unwrap()
        };
        let remaining_token = token(&remaining);
        let moved_token = token(&moved);
        let new_token = token(&new);
        let local = |ordinal| {
            RuntimeLocalDeclarationId::from_accepted_ordinal(NonZeroU32::new(ordinal).unwrap())
        };
        let destination_local = local(23);
        let incoming_local = local(24);
        let moved_local = local(25);
        let destination = RuntimeOwnedSlotId::environment_local(execution, destination_local);
        let incoming = RuntimeOwnedSlotId::environment_local(execution, incoming_local);
        let moved_destination = RuntimeOwnedSlotId::environment_local(execution, moved_local);
        let original = BTreeMap::from([
            (remaining_token.clone(), destination),
            (moved_token.clone(), destination),
            (new_token.clone(), destination),
        ]);
        let before = BTreeMap::from([
            (remaining_token.clone(), destination),
            (moved_token.clone(), moved_destination),
            (new_token.clone(), incoming),
        ]);
        store
            .reconcile_parent_fiber(execution, &original, &before, &Default::default())
            .unwrap();
        let mut env = crate::value::RuntimeEnv::default();
        env.set(
            destination_local,
            RuntimeValue::try_record(vec![
                ("remaining".into(), remaining),
                ("moved".into(), moved),
            ])
            .unwrap(),
        );
        env.set(incoming_local, new);
        let read = crate::value::RuntimeLocalRead::from_admitted_place(
            destination_local,
            crate::value::RuntimeLocalReadMode::Move,
            vec![crate::value::RuntimeRecordFieldId::try_from_zero_based_ordinal(1).unwrap()]
                .into_boxed_slice(),
        );
        let moved = env.read(&read).unwrap();
        env.set(moved_local, moved);
        assert!(env.get(destination_local).is_none());
        let new = env.take(incoming_local).unwrap();
        let discarded = env
            .assign_runtime_place(
                crate::value::RuntimeMutablePlace::Local(destination_local),
                new,
            )
            .unwrap();
        assert_eq!(discarded.len(), 1);
        assert_eq!(
            discarded[0].affine_line_handles().unwrap()[0].token(),
            &remaining_token
        );
        let drops = env.take_assignment_discard_authorization();
        assert_eq!(
            drops.policy_for(&remaining_token),
            Some(RuntimeDropPolicy::Default)
        );
        assert!(drops.policy_for(&moved_token).is_none());
        assert!(drops.policy_for(&new_token).is_none());
        let after = BTreeMap::from([
            (moved_token.clone(), moved_destination),
            (new_token.clone(), destination),
        ]);
        let commands = store
            .reconcile_parent_fiber(execution, &before, &after, &drops)
            .unwrap()
            .into_commands();
        assert_eq!(commands.len(), 1);
        assert!(
            matches!(&commands[0], crate::presentation::RuntimeLineHostCommand::Stage(
            crate::presentation::RuntimeStageCommand::ReleaseActor { actor, .. }) if actor == &remaining_token)
        );
        assert_eq!(token(env.get(moved_local).unwrap()), moved_token);
    }

    #[test]
    fn replacement_discards_only_the_old_nested_graph_and_transfers_the_new_owner() {
        let mut store = DialogueActivationStore::default();
        let (old, execution) = publish_stage_actor(&mut store, &activation(41));
        let (new, _) = publish_stage_actor(&mut store, &activation(42));
        let old_token = crate::line_task::RuntimeLineHandleLedger::token_from_value(&old).unwrap();
        let new_token = crate::line_task::RuntimeLineHandleLedger::token_from_value(&new).unwrap();
        let destination_local =
            RuntimeLocalDeclarationId::from_accepted_ordinal(NonZeroU32::new(23).unwrap());
        let incoming_local =
            RuntimeLocalDeclarationId::from_accepted_ordinal(NonZeroU32::new(24).unwrap());
        let destination = RuntimeOwnedSlotId::environment_local(execution, destination_local);
        let incoming = RuntimeOwnedSlotId::environment_local(execution, incoming_local);
        store
            .reconcile_parent_fiber(
                execution,
                &BTreeMap::from([(new_token.clone(), destination)]),
                &BTreeMap::from([(new_token.clone(), incoming)]),
                &Default::default(),
            )
            .unwrap();
        let before = BTreeMap::from([
            (old_token.clone(), destination),
            (new_token.clone(), incoming),
        ]);
        let mut env = crate::value::RuntimeEnv::default();
        env.set(
            destination_local,
            RuntimeValue::Tuple(vec![RuntimeValue::Tuple(vec![old])]),
        );
        env.set(
            incoming_local,
            RuntimeValue::Tuple(vec![RuntimeValue::Tuple(vec![new])]),
        );
        let value = env.take(incoming_local).unwrap();
        let displaced = env
            .assign_runtime_place(
                crate::value::RuntimeMutablePlace::Local(destination_local),
                value,
            )
            .unwrap();
        assert!(
            !displaced
                .first()
                .expect("live assignment displaces the old owner")
                .affine_line_handles()
                .unwrap()
                .is_empty()
        );
        let drops = env.take_assignment_discard_authorization();
        let after = BTreeMap::from([(new_token.clone(), destination)]);
        assert_eq!(
            drops.policy_for(&old_token),
            Some(RuntimeDropPolicy::Default)
        );
        assert!(drops.policy_for(&new_token).is_none());
        let published = published_registry_snapshot(&store);
        assert_eq!(
            store.reconcile_parent_fiber(execution, &before, &BTreeMap::new(), &drops),
            Err(LineRuntimeError::UnjournaledHandleDrop)
        );
        assert_eq!(published_registry_snapshot(&store), published);
        let commands = store
            .reconcile_parent_fiber(execution, &before, &after, &drops)
            .unwrap()
            .into_commands();
        assert_eq!(commands.len(), 1);
        assert!(
            matches!(&commands[0], crate::presentation::RuntimeLineHostCommand::Stage(
            crate::presentation::RuntimeStageCommand::ReleaseActor { actor, .. }) if actor == &old_token)
        );
        assert!(env.get(incoming_local).is_none());
        assert!(env.get(destination_local).is_some());
    }

    #[test]
    fn affine_handle_traversal_rejects_an_incompatible_payload() {
        let owner = stage_actor_owner();
        let malformed = RuntimeValue::Opaque(RuntimeOpaqueValue::new_exact(
            &owner,
            RuntimeValue::Bool(false),
        ));
        assert!(malformed.affine_line_handles().is_err());
    }
}
