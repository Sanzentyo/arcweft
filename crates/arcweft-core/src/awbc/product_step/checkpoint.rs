//! Private rollback owns the selected fiber, its banks and original admission.

use super::dialogue::ProductDialogueTransaction;
use super::{
    AwbcProductProgram, AwbcProductStepExecutor, ProductChildFiberOwner, ProductStepError,
};
use crate::awbc::fiber::{
    FiberInstructionProjection, FiberInstructionSite, FiberRetainedProjection, FiberState,
    FiberStateError, InstructionRollback,
};
use crate::awbc::vm::{
    VmError, VmExecutionContext, VmExecutionResources, VmPresentationSlotRemoval,
};
use crate::presentation::RuntimePresentationScopeBinding;
use crate::presentation::resources::{
    PresentationBanks, PresentationBody, PresentationScopeExit, PresentationScopeTarget,
    PresentationSlotRemovalAdmission,
};
use crate::runtime_id::{
    RuntimeFiberInstanceId, RuntimeFrameInstanceId, RuntimePresentationBankId,
};
use crate::task::RuntimeProgramOwner;
use crate::value::{
    AwbcRuntimeValueSnapshot, RuntimePayload, RuntimeRetainedValueAdmission,
    RuntimeValueRestoreContext,
};
use arcweft_interaction_model::presentation::PresentationSlotAddress;

/// Coordinates of actual retained execution owners, never reconstructed frames.
#[derive(Clone, Copy)]
pub(super) enum ProductCheckpointTarget<'a> {
    Main,
    Child(usize),
    Detached(&'a super::ProductChildFiber),
    Dialogue(&'a ProductDialogueTransaction),
}

impl<'a> ProductCheckpointTarget<'a> {
    fn flow_defer(self, executor: &AwbcProductStepExecutor) -> bool {
        match self {
            Self::Main => true,
            Self::Child(index) => executor.child_fibers[index]
                .owner
                .line_activation()
                .is_none(),
            Self::Detached(child) => child.owner.line_activation().is_none(),
            Self::Dialogue(_) => false,
        }
    }

    fn transaction(self) -> Option<&'a ProductDialogueTransaction> {
        match self {
            Self::Dialogue(transaction) => Some(transaction),
            Self::Main | Self::Child(_) | Self::Detached(_) => None,
        }
    }

    fn fiber(
        self,
        executor: &'a AwbcProductStepExecutor,
    ) -> Result<&'a FiberState, FiberStateError> {
        match self {
            Self::Main => Some(&executor.fiber),
            Self::Child(index) => executor.child_fibers.get(index).map(|child| &child.fiber),
            Self::Detached(child) => Some(&child.fiber),
            Self::Dialogue(transaction) => transaction.frame().activation_fiber(),
        }
        .ok_or(FiberStateError::InvalidFrame)
    }

    fn detached(self) -> Option<&'a super::ProductChildFiber> {
        match self {
            Self::Detached(child) => Some(child),
            _ => None,
        }
    }
}

/// No Clone or wire reader: the complete original admission is consumed by a
/// single restore. The inert images use the existing owning grammar.
pub(super) struct ProductExecutionCheckpoint {
    fiber: InstructionRollback,
    presentation: Option<PresentationBanks<PresentationBody<AwbcRuntimeValueSnapshot>>>,
    actions: crate::action::RuntimeActionMailbox<AwbcRuntimeValueSnapshot>,
    admission: RuntimeRetainedValueAdmission,
    slot_removal: Option<Result<PresentationSlotAddress, VmError>>,
    instruction: Option<Result<FiberInstructionSite, VmError>>,
    flow_defer: bool,
    pub(super) flow_presentation: Option<ProductFlowPresentationCheckpoint>,
    line_presentation: Option<(
        crate::runtime_id::DialogueActivationId,
        Option<crate::presentation::RuntimePresentationScopeBinding>,
    )>,
}

