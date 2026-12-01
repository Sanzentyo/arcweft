//! Actual execution authority borrowed for one VM slice, never a saved owner.

use super::{
    AwbcProgram, AwbcRegisterId, FiberState, FiberStateError, VmError, VmExecutionContext,
};
use crate::awbc::fiber::{FiberInstructionSite, FiberProjectedInstructionKind};
use crate::effect::{
    RuntimeDropPolicyKind, RuntimePreparedRegistryMutation, RuntimeRegistryDropTarget,
    RuntimeRegistryOwner, RuntimeRegistryReadKind, RuntimeRegistrySourceValidator,
    RuntimeRegistryWriteSource, RuntimeScopeRegistry,
};
use crate::presentation::resources::{
    PresentationBanks, PresentationBody, PresentationScopeExit, PresentationScopeTarget,
};
use crate::value::ownership::RuntimeValueOwnershipRequirement;
use crate::value::{RuntimePayload, RuntimeRetainedValueAdmission, RuntimeStoredValue};
use arcweft_interaction_model::presentation::PresentationSlotAddress;

#[derive(Default)]
pub(crate) struct VmExecutionResources<'execution> {
    pub(crate) context: Option<&'execution VmExecutionContext>,
    pub(crate) presentation:
        Option<&'execution mut Option<PresentationBanks<PresentationBody<RuntimePayload>>>>,
    pub(crate) actions: Option<&'execution mut crate::action::RuntimeActionMailbox>,
    pub(crate) registry: Option<VmRegistryAccess<'execution>>,
    pub(crate) reached_flow_presentation:
        Option<PresentationScopeExit<PresentationScopeTarget<'execution>>>,
    pub(crate) line_presentation:
        Option<PresentationScopeExit<PresentationScopeTarget<'execution>>>,
    pub(crate) presentation_custody: Option<VmPresentationCustody<'execution>>,
    pub(crate) instruction: Option<VmProductInstruction<'execution>>,
}

/// Product admission of the reached instruction's retained state before the
/// VM can copy values or take operands into ordinary defer custody.
pub(crate) struct VmProductInstruction<'execution> {
    original: &'execution RuntimeRetainedValueAdmission,
    projected: Option<&'execution Result<FiberInstructionSite, VmError>>,
    pub(super) flow_defer: bool,
}

impl<'execution> VmProductInstruction<'execution> {
    pub(in crate::awbc) fn from_admitted_checkpoint(
        original: &'execution RuntimeRetainedValueAdmission,
        projected: Option<&'execution Result<FiberInstructionSite, VmError>>,
        flow_defer: bool,
    ) -> Self {
        Self {
            original,
            projected,
            flow_defer,
        }
    }

    pub(super) fn check(
        &self,
        program: &AwbcProgram,
        fiber: &FiberState,
        kind: FiberProjectedInstructionKind,
    ) -> Result<(), VmError> {
        let invalid = || FiberStateError::CheckpointProgramOwner.into();
        if !matches!(
            self.original.program_owner(),
            Some(crate::task::RuntimeProgramOwner::Awbc(owner)) if std::ptr::eq(owner.as_ref(), program)
        ) {
            return Err(invalid());
        }
        match self.projected.ok_or_else(invalid)? {
            Ok(site) if site.matches(fiber, kind) => Ok(()),
            Err(error) => Err(error.clone()),
            Ok(_) => Err(invalid()),
        }
    }
}

/// Single-instruction use of the Product checkpoint's complete, original-bank
/// custody admission. The current operation still borrows the actual ledger.
pub(crate) struct VmPresentationCustody<'execution> {
    admission: &'execution RuntimeRetainedValueAdmission,
    fiber: crate::runtime_id::RuntimeFiberInstanceId,
    frame: crate::runtime_id::RuntimeFrameInstanceId,
    cursor: super::FiberCursor,
    slot_removal: Option<&'execution Result<PresentationSlotAddress, VmError>>,
}

pub(crate) struct VmPresentationSlotRemoval {
    pub(crate) address: PresentationSlotAddress,
    pub(crate) result: crate::pattern::RuntimeSemanticTypeId,
}