enum ProductRetainedProjection<'a> {
    Original,
    SlotRemoval(PresentationSlotRemovalAdmission<'a>),
    Instruction(FiberInstructionProjection<'a>),
    DeferChild(super::defer::FlowDeferChildAdmission<'a>),
}

/// Grant metadata for a promotion into another fiber's actual Flow frame.
pub(super) struct ProductFlowPresentationCheckpoint {
    fiber: RuntimeFiberInstanceId,
    frame: RuntimeFrameInstanceId,
    binding: Option<RuntimePresentationScopeBinding>,
}

impl ProductFlowPresentationCheckpoint {
    pub(super) fn capture(
        target: &PresentationScopeExit<PresentationScopeTarget<'_>>,
    ) -> Result<Self, FiberStateError> {
        Ok(Self {
            fiber: RuntimeFiberInstanceId::from_allocated(target.execution.get()),
            frame: target
                .scope
                .awbc_root_frame()
                .ok_or(FiberStateError::InvalidFrame)?,
            binding: target.scope.binding().cloned(),
        })
    }

    pub(super) fn restore(
        self,
        executor: &mut AwbcProductStepExecutor,
    ) -> Result<(), FiberStateError> {
        let frame = std::iter::once(&mut executor.fiber)
            .chain(
                executor
                    .child_fibers
                    .iter_mut()
                    .map(|child| &mut child.fiber),
            )
            .find(|fiber| fiber.instance == self.fiber)
            .and_then(|fiber| {
                fiber
                    .frames
                    .iter_mut()
                    .find(|frame| frame.instance == self.frame)
            })
            .ok_or(FiberStateError::InvalidFrame)?;
        frame.root_presentation_scope = self.binding;
        Ok(())
    }
}

/// A reducer publication can own staged children as well as the line result.
/// Its retry boundary therefore captures the complete admitted session before
/// withdrawing a dialogue, rather than undoing selected metadata fields.
pub(super) struct ProductSessionCheckpoint {
    image: super::snapshot::AwbcProductExecutorSnapshot,
    admission: RuntimeRetainedValueAdmission,
    format_context: crate::value::RuntimeFormatContext,
}

impl ProductSessionCheckpoint {
    pub(super) fn capture(executor: &AwbcProductStepExecutor) -> Result<Self, ProductStepError> {
        let admission = executor.retained_execution_admission(ProductCheckpointTarget::Main)?;
        let image = executor.snapshot()?;
        Ok(Self {
            image,
            admission,
            format_context: executor.format_context.clone(),
        })
    }

    pub(super) fn restore(
        self,
        executor: &mut AwbcProductStepExecutor,
    ) -> Result<(), ProductStepError> {
        let owner = self
            .admission
            .program_owner()
            .ok_or(FiberStateError::CheckpointProgramOwner)?;
        if !owner.same_program(&RuntimeProgramOwner::Awbc(executor.program_arc()))
            || self.admission.task_source() != executor.program.original_task_source()
            || self.image.fiber.instance != executor.fiber.instance
        {
            return Err(FiberStateError::CheckpointProgramOwner.into());
        }
        let restored = AwbcProductStepExecutor::from_admitted_snapshot(
            executor.program.clone(),
            self.format_context,
            self.image,
            crate::task::NeedProducerRestorePolicy::Rollback,
            &self.admission,
        )?;
        *executor = restored;
        Ok(())
    }
}

impl ProductExecutionCheckpoint {
    pub(super) fn capture_line_presentation(&mut self, frame: &super::ActiveDialogue) {
        self.line_presentation = Some((frame.activation, frame.presentation_root.clone()));
    }

    pub(super) fn take_line_presentation(
        &mut self,
    ) -> Option<(
        crate::runtime_id::DialogueActivationId,
        Option<crate::presentation::RuntimePresentationScopeBinding>,
    )> {
        self.line_presentation.take()
    }

    /// Attach both forms of custody to the instruction selected at capture.
    /// A child or dialogue can additionally borrow its own registry and scopes.
    pub(super) fn resources<'step>(
        &'step self,
        context: &'step VmExecutionContext,
        presentation: &'step mut Option<PresentationBanks<PresentationBody<RuntimePayload>>>,
        actions: &'step mut crate::action::RuntimeActionMailbox,
    ) -> VmExecutionResources<'step> {
        VmExecutionResources {
            context: Some(context),
            presentation: Some(presentation),
            actions: Some(actions),
            presentation_custody: crate::awbc::vm::VmPresentationCustody::from_admitted_checkpoint(
                &self.admission,
                &self.fiber,
                self.slot_removal.as_ref(),
            ),
            instruction: Some(
                crate::awbc::vm::VmProductInstruction::from_admitted_checkpoint(
                    &self.admission,
                    self.instruction.as_ref(),
                    self.flow_defer,
                ),
            ),
            ..VmExecutionResources::default()
        }
    }

    pub(super) fn restore(
        self,
        fiber: &mut FiberState,
        presentation: &mut Option<PresentationBanks<PresentationBody<RuntimePayload>>>,
        actions: &mut crate::action::RuntimeActionMailbox,
        program: &AwbcProductProgram,
    ) -> Result<(), FiberStateError> {
        let owner = self
            .admission
            .program_owner()
            .ok_or(FiberStateError::CheckpointProgramOwner)?;
        if !owner.same_program(&RuntimeProgramOwner::Awbc(program.program_arc()))
            || self.admission.task_source() != program.original_task_source()
            || self.fiber.instance != fiber.instance
            || self.fiber.presentation_bank() != fiber.presentation_bank()
        {
            return Err(FiberStateError::CheckpointProgramOwner);
        }
        let context = RuntimeValueRestoreContext::new(
            owner,
            self.admission
                .task_source()
                .map(|source| crate::task::TaskSourceRestore {
                    program: source,
                    admission: &self.admission,
                }),
        );
        let candidate = self.fiber.into_admitted_live_for_program(context)?;
        let banks = self
            .presentation
            .map(|banks| banks.into_admitted_live(context))
            .transpose()?;
        let candidate_actions = self.actions.into_live_admitted(context)?;
        *fiber = candidate;
        *presentation = banks;
        *actions = candidate_actions;
        Ok(())
    }
}

impl AwbcProductStepExecutor {
    pub(super) fn execution_checkpoint<'a>(
        &'a self,
        target: ProductCheckpointTarget<'a>,
    ) -> Result<ProductExecutionCheckpoint, ProductStepError> {
        let fiber = target.fiber(self)?;
        let mut admission = self.retained_value_budget();
        let slot_removal =
            VmPresentationSlotRemoval::at_instruction(&self.program, fiber, &mut admission);
        let slot_removal = match slot_removal {
            None => {
                self.admit_execution_contour(
                    target,
                    &mut admission,
                    ProductRetainedProjection::Original,
                )?;
                None
            }
            Some(removal) => {
                let projected = removal.and_then(|removal| {
                    self.admit_slot_removal(target, fiber, &mut admission, removal)
                });
                if projected.is_err() {
                    // The VM reports the refusal with the original rollback
                    // contour, whose values have not been moved.
                    admission = self.retained_execution_admission(target)?;
                }
                Some(projected)
            }
        };
        let flow_defer = target.flow_defer(self);
        let instruction = FiberInstructionProjection::at_instruction(
            &self.program,
            fiber,
            flow_defer.then_some(self.flow_defer_frontier),
        )
        .map(|prepared| {
            let projection = prepared?;
            let mut projected = self.retained_value_budget();
            self.admit_execution_contour(
                target,
                &mut projected,
                ProductRetainedProjection::Instruction(projection),
            )
            .map_err(|error| {
                if let Some(resource) = projected.work().failure()
                    && crate::awbc::fiber::FiberTrap::retained_limit(&resource).is_some()
                {
                    return VmError::RetainedInstructionResource(resource);
                }
                match error {
                    ProductStepError::CheckpointValue(cause) => {
                        FiberStateError::Snapshot(cause).into()
                    }
                    other => VmError::Runtime(other.to_string()),
                }
            })?;
            Ok(projection.site())
        });
        let owner = admission
            .program_owner()
            .expect("Product admission retains its original program");
        let fiber = InstructionRollback::from_admitted_live(fiber, owner)?;
        let presentation = self
            .presentation
            .as_ref()
            .map(PresentationBanks::snapshot_admitted)
            .transpose()?;
        Ok(ProductExecutionCheckpoint {
            fiber,
            presentation,
            actions: self.actions.snapshot_admitted(owner)?,
            admission,
            slot_removal,
            instruction,
            flow_defer,
            flow_presentation: None,
            line_presentation: None,
        })
    }

    fn admit_slot_removal(
        &self,
        target: ProductCheckpointTarget<'_>,
        fiber: &FiberState,
        admission: &mut RuntimeRetainedValueAdmission,
        removal: VmPresentationSlotRemoval,
    ) -> Result<PresentationSlotAddress, VmError> {
        let frame = fiber.active_frame()?;
        let bank = fiber.presentation_bank();
        if !bank.matches_artifact(self.program.artifact_fingerprint()) {
            return Err(crate::presentation::RuntimePresentationError::Program.into());
        }
        let projection = PresentationSlotRemovalAdmission {
            bank,
            address: &removal.address,
            result: removal.result,
            binding: frame.type_instantiation.as_deref(),
        };
        if let Err(error) = self.admit_execution_contour(
            target,
            admission,
            ProductRetainedProjection::SlotRemoval(projection),
        ) {
            return Err(match error {
                ProductStepError::CheckpointValue(cause) => {
                    VmError::PresentationAdmission(Box::new(cause))
                }
                other => admission.status().err().map_or_else(
                    || VmError::Runtime(other.to_string()),
                    |cause| VmError::PresentationAdmission(Box::new(cause)),
                ),
            });
        }
        Ok(removal.address)
    }

    /// Completes the actual retained contour before any checkpoint or snapshot
    /// copies values. A withdrawn Dialogue participates through its reservation.
    pub(super) fn retained_execution_admission<'a>(
        &'a self,
        target: ProductCheckpointTarget<'a>,
    ) -> Result<RuntimeRetainedValueAdmission, ProductStepError> {
        let mut admission = self.retained_value_budget();
        self.admit_execution_contour(target, &mut admission, ProductRetainedProjection::Original)?;
        Ok(admission)
    }

    pub(super) fn admit_flow_defer_child(
        &self,
        target: ProductCheckpointTarget<'_>,
        child: super::defer::FlowDeferChildAdmission<'_>,
    ) -> Result<(), ProductStepError> {
        let mut admission = self.retained_value_budget();
        self.admit_execution_contour(
            target,
            &mut admission,
            ProductRetainedProjection::DeferChild(child),
        )
        .map_err(|error| {
            admission.work().failure().map_or(error, |budget| {
                ProductStepError::CheckpointValue(budget.into())
            })
        })
    }

    fn retained_value_budget(&self) -> RuntimeRetainedValueAdmission {
        self.program
            .retained_value_admission(crate::entry::RuntimeSchemaLimits::engine_default())
    }

    fn admit_execution_contour(
        &self,
        target: ProductCheckpointTarget<'_>,
        admission: &mut RuntimeRetainedValueAdmission,
        projection: ProductRetainedProjection<'_>,
    ) -> Result<(), ProductStepError> {
        let (removal, fiber_projection, child) = match projection {
            ProductRetainedProjection::Original => (None, None, None),
            ProductRetainedProjection::SlotRemoval(removal) => (Some(removal), None, None),
            ProductRetainedProjection::Instruction(instruction) => (
                None,
                Some(FiberRetainedProjection::Instruction(instruction)),
                None,
            ),
            ProductRetainedProjection::DeferChild(child) => (
                None,
                Some(FiberRetainedProjection::DeferStart(child.start)),
                Some(child),
            ),
        };
        let children = || target.detached().into_iter().chain(&self.child_fibers);
        self.admit_save_metadata(target.detached(), admission)?;
        if self.fiber.presentation_bank() != RuntimePresentationBankId::Root {
            return Err(ProductStepError::Internal(
                "Product main fiber must retain the Root presentation bank".into(),
            ));
        }
        self.fiber.root.admit_executor_roots(
            self.root.as_ref(),
            &self.program,
            children().map(|child| {
                (
                    child.fiber.root,
                    child.fiber.status,
                    matches!(child.owner, ProductChildFiberOwner::Independent),
                    matches!(
                        child
                            .fiber
                            .suspension
                            .as_ref()
                            .map(|suspension| &suspension.reason),
                        Some(crate::awbc::fiber::FiberSuspensionReason::BudgetYield)
                    ),
                )
            }),
        )?;
        let dialogues = self
            .dialogues
            .retained_contour(target.transaction().into_iter(), admission)?;
        self.admit_presentation_execution_in(&dialogues, target.detached(), child, admission)?;
        let owner = RuntimeProgramOwner::Awbc(self.program_arc());
        if let Some(banks) = &self.presentation {
            banks.admit_retained_for_slot_removal(
                &owner,
                self.program.artifact_fingerprint(),
                admission,
                removal,
            )?;
        } else if let Some(removal) = removal {
            admission.validate_option_preview(
                None,
                removal.result,
                removal.binding,
                crate::value::ownership::RuntimeValueOwnershipRequirement::Owned,
            )?;
        }
        if let Some(root) = &self.root {
            root.admit_retained(admission)?;
        }
        super::defer::validate_flow_defer_contour(
            &self.program,
            self.flow_defer_frontier,
            std::iter::once((&self.fiber, None)).chain(children().filter_map(|child| {
                let owner = match child.owner {
                    ProductChildFiberOwner::FlowDeferred {
                        owner,
                        registration,
                        site,
                    } => Some((owner, registration, site)),
                    ProductChildFiberOwner::Independent
                    | ProductChildFiberOwner::Program { .. } => None,
                    _ => return None,
                };
                Some((&child.fiber, owner))
            })),
        )
        .map_err(ProductStepError::Internal)?;
        self.admit_fiber_state(admission, target.detached(), child, fiber_projection)?;
        self.admit_task_state(admission)?;
        dialogues.admit_retained(admission)?;
        dialogues.try_visit_active(|activation, frame, line| {
            frame.admit_retained(&self.program, activation, line, admission, fiber_projection)
        })?;
        admission.finish_presentation_custody()?;
        Ok(())
    }
}