impl VmPresentationSlotRemoval {
    pub(in crate::awbc) fn at_instruction(
        program: &AwbcProgram,
        fiber: &FiberState,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Option<Result<Self, VmError>> {
        use crate::awbc::schema::AwbcInstruction;
        let AwbcInstruction::CallIntrinsic {
            dst,
            intrinsic,
            args,
        } = crate::awbc::fiber::instruction_at_site(program, fiber.cursor).ok()?
        else {
            return None;
        };
        let row = program.intrinsics.get(intrinsic.index())?;
        let crate::value::RuntimeCallTarget::PresentationSlot(call) = &row.identity else {
            return None;
        };
        if call.is_reference() {
            return None;
        }
        Some(Self::prepare(
            program, fiber, row, call, *dst, args, admission,
        ))
    }

    fn prepare(
        program: &AwbcProgram,
        fiber: &FiberState,
        row: &crate::awbc::schema::AwbcIntrinsic,
        call: &crate::presentation::RuntimePresentationSlotCall,
        dst: Option<AwbcRegisterId>,
        args: &[AwbcRegisterId],
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<Self, VmError> {
        use crate::awbc::schema::AwbcRuntimeTypeShape;
        use crate::presentation::{RuntimePresentationError, RuntimePresentationSlotSelectors};
        let invalid = || RuntimePresentationError::SlotReferenceArguments;
        call.validate_execution(args.len())?;
        if admission.task_source().is_none() {
            return Err(VmError::MissingExecutionContext);
        }
        let signature = program
            .signatures
            .get(row.signature.index())
            .ok_or_else(invalid)?;
        let result = signature.result.ok_or_else(invalid)?;
        let destination = dst.ok_or_else(invalid)?;
        let frame = fiber.active_frame()?;
        let layout = program
            .frame_layouts
            .get(frame.layout.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        if signature.params.len() != args.len()
            || !call.accepts_awbc_result(program, result)
            || !signature.params.iter().zip(args).all(|(ty, register)| {
                program
                    .runtime_types
                    .get(ty.index())
                    .is_some_and(|row| matches!(row.shape(), AwbcRuntimeTypeShape::EntityRef(_)))
                    && layout
                        .slots
                        .get(register.index())
                        .is_some_and(|slot| slot.ty == *ty)
            })
            || !layout
                .slots
                .get(destination.index())
                .is_some_and(|slot| slot.ty == result)
            || destination.index() >= frame.registers.len()
        {
            return Err(invalid().into());
        }
        let result = program
            .runtime_types
            .get(result.index())
            .ok_or(VmError::MissingType(result))?
            .semantic_identity();
        let mut values = Vec::with_capacity(args.len());
        for register in args {
            values.push(frame.register(*register)?);
        }
        let address = RuntimePresentationSlotSelectors::from_values(
            call.inputs().iter().copied().zip(values),
        )?
        .construct_address(call.resource(), admission)
        .map_err(|cause| VmError::PresentationAdmission(Box::new(cause)))?;
        Ok(Self { address, result })
    }
}

impl<'execution> VmPresentationCustody<'execution> {
    pub(in crate::awbc) fn from_admitted_checkpoint(
        admission: &'execution RuntimeRetainedValueAdmission,
        fiber: &crate::awbc::fiber::AwbcFiberStateSnapshot,
        slot_removal: Option<&'execution Result<PresentationSlotAddress, VmError>>,
    ) -> Option<Self> {
        Some(Self {
            admission,
            fiber: fiber.instance,
            frame: fiber.active_frame().ok()?.instance,
            cursor: fiber.cursor,
            slot_removal,
        })
    }

    fn admits(&self, owner: &crate::task::RuntimeProgramOwner, fiber: &FiberState) -> bool {
        self.admission
            .program_owner()
            .is_some_and(|admitted| admitted.same_program(owner))
            && self.fiber == fiber.instance
            && self.cursor == fiber.cursor
            && fiber
                .active_frame()
                .is_ok_and(|frame| self.frame == frame.instance)
    }
}

/// Borrows the scope reached by a Product executable step. The enclosing
/// transaction publishes any write after the instruction and custody checks.
pub(crate) struct VmRegistryAccess<'a> {
    pub(crate) owner: RuntimeRegistryOwner,
    pub(crate) rows: &'a RuntimeScopeRegistry,
    pub(crate) admission: &'a mut RuntimeRetainedValueAdmission,
    pub(crate) validate_source: &'a mut RuntimeRegistrySourceValidator<'a>,
    pub(crate) pending: &'a mut Option<(RuntimeRegistryOwner, RuntimePreparedRegistryMutation)>,
}

impl VmRegistryAccess<'_> {
    fn prepare_write(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        effect: crate::awbc::schema::AwbcEffectPlanId,
        key: &arcweft_id::LifetimeRegistryKey,
        value_type: crate::awbc::schema::AwbcTypeId,
        args: &[AwbcRegisterId],
    ) -> Result<(), VmError> {
        if self.pending.is_some() {
            return Err(FiberStateError::InvalidFrame.into());
        }
        let [source_register] = args else {
            return Err(FiberStateError::InvalidFrame.into());
        };
        let ty = program
            .runtime_types
            .get(value_type.index())
            .ok_or(FiberStateError::InvalidFrame)?
            .semantic_identity();
        let source = match self.owner {
            RuntimeRegistryOwner::Dialogue(activation) => {
                RuntimeRegistryWriteSource::AwbcLine { effect, activation }
            }
            RuntimeRegistryOwner::AwbcFlow { fiber, frame } => RuntimeRegistryWriteSource::Awbc {
                effect,
                fiber,
                frame,
            },
            RuntimeRegistryOwner::NativeFlow => return Err(FiberStateError::InvalidFrame.into()),
        };
        let frame = fiber.active_frame()?;
        let prepared = self
            .rows
            .prepare_write(
                self.owner,
                key,
                ty,
                frame.type_instantiation.as_deref(),
                source,
                self.admission,
            )
            .map_err(FiberStateError::Snapshot)?;
        let transfer = frame.prepare_register_values(program, args)?;
        let update = prepared
            .capture_checked(
                frame.register(*source_register)?,
                Some(self.validate_source),
            )
            .map_err(FiberStateError::Snapshot)?;
        drop(transfer.commit(fiber.active_frame_mut()?));
        *self.pending = Some((self.owner, RuntimePreparedRegistryMutation::Write(update)));
        Ok(())
    }
}

impl VmExecutionResources<'_> {
    fn require_presentation_custody(
        &self,
        program: &AwbcProgram,
        fiber: &FiberState,
    ) -> Result<crate::task::RuntimeProgramOwner, VmError> {
        let owner = self
            .context
            .ok_or(VmError::MissingExecutionContext)?
            .program_owner(program)?;
        if !self
            .presentation_custody
            .as_ref()
            .is_some_and(|custody| custody.admits(&owner, fiber))
        {
            return Err(VmError::MissingExecutionContext);
        }
        Ok(owner)
    }

    pub(super) fn retire_displaced_presentation(
        &mut self,
        program: &AwbcProgram,
        fiber: &FiberState,
        tokens: &[crate::runtime_id::RuntimePresentationHandleToken],
    ) -> Result<(), VmError> {
        if tokens.is_empty() {
            return Ok(());
        }
        let owner = self
            .context
            .ok_or(VmError::MissingExecutionContext)?
            .program_owner(program)?;
        let banks = self
            .presentation
            .as_deref_mut()
            .and_then(Option::as_mut)
            .ok_or(crate::presentation::RuntimePresentationError::MissingLedger)?;
        banks.discard_displaced_handles(&owner, tokens, || {
            fiber
                .presentation_scope_bindings()
                .chain(
                    self.line_presentation
                        .iter()
                        .filter_map(|line| line.scope.binding()),
                )
                .chain(
                    self.reached_flow_presentation
                        .iter()
                        .filter_map(|flow| flow.scope.binding()),
                )
        })?;
        Ok(())
    }

    pub(super) fn retire_exiting_scope(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
    ) -> Result<(), VmError> {
        let pending_values = fiber.pending_flow_transfer.as_ref().is_some_and(|pending| {
            pending
                .destination
                .registers
                .iter()
                .flat_map(|slot| slot.values())
                .any(|value| {
                    value.view().affine_handles().map_or(true, |handles| {
                        handles.iter().any(|handle| {
                            matches!(
                                handle,
                                crate::value::ownership::RuntimeAffineHandle::Presentation { .. }
                            )
                        })
                    })
                })
        });
        if fiber.active_frame()?.presentation_scope_binding().is_none() && !pending_values {
            return Ok(());
        }
        let owner = self
            .context
            .ok_or(VmError::MissingExecutionContext)?
            .program_owner(program)?;
        let banks = self.banks_mut().ok_or_else(|| {
            FiberStateError::Snapshot(
                crate::presentation::RuntimePresentationError::MissingLedger.into(),
            )
        })?;
        fiber
            .retire_presentation_scope(&owner, banks)
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        Ok(())
    }

    pub(super) fn discard_pending_flow_transfer(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
    ) -> Result<(), VmError> {
        if fiber
            .pending_flow_transfer
            .as_ref()
            .is_some_and(|pending| pending.destination.root_presentation_scope.is_some())
        {
            let owner = self
                .context
                .ok_or(VmError::MissingExecutionContext)?
                .program_owner(program)?;
            let banks = self.banks_mut().ok_or_else(|| {
                FiberStateError::Snapshot(
                    crate::presentation::RuntimePresentationError::MissingLedger.into(),
                )
            })?;
            let instance = fiber.instance;
            let pending = fiber
                .pending_flow_transfer
                .as_mut()
                .expect("checked pending transfer");
            banks
                .retire_bound_scope(
                    &owner,
                    crate::runtime_id::ExecutionInstanceId::from_allocated(instance.get()),
                    crate::runtime_id::RuntimePersistentFiberId::from_allocated(
                        instance.get().get(),
                    ),
                    pending.destination.presentation_scope_target(),
                )
                .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        }
        fiber.pending_flow_transfer = None;
        Ok(())
    }
    pub(super) fn registry_read(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        dst: AwbcRegisterId,
        key: &arcweft_id::LifetimeRegistryKey,
        kind: RuntimeRegistryReadKind,
    ) -> Result<(), VmError> {
        use arcweft_id::LifetimeScopeKind;
        let admitted = self
            .context
            .ok_or(VmError::MissingExecutionContext)?
            .admitted_program(program)
            .map_err(|_| VmError::MissingExecutionContext)?;
        let frame = fiber.active_frame()?;
        if !frame
            .registers
            .get(dst.index())
            .is_some_and(crate::value::RuntimePlaceStorage::is_vacant)
        {
            return Err(FiberStateError::InvalidFrame.into());
        }
        let expected = program
            .frame_layouts
            .get(frame.layout.index())
            .and_then(|layout| layout.slots.get(dst.index()))
            .and_then(|slot| program.runtime_types.get(slot.ty.index()))
            .ok_or(FiberStateError::InvalidFrame)?
            .semantic_identity();
        let binding = frame.type_instantiation.as_deref();
        let destination = match key.scope() {
            LifetimeScopeKind::Flow => fiber.reached_flow_frame_index(program),
            LifetimeScopeKind::Line => None,
            _ => return Err(VmError::MissingExecutionContext),
        };
        let value = if let Some(index) = destination {
            let mut admission = admitted
                .retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default());
            fiber
                .admit_retained(&mut admission)
                .map_err(FiberStateError::Snapshot)?;
            let reached = &fiber.frames[index];
            reached.flow_registry.read(
                RuntimeRegistryOwner::AwbcFlow {
                    fiber: fiber.instance,
                    frame: reached.instance,
                },
                key,
                kind,
                expected,
                binding,
                &mut admission,
            )
        } else {
            let reached = self
                .registry
                .as_mut()
                .ok_or(VmError::MissingExecutionContext)?;
            reached.rows.read(
                reached.owner,
                key,
                kind,
                expected,
                binding,
                reached.admission,
            )
        }
        .map_err(FiberStateError::Snapshot)?;
        fiber.active_frame_mut()?.set_register(dst, value)?;
        Ok(())
    }

    pub(super) fn registry_write(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        effect: crate::awbc::schema::AwbcEffectPlanId,
        key: &arcweft_id::LifetimeRegistryKey,
        value_type: crate::awbc::schema::AwbcTypeId,
        args: &[AwbcRegisterId],
    ) -> Result<(), VmError> {
        use crate::effect::{
            RuntimeEffectMaterializeError, RuntimeRegistryOwner, RuntimeRegistryStateUpdate,
            RuntimeRegistryWriteSource,
        };

        let missing = RuntimeEffectMaterializeError::RegistryContextRequired;
        let context = self.context.ok_or(missing.clone())?;
        let admitted = context
            .admitted_program(program)
            .map_err(|_| missing.clone())?;
        if key.scope() == &arcweft_id::LifetimeScopeKind::Line {
            let line = self.registry.as_mut().ok_or(missing.clone())?;
            return line.prepare_write(program, fiber, effect, key, value_type, args);
        }
        if key.scope() != &arcweft_id::LifetimeScopeKind::Flow {
            return Err(missing.into());
        }
        let Some(destination) = fiber.reached_flow_frame_index(program) else {
            let parent = self.registry.as_mut().ok_or(missing.clone())?;
            return parent.prepare_write(program, fiber, effect, key, value_type, args);
        };
        let [source] = args else {
            return Err(FiberStateError::InvalidFrame.into());
        };
        let ty = program
            .runtime_types
            .get(value_type.index())
            .ok_or(missing)?
            .semantic_identity();
        let mut admission =
            admitted.retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default());
        fiber
            .admit_retained(&mut admission)
            .map_err(FiberStateError::Snapshot)?;
        let result = FiberStateError::Snapshot;
        let write_source = RuntimeRegistryWriteSource::Awbc {
            effect,
            fiber: fiber.instance,
            frame: fiber.frames[destination].instance,
        };
        let frame = fiber.active_frame()?;
        let prepared = fiber.frames[destination]
            .flow_registry
            .prepare_write(
                RuntimeRegistryOwner::AwbcFlow {
                    fiber: fiber.instance,
                    frame: fiber.frames[destination].instance,
                },
                key,
                ty,
                frame.type_instantiation.as_deref(),
                write_source,
                &mut admission,
            )
            .map_err(result)?;
        let transfer = frame.prepare_register_values(program, args)?;
        let update = prepared.capture(frame.register(*source)?).map_err(result)?;
        update
            .commit(&mut fiber.frames[destination].flow_registry)
            .map_err(result)?;
        drop(
            transfer.commit(
                fiber
                    .active_frame_mut()
                    .expect("the validated frame is still active"),
            ),
        );
        Ok(())
    }

    pub(super) fn registry_drop(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        target: &RuntimeRegistryDropTarget<crate::awbc::schema::AwbcTypeId>,
        policy: RuntimeDropPolicyKind,
        args: &[AwbcRegisterId],
    ) -> Result<(), VmError> {
        use arcweft_id::LifetimeScopeKind;
        let missing = crate::effect::RuntimeEffectMaterializeError::RegistryContextRequired;
        let admitted = self
            .context
            .ok_or(missing.clone())?
            .admitted_program(program)
            .map_err(|_| missing.clone())?;
        let destination = match target.key().scope() {
            LifetimeScopeKind::Flow => fiber.reached_flow_frame_index(program),
            LifetimeScopeKind::Line => None,
            _ => return Err(missing.into()),
        };
        let ty = program
            .runtime_types
            .get(target.item_type().index())
            .ok_or(FiberStateError::InvalidFrame)?
            .semantic_identity();
        let frame = fiber.active_frame()?;
        let fade = match (policy, args) {
            (RuntimeDropPolicyKind::Stop, [fade]) => {
                let crate::value::RuntimeValue::Duration(fade) = frame.register(*fade)? else {
                    return Err(FiberStateError::InvalidFrame.into());
                };
                Some(*fade)
            }
            (RuntimeDropPolicyKind::Stop, _) | (_, [_, ..]) => {
                return Err(FiberStateError::InvalidFrame.into());
            }
            (_, []) => None,
        };
        let policy = policy
            .materialize(fade)
            .ok_or(FiberStateError::InvalidFrame)?;
        let transfer = frame.prepare_register_values(program, args)?;
        let binding = frame.type_instantiation.as_deref();
        if let Some(index) = destination {
            let mut admission = admitted
                .retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default());
            fiber
                .admit_retained(&mut admission)
                .map_err(FiberStateError::Snapshot)?;
            let reached = &fiber.frames[index];
            let removal = reached
                .flow_registry
                .prepare_drop(
                    RuntimeRegistryOwner::AwbcFlow {
                        fiber: fiber.instance,
                        frame: reached.instance,
                    },
                    target.key(),
                    target.presence(),
                    ty,
                    binding,
                    &mut admission,
                )
                .map_err(FiberStateError::Snapshot)?;
            removal
                .commit(&mut fiber.frames[index].flow_registry)
                .map_err(FiberStateError::Snapshot)?;
        } else {
            let reached = self.registry.as_mut().ok_or(missing)?;
            if reached.pending.is_some() {
                return Err(FiberStateError::InvalidFrame.into());
            }
            let removal = reached
                .rows
                .prepare_drop(
                    reached.owner,
                    target.key(),
                    target.presence(),
                    ty,
                    binding,
                    reached.admission,
                )
                .map_err(FiberStateError::Snapshot)?;
            *reached.pending = Some((
                reached.owner,
                RuntimePreparedRegistryMutation::Drop(removal, policy),
            ));
        }
        drop(
            transfer.commit(
                fiber
                    .active_frame_mut()
                    .expect("the validated frame is still active"),
            ),
        );
        Ok(())
    }

    pub(super) fn receive_action(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        channel: AwbcRegisterId,
        dst: AwbcRegisterId,
    ) -> Result<Option<crate::pattern::RuntimeSemanticTypeId>, VmError> {
        let admitted = self
            .context
            .ok_or(VmError::ActionContextRequired)?
            .admitted_program(program)
            .map_err(|_| VmError::ActionContextRequired)?;
        let mailbox = self
            .actions
            .as_deref_mut()
            .ok_or(VmError::ActionContextRequired)?;
        let frame = fiber.active_frame()?;
        let layout = program
            .frame_layouts
            .get(frame.layout.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let semantic = |register: AwbcRegisterId| {
            layout
                .slots
                .get(register.index())
                .and_then(|slot| program.runtime_types.get(slot.ty.index()))
                .map(|ty| ty.semantic_identity())
                .ok_or(FiberStateError::InvalidFrame)
        };
        let channel_type = semantic(channel)?;
        let destination = semantic(dst)?;
        if !frame
            .registers
            .get(dst.index())
            .is_some_and(crate::value::RuntimePlaceStorage::is_vacant)
        {
            return Err(FiberStateError::InvalidFrame.into());
        }
        let mut admission =
            admitted.retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default());
        let channel_value = frame.register(channel)?.view();
        let payload = admission
            .admit_composite(
                crate::entry::schema::value_encoding::ValueAdmissionOrigin::Live,
                |owner, resources| {
                    owner
                        .expect("admitted execution owns its original program")
                        .types()
                        .action_receive_payload(
                            channel_value,
                            channel_type,
                            destination,
                            frame.type_instantiation.as_deref(),
                            resources,
                        )
                        .map_err(Into::into)
                },
            )
            .map_err(|cause| VmError::ActionAdmission(Box::new(cause)))?;
        fiber
            .admit_retained(&mut admission)
            .map_err(|cause| VmError::ActionAdmission(Box::new(cause)))?;
        if let Some(value) = mailbox.peek(payload) {
            admission
                .validate_owned_typed_borrowed_in_invocation(
                    value.borrowed_value(),
                    destination,
                    frame.type_instantiation.as_deref(),
                )
                .map_err(|cause| VmError::ActionAdmission(Box::new(cause)))?;
        }
        let value = mailbox
            .receive(payload, &mut admission)
            .map_err(|cause| VmError::ActionAdmission(Box::new(cause)))?;
        match value {
            Some(value) => {
                // The vacant destination and exclusive frame were checked before dequeue.
                fiber
                    .active_frame_mut()?
                    .set_register(dst, value.into_value())?;
                Ok(None)
            }
            None => Ok(Some(payload)),
        }
    }

    pub(super) fn emit_action(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        payload_type: crate::awbc::schema::AwbcTypeId,
        args: &[AwbcRegisterId],
    ) -> Result<(), VmError> {
        use crate::value::RuntimeStoredValue;
        let context = self.context.ok_or(VmError::ActionContextRequired)?;
        let admitted = context
            .admitted_program(program)
            .map_err(|_| VmError::ActionContextRequired)?;
        let mailbox = self
            .actions
            .as_deref_mut()
            .ok_or(VmError::ActionContextRequired)?;
        let [source] = args else {
            return Err(VmError::Runtime(
                "Action emission needs one original operand".into(),
            ));
        };
        let ty = program
            .runtime_types
            .get(payload_type.index())
            .ok_or(VmError::MissingExecutionContext)?
            .semantic_identity();
        let mut admission =
            admitted.retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default());
        // Admission and capacity allocation finish before the owning register
        // can be moved. The VM retains this frame exclusively through commit.
        let prepared = mailbox
            .prepare_emit(
                ty,
                fiber.active_frame()?.register(*source)?.borrowed_value(),
                &mut admission,
            )
            .map_err(|error| VmError::ActionAdmission(Box::new(error)))?;
        let mut values = fiber
            .active_frame_mut()?
            .take_register_values(program, args)?;
        prepared.commit(RuntimePayload::new(
            values.pop().expect("the admitted unary operand"),
        ));
        Ok(())
    }

    pub(super) fn remove_presentation_slot(
        &mut self,
        program: &AwbcProgram,
        fiber: &FiberState,
    ) -> Result<crate::value::RuntimeValue, VmError> {
        use crate::value::RuntimeValue;
        let owner = self.require_presentation_custody(program, fiber)?;
        let address = self
            .presentation_custody
            .take()
            .and_then(|custody| custody.slot_removal)
            .ok_or(VmError::MissingExecutionContext)?
            .as_ref()
            .map_err(Clone::clone)?;
        let storage = self
            .presentation
            .as_deref_mut()
            .ok_or(VmError::MissingExecutionContext)?;
        let removed = storage
            .as_mut()
            .map(|banks| banks.clear_slot(&owner, fiber.presentation_bank(), address))
            .transpose()?
            .flatten();
        Ok(removed.map_or_else(RuntimeValue::option_none, |body| {
            RuntimeValue::option_some(body.value.into_value())
        }))
    }

    pub(super) fn apply_presentation_handle_method(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        target: &crate::awbc::schema::AwbcValueTarget,
        method: arcweft_interaction_model::presentation::PresentationHandleMethodId,
    ) -> Result<(), VmError> {
        use crate::value::{RuntimeOpaqueValueClass, RuntimeValue};
        let error = |cause: &dyn std::fmt::Display| VmError::Runtime(cause.to_string());
        let owner = self.require_presentation_custody(program, fiber)?;
        self.presentation_custody = None;
        let banks = self
            .presentation
            .as_deref_mut()
            .and_then(Option::as_mut)
            .ok_or(VmError::MissingExecutionContext)?;
        let frame = fiber.active_frame()?;
        let value = match target {
            crate::awbc::schema::AwbcValueTarget::Value(register) => frame.register(*register)?,
            crate::awbc::schema::AwbcValueTarget::Inspect(place)
            | crate::awbc::schema::AwbcValueTarget::Take(place) => frame
                .registers
                .get(place.base().index())
                .and_then(|storage| storage.field(place.fields()))
                .ok_or(FiberStateError::InvalidFrame)?,
        };
        let RuntimeValue::Opaque(handle) = value else {
            return Err(VmError::Runtime(
                "presentation method requires a handle".into(),
            ));
        };
        if handle.value_class() != RuntimeOpaqueValueClass::PresentationHandle {
            return Err(VmError::Runtime(
                "presentation method requires a handle".into(),
            ));
        }
        let token =
            crate::runtime_id::RuntimePresentationHandleToken::try_decode_payload(handle.payload())
                .map_err(|cause| error(&cause))?;
        let scope = banks.handle_scope(
            &owner,
            &token,
            fiber
                .presentation_scope_bindings()
                .chain(
                    self.line_presentation
                        .iter()
                        .filter_map(|line| line.scope.binding()),
                )
                .chain(
                    self.reached_flow_presentation
                        .iter()
                        .filter_map(|flow| flow.scope.binding()),
                ),
        )?;
        if let Some(destination) = method.operation().promotion_scope() {
            use arcweft_interaction_model::presentation::PresentationPromotionScope;
            let target = match destination {
                PresentationPromotionScope::Line => self.line_presentation.take().ok_or(
                    crate::presentation::RuntimePresentationError::ScopeCapabilityRequired,
                )?,
                PresentationPromotionScope::Flow => match self.reached_flow_presentation.take() {
                    Some(target) => target,
                    None => fiber.flow_presentation_target(program)?,
                },
            };
            banks.promote_handle(&owner, &token, scope, target)?;
            return Ok(());
        }
        banks.apply_handle_method(&owner, &token, scope, method)?;
        Ok(())
    }

    /// Check the original execution authority before any operand is moved or
    /// copied out of its register. A context for equal bytes is not its lease.
    pub(super) fn validate_presentation_factory(
        &self,
        program: &AwbcProgram,
        call: &crate::presentation::RuntimePresentationFactoryCall,
        count: usize,
        result: crate::pattern::RuntimeSemanticTypeId,
    ) -> Result<(), VmError> {
        let error = |cause: &dyn std::fmt::Display| VmError::Runtime(cause.to_string());
        call.validate_argument_count(count)
            .map_err(|cause| error(&cause))?;
        call.result_owner(
            crate::program_types::RuntimeProgramTypes::Awbc(program),
            result,
        )
        .map_err(|cause| error(&cause))?;
        let context = self.context.ok_or(VmError::MissingExecutionContext)?;
        let admitted = context.admitted_program(program)?;
        if admitted.original_task_source().is_none() || self.presentation.is_none() {
            return Err(VmError::MissingExecutionContext);
        }
        Ok(())
    }

    pub(super) fn banks_mut(
        &mut self,
    ) -> Option<&mut PresentationBanks<PresentationBody<RuntimePayload>>> {
        self.presentation.as_deref_mut().and_then(Option::as_mut)
    }

    pub(super) fn validate_presentation_view(
        &self,
        program: &AwbcProgram,
        fiber: &FiberState,
        call: &crate::presentation::RuntimePresentationViewCall,
        count: usize,
        result: crate::pattern::RuntimeSemanticTypeId,
    ) -> Result<(), VmError> {
        call.validate_argument_count(count)
            .and_then(|()| {
                call.validate_result(
                    crate::program_types::RuntimeProgramTypes::Awbc(program),
                    result,
                )
            })
            .map_err(|cause| VmError::Runtime(cause.to_string()))?;
        let admitted = self
            .context
            .ok_or(VmError::MissingExecutionContext)?
            .admitted_program(program)?;
        if admitted.original_task_source().is_none() || self.presentation.is_none() {
            return Err(VmError::MissingExecutionContext);
        }
        self.require_presentation_custody(program, fiber)?;
        Ok(())
    }

    pub(super) fn construct_presentation_view(
        &mut self,
        program: &AwbcProgram,
        fiber: &FiberState,
        call: &std::sync::Arc<crate::presentation::RuntimePresentationViewCall>,
        values: Vec<crate::value::RuntimeValue>,
        result: crate::pattern::RuntimeSemanticTypeId,
    ) -> Result<crate::value::RuntimeValue, VmError> {
        self.validate_presentation_view(program, fiber, call, values.len(), result)?;
        self.presentation_custody = None;
        let context = self.context.ok_or(VmError::MissingExecutionContext)?;
        let admitted = context.admitted_program(program)?;
        let owner = context.program_owner(program)?;
        let source = admitted
            .original_task_source()
            .ok_or(VmError::MissingExecutionContext)?;
        let mut admission =
            admitted.retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default());
        let error = |cause| VmError::PresentationAdmission(Box::new(cause));
        if let Some(banks) = self.presentation.as_deref().and_then(Option::as_ref) {
            banks
                .admit_retained(&owner, context.artifact(), &mut admission)
                .map_err(error)?;
        }
        fiber.admit_retained(&mut admission).map_err(error)?;
        let binding = fiber.active_frame()?.type_instantiation.clone();
        // The checkpoint proved the other actual fibers and banks before the
        // operand packet moved. This budgeted projection admits the new body.
        admission
            .construct_presentation_resource(
                source.clone(),
                crate::presentation::RuntimePresentationResourceLayout::View(
                    std::sync::Arc::clone(call),
                ),
                binding,
                RuntimePayload::new(crate::value::RuntimeValue::Tuple(values)),
            )
            .map_err(error)
    }

    pub(super) fn construct_presentation_factory(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        call: &std::sync::Arc<crate::presentation::RuntimePresentationFactoryCall>,
        values: Vec<crate::value::RuntimeValue>,
        result: crate::pattern::RuntimeSemanticTypeId,
    ) -> Result<crate::value::RuntimeValue, VmError> {
        use crate::{
            entry::RuntimeSchemaLimits, presentation::resources::PresentationLedgerLimits,
            value::RuntimeValue,
        };
        let error = |cause: &dyn std::fmt::Display| VmError::Runtime(cause.to_string());
        self.validate_presentation_factory(program, call, values.len(), result)?;
        let context = self.context.ok_or(VmError::MissingExecutionContext)?;
        let admitted = context.admitted_program(program)?;
        let owner = context.program_owner(program)?;
        let handle_owner = call
            .result_owner(owner.types(), result)
            .map_err(|cause| error(&cause))?;
        let source = admitted
            .original_task_source()
            .ok_or(VmError::MissingExecutionContext)?;
        let limits = RuntimeSchemaLimits::engine_default();
        let storage = self
            .presentation
            .as_deref_mut()
            .ok_or(VmError::MissingExecutionContext)?;
        let mut admission = admitted.retained_value_admission(limits);
        if let Some(banks) = storage.as_ref() {
            banks
                .admit_retained(&owner, context.artifact(), &mut admission)
                .map_err(|cause| error(&cause))?;
        }
        fiber
            .admit_retained(&mut admission)
            .map_err(|cause| error(&cause))?;
        let binding = fiber.active_frame()?.type_instantiation.clone();
        let body = RuntimeValue::Tuple(values);
        let site = call
            .registration_site(&mut admission, &body)
            .map_err(|cause| error(&cause))?;
        let resource = admission
            .construct_presentation_resource(
                source.clone(),
                crate::presentation::RuntimePresentationResourceLayout::Factory(
                    std::sync::Arc::clone(call),
                ),
                binding.clone(),
                RuntimePayload::new(body),
            )
            .map_err(|cause| error(&cause))?;
        let banks = storage.get_or_insert_with(|| {
            PresentationBanks::new(
                owner.clone(),
                context.artifact(),
                PresentationLedgerLimits::for_schema(limits),
            )
        });
        banks
            .preflight_registration_site(&owner, fiber.presentation_bank(), &site)
            .map_err(|cause| error(&cause))?;
        let ledger = banks
            .ledger_mut(fiber.presentation_bank())
            .map_err(|cause| error(&cause))?;
        ledger
            .preflight_register(&owner)
            .map_err(|cause| error(&cause))?;
        let scope = fiber
            .bind_presentation_scope(&owner, ledger)
            .map_err(|cause| error(&cause))?;
        let token = banks
            .register_and_retire(
                &owner,
                scope,
                site,
                PresentationBody {
                    expected: call.resource_type(),
                    binding,
                    value: RuntimePayload::new(resource),
                },
            )
            .map_err(|cause| error(&cause.cause))?;
        handle_owner
            .try_wrap(token.encode_payload())
            .map_err(|cause| error(&cause))
    }

    /// Admit every actual result resource while it still lives in its source
    /// register. A nested return receives it in the caller's current scope;
    /// a terminal result owns its detached original-bank lease.
    pub(super) fn exit_return_scope(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
        registers: impl IntoIterator<Item = AwbcRegisterId>,
    ) -> Result<(), VmError> {
        fiber.validate_cleanup_inputs(program)?;
        let mut escaping = Self::escaping_tokens(fiber, registers)?;
        if let Some(return_to) = &fiber.active_frame()?.return_to {
            return_to.continuation.visit_runtime_values(|value| {
                if let crate::value::RuntimeValue::Opaque(opaque) = value
                    && opaque.value_class()
                        == crate::value::RuntimeOpaqueValueClass::PresentationHandle
                {
                    escaping.push(
                        crate::runtime_id::RuntimePresentationHandleToken::try_decode_payload(
                            opaque.payload(),
                        )
                        .map_err(|error| VmError::Runtime(error.to_string()))?,
                    );
                }
                Ok::<_, VmError>(())
            })?;
        }
        let (targets, destination) = fiber
            .presentation_return_scopes_mut()
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        if targets.is_empty() && escaping.is_empty() {
            return Ok(());
        }
        let context = self.context;
        let banks = self.banks_mut().ok_or_else(|| {
            FiberStateError::Snapshot(
                crate::presentation::RuntimePresentationError::MissingLedger.into(),
            )
        })?;
        let owner = context
            .ok_or(VmError::MissingExecutionContext)?
            .program_owner(program)?;
        banks
            .transition_scope_contour(&owner, targets, destination, &escaping, &[])
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        Ok(())
    }

    fn escaping_tokens(
        fiber: &FiberState,
        registers: impl IntoIterator<Item = AwbcRegisterId>,
    ) -> Result<Vec<crate::runtime_id::RuntimePresentationHandleToken>, VmError> {
        let mut escaping = Vec::new();
        for register in registers {
            for handle in fiber
                .active_frame()?
                .register(register)?
                .view()
                .affine_handles()
                .map_err(|error| VmError::Runtime(error.to_string()))?
            {
                if let crate::value::ownership::RuntimeAffineHandle::Presentation {
                    token, ..
                } = handle
                {
                    escaping.push(token);
                }
            }
        }
        Ok(escaping)
    }

    /// All cleanup declarations and actual scope grants precede body movement.
    /// Without a bank, the standalone VM can unwind resource-free frames only.
    pub(super) fn retire_unwind(
        &mut self,
        program: &AwbcProgram,
        fiber: &mut FiberState,
    ) -> Result<(), VmError> {
        fiber.validate_cleanup_inputs(program)?;
        let targets = fiber
            .presentation_unwind_scopes_mut()
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        if targets.is_empty() {
            return Ok(());
        }
        let context = self.context;
        let banks = self.banks_mut().ok_or_else(|| {
            FiberStateError::Snapshot(
                crate::presentation::RuntimePresentationError::MissingLedger.into(),
            )
        })?;
        let owner = context
            .ok_or(VmError::MissingExecutionContext)?
            .program_owner(program)?;
        banks
            .retire_scope_contour(&owner, targets)
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
