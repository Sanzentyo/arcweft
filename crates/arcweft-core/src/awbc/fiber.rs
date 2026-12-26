//! Executor-neutral AWBC fiber and safe-point state.

use super::schema::{
    AwbcBlockId, AwbcChoiceId, AwbcContentUnitId, AwbcDialogueResultTarget, AwbcEffectPlanId,
    AwbcEntryId, AwbcEntryTarget, AwbcFrameLayoutId, AwbcFrameSlotRole, AwbcFunctionId,
    AwbcFunctionKind, AwbcHostCallId, AwbcInstruction, AwbcPatternId, AwbcProgram, AwbcRegisterId,
    AwbcResumePointId, AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcScopeId, AwbcSignatureId,
    AwbcSourceMapId, AwbcStreamPlanId, AwbcTaskPlanId, AwbcTraitReceiverMode, AwbcTrapCode,
    AwbcTypeId,
};
use crate::entry::FlowParameterCoordinate;
#[cfg(test)]
use crate::pattern::RuntimeSemanticTypeId;
use crate::plan::RuntimeDialogueValueBinding;
use crate::runtime_id::{
    RuntimeFiberInstanceId, RuntimeFrameInstanceId, RuntimeIdCursor, RuntimeIdNamespace,
};
use crate::task::RuntimeProgramOwner;
use crate::value::{
    AwbcRuntimeValueSnapshot, RuntimeArcErrorContextPending, RuntimeBinding,
    RuntimeCallablePendingGroup, RuntimeCallablePendingSnapshot, RuntimeCallableValue,
    RuntimeCallableZeroArgInvocationProof, RuntimeFlowParameterBinding, RuntimeFormatContext,
    RuntimeIterator, RuntimePlaceStorage, RuntimeSeq, RuntimeValue,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use thiserror::Error;

mod await_many;
mod format;
mod input;
mod program_fanout;
mod program_task;
pub(crate) use program_task::PreparedProgramTaskFiber;
mod instruction_projection;
use instruction_projection::{DeferredScopeProjection, FiberRetainedTransition};
pub(in crate::awbc) use instruction_projection::{
    FiberDeferStart, FiberInstructionProjection, FiberInstructionSite,
    FiberProjectedInstructionKind, FiberRetainedProjection,
};
mod register_image;
use register_image::{RegisterImage, RollbackRegisters};
mod return_context;
mod scope;
mod stream;
mod suspension;
mod terminal;
mod transfer;
mod validation;
use crate::value::{InertRuntimeValueStorage, RuntimeStoredValue};
pub use await_many::{FiberAwaitManyInFlight, FiberAwaitManyState};
pub use program_fanout::FiberProgramFanoutState;
pub use stream::FiberStreamState;
pub use terminal::FiberTerminalValue;
pub(in crate::awbc) use transfer::{FiberFlowTransferOrigin, FiberPendingFlowTransfer};
trait InertFiberNeed: Serialize + serde::de::DeserializeOwned {}
impl InertFiberNeed for crate::task::RuntimeNeedHandleSaveSnapshot {}
use format::FormatStaging;
pub use format::{FiberFormatAttemptState, FiberFormatState};
use input::FrameValueContext;
use return_context::FiberReturnContext;
pub(super) use scope::FiberCleanupDispatch;
pub use scope::{FiberDeferredRegistration, FiberDeferredScope, FiberScope, FiberScopeCleanup};

type AwbcSaveResult<T> = Result<T, crate::value::AwbcRuntimeValueSnapshotError>;

impl From<FiberStateError> for crate::value::AwbcRuntimeValueSnapshotError {
    fn from(error: FiberStateError) -> Self {
        match error {
            FiberStateError::Snapshot(error) => error,
            FiberStateError::InputOrder(error) => Self::InputOrder(error),
            error => Self::Fiber(Box::new(error)),
        }
    }
}

/// Authenticated origin of a fiber, independent of its current callee cursor.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum AwbcFiberRoot {
    Entry(AwbcEntryId),
    RootInitializer(AwbcEntryId),
    RootReducer(AwbcEntryId),
    Program(arcweft_id::runtime_program::RuntimePureProgramId),
    Task(crate::awbc::schema::AwbcTaskPlanId),
    Function(AwbcFunctionId),
    Empty,
}

impl AwbcFiberRoot {
    pub(crate) fn validate_presentation_bank(
        self,
        bank: crate::runtime_id::RuntimePresentationBankId,
    ) -> Result<(), crate::presentation::RuntimePresentationError> {
        match self {
            Self::Entry(_)
            | Self::RootInitializer(_)
            | Self::RootReducer(_)
            | Self::Program(_)
            | Self::Empty => crate::presentation::resources::PresentationExecutionRole::Root
                .validate_registration_bank(bank),
            // The actual enclosing task/Dialogue owner admits these roles.
            Self::Task(_) | Self::Function(_) => Ok(()),
        }
    }

    pub(crate) fn active_entry_snapshot_identity(
        self,
        program: &AwbcProgram,
    ) -> Result<crate::entry::ActiveEntrySnapshotV1, crate::root::RootRuntimeError> {
        use crate::root::RootRuntimeError;
        let selected = self
            .entry()
            .ok_or(RootRuntimeError::SnapshotRoleMismatch("entry origin"))?;
        let entry = program
            .entries
            .get(selected.index())
            .ok_or_else(|| RootRuntimeError::MissingEntry(selected.0.to_string()))?;
        let kind = entry
            .kind
            .runtime_kind(&program.strings)
            .ok_or_else(|| RootRuntimeError::MissingEntry(entry.runtime_id.canonical_label()))?;
        Ok(crate::entry::ActiveEntrySnapshotV1 {
            id: entry.runtime_id.clone(),
            kind,
            binding: entry.binding,
        })
    }

    pub(crate) fn admit_executor_roots<P>(
        self,
        root: Option<&crate::root::RootRuntime<P>>,
        program: &AwbcProgram,
        children: impl Iterator<Item = (Self, FiberStatus, bool, bool)>,
    ) -> Result<(), FiberStateError> {
        if matches!(self, Self::RootReducer(_) | Self::Task(_)) {
            return Err(FiberStateError::InvalidFrame);
        }
        self.admit_root_phase(root, program)?;
        let mut reducers = 0;
        for (position, (origin, status, independent, budget_yield)) in children.enumerate() {
            if matches!(origin, Self::RootReducer(_)) {
                if position != 0
                    || !independent
                    || !(status == FiberStatus::Running
                        || (status == FiberStatus::Suspended && budget_yield))
                {
                    return Err(FiberStateError::InvalidFrame);
                }
                origin.admit_root_phase(root, program)?;
                reducers += 1;
            } else if matches!(origin, Self::RootInitializer(_)) {
                return Err(FiberStateError::InvalidFrame);
            }
        }
        let active = root.is_some_and(|root| {
            matches!(
                root.active().phase,
                crate::root::RootPhase::Initialized {
                    reducer: crate::root::RootReducerPhase::Evaluating,
                    ..
                }
            )
        });
        if reducers != usize::from(active) {
            return Err(FiberStateError::InvalidFrame);
        }
        Ok(())
    }

    pub(crate) fn admit_root_phase<P>(
        self,
        root: Option<&crate::root::RootRuntime<P>>,
        program: &AwbcProgram,
    ) -> Result<(), FiberStateError> {
        let selected = self
            .entry()
            .and_then(|entry| program.entries.get(entry.index()));
        match (self, root, selected) {
            (Self::RootReducer(_), Some(root), Some(entry))
                if root.active().entry == entry.runtime_id
                    && matches!(
                        root.active().phase,
                        crate::root::RootPhase::Initialized {
                            reducer: crate::root::RootReducerPhase::Evaluating,
                            ..
                        }
                    ) =>
            {
                Ok(())
            }
            (Self::RootInitializer(_), Some(root), Some(entry))
                if root.active().entry == entry.runtime_id
                    && matches!(
                        root.active().phase,
                        crate::root::RootPhase::Initializing { .. }
                    ) =>
            {
                Ok(())
            }
            (Self::Entry(_), Some(root), Some(entry))
                if root.active().entry == entry.runtime_id
                    && !matches!(
                        root.active().phase,
                        crate::root::RootPhase::Initializing { .. }
                    ) =>
            {
                Ok(())
            }
            (Self::Entry(_), None, Some(entry)) if entry.roles.stateful().is_none() => Ok(()),
            (Self::Program(_) | Self::Task(_) | Self::Function(_) | Self::Empty, None, _) => Ok(()),
            _ => Err(FiberStateError::InvalidFrame),
        }
    }
    pub const fn entry(self) -> Option<AwbcEntryId> {
        match self {
            Self::Entry(entry) | Self::RootInitializer(entry) | Self::RootReducer(entry) => {
                Some(entry)
            }
            Self::Program(_) | Self::Task(_) | Self::Function(_) | Self::Empty => None,
        }
    }

    pub(crate) fn validate(
        self,
        program: &AwbcProgram,
    ) -> Result<Option<AwbcFunctionId>, FiberStateError> {
        match self {
            Self::RootInitializer(entry) | Self::RootReducer(entry) => {
                let entry_record = program
                    .entries
                    .get(entry.index())
                    .ok_or(FiberStateError::UnknownEntry(entry.0))?;
                let roles = entry_record
                    .roles
                    .stateful()
                    .ok_or(FiberStateError::InvalidFrame)?;
                let function = program
                    .callable_executables
                    .iter()
                    .find(|executable| {
                        executable.role
                            == match self {
                                Self::RootInitializer(_) => roles.initializer.clone(),
                                Self::RootReducer(_) => roles.reducer.clone(),
                                _ => unreachable!("matched Root function origin"),
                            }
                    })
                    .ok_or(FiberStateError::InvalidFrame)?
                    .function;
                let row = program
                    .functions
                    .get(function.index())
                    .ok_or(FiberStateError::UnknownFunction(function.0))?;
                let signature = program
                    .signatures
                    .get(row.signature.index())
                    .ok_or(FiberStateError::InvalidFrame)?;
                let arity = if matches!(self, Self::RootReducer(_)) {
                    2
                } else {
                    0
                };
                if signature.params.len() != arity {
                    return Err(FiberStateError::InvalidFrame);
                }
                Ok(Some(function))
            }
            Self::Entry(entry) => program
                .entries
                .get(entry.index())
                .map(|_| None)
                .ok_or(FiberStateError::UnknownEntry(entry.0)),
            Self::Program(id) => program
                .pure_program_binding(id)
                .map(|binding| Some(binding.function))
                .ok_or(FiberStateError::UnknownProgram(id)),
            Self::Task(task) => {
                let row = program
                    .task_plans
                    .get(task.index())
                    .ok_or(FiberStateError::InvalidFrame)?;
                let crate::awbc::schema::AwbcTaskPlanExecution::Program(body) = &row.execution
                else {
                    return Err(FiberStateError::InvalidFrame);
                };
                if program
                    .functions
                    .get(body.kernel.index())
                    .is_none_or(|function| {
                        function.kind != crate::awbc::schema::AwbcFunctionKind::ProgramTask
                    })
                {
                    return Err(FiberStateError::InvalidFrame);
                }
                Ok(Some(body.kernel))
            }
            Self::Function(function) => program
                .functions
                .get(function.index())
                .map(|_| Some(function))
                .ok_or(FiberStateError::UnknownFunction(function.0)),
            Self::Empty if program.entries.is_empty() => Ok(None),
            Self::Empty => Err(FiberStateError::InvalidFrame),
        }
    }

    /// Authenticates the retained root frame while preserving its launch origin.
    /// A directly launched Flow may transfer to another bound Flow through Goto;
    /// ordinary functions and program/Root roles retain their exact declaration.
    fn validate_root_frame(
        self,
        program: &AwbcProgram,
        function: Option<AwbcFunctionId>,
    ) -> Result<Option<AwbcFunctionId>, FiberStateError> {
        let expected = self.validate(program)?;
        if function.is_some_and(|function| {
            program
                .functions
                .get(function.index())
                .is_some_and(|row| row.kind == crate::awbc::schema::AwbcFunctionKind::ProgramTask)
        }) && !matches!(self, Self::Task(_))
        {
            return Err(FiberStateError::InvalidFrame);
        }
        if let (Some(expected), Some(function)) = (expected, function)
            && expected != function
            && !(matches!(self, Self::Function(_))
                && program.flow_identity(expected).is_some()
                && program.flow_identity(function).is_some())
        {
            return Err(FiberStateError::InvalidFrame);
        }
        Ok(expected)
    }
}

/// Complete state that may cross compact-VM and compiled-region boundaries.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage, O: InertRuntimeValueStorage, N: InertFiberNeed, B: Serialize, FiberFrame<V, B, R, G, Registers>: Serialize",
        deserialize = "V: InertRuntimeValueStorage, O: InertRuntimeValueStorage, N: InertFiberNeed, B: Deserialize<'de>, FiberFrame<V, B, R, G, Registers>: Deserialize<'de>"
    )
)]
pub struct FiberState<
    V = RuntimeValue,
    O = crate::value::RuntimeOpaqueValue,
    N = crate::task::RuntimeNeedHandle,
    B = std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>,
    R = FiberReturnPoint,
    G = crate::presentation::RuntimePresentationScopeBinding,
    Registers = Vec<RuntimePlaceStorage<V>>,
> {
    pub instance: RuntimeFiberInstanceId,
    pub(in crate::awbc) presentation_bank: crate::runtime_id::RuntimePresentationBankId,
    pub next_frame_instance: RuntimeIdCursor,
    /// Next per-fiber AwaitMany occurrence ordinal, persisted across safe points.
    pub generation: u64,
    pub root: AwbcFiberRoot,
    pub cursor: FiberCursor,
    pub frames: Vec<FiberFrame<V, B, R, G, Registers>>,
    pub status: FiberStatus,
    pub suspension: Option<FiberSuspension<V, O, N>>,
    pub terminal: Option<FiberTerminalValue<V>>,
    pub(in crate::awbc) pending_flow_transfer:
        Option<FiberPendingFlowTransfer<V, B, R, G, Registers>>,
    /// Non-owning label retained after a return value is delivered to the caller.
    pub return_summary: Option<String>,
    pub budget: FiberBudget,
    pub line_cursor: u64,
    pub streams: Vec<FiberStreamState<V>>,
}

impl<V, O, N, B, R, G, Registers> FiberState<V, O, N, B, R, G, Registers> {
    /// The innermost actual invocation frame, for live and inert inspection.
    pub fn active_frame(&self) -> Result<&FiberFrame<V, B, R, G, Registers>, FiberStateError> {
        self.frames.last().ok_or(FiberStateError::MissingFrame)
    }

    /// The execution bank is independent of both the dynamic fiber number and
    /// a callable's declaration. Nested calls keep this reached context.
    pub const fn presentation_bank(&self) -> crate::runtime_id::RuntimePresentationBankId {
        self.presentation_bank
    }
}

/// The reached lexical owner of deferred execution. Frame instances are
/// allocated by their fiber and therefore only identify a frame within it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AwbcFiberLexicalScopeId {
    pub fiber: RuntimeFiberInstanceId,
    pub frame: RuntimeFrameInstanceId,
    /// None identifies the body owned by this exact invocation frame.
    pub scope: Option<AwbcScopeId>,
}

impl AwbcFiberLexicalScopeId {
    pub(super) fn active_scope<V, O, N, B, R, G>(
        self,
        fiber: &FiberState<V, O, N, B, R, G>,
    ) -> Option<&FiberDeferredScope<V>> {
        let frame = fiber
            .frames
            .last()
            .filter(|frame| fiber.instance == self.fiber && frame.instance == self.frame)?;
        match (self.scope, frame.scopes.last()) {
            (Some(id), Some(scope)) if scope.id == id => Some(&scope.deferred),
            (None, None) => Some(&frame.root_deferred),
            _ => None,
        }
    }

    pub(super) fn active_scope_mut<V, O, N, B, R, G>(
        self,
        fiber: &mut FiberState<V, O, N, B, R, G>,
    ) -> Option<&mut FiberDeferredScope<V>> {
        let instance = fiber.instance;
        let frame = fiber
            .frames
            .last_mut()
            .filter(|frame| instance == self.fiber && frame.instance == self.frame)?;
        match (self.scope, frame.scopes.last_mut()) {
            (Some(id), Some(scope)) if scope.id == id => Some(&mut scope.deferred),
            (None, None) => Some(&mut frame.root_deferred),
            _ => None,
        }
    }
}

/// Complete execution coordinates chosen by the actual spawning owner before
/// a prepared input packet constructs its frame. This contains no grant.
pub(crate) struct FiberCreationContext {
    instance: RuntimeFiberInstanceId,
    generation: u64,
    budget_quantum: u64,
    presentation_bank: crate::runtime_id::RuntimePresentationBankId,
}

impl FiberCreationContext {
    pub(crate) const fn new(
        instance: RuntimeFiberInstanceId,
        generation: u64,
        budget_quantum: u64,
        presentation_bank: crate::runtime_id::RuntimePresentationBankId,
    ) -> Self {
        Self {
            instance,
            generation,
            budget_quantum,
            presentation_bank,
        }
    }
}

impl<
    V: InertRuntimeValueStorage + Clone,
    O: InertRuntimeValueStorage + Clone,
    N: InertFiberNeed + Clone,
    B: Clone,
    R: Clone,
    G: Clone,
> Clone for FiberState<V, O, N, B, R, G>
{
    fn clone(&self) -> Self {
        Self {
            instance: self.instance,
            next_frame_instance: self.next_frame_instance,
            presentation_bank: self.presentation_bank,
            generation: self.generation,
            root: self.root,
            cursor: self.cursor,
            frames: self.frames.clone(),
            status: self.status,
            suspension: self.suspension.clone(),
            terminal: self.terminal.clone(),
            pending_flow_transfer: self.pending_flow_transfer.clone(),
            return_summary: self.return_summary.clone(),
            budget: self.budget,
            line_cursor: self.line_cursor,
            streams: self.streams.clone(),
        }
    }
}

/// Proof produced while a callback remains in its owning dialogue map. It is
/// consumed together with that callback only after the full effect batch has
/// passed preflight.
pub(crate) struct PreparedCallableCallbackActivation {
    function: AwbcFunctionId,
    input_layout: PreparedFunctionInputBinding,
    proof: RuntimeCallableZeroArgInvocationProof,
}

/// Function-frame positional slots sealed by borrowed input validation.
#[derive(Debug)]
pub(crate) struct PreparedFunctionInputBinding {
    function: AwbcFunctionId,
    type_instantiation: Option<crate::program_types::RuntimeFunctionEffectInstantiation>,
    parameter_registers: Box<[AwbcRegisterId]>,
}

/// The actual allocated child frame and its admitted positional destinations.
/// Input values remain with their source until this frame is committed.
pub(crate) struct PreparedFunctionFiber {
    fiber: FiberState,
    parameters: Box<[AwbcRegisterId]>,
}

impl PreparedFunctionFiber {
    pub(crate) const fn instance(&self) -> RuntimeFiberInstanceId {
        self.fiber.instance
    }

    pub(crate) fn input_slots(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
    ) -> impl ExactSizeIterator<Item = crate::value::ownership::RuntimeOwnedSlotId> + '_ {
        self.parameters.iter().map(move |register| {
            crate::value::ownership::RuntimeOwnedSlotId::AwbcRegister {
                execution,
                fiber: self.fiber.instance,
                frame: self.fiber.frames[0].instance,
                register: *register,
            }
        })
    }

    pub(crate) fn commit(mut self, args: Vec<RuntimeValue>) -> FiberState {
        assert_eq!(self.parameters.len(), args.len());
        let registers = &mut self.fiber.frames[0].registers;
        assert!(
            self.parameters
                .iter()
                .all(|register| registers[register.index()].is_vacant())
        );
        for (register, value) in self.parameters.into_iter().zip(args) {
            registers[register.index()] = value.into();
        }
        self.fiber
    }
}

/// An admitted initial Flow frame allocated from its existing fiber's cursor.
pub(crate) struct PreparedInitialFlow {
    owner: RuntimeFiberInstanceId,
    entry: AwbcEntryId,
    frame: FiberFrame,
    cursor: FiberCursor,
    next_frame_instance: RuntimeIdCursor,
    state_register: AwbcRegisterId,
}

/// The actual next root frame, allocated and typed before old custody exits.
pub(crate) struct PreparedFiberRootReplacement {
    owner: RuntimeFiberInstanceId,
    frame: FiberFrame,
    next_frame_instance: RuntimeIdCursor,
    parameters: Box<[AwbcRegisterId]>,
}

/// Borrowed return admission, before result or receiver state leaves the callee.
pub(crate) struct PreparedFiberReturn {
    frame: RuntimeFrameInstanceId,
    implicit_unit: bool,
    receiver_update: Option<(AwbcRegisterId, AwbcRegisterId)>,
}

impl PreparedFiberReturn {
    pub(crate) fn receiver_register(&self) -> Option<AwbcRegisterId> {
        self.receiver_update.map(|(_, source)| source)
    }
}

impl PreparedInitialFlow {
    pub(crate) fn bind_state(mut self, value: RuntimeValue) -> Self {
        self.frame.registers[self.state_register.index()] = value.into();
        self
    }
}

impl PreparedFunctionInputBinding {
    pub(crate) fn prepare_fiber(
        self,
        program: &AwbcProgram,
        root: AwbcFiberRoot,
        creation: FiberCreationContext,
    ) -> PreparedFunctionFiber {
        let mut fiber = FiberState::allocate_function_frame(program, root, self.function, creation)
            .expect("prepared function input binding validated the AWBC frame");
        fiber.frames[0].type_instantiation = self.type_instantiation.map(std::sync::Arc::new);
        PreparedFunctionFiber {
            fiber,
            parameters: self.parameter_registers,
        }
    }
}

pub(crate) struct PreparedFiberResume {
    fiber: RuntimeFiberInstanceId,
    frame: RuntimeFrameInstanceId,
    current_cursor: FiberCursor,
    resume: AwbcResumePointId,
    target: FiberCursor,
}

pub(crate) struct PreparedYieldedInstruction {
    fiber: RuntimeFiberInstanceId,
    frame: RuntimeFrameInstanceId,
    cursor: FiberCursor,
    next_offset: u32,
}

pub(crate) struct PreparedYieldedRegisterWrite {
    instruction: PreparedYieldedInstruction,
    register: AwbcRegisterId,
}

/// Exact owner-return proof for values temporarily held by a yielded VM
/// observation. The proof binds the unadvanced instruction and its consumed
/// register coordinates so an error path can put the sole owners back before
/// failure cleanup reconciles the fiber.
pub(crate) struct PreparedYieldedOperandRestore {
    fiber: RuntimeFiberInstanceId,
    frame: RuntimeFrameInstanceId,
    cursor: FiberCursor,
    registers: Box<[AwbcRegisterId]>,
    types: Box<[AwbcTypeId]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct FiberCursor {
    pub function: AwbcFunctionId,
    pub block: AwbcBlockId,
    /// Offset of the next instruction, or the block length when its terminator is next.
    pub instruction_offset: u32,
}

/// One frame grammar with storage selected by its owning live/inert boundary.
/// Live frames grant neither serde nor Clone, including custom return storage.
///
/// ```compile_fail
/// use arcweft_core::awbc::fiber::FiberFrame;
/// use arcweft_core::value::RuntimeValue;
/// type Frame = FiberFrame<RuntimeValue, (), ()>;
/// fn copy(frame: &Frame) -> Frame { frame.clone() }
/// ```
/// ```compile_fail
/// use arcweft_core::awbc::fiber::FiberFrame;
/// fn save(frame: &FiberFrame) { let _ = serde_json::to_vec(frame); }
/// ```
///
/// The wire grammar requires the original register storage as well as inert values.
///
/// ```compile_fail
/// use arcweft_core::awbc::fiber::FiberFrame;
/// use arcweft_core::value::AwbcRuntimeValueSnapshot;
/// type Alternate = FiberFrame<AwbcRuntimeValueSnapshot, (), (), (), ()>;
/// fn serialize<T: serde::Serialize>() {}
/// serialize::<Alternate>();
/// ```
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage, B: Serialize, R: Serialize, G: Serialize, Registers: RegisterImage + Serialize, FiberFormatState<V>: Serialize, FiberFormatAttemptState<V>: Serialize",
        deserialize = "V: InertRuntimeValueStorage, B: Deserialize<'de>, R: Deserialize<'de>, G: Deserialize<'de>, Registers: RegisterImage + Deserialize<'de>, FiberFormatState<V>: Deserialize<'de>, FiberFormatAttemptState<V>: Deserialize<'de>"
    )
)]
pub struct FiberFrame<
    V = RuntimeValue,
    B = std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>,
    R = FiberReturnPoint,
    G = crate::presentation::RuntimePresentationScopeBinding,
    Registers = Vec<RuntimePlaceStorage<V>>,
> {
    pub instance: RuntimeFrameInstanceId,
    pub function: AwbcFunctionId,
    pub type_instantiation: Option<B>,
    /// Original logical input order, independent of parameter register layout.
    pub input_order: std::sync::Arc<crate::value::RuntimeInputOrder>,
    pub layout: AwbcFrameLayoutId,
    pub return_to: Option<R>,
    pub registers: Registers,
    /// Source-order formatter operands staged at the exact instruction site.
    pub format: Option<FiberFormatState<V>>,
    /// Nested source-ordered Flow formatter transactions owned by this frame.
    pub format_attempts: Vec<FiberFormatAttemptState<V>>,
    pub root_cleanups: Vec<FiberScopeCleanup<V>>,
    pub root_deferred: FiberDeferredScope<V>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_presentation_scope: Option<G>,
    #[serde(
        default,
        skip_serializing_if = "crate::effect::RuntimeScopeRegistry::is_empty"
    )]
    pub(in crate::awbc) flow_registry: crate::effect::RuntimeScopeRegistry,
    pub scopes: Vec<FiberScope<V, G>>,
}

impl<V: InertRuntimeValueStorage + Clone, B: Clone, R: Clone, G: Clone> Clone
    for FiberFrame<V, B, R, G>
{
    fn clone(&self) -> Self {
        Self {
            instance: self.instance,
            function: self.function,
            type_instantiation: self.type_instantiation.clone(),
            input_order: std::sync::Arc::clone(&self.input_order),
            layout: self.layout,
            return_to: self.return_to.clone(),
            registers: self.registers.clone(),
            format: self.format.clone(),
            format_attempts: self.format_attempts.clone(),
            root_cleanups: self.root_cleanups.clone(),
            root_deferred: self.root_deferred.clone(),
            root_presentation_scope: self.root_presentation_scope.clone(),
            flow_registry: self.flow_registry.clone(),
            scopes: self.scopes.clone(),
        }
    }
}

impl<V, O, N, B, R, G> FiberState<V, O, N, B, R, G> {
    /// Visits retained formatter operands at their original physical slots.
    pub(crate) fn visit_formatter_operand_values<E>(
        &self,
        mut visitor: impl FnMut(RuntimeFrameInstanceId, FiberCursor, usize, &V) -> Result<(), E>,
    ) -> Result<(), E> {
        for frame in self.retained_frames() {
            if let Some(format) = &frame.format {
                for (ordinal, value) in format.storage.values.iter().enumerate() {
                    if let Some(value) = value.as_ref() {
                        visitor(frame.instance, format.storage.site, ordinal, value)?;
                    }
                }
            }
            for attempt in &frame.format_attempts {
                for (ordinal, value) in attempt.values().iter().enumerate() {
                    if let Some(value) = value.as_ref() {
                        visitor(frame.instance, attempt.site(), ordinal, value)?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl<V, B, R, G> FiberFrame<V, B, R, G> {
    /// Visits the invocation body and its explicit scopes under one defer grammar.
    pub fn deferred_scopes(
        &self,
    ) -> impl DoubleEndedIterator<Item = (Option<AwbcScopeId>, &FiberDeferredScope<V>)> {
        std::iter::once((None, &self.root_deferred)).chain(
            self.scopes
                .iter()
                .map(|scope| (Some(scope.id), &scope.deferred)),
        )
    }

    pub(super) fn deferred_scopes_mut(
        &mut self,
    ) -> impl DoubleEndedIterator<Item = (Option<AwbcScopeId>, &mut FiberDeferredScope<V>)> {
        std::iter::once((None, &mut self.root_deferred)).chain(
            self.scopes
                .iter_mut()
                .map(|scope| (Some(scope.id), &mut scope.deferred)),
        )
    }

    fn admit_flow_registry(
        &self,
        fiber: RuntimeFiberInstanceId,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> AwbcSaveResult<()> {
        if self.flow_registry.is_empty() {
            return Ok(());
        }
        if !matches!(admission.program_owner(), Some(RuntimeProgramOwner::Awbc(program))
            if program.functions.get(self.function.index()).is_some_and(|function|
                function.kind == super::schema::AwbcFunctionKind::Flow))
        {
            return Err(crate::value::AwbcRuntimeValueSnapshotError::Message {
                message: "Flow registry requires a reached AWBC Flow frame".to_owned(),
            });
        }
        self.flow_registry.admit_retained(
            crate::effect::RuntimeRegistryOwner::AwbcFlow {
                fiber,
                frame: self.instance,
            },
            admission,
        )
    }
}

impl<V, B, R, G> FiberFrame<V, B, R, G>
where
    B: std::borrow::Borrow<crate::program_types::RuntimeFunctionEffectInstantiation>,
{
    fn has_presentation_scopes(&self) -> bool {
        self.root_presentation_scope.is_some()
            || self
                .scopes
                .iter()
                .any(|scope| scope.presentation_scope.is_some())
    }

    /// Borrows the frame's original storage and binding after header admission.
    fn value_context<'a>(
        &'a self,
        code: super::verify::ResumeValidation<'a>,
    ) -> Result<FrameValueContext<'a, V>, FiberStateError> {
        Ok(FrameValueContext {
            code,
            function: self.function,
            layout: code
                .program()
                .frame_layouts
                .get(self.layout.index())
                .ok_or(FiberStateError::InvalidFrame)?,
            binding: self
                .type_instantiation
                .as_ref()
                .map(std::borrow::Borrow::borrow),
            registers: &self.registers,
            scope_count: self.scopes.len(),
        })
    }

    /// Applies the same owning value grammar to either storage representation
    /// under the enclosing fiber's original program and common allowance.
    fn validate_retained_values(
        &self,
        code: super::verify::ResumeValidation<'_>,
        cursor: FiberCursor,
        resources: &mut crate::entry::schema::value_encoding::ValueResourceAdmission,
        view: impl Fn(&V) -> crate::value::RuntimeValueView<'_> + Copy,
        path: &str,
        projection: Option<FiberRetainedProjection<'_>>,
    ) -> AwbcSaveResult<()> {
        let context = self.value_context(code)?;
        context.validate_formats(self.format.as_ref(), &self.format_attempts, resources, view)?;
        let (proof_cursor, transition, deferred) = match projection {
            Some(FiberRetainedProjection::Instruction(instruction)) => {
                let deferred = match instruction.transition {
                    FiberRetainedTransition::ScopedDeferRegistration(row) => {
                        Some(DeferredScopeProjection::Register(row))
                    }
                    FiberRetainedTransition::RegisterCopy(_) => None,
                };
                (instruction.after(), Some(instruction.transition), deferred)
            }
            Some(FiberRetainedProjection::DeferStart(start)) => {
                (cursor, None, Some(DeferredScopeProjection::Start(start)))
            }
            None => (cursor, None, None),
        };
        context.validate_scopes(
            &self.root_cleanups,
            &self.root_deferred,
            &self.scopes,
            resources,
            view,
            deferred,
        )?;
        let copy_proofs = code.copy_proofs_at(proof_cursor).map_err(|error| {
            crate::value::AwbcRuntimeValueSnapshotError::ResumeOwnership(Box::new(error))
        })?;
        context
            .validate_registers(&copy_proofs, resources, view, path, transition)
            .map_err(|error| {
                crate::value::AwbcRuntimeValueSnapshotError::ProgramType(Box::new(error))
            })
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FiberReturnPoint<C = FiberReturnContinuation> {
    /// Exact caller cursor to restore after the callee returns.
    ///
    /// Static calls resolve their declared resume point to this cursor before
    /// entering the callee. Dynamic calls may resume at the instruction after
    /// the call without requiring a synthetic block or resume-point record.
    pub cursor: FiberCursor,
    pub destination: Option<AwbcRegisterId>,
    pub continuation: C,
}

/// Stable re-entry coordinate for a ProjectCall terminator.  The return
/// continuation stores this coordinate instead of cloning the whole call
/// payload; the verified program remains the sole payload authority.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AwbcProjectCallSite {
    pub caller_function: AwbcFunctionId,
    pub block: AwbcBlockId,
}

/// Typed continuation owned by one function return boundary. Project-call
/// default and target stages are part of this union so staged values survive
/// executable suspension and save/restore without a parallel side table.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage, P: Serialize, RuntimeArcErrorContextPending<V>: Serialize",
        deserialize = "V: InertRuntimeValueStorage, P: Deserialize<'de>, RuntimeArcErrorContextPending<V>: Deserialize<'de>"
    )
)]
pub enum FiberReturnContinuation<P = RuntimeCallablePendingGroup, V = RuntimeValue> {
    Ordinary,
    ProjectCallDefault {
        site: AwbcProjectCallSite,
        pending: P,
    },
    ProjectCallTarget {
        site: AwbcProjectCallSite,
    },
    ApplyGroupDefault {
        pending: P,
        destination: AwbcRegisterId,
    },
    /// The result of one formatter operand returns to its exact instruction.
    FormatOperand {
        site: FiberCursor,
        ordinal: usize,
    },
    /// The selected project DisplayText method returns to the exact
    /// FormatContent instruction after its already-staged operands.
    FormatDisplay {
        site: FiberCursor,
    },
    /// A verified instruction call returns to the following cursor. The
    /// program instruction at `site` owns the target and any receiver update.
    InstructionCall {
        site: FiberCursor,
    },
    ContextCallbackDefault {
        site: FiberCursor,
        pending: RuntimeArcErrorContextPending<V>,
        callable_pending: P,
    },
    ContextCallbackInvoke {
        site: FiberCursor,
        pending: RuntimeArcErrorContextPending<V>,
        callable_state: crate::runtime_id::RuntimeCallableStateId,
    },
}

impl FiberReturnPoint {
    #[must_use]
    pub const fn ordinary(cursor: FiberCursor, destination: Option<AwbcRegisterId>) -> Self {
        Self {
            cursor,
            destination,
            continuation: FiberReturnContinuation::Ordinary,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FiberDeferredInFlight {
    pub registration: crate::runtime_id::RuntimeDeferRegistrationId,
    pub site: crate::runtime_id::RuntimeDeferSiteId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FiberDeferredRelease {
    pub registration: crate::runtime_id::RuntimeDeferRegistrationId,
    pub site: crate::runtime_id::RuntimeDeferSiteId,
    pub tokens: Vec<crate::runtime_id::RuntimeLineHandleToken>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FiberStatus {
    Running,
    Suspended,
    Returned,
    Cancelled,
    Trapped,
}

impl FiberStatus {
    /// Whether this fiber has returned, been cancelled, or trapped.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Returned | Self::Cancelled | Self::Trapped)
    }
}

/// One retained suspension grammar. Only inert carriers have a save codec.
///
/// ```compile_fail
/// use arcweft_core::awbc::fiber::FiberSuspension;
/// let _: FiberSuspension = serde_json::from_str("{}").unwrap();
/// ```
///
/// ```compile_fail
/// use arcweft_core::awbc::fiber::FiberSuspension;
/// fn encode_live(state: &FiberSuspension) { let _ = serde_json::to_vec(state); }
/// ```
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage, O: InertRuntimeValueStorage, N: InertFiberNeed",
        deserialize = "V: InertRuntimeValueStorage, O: InertRuntimeValueStorage, N: InertFiberNeed"
    )
)]
pub struct FiberSuspension<
    V = RuntimeValue,
    O = crate::value::RuntimeOpaqueValue,
    N = crate::task::RuntimeNeedHandle,
> {
    pub resume: FiberResumeTarget,
    pub reason: FiberSuspensionReason<V, O, N>,
}

/// Where a suspended fiber continues after the host replenishes or resolves it.
///
/// Program-declared suspension terminators use a verified resume point. Budget
/// preemption between instructions retains the exact execution cursor instead;
/// forcing that cursor through an unrelated declared point can replay work.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FiberResumeTarget {
    Declared(AwbcResumePointId),
    Exact(FiberCursor),
}

impl<V, O, N> FiberSuspension<V, O, N> {
    pub const fn declared_resume(&self) -> Option<AwbcResumePointId> {
        match self.resume {
            FiberResumeTarget::Declared(resume) => Some(resume),
            FiberResumeTarget::Exact(_) => None,
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage, O: InertRuntimeValueStorage, N: InertFiberNeed",
        deserialize = "V: InertRuntimeValueStorage, O: InertRuntimeValueStorage, N: InertFiberNeed"
    )
)]
pub enum FiberSuspensionReason<
    V = RuntimeValue,
    O = crate::value::RuntimeOpaqueValue,
    N = crate::task::RuntimeNeedHandle,
> {
    ActionReceive {
        payload: crate::pattern::RuntimeSemanticTypeId,
    },
    /// The cursor remains on the original Wait instruction until its exact
    /// following instruction is resumed by later logical-time ingress.
    DurationWait(crate::time::LogicalWait),
    /// Owns the complete input packet until Product admits its receiver.
    Dialogue {
        target: O,
        target_type: AwbcTypeId,
        content: AwbcContentUnitId,
        values: Box<[RuntimeDialogueValueBinding<V>]>,
        effects: Box<[FiberDialogueContentEffectBinding<V>]>,
        line_task_captures: Box<[V]>,
        result: AwbcDialogueResultTarget,
    },
    /// The actual registry activation owns the input packet. The parent keeps
    /// only its receiver identity and the original declared continuation.
    DialogueActive {
        activation: crate::runtime_id::DialogueActivationId,
    },
    Choice {
        choice: AwbcChoiceId,
        destination: AwbcRegisterId,
    },
    Await {
        target: FiberAwaitTarget<N>,
        binding: Option<AwbcPatternId>,
        observer: Option<crate::awbc::schema::AwbcAwaitObserverResume>,
    },
    AwaitMany(FiberAwaitManyState<V, N>),
    ProgramFanout(FiberProgramFanoutState<V, N>),
    HostCall {
        call: AwbcHostCallId,
        args: Vec<V>,
        destination: Option<AwbcRegisterId>,
    },
    BudgetYield,
}

/// Metadata-only notification; the fiber retains every suspended live value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FiberSuspensionNotice {
    pub resume: FiberResumeTarget,
    pub kind: FiberSuspensionKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FiberSuspensionKind {
    ActionReceive,
    DurationWait,
    Dialogue,
    Choice,
    Await,
    AwaitMany,
    ProgramFanout,
    HostCall,
    BudgetYield,
}

impl<V, O, N> FiberSuspension<V, O, N> {
    #[must_use]
    pub const fn notice(&self) -> FiberSuspensionNotice {
        FiberSuspensionNotice {
            resume: self.resume,
            kind: self.reason.kind(),
        }
    }
}

impl<V, O, N> FiberSuspensionReason<V, O, N> {
    #[must_use]
    pub const fn kind(&self) -> FiberSuspensionKind {
        match self {
            Self::ActionReceive { .. } => FiberSuspensionKind::ActionReceive,
            Self::DurationWait(_) => FiberSuspensionKind::DurationWait,
            Self::Dialogue { .. } | Self::DialogueActive { .. } => FiberSuspensionKind::Dialogue,
            Self::Choice { .. } => FiberSuspensionKind::Choice,
            Self::Await { .. } => FiberSuspensionKind::Await,
            Self::AwaitMany(_) => FiberSuspensionKind::AwaitMany,
            Self::ProgramFanout(_) => FiberSuspensionKind::ProgramFanout,
            Self::HostCall { .. } => FiberSuspensionKind::HostCall,
            Self::BudgetYield => FiberSuspensionKind::BudgetYield,
        }
    }
}

/// Owned captures transferred from a Dialogue terminator into its suspension.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage",
        deserialize = "V: InertRuntimeValueStorage"
    )
)]
pub struct FiberDialogueContentEffectBinding<V = RuntimeValue> {
    pub site: crate::runtime_id::RuntimeDialogueEffectSiteId,
    pub state: crate::runtime_id::RuntimeCallableStateId,
    pub captures: Box<[V]>,
}

/// Exact await-handle authority retained by a suspended fiber.
///
/// Task handles keep the existing explicit task lifecycle. Need handles carry
/// only their typed identity; their Ready/Err payload is supplied through the
/// in-memory `RuntimeNeedState` step boundary rather than a runtime-value or
/// bytecode compatibility surrogate.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(serialize = "N: InertFiberNeed", deserialize = "N: InertFiberNeed")
)]
pub enum FiberAwaitTarget<N = crate::task::RuntimeNeedHandle> {
    Need {
        need: N,
        item_type: AwbcTypeId,
        handle: AwbcRegisterId,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FiberBudget {
    pub remaining: u64,
    pub quantum: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FiberTrap {
    pub code: AwbcTrapCode,
    pub message: Option<String>,
    pub source_map: Option<AwbcSourceMapId>,
}

impl FiberTrap {
    pub(in crate::awbc) fn retained_limit(
        error: &crate::entry::RuntimeSchemaError,
    ) -> Option<Self> {
        use crate::entry::RuntimeSchemaError;
        // These limits also admit diagnostic text. Retain a fixed reason so
        // the refusal itself can be saved at the very same limit.
        matches!(
            error,
            RuntimeSchemaError::ValidationWork { .. }
                | RuntimeSchemaError::BudgetExceeded {
                    budget: "metadata_bytes"
                }
        )
        .then_some(Self {
            code: AwbcTrapCode::RetainedSessionLimit,
            message: None,
            source_map: None,
        })
    }

    pub(in crate::awbc) fn diagnostic_message(&self) -> String {
        self.message.clone().unwrap_or_else(|| match self.code {
            AwbcTrapCode::RetainedSessionLimit => {
                "AWBC retained session resource limit exceeded".into()
            }
            code => format!("AWBC trap {code:?}"),
        })
    }
}

/// A portable snapshot accepted by a compiled region at one verified safe point.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FiberSafePoint {
    pub generation: u64,
    pub cursor: FiberCursor,
    pub frame_layout: AwbcFrameLayoutId,
    pub resume: Option<AwbcResumePointId>,
}

/// Inert rollback snapshot used to guarantee effect-free VM fallback.
///
/// Retains the original immutable executable lease alongside inert typed
/// values. It never owns live runtime values and has no wire representation.
/// Restore uses that executable's admitted Product Source and replaces the
/// current fiber; callers must not activate a second runnable copy.
///
/// ```compile_fail
/// use arcweft_core::awbc::fiber::FiberCheckpoint;
/// fn require_wire<T: serde::Serialize>() {}
/// require_wire::<FiberCheckpoint>();
/// ```
///
/// ```compile_fail
/// use arcweft_core::awbc::fiber::FiberCheckpoint;
/// fn require_wire<T: for<'de> serde::Deserialize<'de>>() {}
/// require_wire::<FiberCheckpoint>();
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct FiberCheckpoint {
    state: Box<AwbcFiberStateSnapshot>,
    owner: RuntimeProgramOwner,
    task_source: Option<crate::plan::task_source::RuntimeTaskSourceProgram>,
}

/// AWBC session-save projection of [`FiberState`].
///
/// Every live runtime-value slot is replaced by the explicit AWBC value DTO;
/// the live fiber is reconstructed only after the enclosing product has been
/// correlated with its generation-pinned program.
pub type AwbcFiberStateSnapshot = FiberImage<Vec<RuntimePlaceStorage<AwbcRuntimeValueSnapshot>>>;

/// Private, single-use instruction rollback. Only its register storage
/// differs from the public save projection.
pub(in crate::awbc) type InstructionRollback = FiberImage<RollbackRegisters>;

type FiberImage<Registers> = FiberState<
    AwbcRuntimeValueSnapshot,
    AwbcRuntimeValueSnapshot,
    crate::task::RuntimeNeedHandleSaveSnapshot,
    crate::program_types::RuntimeFunctionEffectInstantiation,
    AwbcFiberReturnPointSnapshot,
    crate::presentation::RuntimePresentationScopeSnapshot,
    Registers,
>;

/// Inert storage of the same frame, without a live binding or value owner.
pub type AwbcFiberFrameSnapshot = FrameImage<Vec<RuntimePlaceStorage<AwbcRuntimeValueSnapshot>>>;

type FrameImage<Registers> = FiberFrame<
    AwbcRuntimeValueSnapshot,
    crate::program_types::RuntimeFunctionEffectInstantiation,
    AwbcFiberReturnPointSnapshot,
    crate::presentation::RuntimePresentationScopeSnapshot,
    Registers,
>;

/// Inert lexical scope coordinates; no live program grant can be decoded here.
pub type AwbcFiberScopeSnapshot =
    FiberScope<AwbcRuntimeValueSnapshot, crate::presentation::RuntimePresentationScopeSnapshot>;

pub type AwbcFiberReturnPointSnapshot = FiberReturnPoint<AwbcFiberReturnContinuationSnapshot>;

pub type AwbcFiberReturnContinuationSnapshot =
    FiberReturnContinuation<RuntimeCallablePendingSnapshot, AwbcRuntimeValueSnapshot>;

impl Clone for AwbcFiberReturnPointSnapshot {
    fn clone(&self) -> Self {
        Self {
            cursor: self.cursor,
            destination: self.destination,
            continuation: self.continuation.clone(),
        }
    }
}

impl Clone for AwbcFiberReturnContinuationSnapshot {
    fn clone(&self) -> Self {
        match self {
            Self::Ordinary => Self::Ordinary,
            Self::ProjectCallDefault { site, pending } => Self::ProjectCallDefault {
                site: *site,
                pending: pending.clone(),
            },
            Self::ProjectCallTarget { site } => Self::ProjectCallTarget { site: *site },
            Self::ApplyGroupDefault {
                pending,
                destination,
            } => Self::ApplyGroupDefault {
                pending: pending.clone(),
                destination: *destination,
            },
            Self::FormatOperand { site, ordinal } => Self::FormatOperand {
                site: *site,
                ordinal: *ordinal,
            },
            Self::FormatDisplay { site } => Self::FormatDisplay { site: *site },
            Self::InstructionCall { site } => Self::InstructionCall { site: *site },
            Self::ContextCallbackDefault {
                site,
                pending,
                callable_pending,
            } => Self::ContextCallbackDefault {
                site: *site,
                pending: pending.clone(),
                callable_pending: callable_pending.clone(),
            },
            Self::ContextCallbackInvoke {
                site,
                pending,
                callable_state,
            } => Self::ContextCallbackInvoke {
                site: *site,
                pending: pending.clone(),
                callable_state: *callable_state,
            },
        }
    }
}

impl AwbcFiberStateSnapshot {
    /// The line's ChildScope lease covers the child's own value roots. Lexical
    /// defer packets have separate ScopedDefer custody in the same line.
    pub(super) fn child_scope_affine_line_handle_tokens(
        &self,
    ) -> Result<Vec<crate::runtime_id::RuntimeLineHandleToken>, String> {
        let mut tokens = Vec::new();
        self.visit_saved_value_roots_including_defers(false, |value| {
            extend_snapshot_line_handle_tokens(value, &mut tokens)
        })?;
        Ok(tokens)
    }

    /// Visits original inert value slots through the fiber's owning grammar.
    pub(crate) fn visit_saved_value_roots<E>(
        &self,
        visit: impl FnMut(&AwbcRuntimeValueSnapshot) -> Result<(), E>,
    ) -> Result<(), E> {
        self.visit_saved_value_roots_including_defers(true, visit)
    }

    fn visit_saved_value_roots_including_defers<E>(
        &self,
        include_defers: bool,
        mut visit: impl FnMut(&AwbcRuntimeValueSnapshot) -> Result<(), E>,
    ) -> Result<(), E> {
        for frame in self.retained_frames() {
            for value in frame.registers.iter().flat_map(RuntimePlaceStorage::values) {
                visit(value)?;
            }
            if let Some(format) = &frame.format {
                for value in format.storage.values.iter().flatten() {
                    visit(value)?;
                }
            }
            for attempt in &frame.format_attempts {
                for value in attempt.values().iter().flatten() {
                    visit(value)?;
                }
            }
            if let Some(return_to) = &frame.return_to {
                match &return_to.continuation {
                    AwbcFiberReturnContinuationSnapshot::ProjectCallDefault { pending, .. }
                    | AwbcFiberReturnContinuationSnapshot::ApplyGroupDefault { pending, .. } => {
                        visit_callable_pending_snapshot_values(pending, &mut visit)?;
                    }
                    AwbcFiberReturnContinuationSnapshot::ContextCallbackDefault {
                        pending,
                        callable_pending,
                        ..
                    } => {
                        visit_context_pending_snapshot_values(pending, &mut visit)?;
                        visit_callable_pending_snapshot_values(callable_pending, &mut visit)?;
                    }
                    AwbcFiberReturnContinuationSnapshot::ContextCallbackInvoke {
                        pending, ..
                    } => visit_context_pending_snapshot_values(pending, &mut visit)?,
                    AwbcFiberReturnContinuationSnapshot::Ordinary
                    | AwbcFiberReturnContinuationSnapshot::ProjectCallTarget { .. }
                    | AwbcFiberReturnContinuationSnapshot::FormatOperand { .. }
                    | AwbcFiberReturnContinuationSnapshot::FormatDisplay { .. }
                    | AwbcFiberReturnContinuationSnapshot::InstructionCall { .. } => {}
                }
            }
            for cleanup in &frame.root_cleanups {
                for value in &cleanup.args {
                    visit(value)?;
                }
            }
            if include_defers {
                for registration in &frame.root_deferred.defers {
                    for value in &registration.captures {
                        visit(value)?;
                    }
                }
            }
            for scope in &frame.scopes {
                for cleanup in &scope.cleanups {
                    for value in &cleanup.args {
                        visit(value)?;
                    }
                }
                if include_defers {
                    for registration in &scope.deferred.defers {
                        for value in &registration.captures {
                            visit(value)?;
                        }
                    }
                }
            }
        }
        if let Some(FiberPendingFlowTransfer {
            origin: FiberFlowTransferOrigin::Dynamic { selector, .. },
            ..
        }) = &self.pending_flow_transfer
        {
            visit(selector)?;
        }
        if let Some(suspension) = &self.suspension {
            match &suspension.reason {
                FiberSuspensionReason::Dialogue {
                    target,
                    values,
                    effects,
                    line_task_captures,
                    ..
                } => {
                    visit(target)?;
                    for binding in values {
                        visit(&binding.value)?;
                    }
                    for effect in effects {
                        for value in &effect.captures {
                            visit(value)?;
                        }
                    }
                    for value in line_task_captures {
                        visit(value)?;
                    }
                }
                FiberSuspensionReason::AwaitMany(state) => {
                    for value in &state.captured {
                        visit(value)?;
                    }
                    for handle in state
                        .base
                        .iter()
                        .chain(state.in_flight.iter().map(|child| &child.handle))
                    {
                        for value in handle.request_values() {
                            visit(value)?;
                        }
                    }
                    for value in &state.items {
                        visit(value)?;
                    }
                    for value in state.results.iter().flatten() {
                        visit(value)?;
                    }
                }
                FiberSuspensionReason::HostCall { args, .. } => {
                    for value in args {
                        visit(value)?;
                    }
                }
                FiberSuspensionReason::ProgramFanout(state) => {
                    for value in state.items.iter().chain(&state.results).flatten() {
                        visit(value)?;
                    }
                    for child in &state.in_flight {
                        for value in child.handle.request_values() {
                            visit(value)?;
                        }
                    }
                }
                FiberSuspensionReason::Await {
                    target: FiberAwaitTarget::Need { need, .. },
                    ..
                } => {
                    for value in need.request_values() {
                        visit(value)?;
                    }
                }
                FiberSuspensionReason::ActionReceive { .. }
                | FiberSuspensionReason::DurationWait(_)
                | FiberSuspensionReason::DialogueActive { .. }
                | FiberSuspensionReason::Choice { .. }
                | FiberSuspensionReason::BudgetYield => {}
            }
        }
        if let Some(terminal) = &self.terminal {
            match terminal {
                FiberTerminalValue::Returned(value) => {
                    if let Some(value) = value.as_ref() {
                        visit(value)?;
                    }
                }
                FiberTerminalValue::DialogueResultSelected(value) => {
                    visit(value)?;
                }
                FiberTerminalValue::Cancelled
                | FiberTerminalValue::Trapped(_)
                | FiberTerminalValue::ReturnedTransferred
                | FiberTerminalValue::DialogueResultTransferred => {}
            }
        }
        for stream in &self.streams {
            for value in &stream.queue {
                visit(value)?;
            }
        }
        Ok(())
    }

    pub fn from_live(
        state: &FiberState,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> AwbcSaveResult<Self> {
        state.admit_retained(admission)?;
        let owner = admission
            .program_owner()
            .ok_or(crate::value::AwbcRuntimeValueSnapshotError::MissingFiberOwner)?;
        Self::from_admitted_live(state, owner)
    }

    pub(crate) fn validate_for_program(&self, owner: &RuntimeProgramOwner) -> AwbcSaveResult<()> {
        let mut admission = crate::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        self.admit_retained(&mut admission)
    }

    /// Admits this complete inert fiber before an enclosing owner constructs
    /// any values. Original program, counters and sticky failures remain owned
    /// by the enclosing admission; this issues no execution or Copy proof.
    pub fn admit_retained(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> AwbcSaveResult<()> {
        for frame in self.retained_frames() {
            admission.validate_metadata(&frame.input_order)?;
            frame.admit_flow_registry(self.instance, admission)?;
        }
        admission.admit_awbc_fiber(
            crate::entry::schema::value_encoding::ValueAdmissionOrigin::InertSnapshot,
            |owner, code, resources| {
                self.validate_retained(
                    owner,
                    code,
                    resources,
                    AwbcRuntimeValueSnapshot::view,
                    crate::task::RuntimeNeedHandleSaveSnapshot::view,
                    None,
                )
            },
        )?;
        self.admit_presentation_scopes(admission)?;
        self.admit_task_source_templates(
            admission,
            crate::task::RuntimeNeedHandleSaveSnapshot::view,
        )
        .inspect_err(|error| admission.retain_failure(error.clone()))
    }

    pub fn into_live_for_program(self, owner: &RuntimeProgramOwner) -> AwbcSaveResult<FiberState> {
        self.validate_for_program(owner)?;
        self.into_admitted_live_for_program(owner)
    }
}

impl<Registers> FiberImage<Registers> {
    /// Captures a fiber whose complete original frame inventory and retained
    /// descendants were admitted by the enclosing frame/Product allowance.
    pub(crate) fn from_admitted_live(
        state: &FiberState,
        owner: &RuntimeProgramOwner,
    ) -> AwbcSaveResult<Self>
    where
        Registers: RegisterImage,
    {
        Ok(Self {
            instance: state.instance,
            next_frame_instance: state.next_frame_instance,
            presentation_bank: state.presentation_bank,
            generation: state.generation,
            root: state.root,
            cursor: state.cursor,
            frames: state
                .frames
                .iter()
                .map(|value| FrameImage::<Registers>::from_live(value, owner))
                .collect::<Result<_, _>>()?,
            status: state.status,
            suspension: state
                .suspension
                .as_ref()
                .map(|value| value.snapshot_admitted(owner))
                .transpose()?,
            terminal: state
                .terminal
                .as_ref()
                .map(|value| value.snapshot_admitted(owner))
                .transpose()?,
            pending_flow_transfer: state
                .pending_flow_transfer
                .as_ref()
                .map(|value| value.snapshot_admitted(owner))
                .transpose()?,
            return_summary: state.return_summary.clone(),
            budget: state.budget,
            line_cursor: state.line_cursor,
            streams: state
                .streams
                .iter()
                .map(|value| value.snapshot_admitted(owner))
                .collect::<Result<_, _>>()?,
        })
    }

    /// Consumes the admitted inert grammar without refreshing value quotas.
    pub(crate) fn into_admitted_live_for_program<'a>(
        self,
        owner: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> AwbcSaveResult<FiberState>
    where
        Registers: RegisterImage,
    {
        let owner = owner.into();
        Ok(FiberState {
            instance: self.instance,
            next_frame_instance: self.next_frame_instance,
            presentation_bank: self.presentation_bank,
            generation: self.generation,
            root: self.root,
            cursor: self.cursor,
            frames: self
                .frames
                .into_iter()
                .map(|value| value.into_live(owner))
                .collect::<Result<_, _>>()?,
            status: self.status,
            suspension: self
                .suspension
                .map(|value| value.into_live_admitted(owner))
                .transpose()?,
            terminal: self
                .terminal
                .map(|value| value.into_live_admitted(owner))
                .transpose()?,
            pending_flow_transfer: self
                .pending_flow_transfer
                .map(|value| value.into_live_admitted(owner))
                .transpose()?,
            return_summary: self.return_summary,
            budget: self.budget,
            line_cursor: self.line_cursor,
            streams: self
                .streams
                .into_iter()
                .map(|value| value.into_live_admitted(owner))
                .collect::<Result<_, _>>()?,
        })
    }
}

fn extend_snapshot_line_handle_tokens(
    value: &AwbcRuntimeValueSnapshot,
    tokens: &mut Vec<crate::runtime_id::RuntimeLineHandleToken>,
) -> Result<(), String> {
    tokens.extend(
        value
            .projected_line_handle_tokens()
            .map_err(|error| error.to_string())?,
    );
    Ok(())
}

fn visit_callable_pending_snapshot_values<E>(
    pending: &RuntimeCallablePendingSnapshot,
    visit: &mut impl FnMut(&AwbcRuntimeValueSnapshot) -> Result<(), E>,
) -> Result<(), E> {
    for value in pending.retained.iter().chain(&pending.arguments).flatten() {
        visit(value)?;
    }
    if let Some(value) = &pending.attached {
        visit(value)?;
    }
    Ok(())
}

fn visit_context_pending_snapshot_values<E>(
    pending: &RuntimeArcErrorContextPending<AwbcRuntimeValueSnapshot>,
    visit: &mut impl FnMut(&AwbcRuntimeValueSnapshot) -> Result<(), E>,
) -> Result<(), E> {
    if let RuntimeArcErrorContextPending::ResultErr(value) = pending {
        visit(value)?;
    }
    Ok(())
}

impl<Registers> FrameImage<Registers> {
    fn from_live(frame: &FiberFrame, owner: &RuntimeProgramOwner) -> AwbcSaveResult<Self>
    where
        Registers: RegisterImage,
    {
        Ok(Self {
            instance: frame.instance,
            function: frame.function,
            type_instantiation: frame.type_instantiation.as_deref().cloned(),
            input_order: std::sync::Arc::clone(&frame.input_order),
            layout: frame.layout,
            return_to: frame
                .return_to
                .as_ref()
                .map(|value| AwbcFiberReturnPointSnapshot::from_live(value, owner))
                .transpose()?,
            registers: Registers::capture(&frame.registers, owner)?,
            format: frame
                .format
                .as_ref()
                .map(|value| value.snapshot_admitted(owner))
                .transpose()?,
            format_attempts: frame
                .format_attempts
                .iter()
                .map(|value| value.snapshot_admitted(owner))
                .collect::<Result<_, _>>()?,
            root_cleanups: frame
                .root_cleanups
                .iter()
                .map(|value| value.snapshot_admitted(owner))
                .collect::<Result<_, _>>()?,
            root_deferred: frame.root_deferred.snapshot_admitted(owner)?,
            root_presentation_scope: frame
                .root_presentation_scope
                .as_ref()
                .map(|binding| binding.snapshot_admitted(owner))
                .transpose()?,
            flow_registry: frame.flow_registry.clone(),
            scopes: frame
                .scopes
                .iter()
                .map(|value| value.snapshot_admitted(owner))
                .collect::<Result<_, _>>()?,
        })
    }

    fn into_live<'a>(
        self,
        owner: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> AwbcSaveResult<FiberFrame>
    where
        Registers: RegisterImage,
    {
        let owner = owner.into();
        Ok(FiberFrame {
            instance: self.instance,
            function: self.function,
            type_instantiation: self.type_instantiation.map(std::sync::Arc::new),
            input_order: self.input_order,
            layout: self.layout,
            return_to: self
                .return_to
                .map(|value| value.into_live(owner))
                .transpose()?,
            registers: self.registers.restore(owner)?,
            format: self
                .format
                .map(|value| value.into_live_admitted(owner))
                .transpose()?,
            format_attempts: self
                .format_attempts
                .into_iter()
                .map(|value| value.into_live_admitted(owner))
                .collect::<Result<_, _>>()?,
            root_cleanups: self
                .root_cleanups
                .into_iter()
                .map(|value| value.into_live_admitted(owner))
                .collect::<Result<_, _>>()?,
            root_deferred: self.root_deferred.into_live_admitted(owner)?,
            root_presentation_scope: self
                .root_presentation_scope
                .map(|snapshot| snapshot.into_admitted_live(owner.owner())),
            flow_registry: self.flow_registry,
            scopes: self
                .scopes
                .into_iter()
                .map(|value| value.into_live_admitted(owner))
                .collect::<Result<_, _>>()?,
        })
    }
}

impl AwbcFiberReturnPointSnapshot {
    fn from_live(point: &FiberReturnPoint, owner: &RuntimeProgramOwner) -> AwbcSaveResult<Self> {
        Ok(Self {
            cursor: point.cursor,
            destination: point.destination,
            continuation: AwbcFiberReturnContinuationSnapshot::from_live(
                &point.continuation,
                owner,
            )?,
        })
    }

    fn into_live<'a>(
        self,
        owner: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> AwbcSaveResult<FiberReturnPoint> {
        let owner = owner.into();
        Ok(FiberReturnPoint {
            cursor: self.cursor,
            destination: self.destination,
            continuation: self.continuation.into_live(owner)?,
        })
    }
}

impl AwbcFiberReturnContinuationSnapshot {
    fn from_live(
        continuation: &FiberReturnContinuation,
        owner: &RuntimeProgramOwner,
    ) -> AwbcSaveResult<Self> {
        Ok(match continuation {
            FiberReturnContinuation::Ordinary => Self::Ordinary,
            FiberReturnContinuation::ProjectCallDefault { site, pending } => {
                Self::ProjectCallDefault {
                    site: *site,
                    pending: RuntimeCallablePendingSnapshot::from_live_admitted(pending, owner)?,
                }
            }
            FiberReturnContinuation::ProjectCallTarget { site } => {
                Self::ProjectCallTarget { site: *site }
            }
            FiberReturnContinuation::ApplyGroupDefault {
                pending,
                destination,
            } => Self::ApplyGroupDefault {
                pending: RuntimeCallablePendingSnapshot::from_live_admitted(pending, owner)?,
                destination: *destination,
            },
            FiberReturnContinuation::FormatOperand { site, ordinal } => Self::FormatOperand {
                site: *site,
                ordinal: *ordinal,
            },
            FiberReturnContinuation::FormatDisplay { site } => Self::FormatDisplay { site: *site },
            FiberReturnContinuation::InstructionCall { site } => {
                Self::InstructionCall { site: *site }
            }
            FiberReturnContinuation::ContextCallbackDefault {
                site,
                pending,
                callable_pending,
            } => Self::ContextCallbackDefault {
                site: *site,
                pending: pending.snapshot_admitted(owner)?,
                callable_pending: RuntimeCallablePendingSnapshot::from_live_admitted(
                    callable_pending,
                    owner,
                )?,
            },
            FiberReturnContinuation::ContextCallbackInvoke {
                site,
                pending,
                callable_state,
            } => Self::ContextCallbackInvoke {
                site: *site,
                pending: pending.snapshot_admitted(owner)?,
                callable_state: *callable_state,
            },
        })
    }

    fn into_live<'a>(
        self,
        owner: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> AwbcSaveResult<FiberReturnContinuation> {
        let owner = owner.into();
        Ok(match self {
            Self::Ordinary => FiberReturnContinuation::Ordinary,
            Self::ProjectCallDefault { site, pending } => {
                FiberReturnContinuation::ProjectCallDefault {
                    site,
                    pending: pending.into_live_admitted(owner)?,
                }
            }
            Self::ProjectCallTarget { site } => FiberReturnContinuation::ProjectCallTarget { site },
            Self::ApplyGroupDefault {
                pending,
                destination,
            } => FiberReturnContinuation::ApplyGroupDefault {
                pending: pending.into_live_admitted(owner)?,
                destination,
            },
            Self::FormatOperand { site, ordinal } => {
                FiberReturnContinuation::FormatOperand { site, ordinal }
            }
            Self::FormatDisplay { site } => FiberReturnContinuation::FormatDisplay { site },
            Self::InstructionCall { site } => FiberReturnContinuation::InstructionCall { site },
            Self::ContextCallbackDefault {
                site,
                pending,
                callable_pending,
            } => FiberReturnContinuation::ContextCallbackDefault {
                site,
                pending: pending.into_live_admitted(owner)?,
                callable_pending: callable_pending.into_live_admitted(owner)?,
            },
            Self::ContextCallbackInvoke {
                site,
                pending,
                callable_state,
            } => FiberReturnContinuation::ContextCallbackInvoke {
                site,
                pending: pending.into_live_admitted(owner)?,
                callable_state,
            },
        })
    }
}

trait FiberCallablePendingStorage {
    fn state(&self) -> crate::runtime_id::RuntimeCallableStateId;
    fn validate_inputs(
        &self,
        owner: &RuntimeProgramOwner,
        resources: &mut crate::entry::schema::value_encoding::ValueResourceAdmission,
    ) -> Result<(), crate::value::RuntimeCallableValueError>;
}

impl FiberCallablePendingStorage for RuntimeCallablePendingGroup {
    fn state(&self) -> crate::runtime_id::RuntimeCallableStateId {
        self.state()
    }
    fn validate_inputs(
        &self,
        owner: &RuntimeProgramOwner,
        resources: &mut crate::entry::schema::value_encoding::ValueResourceAdmission,
    ) -> Result<(), crate::value::RuntimeCallableValueError> {
        self.validate_snapshot_inputs(owner, resources)
    }
}

impl FiberCallablePendingStorage for RuntimeCallablePendingSnapshot {
    fn state(&self) -> crate::runtime_id::RuntimeCallableStateId {
        self.state
    }
    fn validate_inputs(
        &self,
        owner: &RuntimeProgramOwner,
        resources: &mut crate::entry::schema::value_encoding::ValueResourceAdmission,
    ) -> Result<(), crate::value::RuntimeCallableValueError> {
        RuntimeCallablePendingSnapshot::validate_inputs(self, owner, resources)
    }
}

impl FiberReturnContinuation {
    /// Values that move with the continuation when its callee exits.
    pub(in crate::awbc) fn visit_runtime_values<E>(
        &self,
        mut visitor: impl FnMut(&RuntimeValue) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Ordinary
            | Self::ProjectCallTarget { .. }
            | Self::FormatOperand { .. }
            | Self::FormatDisplay { .. }
            | Self::InstructionCall { .. } => {}
            Self::ProjectCallDefault { pending, .. } | Self::ApplyGroupDefault { pending, .. } => {
                visit_callable_pending_values(pending, &mut visitor)?;
            }
            Self::ContextCallbackDefault {
                pending,
                callable_pending,
                ..
            } => {
                if let RuntimeArcErrorContextPending::ResultErr(cause) = pending {
                    visit_value_graph(cause, &mut visitor)?;
                }
                visit_callable_pending_values(callable_pending, &mut visitor)?;
            }
            Self::ContextCallbackInvoke { pending, .. } => {
                if let RuntimeArcErrorContextPending::ResultErr(cause) = pending {
                    visit_value_graph(cause, &mut visitor)?;
                }
            }
        }
        Ok(())
    }
}

impl<P, V> FiberReturnContinuation<P, V> {
    fn pending_packet(&self) -> Option<&P> {
        match self {
            Self::ProjectCallDefault { pending, .. } | Self::ApplyGroupDefault { pending, .. } => {
                Some(pending)
            }
            Self::ContextCallbackDefault {
                callable_pending, ..
            } => Some(callable_pending),
            Self::Ordinary
            | Self::ProjectCallTarget { .. }
            | Self::FormatOperand { .. }
            | Self::FormatDisplay { .. }
            | Self::InstructionCall { .. }
            | Self::ContextCallbackInvoke { .. } => None,
        }
    }

    fn validate_context_inputs(
        &self,
        context: &FiberReturnContext<'_>,
        resources: &mut crate::entry::schema::value_encoding::ValueResourceAdmission,
        view: impl Fn(&V) -> crate::value::RuntimeValueView<'_> + Copy,
    ) -> Result<(), FiberStateError>
    where
        P: FiberCallablePendingStorage,
    {
        match self {
            Self::ContextCallbackDefault {
                site,
                pending,
                callable_pending,
            } => context.validate_context_pending(
                *site,
                pending,
                true,
                callable_pending.state(),
                view,
                resources,
            ),
            Self::ContextCallbackInvoke {
                site,
                pending,
                callable_state,
            } => context.validate_context_pending(
                *site,
                pending,
                false,
                *callable_state,
                view,
                resources,
            ),
            Self::Ordinary
            | Self::ProjectCallDefault { .. }
            | Self::ProjectCallTarget { .. }
            | Self::ApplyGroupDefault { .. }
            | Self::FormatOperand { .. }
            | Self::FormatDisplay { .. }
            | Self::InstructionCall { .. } => Ok(()),
        }
    }

    fn validate_pending_inputs(
        &self,
        owner: &RuntimeProgramOwner,
        context: &FiberReturnContext<'_>,
        resources: &mut crate::entry::schema::value_encoding::ValueResourceAdmission,
        view: impl Fn(&V) -> crate::value::RuntimeValueView<'_> + Copy,
    ) -> AwbcSaveResult<()>
    where
        P: FiberCallablePendingStorage,
    {
        self.validate_context_inputs(context, resources, view)?;
        let Some(pending) = self.pending_packet() else {
            return Ok(());
        };
        crate::value::RuntimeCallableBodyReference::Awbc(context.returning_function)
            .validate_default_return(owner.types(), pending.state())?;
        pending.validate_inputs(owner, resources)?;
        Ok(())
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum FiberStateError {
    #[error(transparent)]
    InputOrder(#[from] crate::value::RuntimeInputOrderError),
    #[error("Program capture {position} requires unrestricted Copy custody")]
    ProgramCaptureCopy { position: usize },
    #[error("Program capture moves register {register:?} more than once")]
    DuplicateProgramCaptureMove { register: AwbcRegisterId },
    #[error(transparent)]
    EffectMaterialization(#[from] crate::effect::RuntimeEffectMaterializeError),
    #[error(transparent)]
    Snapshot(#[from] crate::value::AwbcRuntimeValueSnapshotError),
    #[error(transparent)]
    RuntimeIdentity(#[from] crate::runtime_id::RuntimeIdExhausted),
    #[error("AWBC entry {0} does not exist")]
    UnknownEntry(u32),
    #[error("AWBC program {0} does not exist")]
    UnknownProgram(arcweft_id::runtime_program::RuntimePureProgramId),
    #[error("AWBC entry target is a route set and needs a host-selected route")]
    RouteSelectionRequired,
    #[error("AWBC function {0} does not exist")]
    UnknownFunction(u32),
    #[error("AWBC frame layout {0} does not exist")]
    UnknownFrameLayout(u32),
    #[error("AWBC resume point {0} does not exist")]
    UnknownResumePoint(u32),
    #[error("AWBC resume point {resume} belongs to function {actual}, not {expected}")]
    ResumeFunctionMismatch {
        resume: u32,
        actual: u32,
        expected: u32,
    },
    #[error("AWBC resume point {resume} expects frame layout {actual}, not {expected}")]
    ResumeLayoutMismatch {
        resume: u32,
        actual: u32,
        expected: u32,
    },
    #[error("fiber has no active frame")]
    MissingFrame,
    #[error("fiber is {actual:?}; operation requires {expected:?}")]
    InvalidStatus {
        actual: FiberStatus,
        expected: FiberStatus,
    },
    #[error("fiber suspension, terminal value and summary are inconsistent with status {status:?}")]
    InvalidTerminalShape { status: FiberStatus },
    #[error("fiber return summary differs from its retained return value")]
    ReturnSummaryMismatch,
    #[error("fiber cursor is stale: observed {observed:?}, current {current:?}")]
    StaleCursor {
        observed: FiberCursor,
        current: FiberCursor,
    },
    #[error("fiber instruction offset overflowed at cursor {cursor:?}")]
    InstructionOffsetOverflow { cursor: FiberCursor },
    #[error("fiber register {register} does not exist in frame layout {layout}")]
    RegisterOutOfBounds { register: u32, layout: u32 },
    #[error("fiber register {register} is already initialized in frame layout {layout}")]
    RegisterAlreadyInitialized { register: u32, layout: u32 },
    #[error("fiber frame function/layout pair is invalid")]
    InvalidFrame,
    #[error("dialogue input handoff for {activation:?} has no matching receiver")]
    InvalidDialogueReceiver {
        activation: crate::runtime_id::DialogueActivationId,
    },
    #[error("fiber checkpoint belongs to another original executable")]
    CheckpointProgramOwner,
    #[error("fiber call return value does not match its destination")]
    ReturnValueMismatch,
    #[error("invalid AWBC runtime callable: {reason}")]
    InvalidRuntimeCallable { reason: String },
    #[error("invalid runtime value at {path}: {reason}")]
    InvalidRuntimeValue { path: String, reason: String },
    #[error("function argument instantiation failed: {0}")]
    FunctionInstantiation(#[source] crate::program_types::RuntimeFunctionEffectInstantiationError),
    #[error("{kind} has no admitted AWBC snapshot representation")]
    UnsupportedSnapshotValue { kind: &'static str },
    #[error("AWBC function expects {expected} arguments, received {actual}")]
    ArgumentCount { expected: usize, actual: usize },
    #[error("AWBC function argument `{name}` is duplicated")]
    DuplicateArgument { name: String },
    #[error("AWBC function argument `{name}` does not match a parameter")]
    UnknownArgument { name: String },
    #[error("AWBC function argument `{name}` expected {expected}, received {actual}")]
    ArgumentType {
        name: String,
        expected: String,
        actual: String,
    },
    #[error("AWBC function input ownership validation failed: {reason}")]
    InvalidFunctionInputOwnership { reason: String },
    #[error("AWBC function argument {position} is affine but this binding path copies it")]
    ArgumentNotCopyable { position: usize },
    #[error("AWBC Flow parameter coordinate {parameter:?} is out of range")]
    UnknownFlowParameter { parameter: FlowParameterCoordinate },
    #[error("AWBC Flow parameter coordinate {parameter:?} is duplicated")]
    DuplicateFlowParameter { parameter: FlowParameterCoordinate },
}

fn visit_value_graph<E>(
    value: &RuntimeValue,
    visitor: &mut impl FnMut(&RuntimeValue) -> Result<(), E>,
) -> Result<(), E> {
    crate::value::visit_runtime_value_graph(value, |nested| visitor(nested))
}

fn visit_value_slice<E>(
    values: &[RuntimeValue],
    visitor: &mut impl FnMut(&RuntimeValue) -> Result<(), E>,
) -> Result<(), E> {
    for value in values {
        visit_value_graph(value, visitor)?;
    }
    Ok(())
}

fn visit_callable_pending_values<E>(
    pending: &RuntimeCallablePendingGroup,
    visitor: &mut impl FnMut(&RuntimeValue) -> Result<(), E>,
) -> Result<(), E> {
    for value in pending
        .retained()
        .iter()
        .chain(pending.arguments())
        .filter_map(Option::as_ref)
    {
        visit_value_graph(value, visitor)?;
    }
    if let Some(value) = pending.attached() {
        visit_value_graph(value, visitor)?;
    }
    Ok(())
}

fn visit_scope_cleanup_values<E>(
    cleanups: &[FiberScopeCleanup],
    visitor: &mut impl FnMut(&RuntimeValue) -> Result<(), E>,
) -> Result<(), E> {
    for cleanup in cleanups {
        visit_value_slice(&cleanup.args, visitor)?;
    }
    Ok(())
}

fn visit_deferred_capture_values<E>(
    registrations: &[FiberDeferredRegistration],
    visitor: &mut impl FnMut(&RuntimeValue) -> Result<(), E>,
) -> Result<(), E> {
    for registration in registrations {
        visit_value_slice(&registration.captures, visitor)?;
    }
    Ok(())
}

impl FiberState {
    pub(crate) fn reached_flow_frame_index(&self, program: &AwbcProgram) -> Option<usize> {
        self.frames.iter().rposition(|frame| {
            program
                .functions
                .get(frame.function.index())
                .is_some_and(|function| function.kind == AwbcFunctionKind::Flow)
        })
    }

    /// Borrows live frame/value owners under the enclosing original program
    /// and allowance before any retained snapshot carrier is copied.
    pub(crate) fn admit_retained(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> AwbcSaveResult<()> {
        self.admit_retained_with_projection(admission, None)
    }

    pub(in crate::awbc) fn admit_retained_with_projection(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
        projection: Option<FiberRetainedProjection<'_>>,
    ) -> AwbcSaveResult<()> {
        for frame in self.retained_frames() {
            admission.validate_metadata(&frame.input_order)?;
            frame.admit_flow_registry(self.instance, admission)?;
        }
        admission.admit_awbc_fiber(
            crate::entry::schema::value_encoding::ValueAdmissionOrigin::Live,
            |owner, code, resources| {
                self.validate_retained(
                    owner,
                    code,
                    resources,
                    crate::value::RuntimeOpaqueValue::view,
                    crate::task::RuntimeNeedHandle::view,
                    projection,
                )
            },
        )?;
        self.admit_presentation_scopes(admission)?;
        self.admit_task_source_templates(admission, crate::task::RuntimeNeedHandle::view)
            .inspect_err(|error| admission.retain_failure(error.clone()))
    }

    /// Completed root frames may retain Copy values and lexical metadata.
    /// Their affine owners and unfinished cleanup work cannot be discarded by
    /// a program continuation.
    pub(crate) fn program_continuation_ready(&self) -> bool {
        matches!(self.root, AwbcFiberRoot::Program(_)) && self.returned_root_frame_releasable()
    }

    fn returned_root_frame_releasable(&self) -> bool {
        self.status == FiberStatus::Returned
            && matches!(self.terminal, Some(FiberTerminalValue::Returned(Some(_))))
            && self.suspension.is_none()
            && self.frames.len() <= 1
            && self.frames.iter().all(|frame| {
                frame.return_to.is_none()
                    && frame.format.is_none()
                    && frame.format_attempts.is_empty()
                    && frame.root_cleanups.is_empty()
                    && frame.root_deferred.is_empty()
                    && frame.root_presentation_scope.is_none()
                    && frame.scopes.iter().all(|scope| {
                        scope.cleanups.is_empty()
                            && scope.deferred.is_empty()
                            && scope.presentation_scope.is_none()
                    })
                    && frame
                        .registers
                        .iter()
                        .flat_map(RuntimePlaceStorage::values)
                        .all(|value| value.ownership().permits_copy())
            })
    }
    /// Visits every runtime value retained by this fiber, including values in
    /// saved call continuations, defer captures, suspension payloads, streams,
    /// and terminal results.
    pub fn visit_runtime_values<E>(
        &self,
        mut visitor: impl FnMut(&RuntimeValue) -> Result<(), E>,
    ) -> Result<(), E> {
        for frame in self.retained_frames() {
            for value in frame.registers.iter().flat_map(RuntimePlaceStorage::values) {
                visit_value_graph(value, &mut visitor)?;
            }
            if let Some(format) = &frame.format {
                for value in format.storage.values.iter().flatten() {
                    visit_value_graph(value, &mut visitor)?;
                }
            }
            for attempt in &frame.format_attempts {
                for value in attempt.values().iter().flatten() {
                    visit_value_graph(value, &mut visitor)?;
                }
            }
            if let Some(return_to) = &frame.return_to {
                return_to.continuation.visit_runtime_values(&mut visitor)?;
            }
            visit_scope_cleanup_values(&frame.root_cleanups, &mut visitor)?;
            visit_deferred_capture_values(&frame.root_deferred.defers, &mut visitor)?;
            for scope in &frame.scopes {
                visit_scope_cleanup_values(&scope.cleanups, &mut visitor)?;
                visit_deferred_capture_values(&scope.deferred.defers, &mut visitor)?;
            }
        }
        if let Some(FiberPendingFlowTransfer {
            origin: FiberFlowTransferOrigin::Dynamic { selector, .. },
            ..
        }) = &self.pending_flow_transfer
        {
            visit_value_graph(selector, &mut visitor)?;
        }
        if let Some(suspension) = &self.suspension {
            match &suspension.reason {
                FiberSuspensionReason::Dialogue {
                    target,
                    values,
                    effects,
                    line_task_captures,
                    ..
                } => {
                    visit_value_graph(target.payload(), &mut visitor)?;
                    for binding in values {
                        visit_value_graph(&binding.value, &mut visitor)?;
                    }
                    for effect in effects {
                        visit_value_slice(&effect.captures, &mut visitor)?;
                    }
                    visit_value_slice(line_task_captures, &mut visitor)?;
                }
                FiberSuspensionReason::AwaitMany(state) => {
                    visit_value_slice(&state.captured, &mut visitor)?;
                    for handle in state
                        .base
                        .iter()
                        .chain(state.in_flight.iter().map(|child| &child.handle))
                    {
                        for value in handle.request_values() {
                            visit_value_graph(value, &mut visitor)?;
                        }
                    }
                    visit_value_slice(&state.items, &mut visitor)?;
                    for value in state.results.iter().flatten() {
                        visit_value_graph(value, &mut visitor)?;
                    }
                }
                FiberSuspensionReason::HostCall { args, .. } => {
                    visit_value_slice(args, &mut visitor)?;
                }
                FiberSuspensionReason::ProgramFanout(state) => {
                    for value in state.items.iter().chain(&state.results).flatten() {
                        visit_value_graph(value, &mut visitor)?;
                    }
                    for child in &state.in_flight {
                        for value in child.handle.request_values() {
                            visit_value_graph(value, &mut visitor)?;
                        }
                    }
                }
                FiberSuspensionReason::Await {
                    target: FiberAwaitTarget::Need { need, .. },
                    ..
                } => {
                    for value in need.request_values() {
                        visit_value_graph(value, &mut visitor)?;
                    }
                }
                FiberSuspensionReason::ActionReceive { .. }
                | FiberSuspensionReason::DurationWait(_)
                | FiberSuspensionReason::DialogueActive { .. }
                | FiberSuspensionReason::Choice { .. }
                | FiberSuspensionReason::BudgetYield => {}
            }
        }
        for stream in &self.streams {
            visit_value_slice(&stream.queue, &mut visitor)?;
        }
        if let Some(terminal) = &self.terminal {
            match terminal {
                FiberTerminalValue::Returned(Some(value))
                | FiberTerminalValue::DialogueResultSelected(value) => {
                    visit_value_graph(value, &mut visitor)?;
                }
                FiberTerminalValue::Returned(None)
                | FiberTerminalValue::Cancelled
                | FiberTerminalValue::Trapped(_)
                | FiberTerminalValue::ReturnedTransferred
                | FiberTerminalValue::DialogueResultTransferred => {}
            }
        }
        Ok(())
    }

    /// Creates a root fiber for a function entrypoint.
    pub fn for_entry(
        program: &AwbcProgram,
        entry: AwbcEntryId,
        generation: u64,
        budget_quantum: u64,
    ) -> Result<Self, FiberStateError> {
        Self::for_entry_with_instance(
            program,
            entry,
            RuntimeFiberInstanceId::from_allocated(std::num::NonZeroU64::MIN),
            generation,
            budget_quantum,
        )
    }

    pub(crate) fn for_root_initializer(
        program: &AwbcProgram,
        entry: AwbcEntryId,
        generation: u64,
        budget_quantum: u64,
    ) -> Result<Self, FiberStateError> {
        let root = AwbcFiberRoot::RootInitializer(entry);
        let function = root
            .validate(program)?
            .ok_or(FiberStateError::InvalidFrame)?;
        Self::for_function(program, root, function, generation, budget_quantum)
    }

    pub(crate) fn prepare_initial_flow(
        &self,
        program: &AwbcProgram,
        entry: AwbcEntryId,
        prepared: PreparedFunctionInputBinding,
    ) -> Result<PreparedInitialFlow, FiberStateError> {
        if self.root != AwbcFiberRoot::RootInitializer(entry)
            || self.frames.len() != 1
            || !self.returned_root_frame_releasable()
        {
            return Err(FiberStateError::InvalidFrame);
        }
        let record = program
            .entries
            .get(entry.index())
            .ok_or(FiberStateError::UnknownEntry(entry.0))?;
        let AwbcEntryTarget::Function { function, .. } = &record.target else {
            return Err(FiberStateError::RouteSelectionRequired);
        };
        let function = *function;
        if function != prepared.function {
            return Err(FiberStateError::InvalidFrame);
        }
        let [state_register] = &prepared.parameter_registers[..] else {
            return Err(FiberStateError::InvalidFrame);
        };
        let mut next_frame_instance = self.next_frame_instance;
        let instance = RuntimeFrameInstanceId::from_allocated(
            next_frame_instance.take_next(RuntimeIdNamespace::FrameInstance)?,
        );
        let mut frame = FiberFrame::new(instance, program, function, None)?;
        frame.type_instantiation = prepared.type_instantiation.map(std::sync::Arc::new);
        let block = program
            .functions
            .get(function.index())
            .ok_or(FiberStateError::UnknownFunction(function.0))?
            .entry_block;
        Ok(PreparedInitialFlow {
            owner: self.instance,
            entry,
            frame,
            cursor: FiberCursor {
                function,
                block,
                instruction_offset: 0,
            },
            next_frame_instance,
            state_register: *state_register,
        })
    }

    pub(crate) fn commit_initial_flow(&mut self, prepared: PreparedInitialFlow) {
        debug_assert_eq!(self.instance, prepared.owner);
        debug_assert_eq!(self.root, AwbcFiberRoot::RootInitializer(prepared.entry));
        self.root = AwbcFiberRoot::Entry(prepared.entry);
        self.frames = vec![prepared.frame];
        self.cursor = prepared.cursor;
        self.next_frame_instance = prepared.next_frame_instance;
        self.status = FiberStatus::Running;
        self.suspension = None;
        self.terminal = None;
        self.return_summary = None;
    }

    pub(crate) fn for_entry_with_instance(
        program: &AwbcProgram,
        entry: AwbcEntryId,
        instance: RuntimeFiberInstanceId,
        generation: u64,
        budget_quantum: u64,
    ) -> Result<Self, FiberStateError> {
        let entry_record = program
            .entries
            .get(entry.index())
            .ok_or(FiberStateError::UnknownEntry(entry.0))?;
        let function = match &entry_record.target {
            AwbcEntryTarget::Function { function, .. } => *function,
            AwbcEntryTarget::Routes(_) => return Err(FiberStateError::RouteSelectionRequired),
        };
        Self::for_function_in_context(
            program,
            AwbcFiberRoot::Entry(entry),
            function,
            FiberCreationContext::new(
                instance,
                generation,
                budget_quantum,
                crate::runtime_id::RuntimePresentationBankId::Root,
            ),
        )
    }

    /// Creates a root fiber after the host has selected an exact function from
    /// this entry's closed target inventory.
    pub fn for_entry_target_function(
        program: &AwbcProgram,
        entry: AwbcEntryId,
        function: AwbcFunctionId,
        generation: u64,
        budget_quantum: u64,
    ) -> Result<Self, FiberStateError> {
        let entry_record = program
            .entries
            .get(entry.index())
            .ok_or(FiberStateError::UnknownEntry(entry.0))?;
        let selected = match &entry_record.target {
            AwbcEntryTarget::Function { function: expected } => *expected == function,
            AwbcEntryTarget::Routes(routes) => routes.iter().any(|route| route.target == function),
        };
        if !selected {
            return Err(FiberStateError::InvalidFrame);
        }
        Self::for_function(
            program,
            AwbcFiberRoot::Entry(entry),
            function,
            generation,
            budget_quantum,
        )
    }

    /// Creates an internal function fiber. Entry target membership is not an
    /// invariant of trait methods, stream transforms, pure calls, or child
    /// functions; external entry/route selection must use
    /// [`Self::for_entry_target_function`].
    pub fn for_function(
        program: &AwbcProgram,
        root: AwbcFiberRoot,
        function: AwbcFunctionId,
        generation: u64,
        budget_quantum: u64,
    ) -> Result<Self, FiberStateError> {
        Self::for_function_in_context(
            program,
            root,
            function,
            FiberCreationContext::new(
                RuntimeFiberInstanceId::from_allocated(std::num::NonZeroU64::MIN),
                generation,
                budget_quantum,
                crate::runtime_id::RuntimePresentationBankId::Root,
            ),
        )
    }

    pub(crate) fn for_function_in_context(
        program: &AwbcProgram,
        root: AwbcFiberRoot,
        function: AwbcFunctionId,
        creation: FiberCreationContext,
    ) -> Result<Self, FiberStateError> {
        if matches!(root, AwbcFiberRoot::Task(_)) {
            return Err(FiberStateError::InvalidFrame);
        }
        let mut fiber = Self::allocate_function_frame(program, root, function, creation)?;
        let signature = program
            .functions
            .get(function.index())
            .and_then(|row| program.signatures.get(row.signature.index()))
            .ok_or(FiberStateError::InvalidFrame)?;
        // Empty input packets can be bound at construction. Argument-bearing
        // frames remain staged until their caller supplies the checked packet.
        if signature.params.is_empty() {
            fiber.frames[0].bind_positional_arguments(program, &[])?;
        }
        Ok(fiber)
    }

    fn allocate_function_frame(
        program: &AwbcProgram,
        root: AwbcFiberRoot,
        function: AwbcFunctionId,
        creation: FiberCreationContext,
    ) -> Result<Self, FiberStateError> {
        let FiberCreationContext {
            instance,
            generation,
            budget_quantum,
            presentation_bank,
        } = creation;
        if root == AwbcFiberRoot::Empty
            || root
                .validate_root_frame(program, Some(function))?
                .is_some_and(|expected| expected != function)
        {
            return Err(FiberStateError::InvalidFrame);
        }
        let function_record = program
            .functions
            .get(function.index())
            .ok_or(FiberStateError::UnknownFunction(function.0))?;
        let mut next_frame_instance = RuntimeIdCursor::initial();
        let frame_instance = RuntimeFrameInstanceId::from_allocated(
            next_frame_instance.take_next(RuntimeIdNamespace::FrameInstance)?,
        );
        let frame = FiberFrame::new(frame_instance, program, function, None)?;
        Ok(Self {
            instance,
            next_frame_instance,
            presentation_bank,
            generation,
            root,
            cursor: FiberCursor {
                function,
                block: function_record.entry_block,
                instruction_offset: 0,
            },
            frames: vec![frame],
            status: FiberStatus::Running,
            suspension: None,
            terminal: None,
            pending_flow_transfer: None,
            return_summary: None,
            budget: FiberBudget {
                remaining: budget_quantum,
                quantum: budget_quantum,
            },
            line_cursor: 0,
            streams: program
                .stream_plans
                .iter()
                .enumerate()
                .filter_map(|(index, _)| u32::try_from(index).ok())
                .map(|index| FiberStreamState {
                    plan: AwbcStreamPlanId(index),
                    queue: Vec::new(),
                    closed: false,
                    emitted_count: 0,
                })
                .collect(),
        })
    }

    /// Moves already-admitted positional owners into a frame sealed by a
    /// borrowed preflight. No type checks or other fallible work remains after
    /// the caller transfers `args`.
    pub(crate) fn for_function_with_arguments_prepared(
        program: &AwbcProgram,
        root: AwbcFiberRoot,
        args: Vec<RuntimeValue>,
        prepared: PreparedFunctionInputBinding,
        creation: FiberCreationContext,
    ) -> Self {
        prepared.prepare_fiber(program, root, creation).commit(args)
    }

    /// Creates an internal callback fiber from a fully preflighted zero-arg
    /// callable. All fallible program, body, capture, signature, and frame
    /// checks are performed by `validate_runtime_callable_activation` before
    /// the callback is removed from its owning dialogue.
    pub(crate) fn for_callable_callback_prepared(
        program: &AwbcProgram,
        callable: RuntimeCallableValue,
        prepared: PreparedCallableCallbackActivation,
        creation: FiberCreationContext,
    ) -> Self {
        let PreparedCallableCallbackActivation {
            function,
            input_layout,
            proof,
        } = prepared;
        let invocation = callable.commit_zero_arg_invocation(proof);
        debug_assert!(matches!(
            invocation.body,
            crate::value::RuntimeCallableBodyReference::Awbc(actual)
                if actual == function
        ));
        debug_assert_eq!(
            invocation.captures.len() + invocation.arguments.len(),
            program.signatures[program.functions[function.index()].signature.index()]
                .params
                .len(),
            "the prepared callback projects the complete body input ABI",
        );
        let mut values = invocation.captures;
        values.extend(invocation.arguments);
        let mut fiber = Self::for_function_with_arguments_prepared(
            program,
            AwbcFiberRoot::Function(function),
            values,
            input_layout,
            creation,
        );
        fiber.frames[0].input_order = std::sync::Arc::new(invocation.input_order);
        fiber
    }

    /// Transactionally binds checked Flow parameter coordinates to the active
    /// Flow frame. This is the sole external Flow ABI path and never resolves
    /// diagnostic parameter names.
    pub(super) fn bind_flow_parameter_coordinates(
        &mut self,
        program: &AwbcProgram,
        bindings: Vec<RuntimeFlowParameterBinding>,
    ) -> Result<(), FiberStateError> {
        let frame = self.active_frame()?;
        let function = program
            .functions
            .get(frame.function.index())
            .ok_or(FiberStateError::UnknownFunction(frame.function.0))?;
        self.bind_active_flow_parameter_coordinates(program, function.signature, bindings)
    }

    /// Transactionally binds arguments to the active function frame.
    pub fn bind_function_arguments(
        &mut self,
        program: &AwbcProgram,
        bindings: &[RuntimeBinding],
    ) -> Result<(), FiberStateError> {
        let frame = self.active_frame()?;
        let function = program
            .functions
            .get(frame.function.index())
            .ok_or(FiberStateError::UnknownFunction(frame.function.0))?;
        self.bind_active_frame_arguments(program, function.signature, bindings)
    }

    #[cfg(test)]
    /// Transactionally binds positional values to the active function frame.
    ///
    /// This crate-private path is the exact ABI for sealed internal function
    /// activation. It does not resolve parameter names or construct named
    /// bindings; the active frame owns the signature/layout validation and
    /// commits its cloned register vector only after every value is accepted.
    pub(crate) fn bind_function_argument_values(
        &mut self,
        program: &AwbcProgram,
        values: &[RuntimeValue],
    ) -> Result<(), FiberStateError> {
        self.active_frame_mut()?
            .bind_positional_arguments(program, values)
    }

    /// Move-only counterpart used when an external custody packet transfers
    /// affine arguments into this frame. Validation completes before the
    /// register vector is replaced, and no second committed value carrier is
    /// created.
    pub(crate) fn bind_function_argument_values_owned(
        &mut self,
        program: &AwbcProgram,
        values: Vec<RuntimeValue>,
    ) -> Result<(), FiberStateError> {
        self.active_frame_mut()?
            .bind_positional_arguments_owned(program, values)
    }

    /// Atomically removes current parameter storage in sealed positional order,
    /// retaining vacancies and partial owners for the custody reducer.
    pub(crate) fn take_function_argument_storage(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<Vec<RuntimePlaceStorage<RuntimeValue>>, FiberStateError> {
        self.active_frame_mut()?
            .take_positional_argument_storage(program)
    }

    /// Borrows the current function's positional argument slots in the exact
    /// order used by `take_function_argument_storage`, including partial cells.
    pub(crate) fn function_argument_storage<'a>(
        &'a self,
        program: &AwbcProgram,
    ) -> Result<Vec<&'a RuntimePlaceStorage<RuntimeValue>>, FiberStateError> {
        self.active_frame()?.positional_argument_storage(program)
    }

    fn bind_active_frame_arguments(
        &mut self,
        program: &AwbcProgram,
        signature_id: AwbcSignatureId,
        bindings: &[RuntimeBinding],
    ) -> Result<(), FiberStateError> {
        let frame = self.active_frame()?;
        let signature = program
            .signatures
            .get(signature_id.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let layout = program
            .frame_layouts
            .get(frame.layout.index())
            .ok_or(FiberStateError::UnknownFrameLayout(frame.layout.0))?;
        let parameters = layout
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.role == AwbcFrameSlotRole::Parameter)
            .collect::<Vec<_>>();
        if parameters.len() != signature.params.len() {
            return Err(FiberStateError::InvalidFrame);
        }
        if bindings.len() != parameters.len() {
            return Err(FiberStateError::ArgumentCount {
                expected: parameters.len(),
                actual: bindings.len(),
            });
        }

        let parameter_names = parameters
            .iter()
            .map(|(_, slot)| {
                slot.name
                    .and_then(|name| program.strings.get(name.index()).map(String::as_str))
            })
            .collect::<Vec<_>>();
        let named = bindings.iter().any(|binding| {
            parameter_names
                .iter()
                .flatten()
                .any(|name| *name == binding.name)
        });
        let mut assignments = Vec::with_capacity(bindings.len());
        if named {
            let mut used = std::collections::BTreeSet::new();
            for binding in bindings {
                if !used.insert(binding.name.as_str()) {
                    return Err(FiberStateError::DuplicateArgument {
                        name: binding.name.clone(),
                    });
                }
                let Some(position) = parameter_names
                    .iter()
                    .position(|name| name.is_some_and(|name| name == binding.name))
                else {
                    return Err(FiberStateError::UnknownArgument {
                        name: binding.name.clone(),
                    });
                };
                assignments.push((position, &binding.value, binding.name.as_str()));
            }
            assignments.sort_unstable_by_key(|(position, _, _)| *position);
        } else {
            assignments.extend(bindings.iter().enumerate().map(|(position, binding)| {
                let name = parameter_names[position].unwrap_or(binding.name.as_str());
                (position, &binding.value, name)
            }));
        }

        let mut argument_values = vec![None; parameters.len()];
        for &(position, value, _) in &assignments {
            let (register, slot) = parameters[position];
            let expected = signature.params[position];
            if slot.ty != expected {
                return Err(FiberStateError::InvalidFrame);
            }
            argument_values[position] = Some((register, value));
        }
        let references = argument_values
            .iter()
            .map(|value| {
                value
                    .as_ref()
                    .map(|(_, value)| *value)
                    .expect("all ABI inputs assigned")
            })
            .collect::<Vec<_>>();
        let type_instantiation = frame.instantiate_arguments(program, &references)?;
        for (position, value, name) in assignments {
            let expected = signature.params[position];
            if !FiberFrame::value_matches_instantiation(
                program,
                type_instantiation.as_ref(),
                value,
                expected,
            ) {
                return Err(FiberStateError::ArgumentType {
                    name: name.to_owned(),
                    expected: runtime_type_label(program, expected),
                    actual: runtime_value_type_label(value),
                });
            }
        }
        super::vm::validate_function_input_ownership_values(program, frame.function, &references)
            .map_err(|error| FiberStateError::InvalidFunctionInputOwnership {
            reason: error.to_string(),
        })?;
        for (position, value) in references.iter().enumerate() {
            if !value.ownership().permits_copy() {
                return Err(FiberStateError::ArgumentNotCopyable { position });
            }
        }
        let mut register_values = frame.registers.clone();
        for (register, value) in argument_values.into_iter().flatten() {
            register_values[register] = value.clone().into();
        }
        let frame = self.active_frame_mut()?;
        frame.registers = register_values;
        frame.type_instantiation = type_instantiation.map(std::sync::Arc::new);
        Ok(())
    }

    fn bind_active_flow_parameter_coordinates(
        &mut self,
        program: &AwbcProgram,
        signature_id: AwbcSignatureId,
        bindings: Vec<RuntimeFlowParameterBinding>,
    ) -> Result<(), FiberStateError> {
        let frame = self.active_frame()?;
        let signature = program
            .signatures
            .get(signature_id.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let function = program
            .functions
            .get(frame.function.index())
            .ok_or(FiberStateError::UnknownFunction(frame.function.0))?;
        if function.signature != signature_id || function.frame_layout != frame.layout {
            return Err(FiberStateError::InvalidFrame);
        }
        let layout = program
            .frame_layouts
            .get(frame.layout.index())
            .ok_or(FiberStateError::UnknownFrameLayout(frame.layout.0))?;
        if frame.registers.len() != layout.slots.len() {
            return Err(FiberStateError::InvalidFrame);
        }
        if bindings.len() != signature.params.len() {
            return Err(FiberStateError::ArgumentCount {
                expected: signature.params.len(),
                actual: bindings.len(),
            });
        }

        let mut values = vec![None; signature.params.len()];
        for binding in bindings {
            let position =
                binding
                    .parameter
                    .index()
                    .map_err(|_| FiberStateError::UnknownFlowParameter {
                        parameter: binding.parameter,
                    })?;
            let Some(value) = values.get_mut(position) else {
                return Err(FiberStateError::UnknownFlowParameter {
                    parameter: binding.parameter,
                });
            };
            if value.replace(binding.value).is_some() {
                return Err(FiberStateError::DuplicateFlowParameter {
                    parameter: binding.parameter,
                });
            }
        }
        let values = values
            .into_iter()
            .map(|value| {
                value.expect("distinct in-range coordinates fill the exact argument count")
            })
            .collect::<Vec<_>>();
        self.bind_function_argument_values_owned(program, values)
    }

    pub fn checkpoint(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> Result<FiberCheckpoint, FiberStateError> {
        let state = AwbcFiberStateSnapshot::from_live(self, admission)?;
        Ok(FiberCheckpoint {
            state: Box::new(state),
            owner: admission
                .program_owner()
                .ok_or(FiberStateError::InvalidFrame)?
                .clone(),
            task_source: admission.task_source().cloned(),
        })
    }

    pub fn restore(
        &mut self,
        checkpoint: FiberCheckpoint,
        program: &crate::awbc::product_step::AwbcProductProgram,
    ) -> Result<(), FiberStateError> {
        let owner = RuntimeProgramOwner::Awbc(program.program_arc());
        if !checkpoint.owner.same_program(&owner)
            || checkpoint
                .task_source
                .as_ref()
                .is_some_and(|source| program.original_task_source() != Some(source))
        {
            return Err(FiberStateError::CheckpointProgramOwner);
        }
        let candidate = program.restore_fiber_snapshot(*checkpoint.state)?;
        *self = candidate;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn replace_from_snapshot(
        &mut self,
        snapshot: AwbcFiberStateSnapshot,
        owner: &RuntimeProgramOwner,
    ) -> Result<(), FiberStateError> {
        let candidate = snapshot.into_live_for_program(owner)?;
        *self = candidate;
        Ok(())
    }

    pub fn validate_for_program(&self, program: &AwbcProgram) -> Result<(), FiberStateError> {
        let mut resources = crate::entry::schema::value_encoding::ValueResourceAdmission::live(
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        self.validate_structure(program.resume_validation(), &mut resources)?;
        if let Some(pending) = &self.pending_flow_transfer {
            pending.validate_retained(program.resume_validation(), &mut resources)?;
        }
        if self.root == AwbcFiberRoot::Empty {
            return Ok(());
        }
        for (index, frame) in self.frames.iter().enumerate() {
            validate_frame(
                program,
                frame,
                self.frame_resume_cursor(index)?,
                &mut resources,
                &format!("frames[{index}]"),
            )?;
            if let Some(point) = &frame.return_to {
                if let Some(pending) = point.continuation.pending_packet() {
                    pending
                        .validate_borrowed_program_inputs(
                            crate::program_types::RuntimeProgramTypes::Awbc(program),
                            &mut resources,
                        )
                        .map_err(|error| FiberStateError::Snapshot(error.into()))?;
                }
                point.continuation.validate_context_inputs(
                    &FiberReturnContext {
                        program,
                        caller: index
                            .checked_sub(1)
                            .map(|index| self.frames[index].function),
                        binding: index
                            .checked_sub(1)
                            .and_then(|index| self.frames[index].type_instantiation.as_deref()),
                        returning_function: frame.function,
                        cursor: point.cursor,
                        destination: point.destination,
                    },
                    &mut resources,
                    RuntimeValue::view,
                )?;
            }
        }
        if let Some(terminal) = &self.terminal {
            terminal.validate_summary(
                Some(crate::program_types::RuntimeProgramTypes::Awbc(program)),
                self.return_summary.as_deref(),
                RuntimeValue::view,
            )?;
        }
        if let Some(suspension) = &self.suspension {
            if self.status != FiberStatus::Suspended {
                return Err(FiberStateError::InvalidStatus {
                    actual: self.status,
                    expected: FiberStatus::Suspended,
                });
            }
            suspension.validate_inputs(
                &self
                    .active_frame()?
                    .value_context(program.resume_validation())?,
                self.cursor,
                &mut resources,
                RuntimeValue::view,
                crate::value::RuntimeOpaqueValue::view,
                crate::task::RuntimeNeedHandle::view,
            )?;
        }
        if let Some(terminal) = &self.terminal {
            let context = self
                .frames
                .first()
                .map(|frame| frame.value_context(program.resume_validation()))
                .transpose()?;
            terminal.validate_inputs(
                program,
                self.root,
                context.as_ref(),
                self.frames.len(),
                &mut resources,
                RuntimeValue::view,
            )?;
        }
        FiberStreamState::validate_inventory(
            program,
            self.root,
            &self.streams,
            &mut resources,
            RuntimeValue::view,
        )?;
        Ok(())
    }

    pub fn active_frame_mut(&mut self) -> Result<&mut FiberFrame, FiberStateError> {
        self.frames.last_mut().ok_or(FiberStateError::MissingFrame)
    }

    /// Starts or resumes the formatter staged at the current instruction.
    /// The instruction itself remains the authority for operand order and ABI.
    pub(crate) fn begin_format_content(
        &mut self,
        program: &AwbcProgram,
        context: &RuntimeFormatContext,
    ) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        let site = self.cursor;
        let operand_count = format_operand_count_at_site(program, site)?;
        let frame = self.active_frame_mut()?;
        if frame.function != site.function {
            return Err(FiberStateError::InvalidFrame);
        }
        if let Some(state) = &frame.format {
            if state.storage.site != site {
                return Err(FiberStateError::InvalidFrame);
            }
            return validate_format_state(program, frame, state);
        }
        frame.format = Some(FiberFormatState {
            storage: FormatStaging::new(site, context, operand_count)?,
        });
        Ok(())
    }

    pub(crate) fn format_content_state(&self) -> Result<&FiberFormatState, FiberStateError> {
        let state = self
            .active_frame()?
            .format
            .as_ref()
            .ok_or(FiberStateError::InvalidFrame)?;
        if state.storage.site != self.cursor {
            return Err(FiberStateError::InvalidFrame);
        }
        Ok(state)
    }

    /// Takes a fully evaluated formatter after the VM has built its Content.
    pub(crate) fn take_completed_format_content(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<FiberFormatState, FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        let site = self.cursor;
        let count = format_operand_count_at_site(program, site)?;
        let frame = self.active_frame()?;
        let state = frame.format.as_ref().ok_or(FiberStateError::InvalidFrame)?;
        validate_format_state(program, frame, state)?;
        if state.storage.site != site || state.storage.next_operand != count {
            return Err(FiberStateError::InvalidFrame);
        }
        self.active_frame_mut()?
            .format
            .take()
            .ok_or(FiberStateError::InvalidFrame)
    }

    /// Converts an evaluation failure into the next formatter operand, or
    /// records a recoverable project DisplayText method failure. Other error
    /// categories never call this boundary.
    /// Any frame carrying a cleanup/defer is left untouched for its VM owner.
    pub(crate) fn recover_format_operand(
        &mut self,
        program: &AwbcProgram,
        reason: String,
    ) -> Result<bool, FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        let direct = self
            .frames
            .iter()
            .enumerate()
            .rev()
            .find_map(
                |(index, frame)| match frame.return_to.as_ref()?.continuation {
                    FiberReturnContinuation::FormatOperand { site, ordinal } => {
                        Some((index, site, Some(ordinal)))
                    }
                    FiberReturnContinuation::FormatDisplay { site } => Some((index, site, None)),
                    _ => None,
                },
            );
        if let Some((child_index, site, operand_ordinal)) = direct {
            let child = &self.frames[child_index];
            let caller = self
                .frames
                .get(child_index - 1)
                .ok_or(FiberStateError::InvalidFrame)?;
            validate_return_point(
                program,
                caller,
                child.function,
                child
                    .return_to
                    .as_ref()
                    .ok_or(FiberStateError::InvalidFrame)?,
            )?;
            if self.frames[child_index..]
                .iter()
                .any(FiberFrame::has_pending_cleanup)
            {
                return Ok(false);
            }
            FormatStaging::<RuntimeValue>::validate_failure_message(&reason)?;
            self.frames.truncate(child_index);
            self.cursor = site;
            let state = self
                .active_frame_mut()?
                .format
                .as_mut()
                .ok_or(FiberStateError::InvalidFrame)?;
            if state.storage.first_recoverable.is_none() {
                state.storage.first_recoverable = Some(reason);
            }
            if let Some(ordinal) = operand_ordinal {
                state.storage.next_operand = ordinal + 1;
            }
            return Ok(true);
        }

        self.recover_format_attempt_operand(program, reason)
    }

    pub fn safe_point(
        &self,
        resume: Option<AwbcResumePointId>,
    ) -> Result<FiberSafePoint, FiberStateError> {
        let frame = self.active_frame()?;
        Ok(FiberSafePoint {
            generation: self.generation,
            cursor: self.cursor,
            frame_layout: frame.layout,
            resume,
        })
    }

    /// Commits one externally handled yielding instruction after confirming
    /// that the observed cursor is still the fiber's exact running position.
    ///
    /// All validation, including the checked cursor advance, happens before
    /// the fiber is mutated. A stale observation, invalid running state, or
    /// offset overflow therefore leaves the fiber unchanged.
    pub fn commit_yielded_instruction(
        &mut self,
        observed_cursor: FiberCursor,
    ) -> Result<(), FiberStateError> {
        let prepared = self.validate_yielded_instruction(observed_cursor)?;
        self.commit_yielded_instruction_prepared(prepared);
        Ok(())
    }

    pub(crate) fn validate_yielded_instruction(
        &self,
        observed_cursor: FiberCursor,
    ) -> Result<PreparedYieldedInstruction, FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        let active_frame = self.active_frame()?;
        let current_cursor = self.cursor;
        if current_cursor != observed_cursor {
            return Err(FiberStateError::StaleCursor {
                observed: observed_cursor,
                current: current_cursor,
            });
        }
        if active_frame.function != current_cursor.function {
            return Err(FiberStateError::InvalidFrame);
        }
        let next_offset = current_cursor.instruction_offset.checked_add(1).ok_or(
            FiberStateError::InstructionOffsetOverflow {
                cursor: current_cursor,
            },
        )?;
        Ok(PreparedYieldedInstruction {
            fiber: self.instance,
            frame: active_frame.instance,
            cursor: current_cursor,
            next_offset,
        })
    }

    pub(crate) fn commit_yielded_instruction_prepared(
        &mut self,
        prepared: PreparedYieldedInstruction,
    ) {
        assert_eq!(self.instance, prepared.fiber);
        assert_eq!(self.cursor, prepared.cursor);
        let frame = self
            .active_frame()
            .expect("prepared yielded instruction retains its active frame");
        assert_eq!(frame.instance, prepared.frame);
        self.cursor.instruction_offset = prepared.next_offset;
    }

    pub(crate) fn validate_yielded_register_write(
        &self,
        observed_cursor: FiberCursor,
        register: AwbcRegisterId,
    ) -> Result<PreparedYieldedRegisterWrite, FiberStateError> {
        let instruction = self.validate_yielded_instruction(observed_cursor)?;
        let frame = self.active_frame()?;
        let slot =
            frame
                .registers
                .get(register.index())
                .ok_or(FiberStateError::RegisterOutOfBounds {
                    register: register.0,
                    layout: frame.layout.0,
                })?;
        if !slot.is_vacant() {
            return Err(FiberStateError::RegisterAlreadyInitialized {
                register: register.0,
                layout: frame.layout.0,
            });
        }
        Ok(PreparedYieldedRegisterWrite {
            instruction,
            register,
        })
    }

    pub(crate) fn commit_yielded_register_write_prepared(
        &mut self,
        prepared: PreparedYieldedRegisterWrite,
        value: RuntimeValue,
    ) {
        assert_eq!(self.instance, prepared.instruction.fiber);
        assert_eq!(self.cursor, prepared.instruction.cursor);
        let frame = self
            .active_frame_mut()
            .expect("prepared yielded register write retains its active frame");
        assert_eq!(frame.instance, prepared.instruction.frame);
        let slot = frame
            .registers
            .get_mut(prepared.register.index())
            .expect("prepared yielded register write retains its destination");
        assert!(
            slot.is_vacant(),
            "prepared destination register remains vacant"
        );
        *slot = value.into();
        self.cursor.instruction_offset = prepared.instruction.next_offset;
    }

    pub(crate) fn inspect_yielded_operand_restore(
        &self,
        program: &AwbcProgram,
        observed_cursor: FiberCursor,
        operands: &[(AwbcRegisterId, &RuntimeValue)],
    ) -> Result<PreparedYieldedOperandRestore, FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        if self.cursor != observed_cursor {
            return Err(FiberStateError::StaleCursor {
                observed: observed_cursor,
                current: self.cursor,
            });
        }
        let frame = self.active_frame()?;
        if frame.function != observed_cursor.function {
            return Err(FiberStateError::InvalidFrame);
        }
        let expected_registers = match instruction_at_site(program, observed_cursor)? {
            AwbcInstruction::ExecuteLineOperation {
                operation, args, ..
            } => match program.line_operations.get(operation.index()) {
                Some(super::schema::AwbcLineOperation::ActorLook { .. }) => {
                    args.get(1..).ok_or(FiberStateError::InvalidFrame)?.to_vec()
                }
                Some(_) => args.clone(),
                None => return Err(FiberStateError::InvalidFrame),
            },
            AwbcInstruction::RegisterDefer { captures, .. } => captures.clone(),
            AwbcInstruction::CommitDialogueResult { source } => vec![*source],
            _ => return Err(FiberStateError::InvalidFrame),
        };
        if expected_registers.len() != operands.len()
            || expected_registers
                .iter()
                .zip(operands)
                .any(|(expected, (actual, _))| expected != actual)
        {
            return Err(FiberStateError::InvalidFrame);
        }

        let layout = program
            .frame_layouts
            .get(frame.layout.index())
            .ok_or(FiberStateError::UnknownFrameLayout(frame.layout.0))?;
        let mut seen = BTreeSet::new();
        let mut types = Vec::with_capacity(operands.len());
        for (register, value) in operands {
            if !seen.insert(*register) {
                return Err(FiberStateError::InvalidFrame);
            }
            let live_slot = frame.registers.get(register.index()).ok_or(
                FiberStateError::RegisterOutOfBounds {
                    register: register.0,
                    layout: frame.layout.0,
                },
            )?;
            if !live_slot.is_vacant() {
                return Err(FiberStateError::RegisterAlreadyInitialized {
                    register: register.0,
                    layout: frame.layout.0,
                });
            }
            let layout_slot =
                layout
                    .slots
                    .get(register.index())
                    .ok_or(FiberStateError::RegisterOutOfBounds {
                        register: register.0,
                        layout: frame.layout.0,
                    })?;
            if !frame.value_matches_type(program, value, layout_slot.ty) {
                return Err(FiberStateError::InvalidRuntimeValue {
                    path: format!("yielded operand register {}", register.0),
                    reason: "value does not match the sealed register type".to_owned(),
                });
            }
            types.push(layout_slot.ty);
        }

        Ok(PreparedYieldedOperandRestore {
            fiber: self.instance,
            frame: frame.instance,
            cursor: observed_cursor,
            registers: expected_registers.into_boxed_slice(),
            types: types.into_boxed_slice(),
        })
    }

    pub(crate) fn restore_yielded_operands_prepared(
        &mut self,
        program: &AwbcProgram,
        prepared: PreparedYieldedOperandRestore,
        operands: Vec<(AwbcRegisterId, RuntimeValue)>,
    ) {
        assert_eq!(self.instance, prepared.fiber);
        assert_eq!(self.cursor, prepared.cursor);
        let frame = self
            .active_frame_mut()
            .expect("prepared operand restore retains its active frame");
        assert_eq!(frame.instance, prepared.frame);
        assert_eq!(operands.len(), prepared.registers.len());
        assert_eq!(operands.len(), prepared.types.len());
        for (((register, value), expected_register), expected_type) in operands
            .into_iter()
            .zip(prepared.registers.iter().copied())
            .zip(prepared.types.iter().copied())
        {
            assert_eq!(register, expected_register);
            assert!(frame.value_matches_type(program, &value, expected_type));
            let slot = frame
                .registers
                .get_mut(register.index())
                .expect("prepared operand restore retains its source register");
            assert!(slot.is_vacant(), "prepared source register remains vacant");
            *slot = value.into();
        }
    }

    pub fn consume_budget(&mut self, units: u64) -> bool {
        if units > self.budget.remaining {
            return false;
        }
        self.budget.remaining -= units;
        true
    }

    pub fn replenish_budget(&mut self) {
        self.budget.remaining = self.budget.quantum;
    }

    pub fn suspend(&mut self, suspension: FiberSuspension) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        self.status = FiberStatus::Suspended;
        self.suspension = Some(suspension);
        Ok(())
    }

    /// Applies a verified resume point after the host/VM has materialized results.
    pub fn resume_at(
        &mut self,
        program: &AwbcProgram,
        resume: AwbcResumePointId,
    ) -> Result<(), FiberStateError> {
        let prepared = self.validate_resume_at(program, resume)?;
        self.resume_at_prepared(prepared);
        Ok(())
    }

    /// Validates a declared resume point without changing the suspended fiber.
    pub(crate) fn validate_resume_at(
        &self,
        program: &AwbcProgram,
        resume: AwbcResumePointId,
    ) -> Result<PreparedFiberResume, FiberStateError> {
        self.require_status(FiberStatus::Suspended)?;
        if self
            .suspension
            .as_ref()
            .and_then(FiberSuspension::declared_resume)
            != Some(resume)
        {
            return Err(FiberStateError::InvalidFrame);
        }
        let point = program
            .resume_points
            .get(resume.index())
            .ok_or(FiberStateError::UnknownResumePoint(resume.0))?;
        let frame = self.active_frame()?;
        if point.function != frame.function {
            return Err(FiberStateError::ResumeFunctionMismatch {
                resume: resume.0,
                actual: point.function.0,
                expected: frame.function.0,
            });
        }
        if point.frame_layout != frame.layout {
            return Err(FiberStateError::ResumeLayoutMismatch {
                resume: resume.0,
                actual: point.frame_layout.0,
                expected: frame.layout.0,
            });
        }
        Ok(PreparedFiberResume {
            fiber: self.instance,
            frame: frame.instance,
            current_cursor: self.cursor,
            resume,
            target: FiberCursor {
                function: point.function,
                block: point.block,
                instruction_offset: 0,
            },
        })
    }

    /// Commits a resume point already validated against this exact dynamic
    /// fiber/frame state. No data-dependent failure remains after ownership
    /// moves into the resumed frame.
    pub(crate) fn resume_at_prepared(&mut self, prepared: PreparedFiberResume) {
        assert_eq!(self.instance, prepared.fiber);
        assert_eq!(self.cursor, prepared.current_cursor);
        assert!(matches!(self.status, FiberStatus::Suspended));
        assert_eq!(
            self.suspension
                .as_ref()
                .and_then(FiberSuspension::declared_resume),
            Some(prepared.resume)
        );
        assert_eq!(
            self.active_frame()
                .expect("prepared resume retains its frame")
                .instance,
            prepared.frame
        );
        self.cursor = prepared.target;
        self.status = FiberStatus::Running;
        self.suspension = None;
    }

    /// Selects the verified Progress continuation retained by an Await
    /// suspension, then resumes through the ordinary declared-point path.
    pub fn resume_await_observer_at(
        &mut self,
        program: &AwbcProgram,
        resume: AwbcResumePointId,
    ) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Suspended)?;
        let suspension = self
            .suspension
            .as_ref()
            .ok_or(FiberStateError::InvalidFrame)?;
        let FiberSuspensionReason::Await {
            observer: Some(observer),
            ..
        } = &suspension.reason
        else {
            return Err(FiberStateError::InvalidFrame);
        };
        if observer.resume != resume {
            return Err(FiberStateError::InvalidFrame);
        }
        if !matches!(
            self.active_frame()?.register(observer.destination),
            Ok(RuntimeValue::Progress(_))
        ) {
            return Err(FiberStateError::InvalidRuntimeValue {
                path: "suspension.await.observer.destination".to_owned(),
                reason: "Await observer resume requires its published Progress value".to_owned(),
            });
        }
        suspension.validate_state(program, self)?;

        let previous_resume = suspension.resume;
        self.suspension
            .as_mut()
            .expect("validated suspension exists")
            .resume = FiberResumeTarget::Declared(resume);
        let prepared = match self.validate_resume_at(program, resume) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.suspension
                    .as_mut()
                    .expect("validated suspension exists")
                    .resume = previous_resume;
                return Err(error);
            }
        };
        let reason = std::mem::replace(
            &mut self
                .suspension
                .as_mut()
                .expect("validated suspension exists")
                .reason,
            FiberSuspensionReason::BudgetYield,
        );
        let FiberSuspensionReason::Await {
            target: FiberAwaitTarget::Need { need, handle, .. },
            ..
        } = reason
        else {
            unreachable!("validated observer suspension owns a Need")
        };
        self.resume_at_prepared(prepared);
        let frame = self
            .active_frame_mut()
            .expect("prepared resume retains its frame");
        let slot = frame
            .registers
            .get_mut(handle.index())
            .expect("validated Await handle register exists");
        assert!(
            slot.is_vacant(),
            "validated Await handle register stays vacant"
        );
        *slot = RuntimeValue::NeedHandle(need).into();
        Ok(())
    }

    /// Advances an existing Duration suspension once at runtime-step ingress.
    /// Zero elapsed time preserves it; completion resumes the exact instruction
    /// after the authenticated Wait without evaluating its operands again.
    pub fn advance_duration_wait(
        &mut self,
        program: &AwbcProgram,
        elapsed: crate::time::LogicalDuration,
    ) -> Result<(), FiberStateError> {
        let Some(suspension) = self.suspension.as_ref() else {
            return Ok(());
        };
        let FiberSuspensionReason::DurationWait(wait) = &suspension.reason else {
            return Ok(());
        };
        self.require_status(FiberStatus::Suspended)?;
        if self.active_frame()?.function != self.cursor.function {
            return Err(FiberStateError::InvalidFrame);
        }
        let next = suspension.duration_wait_resume(program, self.cursor)?;
        if let Some(wait) = wait.advance(elapsed) {
            self.suspension
                .as_mut()
                .expect("validated suspension")
                .reason = FiberSuspensionReason::DurationWait(wait);
        } else {
            self.cursor = next;
            self.status = FiberStatus::Running;
            self.suspension = None;
        }
        Ok(())
    }

    /// Resumes a budget yield at its declared or exact preemption target.
    pub(crate) fn resume_action_receive(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Suspended)?;
        let suspension = self
            .suspension
            .as_ref()
            .ok_or(FiberStateError::InvalidFrame)?;
        if !matches!(
            suspension.reason,
            FiberSuspensionReason::ActionReceive { .. }
        ) || suspension.resume != FiberResumeTarget::Exact(self.cursor)
            || !matches!(
                instruction_at_site(program, self.cursor)?,
                super::schema::AwbcInstruction::ReceiveAction { .. }
            )
        {
            return Err(FiberStateError::InvalidFrame);
        }
        self.status = FiberStatus::Running;
        self.suspension = None;
        Ok(())
    }

    pub fn resume_budget_yield(&mut self, program: &AwbcProgram) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Suspended)?;
        let suspension = self
            .suspension
            .as_ref()
            .ok_or(FiberStateError::InvalidFrame)?;
        if suspension.reason != FiberSuspensionReason::BudgetYield {
            return Err(FiberStateError::InvalidFrame);
        }
        match suspension.resume {
            FiberResumeTarget::Declared(resume) => self.resume_at(program, resume),
            FiberResumeTarget::Exact(cursor) => {
                validate_cursor(program, cursor)?;
                if self.active_frame()?.function != cursor.function {
                    return Err(FiberStateError::InvalidFrame);
                }
                self.cursor = cursor;
                self.status = FiberStatus::Running;
                self.suspension = None;
                Ok(())
            }
        }
    }

    pub fn push_call_frame(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: AwbcResumePointId,
        destination: Option<AwbcRegisterId>,
    ) -> Result<(), FiberStateError> {
        self.push_call_frame_with_args(program, function, return_to, destination, &[])
    }

    pub fn push_call_frame_with_args(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: AwbcResumePointId,
        destination: Option<AwbcRegisterId>,
        args: &[RuntimeValue],
    ) -> Result<(), FiberStateError> {
        let caller = self.active_frame()?;
        let point = validate_resume_point(program, caller, return_to)?;
        self.push_call_frame_at(
            program,
            function,
            FiberReturnPoint::ordinary(
                FiberCursor {
                    function: point.function,
                    block: point.block,
                    instruction_offset: 0,
                },
                destination,
            ),
            args,
        )
    }

    /// Pushes a call frame by transferring its already evaluated arguments.
    ///
    /// Unlike the borrowed compatibility path, this does not clone captured
    /// affine values into the callee frame.
    pub fn push_call_frame_with_owned_args(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: AwbcResumePointId,
        destination: Option<AwbcRegisterId>,
        args: Vec<RuntimeValue>,
    ) -> Result<(), FiberStateError> {
        let caller = self.active_frame()?;
        let point = validate_resume_point(program, caller, return_to)?;
        self.push_call_frame_at_owned(
            program,
            function,
            FiberReturnPoint::ordinary(
                FiberCursor {
                    function: point.function,
                    block: point.block,
                    instruction_offset: 0,
                },
                destination,
            ),
            args,
        )
    }

    /// Pushes a function frame with an exact caller continuation.
    ///
    /// The continuation and all positional arguments are validated before the
    /// live fiber is mutated, so malformed function values cannot leave a
    /// partially entered frame behind.
    pub fn push_call_frame_at(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: FiberReturnPoint,
        args: &[RuntimeValue],
    ) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        match return_to.continuation {
            FiberReturnContinuation::FormatOperand { .. } if self.cursor != return_to.cursor => {
                return Err(FiberStateError::InvalidFrame);
            }
            FiberReturnContinuation::FormatDisplay { site }
                if self.cursor != site || return_to.cursor != site =>
            {
                return Err(FiberStateError::InvalidFrame);
            }
            FiberReturnContinuation::InstructionCall { site } if self.cursor != site => {
                return Err(FiberStateError::InvalidFrame);
            }
            FiberReturnContinuation::ContextCallbackDefault { site, .. }
            | FiberReturnContinuation::ContextCallbackInvoke { site, .. }
                if self.cursor != site || return_to.cursor != site =>
            {
                return Err(FiberStateError::InvalidFrame);
            }
            _ => {}
        }
        validate_return_point(program, self.active_frame()?, function, &return_to)?;
        let function_record = program
            .functions
            .get(function.index())
            .ok_or(FiberStateError::UnknownFunction(function.0))?;
        let mut next_frame_instance = self.next_frame_instance;
        let frame_instance = RuntimeFrameInstanceId::from_allocated(
            next_frame_instance.take_next(RuntimeIdNamespace::FrameInstance)?,
        );
        let mut frame = FiberFrame::new(frame_instance, program, function, Some(return_to))?;
        frame.bind_positional_arguments(program, args)?;
        self.next_frame_instance = next_frame_instance;
        self.frames.push(frame);
        self.cursor = FiberCursor {
            function,
            block: function_record.entry_block,
            instruction_offset: 0,
        };
        Ok(())
    }

    /// Pushes a function frame with owned positional arguments.
    pub(crate) fn push_call_frame_at_owned(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: FiberReturnPoint,
        args: Vec<RuntimeValue>,
    ) -> Result<(), FiberStateError> {
        let order = crate::value::RuntimeInputOrder::for_arity(args.len())?;
        self.push_call_frame_at_owned_ordered(program, function, return_to, args, order)
    }

    /// Transfers the original callable packet into its actual execution frame.
    pub(crate) fn push_callable_invocation(
        &mut self,
        program: &AwbcProgram,
        invocation: crate::value::RuntimeCallableInvocation,
        return_to: FiberReturnPoint,
    ) -> Result<(), FiberStateError> {
        let crate::value::RuntimeCallableBodyReference::Awbc(function) = invocation.body else {
            return Err(FiberStateError::InvalidFrame);
        };
        invocation
            .input_order
            .validate_arity(invocation.captures.len() + invocation.arguments.len())?;
        let mut values = invocation.captures;
        values.extend(invocation.arguments);
        self.push_call_frame_at_owned_ordered(
            program,
            function,
            return_to,
            values,
            invocation.input_order,
        )
    }

    fn push_call_frame_at_owned_ordered(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: FiberReturnPoint,
        args: Vec<RuntimeValue>,
        input_order: crate::value::RuntimeInputOrder,
    ) -> Result<(), FiberStateError> {
        input_order.validate_arity(args.len())?;
        self.require_status(FiberStatus::Running)?;
        match return_to.continuation {
            FiberReturnContinuation::FormatOperand { .. } if self.cursor != return_to.cursor => {
                return Err(FiberStateError::InvalidFrame);
            }
            FiberReturnContinuation::FormatDisplay { site }
                if self.cursor != site || return_to.cursor != site =>
            {
                return Err(FiberStateError::InvalidFrame);
            }
            FiberReturnContinuation::InstructionCall { site } if self.cursor != site => {
                return Err(FiberStateError::InvalidFrame);
            }
            FiberReturnContinuation::ContextCallbackDefault { site, .. }
            | FiberReturnContinuation::ContextCallbackInvoke { site, .. }
                if self.cursor != site || return_to.cursor != site =>
            {
                return Err(FiberStateError::InvalidFrame);
            }
            _ => {}
        }
        validate_return_point(program, self.active_frame()?, function, &return_to)?;
        let function_record = program
            .functions
            .get(function.index())
            .ok_or(FiberStateError::UnknownFunction(function.0))?;
        let mut next_frame_instance = self.next_frame_instance;
        let frame_instance = RuntimeFrameInstanceId::from_allocated(
            next_frame_instance.take_next(RuntimeIdNamespace::FrameInstance)?,
        );
        let mut frame = FiberFrame::new(frame_instance, program, function, Some(return_to))?;
        frame.input_order = std::sync::Arc::new(input_order);
        frame.bind_positional_arguments_owned(program, args)?;
        self.next_frame_instance = next_frame_instance;
        self.frames.push(frame);
        self.cursor = FiberCursor {
            function,
            block: function_record.entry_block,
            instruction_offset: 0,
        };
        Ok(())
    }

    #[cfg(test)]
    /// Enters a callee with an explicit typed return continuation. ProjectCall
    /// stages use this single frame-owned union so default/target values remain
    /// part of the persisted call boundary rather than a parallel side table.
    pub(crate) fn push_call_frame_with_continuation(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: FiberReturnPoint,
        args: &[RuntimeValue],
    ) -> Result<(), FiberStateError> {
        self.push_call_frame_at(program, function, return_to, args)
    }

    /// Enters a callee while transferring its arguments into the new frame.
    pub(crate) fn push_call_frame_with_owned_continuation(
        &mut self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: FiberReturnPoint,
        args: Vec<RuntimeValue>,
    ) -> Result<(), FiberStateError> {
        self.push_call_frame_at_owned(program, function, return_to, args)
    }

    /// Replaces the call stack while transferring already evaluated Flow
    /// arguments into the actual next root frame, after complete admission.
    pub(crate) fn prepare_root_replacement(
        &self,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        args: &[&RuntimeValue],
    ) -> Result<PreparedFiberRootReplacement, FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        let input = validate_function_argument_value_refs(program, function, args)?;
        let mut next_frame_instance = self.next_frame_instance;
        let frame_instance = RuntimeFrameInstanceId::from_allocated(
            next_frame_instance.take_next(RuntimeIdNamespace::FrameInstance)?,
        );
        let mut frame = FiberFrame::new(frame_instance, program, function, None)?;
        frame.type_instantiation = input.type_instantiation.map(std::sync::Arc::new);
        Ok(PreparedFiberRootReplacement {
            owner: self.instance,
            frame,
            next_frame_instance,
            parameters: input.parameter_registers,
        })
    }

    pub fn pop_call_frame(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<Option<FiberReturnPoint>, FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        let frame = self.frames.last().ok_or(FiberStateError::MissingFrame)?;
        let Some(return_to) = frame.return_to.as_ref() else {
            return Ok(None);
        };
        let returning_function = frame.function;
        let caller = self
            .frames
            .get(self.frames.len().saturating_sub(2))
            .ok_or(FiberStateError::MissingFrame)?;
        validate_return_point(program, caller, returning_function, return_to)?;
        let popped = self.frames.pop().ok_or(FiberStateError::MissingFrame)?;
        let return_to = popped.return_to.ok_or(FiberStateError::InvalidFrame)?;
        self.cursor = return_to.cursor;
        Ok(Some(return_to))
    }

    /// Completes either a nested call or the root function.
    ///
    /// Shape and destination checks happen before the callee frame is removed so
    /// an invalid compiled/VM return cannot partially mutate the fiber.
    pub fn finish_return(
        &mut self,
        program: &AwbcProgram,
        value: Option<RuntimeValue>,
    ) -> Result<bool, FiberStateError> {
        self.finish_return_with_continuation(program, value)
            .map(|(return_to, _)| return_to.is_none())
    }

    /// Completes a return and moves any continuation payload to the VM caller.
    /// The returned value is present only for project/context continuations
    /// whose completion logic lives outside the fiber.
    pub(crate) fn finish_return_with_continuation(
        &mut self,
        program: &AwbcProgram,
        value: Option<RuntimeValue>,
    ) -> Result<(Option<FiberReturnPoint>, Option<RuntimeValue>), FiberStateError> {
        let prepared = self.prepare_return(program, value.as_ref())?;
        self.finish_return_prepared(program, value, prepared)
    }

    pub(crate) fn prepare_return(
        &self,
        program: &AwbcProgram,
        value: Option<&RuntimeValue>,
    ) -> Result<PreparedFiberReturn, FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        if self.frames.len() == 1 {
            let frame = self.active_frame()?;
            let signature = program
                .functions
                .get(frame.function.index())
                .and_then(|function| program.signatures.get(function.signature.index()))
                .ok_or(FiberStateError::InvalidFrame)?;
            if let Some(value) = value
                && !signature
                    .result
                    .is_some_and(|expected| frame.value_matches_type(program, value, expected))
            {
                return Err(FiberStateError::ReturnValueMismatch);
            }
            return Ok(PreparedFiberReturn {
                frame: frame.instance,
                implicit_unit: false,
                receiver_update: None,
            });
        }
        let returning_frame = self.frames.last().ok_or(FiberStateError::MissingFrame)?;
        let return_to = returning_frame
            .return_to
            .as_ref()
            .ok_or(FiberStateError::InvalidFrame)?;
        let caller_frame = self
            .frames
            .get(self.frames.len() - 2)
            .ok_or(FiberStateError::MissingFrame)?;
        validate_return_point(program, caller_frame, returning_frame.function, return_to)?;
        let returning_function = program
            .functions
            .get(returning_frame.function.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let signature = program
            .signatures
            .get(returning_function.signature.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let return_value = match (signature.result, value) {
            (Some(expected), Some(value))
                if returning_frame.value_matches_type(program, value, expected) =>
            {
                Some(value)
            }
            (Some(expected), None)
                if returning_function.kind == AwbcFunctionKind::Flow
                    && returning_function
                        .semantic_role
                        .allows_implicit_unit_completion()
                    && returning_frame.value_matches_type(
                        program,
                        &RuntimeValue::Unit,
                        expected,
                    ) =>
            {
                Some(&RuntimeValue::Unit)
            }
            (None, None) if return_to.destination.is_some() => Some(&RuntimeValue::Unit),
            (None, None) => None,
            _ => return Err(FiberStateError::ReturnValueMismatch),
        };
        if matches!(
            &return_to.continuation,
            FiberReturnContinuation::FormatOperand { .. }
                | FiberReturnContinuation::FormatDisplay { .. }
        ) && return_value.is_none()
        {
            return Err(FiberStateError::ReturnValueMismatch);
        }
        if let (Some(destination), Some(value)) = (return_to.destination, return_value) {
            if destination.index() >= caller_frame.registers.len() {
                return Err(FiberStateError::RegisterOutOfBounds {
                    register: destination.0,
                    layout: caller_frame.layout.0,
                });
            }
            let destination_type = program
                .frame_layouts
                .get(caller_frame.layout.index())
                .and_then(|layout| layout.slots.get(destination.index()))
                .map(|slot| slot.ty)
                .ok_or(FiberStateError::InvalidFrame)?;
            if !caller_frame.value_matches_type(program, value, destination_type) {
                return Err(FiberStateError::ReturnValueMismatch);
            }
        }
        let receiver_update = instruction_call_receiver_update(
            program,
            caller_frame,
            returning_frame,
            &return_to.continuation,
        )?;
        Ok(PreparedFiberReturn {
            frame: returning_frame.instance,
            implicit_unit: value.is_none() && return_value.is_some(),
            receiver_update,
        })
    }

    pub(crate) fn finish_return_prepared(
        &mut self,
        program: &AwbcProgram,
        value: Option<RuntimeValue>,
        prepared: PreparedFiberReturn,
    ) -> Result<(Option<FiberReturnPoint>, Option<RuntimeValue>), FiberStateError> {
        assert_eq!(self.active_frame()?.instance, prepared.frame);
        if self.frames.len() == 1 {
            self.clear_exited_frame_storage(program)?;
            self.mark_returned(value)?;
            return Ok((None, None));
        }
        let return_value = value.or_else(|| prepared.implicit_unit.then_some(RuntimeValue::Unit));
        let receiver_update = prepared
            .receiver_update
            .map(|(destination, source)| {
                self.active_frame_mut()?
                    .take_register(source)
                    .map(|value| (destination, value))
            })
            .transpose()?;
        let popped = self
            .pop_call_frame(program)?
            .ok_or(FiberStateError::InvalidFrame)?;
        let external = matches!(
            &popped.continuation,
            FiberReturnContinuation::ProjectCallDefault { .. }
                | FiberReturnContinuation::ProjectCallTarget { .. }
                | FiberReturnContinuation::ApplyGroupDefault { .. }
                | FiberReturnContinuation::ContextCallbackDefault { .. }
                | FiberReturnContinuation::ContextCallbackInvoke { .. }
        );
        let format_operand_ordinal = match &popped.continuation {
            FiberReturnContinuation::FormatOperand { ordinal, .. } => Some(*ordinal),
            _ => None,
        };
        if let Some(ordinal) = format_operand_ordinal {
            let state = self
                .active_frame_mut()?
                .format
                .as_mut()
                .ok_or(FiberStateError::InvalidFrame)?;
            state.storage.values[ordinal] = return_value;
            state.storage.next_operand = ordinal + 1;
            return Ok((Some(popped), None));
        }
        if let Some((destination, value)) = receiver_update {
            self.active_frame_mut()?.set_register(destination, value)?;
        }
        if external {
            return Ok((Some(popped), return_value));
        }
        if let (Some(destination), Some(value)) = (popped.destination, return_value) {
            self.active_frame_mut()?.set_register(destination, value)?;
        }
        Ok((Some(popped), None))
    }

    /// Retire root storage while keeping the moved Line captures owned by
    /// their positional return slots until the line transaction receives them.
    pub(super) fn clear_exited_frame_storage(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<(), FiberStateError> {
        use crate::plan::{RuntimeFunctionCaptureMode, RuntimeFunctionInputTransfer};

        let frame = self.active_frame_mut()?;
        let function = program
            .functions
            .get(frame.function.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let returned_captures = if function.kind == AwbcFunctionKind::LineTask
            && function.input_ownership.iter().any(|input| {
                input.transfer
                    == RuntimeFunctionInputTransfer::Transferred(RuntimeFunctionCaptureMode::Move)
            }) {
            frame
                .validated_positional_argument_registers(program)?
                .into_iter()
                .zip(&function.input_ownership)
                .filter_map(|(register, input)| {
                    (input.transfer
                        == RuntimeFunctionInputTransfer::Transferred(
                            RuntimeFunctionCaptureMode::Move,
                        ))
                    .then_some(register.index())
                })
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        for (index, register) in frame.registers.iter_mut().enumerate() {
            if !returned_captures.contains(&index) {
                *register = Default::default();
            }
        }
        frame.format = None;
        frame.format_attempts.clear();
        frame.flow_registry.clear();
        Ok(())
    }

    pub fn mark_returned(&mut self, value: Option<RuntimeValue>) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        self.discard_format_attempts();
        self.status = FiberStatus::Returned;
        self.suspension = None;
        self.return_summary = value.as_ref().map(crate::value::runtime_value_label);
        self.terminal = Some(FiberTerminalValue::Returned(value));
        Ok(())
    }

    pub fn mark_dialogue_result_selected(
        &mut self,
        value: RuntimeValue,
    ) -> Result<(), FiberStateError> {
        self.require_status(FiberStatus::Running)?;
        self.discard_format_attempts();
        self.status = FiberStatus::Returned;
        self.suspension = None;
        self.return_summary = None;
        self.terminal = Some(FiberTerminalValue::DialogueResultSelected(value));
        Ok(())
    }

    pub(super) fn mark_cancelled(&mut self) {
        self.discard_format_attempts();
        self.status = FiberStatus::Cancelled;
        self.suspension = None;
        self.return_summary = None;
        self.terminal = Some(FiberTerminalValue::Cancelled);
    }

    /// Retires an empty terminal callee so unwind can reach the caller's
    /// lexical scopes. This never resumes the caller's code or binds a result.
    pub(super) fn retire_exiting_callee(&mut self) -> Result<(), FiberStateError> {
        let callee = self.active_frame()?;
        if (!self.status.is_terminal() && self.pending_flow_transfer.is_none())
            || self.frames.len() < 2
            || !callee.scopes.is_empty()
            || !callee.root_cleanups.is_empty()
            || !callee.root_deferred.is_empty()
        {
            return Err(FiberStateError::InvalidFrame);
        }
        let resume = callee
            .return_to
            .as_ref()
            .ok_or(FiberStateError::InvalidFrame)?
            .cursor;
        self.frames.pop();
        self.cursor = resume;
        Ok(())
    }

    /// Promote the first cleanup failure during a terminal exit or pending
    /// transfer. A pre-existing trap remains the cause of that exit.
    pub(super) fn record_terminal_defer_failure(&mut self, trap: FiberTrap) -> Option<FiberTrap> {
        assert!(self.status.is_terminal() || self.pending_flow_transfer.is_some());
        if self.status == FiberStatus::Trapped {
            return None;
        }
        self.status = FiberStatus::Trapped;
        self.return_summary = None;
        self.terminal = Some(FiberTerminalValue::Trapped(trap.clone()));
        Some(trap)
    }

    pub fn mark_trapped(&mut self, trap: FiberTrap) {
        if matches!(
            self.status,
            FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Trapped
        ) {
            return;
        }
        self.discard_format_attempts();
        self.status = FiberStatus::Trapped;
        self.suspension = None;
        self.return_summary = None;
        self.terminal = Some(FiberTerminalValue::Trapped(trap));
    }

    /// Admits every cleanup and its original lexical/source inventory before
    /// any unwind or terminal transition detaches values from the fiber.
    pub(super) fn validate_cleanup_inputs(
        &self,
        program: &AwbcProgram,
    ) -> Result<(), FiberStateError> {
        let mut resources = crate::entry::schema::value_encoding::ValueResourceAdmission::live(
            crate::entry::RuntimeSchemaLimits::engine_default(),
        );
        resources
            .work()
            .collection(self.frames.len())
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        for frame in self.retained_frames() {
            validate_frame_layout(
                program,
                frame.function,
                frame.layout,
                frame.type_instantiation.as_deref(),
                frame.registers.len(),
                &frame.input_order,
                &resources.work(),
            )?;
        }
        for frame in self.retained_frames() {
            frame
                .value_context(program.resume_validation())?
                .validate_scopes(
                    &frame.root_cleanups,
                    &frame.root_deferred,
                    &frame.scopes,
                    &mut resources,
                    RuntimeValue::view,
                    None,
                )?;
        }
        Ok(())
    }
    /// Checks whole-stack custody before a goto moves its target or arguments.
    pub(super) fn validate_unwind_cleanup_inputs(
        &self,
        program: &AwbcProgram,
    ) -> Result<(), FiberStateError> {
        if self.frames.iter().any(FiberFrame::has_presentation_scopes) {
            return Err(FiberStateError::Snapshot(
                crate::presentation::RuntimePresentationError::MissingLedger.into(),
            ));
        }
        self.validate_cleanup_inputs(program)
    }

    /// Detaches all registered cleanups in whole-stack unwind order.
    /// Frames unwind from callee to caller, lexical scopes before root cleanups.
    /// Removing entries here prevents a later terminal signal from repeating them.
    pub(super) fn take_unwind_cleanups(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<Vec<FiberCleanupDispatch>, FiberStateError> {
        self.validate_unwind_cleanup_inputs(program)?;
        let mut cleanups = Vec::new();
        for frame in self.frames.iter_mut().rev() {
            for scope in frame.scopes.iter_mut().rev() {
                while let Some(cleanup) = scope.cleanups.pop() {
                    cleanups.push(cleanup.into_dispatch_admitted(program));
                }
            }
            while let Some(cleanup) = frame.root_cleanups.pop() {
                cleanups.push(cleanup.into_dispatch_admitted(program));
            }
        }
        Ok(cleanups)
    }

    /// Checks return/selection custody without moving the result register.
    pub(super) fn validate_active_frame_cleanup_inputs(
        &self,
        program: &AwbcProgram,
    ) -> Result<(), FiberStateError> {
        if self.active_frame()?.has_presentation_scopes() {
            return Err(FiberStateError::Snapshot(
                crate::presentation::RuntimePresentationError::MissingLedger.into(),
            ));
        }
        self.validate_cleanup_inputs(program)
    }

    pub(super) fn take_active_frame_cleanups(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<Vec<FiberCleanupDispatch>, FiberStateError> {
        self.validate_active_frame_cleanup_inputs(program)?;
        let frame = self.active_frame_mut()?;
        let mut cleanups = Vec::new();
        for scope in frame.scopes.iter_mut().rev() {
            while let Some(cleanup) = scope.cleanups.pop() {
                cleanups.push(cleanup.into_dispatch_admitted(program));
            }
        }
        while let Some(cleanup) = frame.root_cleanups.pop() {
            cleanups.push(cleanup.into_dispatch_admitted(program));
        }
        Ok(cleanups)
    }

    fn require_status(&self, expected: FiberStatus) -> Result<(), FiberStateError> {
        if self.status == expected {
            Ok(())
        } else {
            Err(FiberStateError::InvalidStatus {
                actual: self.status,
                expected,
            })
        }
    }
}

fn validate_cursor(program: &AwbcProgram, cursor: FiberCursor) -> Result<(), FiberStateError> {
    let function = program
        .functions
        .get(cursor.function.index())
        .ok_or(FiberStateError::UnknownFunction(cursor.function.0))?;
    if !function_owns_block(function, cursor.block) {
        return Err(FiberStateError::InvalidFrame);
    }
    let block = program
        .blocks
        .get(cursor.block.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    if block.owner != cursor.function || cursor.instruction_offset > block.instructions.len {
        return Err(FiberStateError::InvalidFrame);
    }
    Ok(())
}

pub(super) fn instruction_at_site(
    program: &AwbcProgram,
    site: FiberCursor,
) -> Result<&AwbcInstruction, FiberStateError> {
    validate_cursor(program, site)?;
    let block = &program.blocks[site.block.index()];
    if site.instruction_offset >= block.instructions.len {
        return Err(FiberStateError::InvalidFrame);
    }
    let instruction = block
        .instructions
        .start
        .checked_add(site.instruction_offset)
        .and_then(|index| program.instructions.get(index as usize))
        .ok_or(FiberStateError::InvalidFrame)?;
    Ok(instruction)
}

fn format_operands_at_site(
    program: &AwbcProgram,
    site: FiberCursor,
) -> Result<&[super::schema::AwbcFormatOperand], FiberStateError> {
    let AwbcInstruction::FormatContent { operands, .. } = instruction_at_site(program, site)?
    else {
        return Err(FiberStateError::InvalidFrame);
    };
    Ok(operands)
}

fn format_operand_count_at_site(
    program: &AwbcProgram,
    site: FiberCursor,
) -> Result<usize, FiberStateError> {
    if let Some((_, operands)) = format::format_attempt_operands_at_site(program, site)? {
        Ok(operands.len())
    } else {
        Ok(format_operands_at_site(program, site)?.len())
    }
}

fn format_operand_type_at_site(
    program: &AwbcProgram,
    site: FiberCursor,
    ordinal: usize,
) -> Result<AwbcTypeId, FiberStateError> {
    if let Some((_, operands)) = format::format_attempt_operands_at_site(program, site)? {
        return operands
            .get(ordinal)
            .map(|operand| operand.ty)
            .ok_or(FiberStateError::InvalidFrame);
    }
    let operand = format_operands_at_site(program, site)?
        .get(ordinal)
        .ok_or(FiberStateError::InvalidFrame)?;
    program
        .functions
        .get(operand.function.index())
        .and_then(|function| program.signatures.get(function.signature.index()))
        .and_then(|signature| signature.result)
        .ok_or(FiberStateError::InvalidFrame)
}

fn format_project_method_at_site(
    program: &AwbcProgram,
    site: FiberCursor,
) -> Result<Option<(&super::schema::AwbcTraitMethod, AwbcRegisterId, AwbcTypeId)>, FiberStateError>
{
    let AwbcInstruction::FormatContent {
        project_method,
        project_result,
        ..
    } = instruction_at_site(program, site)?
    else {
        return Err(FiberStateError::InvalidFrame);
    };
    match (project_method, project_result) {
        (None, None) => Ok(None),
        (Some(method), Some(result)) => {
            let method = program
                .trait_methods
                .get(method.index())
                .ok_or(FiberStateError::InvalidFrame)?;
            let function = program
                .functions
                .get(method.function.index())
                .ok_or(FiberStateError::InvalidFrame)?;
            let signature = program
                .signatures
                .get(function.signature.index())
                .ok_or(FiberStateError::InvalidFrame)?;
            let result_type = signature.result.ok_or(FiberStateError::InvalidFrame)?;
            Ok(Some((method, *result, result_type)))
        }
        _ => Err(FiberStateError::InvalidFrame),
    }
}

fn validate_format_state<V: RuntimeStoredValue, B, R, G>(
    program: &AwbcProgram,
    frame: &FiberFrame<V, B, R, G>,
    state: &FiberFormatState<V>,
) -> Result<(), FiberStateError>
where
    B: std::borrow::Borrow<crate::program_types::RuntimeFunctionEffectInstantiation>,
{
    let context = frame.value_context(program.resume_validation())?;
    let limits = crate::entry::RuntimeSchemaLimits::engine_default();
    let mut resources = V::resource_admission(limits);
    state.validate_inputs(&context, &mut resources, V::borrowed_view)
}

fn scope_has_pending_cleanup(scope: &FiberScope) -> bool {
    scope.presentation_scope.is_some()
        || !scope.cleanups.is_empty()
        || !scope.deferred.defers.is_empty()
        || !scope.deferred.defer_releasing.is_empty()
        || scope.deferred.defer_inflight.is_some()
        || scope.deferred.defer_exit.is_some()
        || scope.deferred.defer_failure.is_some()
}

/// Resolves the original frame inventory and declaration binding for live
/// validation, snapshot capture and inert restore before metadata is copied.
fn validate_frame_layout<'program>(
    program: &'program AwbcProgram,
    function: AwbcFunctionId,
    layout: AwbcFrameLayoutId,
    instantiation: Option<&crate::program_types::RuntimeFunctionEffectInstantiation>,
    register_count: usize,
    input_order: &crate::value::RuntimeInputOrder,
    work: &crate::entry::schema::value_budget::ValidationWork,
) -> Result<&'program super::schema::AwbcFrameLayout, FiberStateError> {
    work.clone()
        .charge(0)
        .map_err(|error| FiberStateError::InvalidRuntimeValue {
            path: "frame".to_owned(),
            reason: error.to_string(),
        })?;
    let function = program
        .functions
        .get(function.index())
        .ok_or(FiberStateError::UnknownFunction(function.0))?;
    if function.frame_layout != layout {
        return Err(FiberStateError::InvalidFrame);
    }
    let signature = program
        .signatures
        .get(function.signature.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    input_order.validate_arity(signature.params.len())?;
    match (function.type_context, instantiation) {
        (None, None) => {}
        (Some(context), Some(binding))
            if program
                .runtime_types
                .get(context.owner_type().index())
                .is_some_and(|row| row.semantic_identity() == binding.context())
                && binding.is_valid_with_work(program, work) => {}
        _ => return Err(FiberStateError::InvalidFrame),
    }
    let layout = program
        .frame_layouts
        .get(layout.index())
        .ok_or(FiberStateError::UnknownFrameLayout(layout.0))?;
    if register_count != layout.slots.len() {
        return Err(FiberStateError::InvalidFrame);
    }
    Ok(layout)
}

fn validate_frame(
    program: &AwbcProgram,
    frame: &FiberFrame,
    cursor: FiberCursor,
    resources: &mut crate::entry::schema::value_encoding::ValueResourceAdmission,
    path: &str,
) -> Result<(), FiberStateError> {
    validate_frame_layout(
        program,
        frame.function,
        frame.layout,
        frame.type_instantiation.as_deref(),
        frame.registers.len(),
        &frame.input_order,
        &resources.work(),
    )?;
    let context = frame.value_context(program.resume_validation())?;
    let copy_proofs = context.code.copy_proofs_at(cursor).map_err(|error| {
        FiberStateError::Snapshot(
            crate::value::AwbcRuntimeValueSnapshotError::ResumeOwnership(Box::new(error)),
        )
    })?;
    context
        .validate_registers(&copy_proofs, resources, RuntimeValue::view, path, None)
        .map_err(|error| FiberStateError::InvalidRuntimeValue {
            path: path.to_owned(),
            reason: error.to_string(),
        })?;
    context.validate_formats(
        frame.format.as_ref(),
        &frame.format_attempts,
        resources,
        RuntimeValue::view,
    )?;
    context.validate_scopes(
        &frame.root_cleanups,
        &frame.root_deferred,
        &frame.scopes,
        resources,
        RuntimeValue::view,
        None,
    )?;
    Ok(())
}

fn validate_place_storage_at(
    program: &AwbcProgram,
    instantiation: Option<&crate::program_types::RuntimeFunctionEffectInstantiation>,
    storage: &RuntimePlaceStorage<RuntimeValue>,
    expected: AwbcTypeId,
    path: String,
    depth: usize,
) -> Result<(), FiberStateError> {
    if depth > crate::value::MAX_RUNTIME_VALUE_NESTING_DEPTH
        || !storage.matches_program_type(
            crate::program_types::RuntimeProgramValueType::Awbc {
                program,
                ty: expected,
            },
            instantiation,
        )
    {
        return Err(FiberStateError::InvalidRuntimeValue {
            path,
            reason: "place does not match the frame's instantiated type and record schema".into(),
        });
    }
    for (ordinal, value) in storage.values().enumerate() {
        validate_runtime_value_at(program, value, None, format!("{path}.values[{ordinal}]"))?;
    }
    Ok(())
}

fn validate_runtime_value_at(
    program: &AwbcProgram,
    value: &RuntimeValue,
    expected: Option<AwbcTypeId>,
    path: String,
) -> Result<(), FiberStateError> {
    if let Some(expected) = expected
        && !runtime_value_matches_type(program, value, expected, 0)
    {
        return Err(FiberStateError::InvalidRuntimeValue {
            path,
            reason: format!(
                "expected {}, received {}",
                runtime_type_label(program, expected),
                runtime_value_type_label(value)
            ),
        });
    }
    validate_nested_runtime_value(program, value, 0).map_err(|error| {
        FiberStateError::InvalidRuntimeValue {
            path,
            reason: error.to_string(),
        }
    })
}

fn validate_nested_runtime_value(
    program: &AwbcProgram,
    value: &RuntimeValue,
    depth: usize,
) -> Result<(), FiberStateError> {
    if depth > crate::value::MAX_RUNTIME_VALUE_NESTING_DEPTH {
        return Err(FiberStateError::InvalidRuntimeCallable {
            reason: format!(
                "runtime value nesting exceeds {} levels",
                crate::value::MAX_RUNTIME_VALUE_NESTING_DEPTH
            ),
        });
    }
    match value {
        RuntimeValue::Callable(callable) => validate_runtime_callable(program, callable, depth),
        RuntimeValue::Tuple(items) => items
            .iter()
            .try_for_each(|item| validate_nested_runtime_value(program, item, depth + 1)),
        RuntimeValue::Seq(sequence) => validate_nested_runtime_sequence(program, sequence, depth),
        RuntimeValue::Record(fields) => fields
            .iter()
            .try_for_each(|field| validate_nested_runtime_value(program, field.value(), depth + 1)),
        RuntimeValue::NominalRecord(record) => record
            .fields()
            .iter()
            .try_for_each(|field| validate_nested_runtime_value(program, field, depth + 1)),
        RuntimeValue::Opaque(value) => {
            validate_nested_runtime_value(program, value.payload(), depth + 1)
        }
        RuntimeValue::PresentationResource(value) => {
            validate_nested_runtime_value(program, value.body(), depth + 1)
        }
        // Reduction is a typed producer-owned carrier, but AWBC has not yet
        // admitted a runtime type that retains its owner and generic state
        // projection. Reject it at the durable fiber boundary instead of
        // accepting it through Dynamic and losing that authority on restore.
        RuntimeValue::Reduction(_) => {
            Err(FiberStateError::UnsupportedSnapshotValue { kind: "Reduction" })
        }
        RuntimeValue::Agent(value) => {
            if depth.saturating_add(value.structural_nesting_depth())
                > crate::value::MAX_RUNTIME_VALUE_NESTING_DEPTH
            {
                return Err(FiberStateError::InvalidRuntimeCallable {
                    reason: format!(
                        "runtime value nesting exceeds {} levels",
                        crate::value::MAX_RUNTIME_VALUE_NESTING_DEPTH
                    ),
                });
            }
            value
                .nested_runtime_values_with_depth()
                .into_iter()
                .try_for_each(|(offset, value)| {
                    validate_nested_runtime_value(program, value, depth.saturating_add(offset))
                })
        }
        RuntimeValue::Iterator(RuntimeIterator::Values { items, .. }) => items
            .iter()
            .try_for_each(|item| validate_nested_runtime_value(program, item, depth + 1)),
        RuntimeValue::Iterator(RuntimeIterator::Witness(witness)) => {
            if !matches!(witness.owner(), crate::task::RuntimeProgramOwner::Awbc(owner) if std::ptr::eq(owner.as_ref(), program))
            {
                return Err(FiberStateError::InvalidRuntimeCallable {
                    reason: "iterator witness belongs to another program".to_owned(),
                });
            }
            validate_nested_runtime_value(program, witness.state(), depth + 1)
        }
        RuntimeValue::Variant(variant) => variant.payload().map_or(Ok(()), |payload| {
            validate_nested_runtime_value(program, payload, depth + 1)
        }),
        RuntimeValue::Unit
        | RuntimeValue::Bool(_)
        | RuntimeValue::Int(_)
        | RuntimeValue::UInt(_)
        | RuntimeValue::F16(_)
        | RuntimeValue::BF16(_)
        | RuntimeValue::F128(_)
        | RuntimeValue::F32(_)
        | RuntimeValue::F64(_)
        | RuntimeValue::DenseNumeric(_)
        | RuntimeValue::String(_)
        | RuntimeValue::Color(_)
        | RuntimeValue::NeedHandle(_)
        | RuntimeValue::Char(_)
        | RuntimeValue::Duration(_)
        | RuntimeValue::Progress(_)
        | RuntimeValue::Range(_)
        | RuntimeValue::Iterator(RuntimeIterator::Range(_))
        | RuntimeValue::EntityRef(_) => Ok(()),
    }
}

fn validate_runtime_callable(
    program: &AwbcProgram,
    callable: &RuntimeCallableValue,
    depth: usize,
) -> Result<(), FiberStateError> {
    if !matches!(
        callable.owner(),
        RuntimeProgramOwner::Awbc(owner) if std::ptr::eq(owner.as_ref(), program)
    ) {
        return Err(FiberStateError::InvalidRuntimeCallable {
            reason: "callable is leased to a different AWBC program".to_owned(),
        });
    }
    callable
        .validate_retained()
        .map_err(|error| FiberStateError::InvalidRuntimeCallable {
            reason: error.to_string(),
        })?;
    let definition = program
        .callable_states
        .get(callable.state().index())
        .ok_or_else(|| FiberStateError::InvalidRuntimeCallable {
            reason: format!("callable state {} is absent", callable.state()),
        })?;
    for (position, (retained, value)) in definition
        .retained
        .iter()
        .zip(callable.retained())
        .enumerate()
    {
        if !runtime_value_matches_type(program, value, retained.ty, depth + 1) {
            return Err(FiberStateError::InvalidRuntimeCallable {
                reason: format!(
                    "callable retained value {position} has type {} instead of {}",
                    runtime_value_type_label(value),
                    runtime_type_label(program, retained.ty)
                ),
            });
        }
        validate_nested_runtime_value(program, value, depth + 1)?;
    }
    Ok(())
}

fn validate_nested_runtime_sequence(
    program: &AwbcProgram,
    sequence: &RuntimeSeq,
    depth: usize,
) -> Result<(), FiberStateError> {
    match sequence {
        RuntimeSeq::Values(items) => items
            .iter()
            .try_for_each(|item| validate_nested_runtime_value(program, item, depth + 1)),
        RuntimeSeq::TupleColumns(columns) => columns
            .columns()
            .iter()
            .try_for_each(|column| validate_nested_runtime_sequence(program, column, depth + 1)),
        RuntimeSeq::RecordColumns(records) => records.fields().iter().try_for_each(|field| {
            validate_nested_runtime_sequence(program, field.values(), depth + 1)
        }),
        RuntimeSeq::Dense(_) => Ok(()),
    }
}

/// Preflights one zero-argument callback without moving or copying its capture
/// values. The resulting proof is consumed only after every callback in the
/// enclosing Product event batch has passed validation.
pub(crate) fn validate_runtime_callable_activation(
    program: &AwbcProgram,
    callable: &RuntimeCallableValue,
) -> Result<PreparedCallableCallbackActivation, FiberStateError> {
    validate_runtime_callable(program, callable, 0)?;
    let proof = callable.inspect_zero_arg_invocation().map_err(|error| {
        FiberStateError::InvalidRuntimeCallable {
            reason: error.to_string(),
        }
    })?;
    let crate::value::RuntimeCallableBodyReference::Awbc(function) = proof.body() else {
        return Err(FiberStateError::InvalidRuntimeCallable {
            reason: "callback callable must invoke one AWBC function body".to_owned(),
        });
    };
    let abi = program
        .inspect_dialogue_callback(callable.state())
        .map_err(|error| FiberStateError::InvalidRuntimeCallable {
            reason: error.to_string(),
        })?;
    if abi.function() != function {
        return Err(FiberStateError::InvalidRuntimeCallable {
            reason: "dialogue callback invocation body disagrees with its proof".to_owned(),
        });
    }
    let signature = abi.signature();
    let mut input_values = Vec::with_capacity(abi.input_count());
    for (position, (retained, expected)) in abi.positions().zip(&signature.params).enumerate() {
        let value = callable.retained().get(retained).ok_or_else(|| {
            FiberStateError::InvalidRuntimeCallable {
                reason: "dialogue callback capture projection is out of range".to_owned(),
            }
        })?;
        if !super::vm::runtime_value_view_matches_type(program, value.view(), *expected, 0) {
            return Err(FiberStateError::InvalidRuntimeCallable {
                reason: format!(
                    "dialogue callback capture {position} does not match its function parameter"
                ),
            });
        }
        input_values.push(value);
    }
    let input_layout = validate_function_argument_value_refs(program, function, &input_values)?;
    Ok(PreparedCallableCallbackActivation {
        function,
        input_layout,
        proof,
    })
}

/// Borrowed preflight for any positional function activation. The returned
/// slot proof may be reused only with the exact owner packet that the caller
/// kept untouched while validation ran.
pub(crate) fn validate_function_argument_values(
    program: &AwbcProgram,
    function: AwbcFunctionId,
    values: &[RuntimeValue],
) -> Result<PreparedFunctionInputBinding, FiberStateError> {
    let references = values.iter().collect::<Vec<_>>();
    validate_function_argument_value_refs(program, function, &references)
}

pub(crate) fn validate_function_argument_value_refs(
    program: &AwbcProgram,
    function: AwbcFunctionId,
    values: &[&RuntimeValue],
) -> Result<PreparedFunctionInputBinding, FiberStateError> {
    validate_function_argument_value_refs_in(
        program,
        function,
        values,
        FunctionInputInstantiation::Infer,
    )
}

pub(crate) fn validate_program_task_argument_refs(
    program: &AwbcProgram,
    task: crate::awbc::schema::AwbcTaskPlanId,
    values: &[&RuntimeValue],
    binding: Option<&crate::program_types::RuntimeFunctionEffectInstantiation>,
    work: &crate::entry::schema::value_budget::ValidationWork,
) -> Result<PreparedFunctionInputBinding, FiberStateError> {
    let row = program
        .task_plans
        .get(task.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    let crate::awbc::schema::AwbcTaskPlanExecution::Program(body) = &row.execution else {
        return Err(FiberStateError::InvalidFrame);
    };
    validate_function_argument_value_refs_in(
        program,
        body.kernel,
        values,
        FunctionInputInstantiation::ProgramBody { binding, work },
    )
}

enum FunctionInputInstantiation<'a> {
    Infer,
    ProgramBody {
        binding: Option<&'a crate::program_types::RuntimeFunctionEffectInstantiation>,
        work: &'a crate::entry::schema::value_budget::ValidationWork,
    },
}

fn validate_function_argument_value_refs_in(
    program: &AwbcProgram,
    function: AwbcFunctionId,
    values: &[&RuntimeValue],
    context: FunctionInputInstantiation<'_>,
) -> Result<PreparedFunctionInputBinding, FiberStateError> {
    let function_record = program
        .functions
        .get(function.index())
        .ok_or(FiberStateError::UnknownFunction(function.0))?;
    let signature = program
        .signatures
        .get(function_record.signature.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    let layout = program
        .frame_layouts
        .get(function_record.frame_layout.index())
        .ok_or(FiberStateError::UnknownFrameLayout(
            function_record.frame_layout.0,
        ))?;
    let parameter_registers = layout
        .slots
        .iter()
        .enumerate()
        .filter_map(|(register, slot)| {
            (slot.role == AwbcFrameSlotRole::Parameter)
                .then(|| u32::try_from(register).ok().map(AwbcRegisterId))
                .flatten()
        })
        .collect::<Vec<_>>();
    if parameter_registers.len() != signature.params.len() || values.len() != signature.params.len()
    {
        return Err(FiberStateError::ArgumentCount {
            expected: parameter_registers.len(),
            actual: values.len(),
        });
    }
    let type_instantiation = match context {
        FunctionInputInstantiation::Infer => {
            if function_record.kind == crate::awbc::schema::AwbcFunctionKind::ProgramTask {
                return Err(FiberStateError::InvalidFrame);
            }
            FiberFrame::instantiate_context(program, function_record.type_context, values)?
        }
        FunctionInputInstantiation::ProgramBody { binding, work } => {
            if function_record.kind != crate::awbc::schema::AwbcFunctionKind::ProgramTask {
                return Err(FiberStateError::InvalidFrame);
            }
            match (function_record.type_context, binding) {
                (None, None) => None,
                (
                    Some(crate::awbc::schema::AwbcFunctionTypeContext::ProgramBody(owner)),
                    Some(binding),
                ) if program
                    .runtime_types
                    .get(owner.index())
                    .is_some_and(|row| row.semantic_identity() == binding.context())
                    && binding.is_valid_with_work(program, work) =>
                {
                    Some(binding.clone())
                }
                _ => return Err(FiberStateError::InvalidFrame),
            }
        }
    };
    for (position, ((register, slot), value)) in parameter_registers
        .iter()
        .map(|register| (*register, &layout.slots[register.index()]))
        .zip(values)
        .enumerate()
    {
        let expected = signature.params[position];
        if slot.ty != expected
            || !FiberFrame::value_matches_instantiation(
                program,
                type_instantiation.as_ref(),
                value,
                expected,
            )
        {
            return Err(FiberStateError::ArgumentType {
                name: slot
                    .name
                    .and_then(|name| program.strings.get(name.index()).cloned())
                    .unwrap_or_else(|| format!("${position}")),
                expected: runtime_type_label(program, expected),
                actual: runtime_value_type_label(value),
            });
        }
        if register.index() >= layout.slots.len() {
            return Err(FiberStateError::InvalidFrame);
        }
    }
    super::vm::validate_function_input_ownership_values(program, function, values).map_err(
        |error| FiberStateError::InvalidFunctionInputOwnership {
            reason: error.to_string(),
        },
    )?;
    Ok(PreparedFunctionInputBinding {
        function,
        type_instantiation,
        parameter_registers: parameter_registers.into_boxed_slice(),
    })
}

fn validate_return_point(
    program: &AwbcProgram,
    caller: &FiberFrame,
    returning_function: AwbcFunctionId,
    point: &FiberReturnPoint,
) -> Result<(), FiberStateError> {
    let mut resources =
        RuntimeValue::resource_admission(crate::entry::RuntimeSchemaLimits::engine_default());
    validate_return_point_metadata(
        program,
        caller,
        returning_function,
        point,
        &mut resources.work(),
    )?;
    if matches!(
        point.continuation,
        FiberReturnContinuation::FormatOperand { .. }
            | FiberReturnContinuation::FormatDisplay { .. }
    ) {
        let format = caller
            .format
            .as_ref()
            .ok_or(FiberStateError::InvalidFrame)?;
        format.validate_inputs(
            &caller.value_context(program.resume_validation())?,
            &mut resources,
            RuntimeValue::view,
        )?;
    }
    point.continuation.validate_context_inputs(
        &FiberReturnContext {
            program,
            caller: Some(caller.function),
            binding: caller.value_context(program.resume_validation())?.binding,
            returning_function,
            cursor: point.cursor,
            destination: point.destination,
        },
        &mut resources,
        RuntimeValue::view,
    )
}
fn validate_return_point_metadata<V: RuntimeStoredValue, B, P: FiberCallablePendingStorage, G>(
    program: &AwbcProgram,
    caller: &FiberFrame<V, B, FiberReturnPoint<FiberReturnContinuation<P, V>>, G>,
    returning_function: AwbcFunctionId,
    return_to: &FiberReturnPoint<FiberReturnContinuation<P, V>>,
    work: &mut crate::entry::schema::value_budget::ValidationWork,
) -> Result<(), FiberStateError>
where
    B: std::borrow::Borrow<crate::program_types::RuntimeFunctionEffectInstantiation>,
{
    work.charge(0)
        .map_err(|error| FiberStateError::Snapshot(error.into()))?;
    validate_cursor(program, return_to.cursor)?;
    if return_to.cursor.function != caller.function {
        return Err(FiberStateError::InvalidFrame);
    }
    if let Some(destination) = return_to.destination
        && destination.index() >= caller.registers.len()
    {
        return Err(FiberStateError::RegisterOutOfBounds {
            register: destination.0,
            layout: caller.layout.0,
        });
    }
    validate_return_continuation(program, caller, returning_function, return_to, work)?;
    Ok(())
}

fn validate_return_continuation<V: RuntimeStoredValue, B, P: FiberCallablePendingStorage, G>(
    program: &AwbcProgram,
    caller: &FiberFrame<V, B, FiberReturnPoint<FiberReturnContinuation<P, V>>, G>,
    returning_function: AwbcFunctionId,
    return_to: &FiberReturnPoint<FiberReturnContinuation<P, V>>,
    work: &mut crate::entry::schema::value_budget::ValidationWork,
) -> Result<(), FiberStateError>
where
    B: std::borrow::Borrow<crate::program_types::RuntimeFunctionEffectInstantiation>,
{
    let context = FiberReturnContext {
        program,
        caller: Some(caller.function),
        binding: caller.value_context(program.resume_validation())?.binding,
        returning_function,
        cursor: return_to.cursor,
        destination: return_to.destination,
    };
    let (site, default_stage) = match &return_to.continuation {
        FiberReturnContinuation::Ordinary => return Ok(()),
        FiberReturnContinuation::FormatOperand { site, ordinal } => {
            return validate_format_operand_return(
                program,
                caller,
                returning_function,
                return_to,
                *site,
                *ordinal,
                work,
            );
        }
        FiberReturnContinuation::FormatDisplay { site } => {
            return validate_format_display_return(
                program,
                caller,
                returning_function,
                return_to,
                *site,
            );
        }
        FiberReturnContinuation::InstructionCall { site } => {
            return validate_instruction_call_return(
                program,
                caller,
                returning_function,
                return_to,
                *site,
            );
        }
        FiberReturnContinuation::ContextCallbackDefault {
            site,
            pending,
            callable_pending,
        } => {
            return context.validate_context_metadata(
                *site,
                pending.kind(),
                true,
                callable_pending.state(),
            );
        }
        FiberReturnContinuation::ContextCallbackInvoke {
            site,
            pending,
            callable_state,
        } => {
            return context.validate_context_metadata(
                *site,
                pending.kind(),
                false,
                *callable_state,
            );
        }
        FiberReturnContinuation::ProjectCallDefault { site, pending } => {
            validate_project_call_stage_values(&context, caller, *site, Some(pending), true, work)?;
            (*site, true)
        }
        FiberReturnContinuation::ProjectCallTarget { site } => {
            validate_project_call_stage_values(&context, caller, *site, None::<&P>, false, work)?;
            (*site, false)
        }
        FiberReturnContinuation::ApplyGroupDefault {
            pending,
            destination,
        } => {
            if destination.index() >= caller.registers.len() || return_to.destination.is_some() {
                return Err(FiberStateError::InvalidFrame);
            }
            if !pending_default_matches(program, pending.state(), returning_function) {
                return Err(FiberStateError::InvalidFrame);
            }
            return Ok(());
        }
    };
    if site.caller_function != caller.function {
        return Err(FiberStateError::InvalidFrame);
    }
    let block = program
        .blocks
        .get(site.block.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    if block.owner != caller.function {
        return Err(FiberStateError::InvalidFrame);
    }
    let super::schema::AwbcTerminator::ProjectCall { call } = &block.terminator else {
        return Err(FiberStateError::InvalidFrame);
    };
    let resume = program
        .resume_points
        .get(call.resume.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    if resume.function != caller.function
        || resume.frame_layout != caller.layout
        || return_to.cursor.function != caller.function
        || return_to.cursor.block != resume.block
        || return_to.cursor.instruction_offset != 0
    {
        return Err(FiberStateError::InvalidFrame);
    }
    let Some(state) = program.callable_states.get(call.state.index()) else {
        return Err(FiberStateError::InvalidFrame);
    };
    if program.runtime_types.get(state.result.index()).is_none()
        || program.patterns.get(call.result_pattern.index()).is_none()
    {
        return Err(FiberStateError::InvalidFrame);
    }
    match (default_stage, &state.attached, &state.transition) {
        (true, crate::plan::RuntimeCallableAttachedContract::Defaulted { default, .. }, _) => {
            let Some(attached) = call.attached.as_ref() else {
                return Err(FiberStateError::InvalidFrame);
            };
            if attached.presence != super::schema::AwbcProjectCallAttachedPresence::DefaultedOmitted
            {
                return Err(FiberStateError::InvalidFrame);
            }
            let crate::plan::RuntimeCallableDefault::Body { function, .. } = default else {
                return Err(FiberStateError::InvalidFrame);
            };
            if returning_function != *function || program.functions.get(function.index()).is_none()
            {
                return Err(FiberStateError::InvalidFrame);
            }
        }
        (false, _, crate::plan::RuntimeCallableTransition::Invoke { function, .. })
            if returning_function == *function
                && program.functions.get(function.index()).is_some() => {}
        _ => return Err(FiberStateError::InvalidFrame),
    }
    Ok(())
}

fn validate_format_operand_return<V: RuntimeStoredValue, B, R, C, G>(
    program: &AwbcProgram,
    caller: &FiberFrame<V, B, R, G>,
    returning_function: AwbcFunctionId,
    return_to: &FiberReturnPoint<C>,
    site: FiberCursor,
    ordinal: usize,
    work: &mut crate::entry::schema::value_budget::ValidationWork,
) -> Result<(), FiberStateError>
where
    B: std::borrow::Borrow<crate::program_types::RuntimeFunctionEffectInstantiation>,
{
    if return_to.cursor != site || return_to.destination.is_some() {
        return Err(FiberStateError::InvalidFrame);
    }
    let state = caller
        .format
        .as_ref()
        .ok_or(FiberStateError::InvalidFrame)?;
    if state.storage.site != site || state.storage.next_operand != ordinal {
        return Err(FiberStateError::InvalidFrame);
    }
    let operand = format_operands_at_site(program, site)?
        .get(ordinal)
        .ok_or(FiberStateError::InvalidFrame)?;
    let signature = program
        .functions
        .get(operand.function.index())
        .and_then(|function| program.signatures.get(function.signature.index()))
        .ok_or(FiberStateError::InvalidFrame)?;
    let layout = program
        .frame_layouts
        .get(caller.layout.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    if returning_function != operand.function
        || signature.result.is_none()
        || operand.captures.len() != signature.params.len()
    {
        return Err(FiberStateError::InvalidFrame);
    }
    work.collection(operand.captures.len())
        .map_err(|error| FiberStateError::Snapshot(error.into()))?;
    for (capture, ty) in operand.captures.iter().zip(&signature.params) {
        work.charge(0)
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        if layout
            .slots
            .get(capture.index())
            .is_none_or(|slot| slot.ty != *ty)
        {
            return Err(FiberStateError::InvalidFrame);
        }
    }
    Ok(())
}

fn validate_format_display_return<V: RuntimeStoredValue, B, R, C, G>(
    program: &AwbcProgram,
    caller: &FiberFrame<V, B, R, G>,
    returning_function: AwbcFunctionId,
    return_to: &FiberReturnPoint<C>,
    site: FiberCursor,
) -> Result<(), FiberStateError>
where
    B: std::borrow::Borrow<crate::program_types::RuntimeFunctionEffectInstantiation>,
{
    if return_to.cursor != site || site.function != caller.function {
        return Err(FiberStateError::InvalidFrame);
    }
    let state = caller
        .format
        .as_ref()
        .ok_or(FiberStateError::InvalidFrame)?;
    let operand_count = format_operand_count_at_site(program, site)?;
    if state.storage.site != site
        || state.storage.next_operand != operand_count
        || state.storage.first_recoverable.is_some()
    {
        return Err(FiberStateError::InvalidFrame);
    }
    let AwbcInstruction::FormatContent {
        project_method: Some(method_id),
        project_result: Some(result_register),
        ..
    } = instruction_at_site(program, site)?
    else {
        return Err(FiberStateError::InvalidFrame);
    };
    let method = program
        .trait_methods
        .get(method_id.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    let function = program
        .functions
        .get(method.function.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    let signature = program
        .signatures
        .get(function.signature.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    let destination_type = program
        .frame_layouts
        .get(caller.layout.index())
        .and_then(|layout| layout.slots.get(result_register.index()))
        .map(|slot| slot.ty)
        .ok_or(FiberStateError::InvalidFrame)?;
    if method.receiver != AwbcTraitReceiverMode::Owned
        || method.receiver_state_slot.is_some()
        || returning_function != method.function
        || return_to.destination != Some(*result_register)
        || signature.params.len() != 2
        || signature.result != Some(destination_type)
    {
        return Err(FiberStateError::InvalidFrame);
    }
    Ok(())
}

fn validate_instruction_call_return<V, B, R, C, G>(
    program: &AwbcProgram,
    caller: &FiberFrame<V, B, R, G>,
    returning_function: AwbcFunctionId,
    return_to: &FiberReturnPoint<C>,
    site: FiberCursor,
) -> Result<(), FiberStateError> {
    let next_offset = site
        .instruction_offset
        .checked_add(1)
        .ok_or(FiberStateError::InvalidFrame)?;
    if site.function != caller.function
        || return_to.cursor
            != (FiberCursor {
                instruction_offset: next_offset,
                ..site
            })
    {
        return Err(FiberStateError::InvalidFrame);
    }
    let (destination, function, receiver_out) = match instruction_at_site(program, site)? {
        AwbcInstruction::CallPureHelper { dst, helper, .. } => {
            let function = program
                .pure_helpers
                .get(helper.index())
                .ok_or(FiberStateError::InvalidFrame)?
                .function;
            (*dst, function, None)
        }
        AwbcInstruction::CallTraitMethod {
            dst,
            method,
            receiver_out,
            ..
        } => {
            let method = program
                .trait_methods
                .get(method.index())
                .ok_or(FiberStateError::InvalidFrame)?;
            if receiver_out.is_some() != (method.receiver == AwbcTraitReceiverMode::MutRef) {
                return Err(FiberStateError::InvalidFrame);
            }
            (*dst, method.function, *receiver_out)
        }
        _ => return Err(FiberStateError::InvalidFrame),
    };
    if return_to.destination != Some(destination)
        || returning_function != function
        || receiver_out.is_some_and(|register| register.index() >= caller.registers.len())
    {
        return Err(FiberStateError::InvalidFrame);
    }
    Ok(())
}

fn instruction_call_receiver_update(
    program: &AwbcProgram,
    caller: &FiberFrame,
    callee: &FiberFrame,
    continuation: &FiberReturnContinuation,
) -> Result<Option<(AwbcRegisterId, AwbcRegisterId)>, FiberStateError> {
    let FiberReturnContinuation::InstructionCall { site } = continuation else {
        return Ok(None);
    };
    let AwbcInstruction::CallTraitMethod {
        method,
        receiver_out: Some(destination),
        ..
    } = instruction_at_site(program, *site)?
    else {
        return Ok(None);
    };
    let method = program
        .trait_methods
        .get(method.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    let slot = method
        .receiver_state_slot
        .ok_or(FiberStateError::InvalidFrame)?;
    let value = callee.register(slot)?;
    let expected = program
        .frame_layouts
        .get(caller.layout.index())
        .and_then(|layout| layout.slots.get(destination.index()))
        .map(|slot| slot.ty)
        .ok_or(FiberStateError::InvalidFrame)?;
    if !caller.value_matches_type(program, value, expected) {
        return Err(FiberStateError::ReturnValueMismatch);
    }
    Ok(Some((*destination, slot)))
}

fn validate_project_call_stage_values<V, B, R, P: FiberCallablePendingStorage, G>(
    context: &FiberReturnContext<'_>,
    caller: &FiberFrame<V, B, R, G>,
    site: AwbcProjectCallSite,
    pending: Option<&P>,
    default_stage: bool,
    work: &mut crate::entry::schema::value_budget::ValidationWork,
) -> Result<(), FiberStateError> {
    let program = context.program;
    let returning_function = context.returning_function;
    let block = program
        .blocks
        .get(site.block.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    let super::schema::AwbcTerminator::ProjectCall { call } = &block.terminator else {
        return Err(FiberStateError::InvalidFrame);
    };
    let state = program
        .callable_states
        .get(call.state.index())
        .ok_or(FiberStateError::InvalidFrame)?;
    if context.destination.is_some()
        || state.result.index() >= program.runtime_types.len()
        || call.result_pattern.index() >= program.patterns.len()
    {
        return Err(FiberStateError::InvalidFrame);
    }
    if default_stage {
        if pending.is_none_or(|pending| {
            pending.state() != call.state
                || !pending_default_matches(program, pending.state(), returning_function)
        }) {
            return Err(FiberStateError::InvalidFrame);
        }
    } else if pending.is_some()
        || !matches!(
            state.transition,
            crate::plan::RuntimeCallableTransition::Invoke { function, .. }
                if function == returning_function
        )
    {
        return Err(FiberStateError::InvalidFrame);
    }
    if site.caller_function != caller.function {
        return Err(FiberStateError::InvalidFrame);
    }
    if caller
        .registers
        .get(call.callee.index())
        .is_none_or(|storage| !storage.is_vacant())
    {
        return Err(FiberStateError::InvalidFrame);
    }
    work.collection(call.operands.len())
        .map_err(|error| FiberStateError::Snapshot(error.into()))?;
    for operand in &call.operands {
        work.charge(0)
            .map_err(|error| FiberStateError::Snapshot(error.into()))?;
        if caller
            .registers
            .get(operand.value.index())
            .is_none_or(|storage| !storage.is_vacant())
        {
            return Err(FiberStateError::InvalidFrame);
        }
    }
    Ok(())
}

fn pending_default_matches(
    program: &AwbcProgram,
    state_id: crate::runtime_id::RuntimeCallableStateId,
    returning_function: AwbcFunctionId,
) -> bool {
    crate::value::RuntimeCallableBodyReference::Awbc(returning_function)
        .validate_default_return(
            crate::program_types::RuntimeProgramTypes::Awbc(program),
            state_id,
        )
        .is_ok()
}

fn validate_resume_point<'a>(
    program: &'a AwbcProgram,
    frame: &FiberFrame,
    resume: AwbcResumePointId,
) -> Result<&'a super::schema::AwbcResumePoint, FiberStateError> {
    let point = program
        .resume_points
        .get(resume.index())
        .ok_or(FiberStateError::UnknownResumePoint(resume.0))?;
    if point.function != frame.function {
        return Err(FiberStateError::ResumeFunctionMismatch {
            resume: resume.0,
            actual: point.function.0,
            expected: frame.function.0,
        });
    }
    if point.frame_layout != frame.layout {
        return Err(FiberStateError::ResumeLayoutMismatch {
            resume: resume.0,
            actual: point.frame_layout.0,
            expected: frame.layout.0,
        });
    }
    Ok(point)
}

pub(crate) fn dialogue_target_matches_program(
    program: &AwbcProgram,
    target_type: AwbcTypeId,
    value: &RuntimeValue,
) -> bool {
    let RuntimeValue::Opaque(target) = value else {
        return false;
    };
    dialogue_target_opaque_matches_program(program, target_type, target)
}

pub(crate) fn dialogue_target_opaque_matches_program(
    program: &AwbcProgram,
    target_type: AwbcTypeId,
    target: &crate::value::RuntimeOpaqueValue,
) -> bool {
    dialogue_target_type_matches_program(program, target_type)
        && program
            .opaque_owner(target_type)
            .ok()
            .flatten()
            .is_some_and(|owner| owner.accepts_opaque_value(target))
        && target.producer() == &crate::value::RuntimeCharacterDialogueProducerId::get()
}

pub(crate) fn dialogue_target_type_matches_program(
    program: &AwbcProgram,
    target_type: AwbcTypeId,
) -> bool {
    let Some(AwbcRuntimeTypeShape::Opaque {
        arguments,
        value_class: crate::value::RuntimeOpaqueValueClass::Plain,
        persistence: crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
        ..
    }) = program
        .runtime_types
        .get(target_type.index())
        .map(AwbcRuntimeType::shape)
    else {
        return false;
    };
    arguments.is_empty()
        && program
            .opaque_owner(target_type)
            .ok()
            .flatten()
            .is_some_and(|owner| {
                owner.producer() == &crate::value::RuntimeCharacterDialogueProducerId::get()
            })
}

fn function_owns_block(function: &super::schema::AwbcFunction, block: AwbcBlockId) -> bool {
    let Some(end) = function.blocks.checked_end() else {
        return false;
    };
    block.0 >= function.blocks.start && block.0 < end
}

impl FiberFrame {
    pub fn new(
        instance: RuntimeFrameInstanceId,
        program: &AwbcProgram,
        function: AwbcFunctionId,
        return_to: Option<FiberReturnPoint>,
    ) -> Result<Self, FiberStateError> {
        let function_record = program
            .functions
            .get(function.index())
            .ok_or(FiberStateError::UnknownFunction(function.0))?;
        let layout = program
            .frame_layouts
            .get(function_record.frame_layout.index())
            .ok_or(FiberStateError::UnknownFrameLayout(
                function_record.frame_layout.0,
            ))?;
        let signature = program
            .signatures
            .get(function_record.signature.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        Ok(Self {
            instance,
            function,
            type_instantiation: None,
            input_order: std::sync::Arc::new(crate::value::RuntimeInputOrder::for_arity(
                signature.params.len(),
            )?),
            layout: function_record.frame_layout,
            return_to,
            registers: vec![RuntimePlaceStorage::default(); layout.slots.len()],
            format: None,
            format_attempts: Vec::new(),
            root_cleanups: Vec::new(),
            root_deferred: FiberDeferredScope::new(),
            root_presentation_scope: None,
            flow_registry: crate::effect::RuntimeScopeRegistry::default(),
            scopes: Vec::with_capacity(layout.max_scope_depth as usize),
        })
    }

    fn has_pending_cleanup(&self) -> bool {
        self.root_presentation_scope.is_some()
            || !self.root_cleanups.is_empty()
            || !self.root_deferred.is_empty()
            || self.scopes.iter().any(|scope| {
                scope.presentation_scope.is_some()
                    || !scope.cleanups.is_empty()
                    || !scope.deferred.defers.is_empty()
                    || !scope.deferred.defer_releasing.is_empty()
                    || scope.deferred.defer_inflight.is_some()
                    || scope.deferred.defer_exit.is_some()
            })
    }

    pub fn bind_positional_arguments(
        &mut self,
        program: &AwbcProgram,
        args: &[RuntimeValue],
    ) -> Result<(), FiberStateError> {
        let function = program
            .functions
            .get(self.function.index())
            .ok_or(FiberStateError::UnknownFunction(self.function.0))?;
        let signature = program
            .signatures
            .get(function.signature.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let layout = program
            .frame_layouts
            .get(self.layout.index())
            .ok_or(FiberStateError::UnknownFrameLayout(self.layout.0))?;
        let parameters = layout
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.role == AwbcFrameSlotRole::Parameter)
            .collect::<Vec<_>>();
        if parameters.len() != signature.params.len() || args.len() != parameters.len() {
            return Err(FiberStateError::ArgumentCount {
                expected: parameters.len(),
                actual: args.len(),
            });
        }
        let references = args.iter().collect::<Vec<_>>();
        let type_instantiation = self.instantiate_arguments(program, &references)?;
        super::vm::validate_function_input_ownership_values(program, self.function, &references)
            .map_err(|error| FiberStateError::InvalidFunctionInputOwnership {
                reason: error.to_string(),
            })?;
        for (position, value) in args.iter().enumerate() {
            if !value.ownership().permits_copy() {
                return Err(FiberStateError::ArgumentNotCopyable { position });
            }
        }
        let mut next = self.registers.clone();
        for (position, ((register, slot), value)) in parameters.iter().zip(args).enumerate() {
            let expected = signature.params[position];
            if slot.ty != expected
                || !Self::value_matches_instantiation(
                    program,
                    type_instantiation.as_ref(),
                    value,
                    expected,
                )
            {
                return Err(FiberStateError::ArgumentType {
                    name: slot
                        .name
                        .and_then(|id| program.strings.get(id.index()).cloned())
                        .unwrap_or_else(|| format!("${position}")),
                    expected: runtime_type_label(program, expected),
                    actual: runtime_value_type_label(value),
                });
            }
            next[*register] = value.clone().into();
        }
        self.registers = next;
        self.type_instantiation = type_instantiation.map(std::sync::Arc::new);
        Ok(())
    }

    pub(crate) fn bind_positional_arguments_owned(
        &mut self,
        program: &AwbcProgram,
        args: Vec<RuntimeValue>,
    ) -> Result<(), FiberStateError> {
        let function = program
            .functions
            .get(self.function.index())
            .ok_or(FiberStateError::UnknownFunction(self.function.0))?;
        let signature = program
            .signatures
            .get(function.signature.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let layout = program
            .frame_layouts
            .get(self.layout.index())
            .ok_or(FiberStateError::UnknownFrameLayout(self.layout.0))?;
        let parameters = layout
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.role == AwbcFrameSlotRole::Parameter)
            .collect::<Vec<_>>();
        if parameters.len() != signature.params.len() || args.len() != parameters.len() {
            return Err(FiberStateError::ArgumentCount {
                expected: parameters.len(),
                actual: args.len(),
            });
        }
        let references = args.iter().collect::<Vec<_>>();
        let type_instantiation = self.instantiate_arguments(program, &references)?;
        for (position, ((_, slot), value)) in parameters.iter().zip(&args).enumerate() {
            let expected = signature.params[position];
            if slot.ty != expected
                || !Self::value_matches_instantiation(
                    program,
                    type_instantiation.as_ref(),
                    value,
                    expected,
                )
            {
                return Err(FiberStateError::ArgumentType {
                    name: slot
                        .name
                        .and_then(|id| program.strings.get(id.index()).cloned())
                        .unwrap_or_else(|| format!("${position}")),
                    expected: runtime_type_label(program, expected),
                    actual: runtime_value_type_label(value),
                });
            }
        }
        super::vm::validate_function_input_ownership_values(program, self.function, &references)
            .map_err(|error| FiberStateError::InvalidFunctionInputOwnership {
                reason: error.to_string(),
            })?;
        let mut next = self.registers.clone();
        for ((register, _), value) in parameters.into_iter().zip(args) {
            next[register] = value.into();
        }
        self.registers = next;
        self.type_instantiation = type_instantiation.map(std::sync::Arc::new);
        Ok(())
    }

    fn instantiate_arguments(
        &self,
        program: &AwbcProgram,
        values: &[&RuntimeValue],
    ) -> Result<Option<crate::program_types::RuntimeFunctionEffectInstantiation>, FiberStateError>
    {
        let function = program
            .functions
            .get(self.function.index())
            .ok_or(FiberStateError::UnknownFunction(self.function.0))?;
        Self::instantiate_context(program, function.type_context, values)
    }

    fn instantiate_context(
        program: &AwbcProgram,
        context: Option<crate::awbc::schema::AwbcFunctionTypeContext>,
        values: &[&RuntimeValue],
    ) -> Result<Option<crate::program_types::RuntimeFunctionEffectInstantiation>, FiberStateError>
    {
        context
            .map(|context| {
                let crate::awbc::schema::AwbcFunctionTypeContext::Signature(context) = context
                else {
                    return Err(FiberStateError::InvalidFrame);
                };
                program
                    .instantiate_function_effects(
                        context,
                        values,
                        &crate::entry::schema::value_budget::ValidationWork::new(
                            crate::entry::RuntimeSchemaLimits::engine_default(),
                        ),
                    )
                    .map_err(FiberStateError::FunctionInstantiation)
            })
            .transpose()
    }

    fn value_matches_instantiation(
        program: &AwbcProgram,
        instantiation: Option<&crate::program_types::RuntimeFunctionEffectInstantiation>,
        value: &RuntimeValue,
        expected: super::schema::AwbcTypeId,
    ) -> bool {
        instantiation.map_or_else(
            || runtime_value_matches_type(program, value, expected, 0),
            |binding| binding.value_matches(program, expected, value),
        )
    }

    pub(crate) fn value_matches_type(
        &self,
        program: &AwbcProgram,
        value: &RuntimeValue,
        expected: super::schema::AwbcTypeId,
    ) -> bool {
        Self::value_matches_instantiation(
            program,
            self.type_instantiation.as_deref(),
            value,
            expected,
        )
    }

    pub(crate) fn value_view_matches_type(
        &self,
        program: &AwbcProgram,
        value: crate::value::RuntimeValueView<'_>,
        expected: AwbcTypeId,
    ) -> bool {
        self.type_instantiation.as_deref().map_or_else(
            || super::vm::runtime_value_view_matches_type(program, value, expected, 0),
            |binding| binding.value_view_matches(program, expected, value),
        )
    }

    pub(crate) fn take_positional_argument_storage(
        &mut self,
        program: &AwbcProgram,
    ) -> Result<Vec<RuntimePlaceStorage<RuntimeValue>>, FiberStateError> {
        let registers = self.validated_positional_argument_registers(program)?;
        Ok(registers
            .into_iter()
            .map(|register| std::mem::take(&mut self.registers[register.index()]))
            .collect())
    }

    pub(crate) fn positional_argument_storage<'a>(
        &'a self,
        program: &AwbcProgram,
    ) -> Result<Vec<&'a RuntimePlaceStorage<RuntimeValue>>, FiberStateError> {
        Ok(self
            .validated_positional_argument_registers(program)?
            .into_iter()
            .map(|register| &self.registers[register.index()])
            .collect())
    }

    fn validated_positional_argument_registers(
        &self,
        program: &AwbcProgram,
    ) -> Result<Vec<AwbcRegisterId>, FiberStateError> {
        let function = program
            .functions
            .get(self.function.index())
            .ok_or(FiberStateError::UnknownFunction(self.function.0))?;
        let signature = program
            .signatures
            .get(function.signature.index())
            .ok_or(FiberStateError::InvalidFrame)?;
        let layout = program
            .frame_layouts
            .get(self.layout.index())
            .ok_or(FiberStateError::UnknownFrameLayout(self.layout.0))?;
        let parameters = layout
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.role == AwbcFrameSlotRole::Parameter)
            .collect::<Vec<_>>();
        if parameters.len() != signature.params.len() {
            return Err(FiberStateError::InvalidFrame);
        }
        parameters
            .into_iter()
            .zip(&signature.params)
            .map(|((index, slot), expected)| {
                if slot.ty != *expected {
                    return Err(FiberStateError::InvalidFrame);
                }
                let register = u32::try_from(index)
                    .map(AwbcRegisterId)
                    .map_err(|_| FiberStateError::InvalidFrame)?;
                let storage =
                    self.registers
                        .get(index)
                        .ok_or(FiberStateError::RegisterOutOfBounds {
                            register: register.0,
                            layout: self.layout.0,
                        })?;
                validate_place_storage_at(
                    program,
                    self.type_instantiation.as_deref(),
                    storage,
                    *expected,
                    format!("parameter_storage[{index}]"),
                    0,
                )?;
                Ok(register)
            })
            .collect()
    }
    pub fn register(&self, register: AwbcRegisterId) -> Result<&RuntimeValue, FiberStateError> {
        self.registers
            .get(register.index())
            .and_then(RuntimePlaceStorage::as_ref)
            .ok_or(FiberStateError::RegisterOutOfBounds {
                register: register.0,
                layout: self.layout.0,
            })
    }

    pub fn set_register(
        &mut self,
        register: AwbcRegisterId,
        value: RuntimeValue,
    ) -> Result<(), FiberStateError> {
        let slot = self.registers.get_mut(register.index()).ok_or(
            FiberStateError::RegisterOutOfBounds {
                register: register.0,
                layout: self.layout.0,
            },
        )?;
        *slot = value.into();
        Ok(())
    }

    pub fn clear_register(&mut self, register: AwbcRegisterId) -> Result<(), FiberStateError> {
        let slot = self.registers.get_mut(register.index()).ok_or(
            FiberStateError::RegisterOutOfBounds {
                register: register.0,
                layout: self.layout.0,
            },
        )?;
        *slot = RuntimePlaceStorage::default();
        Ok(())
    }

    pub fn take_register(
        &mut self,
        register: AwbcRegisterId,
    ) -> Result<RuntimeValue, FiberStateError> {
        self.registers
            .get_mut(register.index())
            .ok_or(FiberStateError::RegisterOutOfBounds {
                register: register.0,
                layout: self.layout.0,
            })?
            .take()
            .ok_or(FiberStateError::RegisterOutOfBounds {
                register: register.0,
                layout: self.layout.0,
            })
    }
}

pub(crate) fn runtime_value_matches_type(
    program: &AwbcProgram,
    value: &RuntimeValue,
    ty: AwbcTypeId,
    depth: usize,
) -> bool {
    super::vm::runtime_value_view_matches_type(program, value.view(), ty, depth)
}

fn runtime_type_label(program: &AwbcProgram, ty: AwbcTypeId) -> String {
    program
        .runtime_types
        .get(ty.index())
        .map_or_else(|| format!("type#{}", ty.0), |ty| format!("{ty:?}"))
}

fn runtime_value_type_label(value: &RuntimeValue) -> String {
    match value {
        RuntimeValue::Unit => "unit",
        RuntimeValue::Bool(_) => "bool",
        RuntimeValue::Int(_) => "int",
        RuntimeValue::UInt(_) => "uint",
        RuntimeValue::F16(_) => "f16",
        RuntimeValue::BF16(_) => "bf16",
        RuntimeValue::F128(_) => "f128",
        RuntimeValue::F32(_) => "f32",
        RuntimeValue::F64(_) => "f64",
        RuntimeValue::DenseNumeric(value) => value.ty().source_label(),
        RuntimeValue::String(_) => "string",
        RuntimeValue::Color(_) => "color",
        RuntimeValue::NeedHandle(_) => "need",
        RuntimeValue::Char(_) => "char",
        RuntimeValue::Duration(_) => "duration",
        RuntimeValue::Progress(_) => "progress",
        RuntimeValue::Range(_) => "range",
        RuntimeValue::Iterator(_) => "iterator",
        RuntimeValue::EntityRef(_) => "entity",
        RuntimeValue::Tuple(_) => "tuple",
        RuntimeValue::Seq(_) => "sequence",
        RuntimeValue::Record(_) => "record",
        RuntimeValue::NominalRecord(record) => record.type_id().as_str(),
        RuntimeValue::Opaque(_) => "opaque value",
        RuntimeValue::PresentationResource(_) => "presentation resource",
        RuntimeValue::Reduction(_) => "reduction",
        RuntimeValue::Agent(value) => value.label(),
        RuntimeValue::Callable(_) => "callable",
        RuntimeValue::Variant(_) => "variant",
    }
    .to_owned()
}

#[cfg(test)]
#[allow(clippy::default_trait_access, clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    mod presentation;
    mod transfer;
    use crate::awbc::schema::{
        AwbcBlock, AwbcEntry, AwbcEntryKind, AwbcFlowBinding, AwbcFlowExecutable,
        AwbcFormatOperand, AwbcFrameLayout, AwbcFrameSlot, AwbcFrameSlotRole, AwbcFunction,
        AwbcFunctionFlags, AwbcFunctionInputOwnership, AwbcFunctionKind, AwbcResumePoint,
        AwbcRuntimeType, AwbcSafePointKind, AwbcSignature, AwbcStringId, AwbcTableRange,
        AwbcTerminator,
    };
    use crate::value::AwbcRuntimeValueSnapshotError;

    fn zero_parameter_entry_program() -> AwbcProgram {
        let mut program = AwbcProgram::default();
        program.strings = vec!["entry".to_owned()];
        program.signatures.push(AwbcSignature {
            params: Vec::new(),
            result: None,
            effects: Default::default(),
        });
        program.frame_layouts.push(AwbcFrameLayout {
            scopes: Vec::new(),
            slots: Vec::new(),
            max_scope_depth: 0,
        });
        program.functions.push(AwbcFunction {
            definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-core.src.awbc.fiber.zero_parameter_entry_program.definition.0.v1\0").as_bytes()),
            semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: Some(AwbcStringId(0)),
            kind: AwbcFunctionKind::Flow,
            signature: Default::default(),
            type_context: None,
            input_ownership: Vec::new(),
            frame_layout: Default::default(),
            blocks: AwbcTableRange::new(0, 1),
            entry_block: Default::default(),
            flags: AwbcFunctionFlags::default(),
        });
        program.flow_bindings.push(AwbcFlowBinding {
            flow: crate::plan::FlowRuntimeId::from_checked_declaration_digest(
                [0x34; 32],
                "flow.main",
            )
            .expect("test checked Flow identity"),
            function: Default::default(),
        });
        program.blocks.push(AwbcBlock {
            owner: Default::default(),
            instructions: AwbcTableRange::default(),
            terminator: AwbcTerminator::Return { value: None },
            safe_point: AwbcSafePointKind::Return,
            source_map: None,
        });
        program.entries.push(AwbcEntry {
            runtime_id: crate::plan::EntryRuntimeId::canonical("main")
                .expect("test entry runtime ID is valid"),
            binding: crate::entry::EntryBindingIdentity::from_bytes([1; 32]),
            public_id: AwbcStringId(0),
            kind: AwbcEntryKind::Cli,
            target: AwbcEntryTarget::Function {
                function: Default::default(),
            },
            roles: crate::entry::RuntimeEntryRoles::None,
        });
        program
    }

    fn one_unit_parameter_entry_program() -> AwbcProgram {
        let mut program = zero_parameter_entry_program();
        program.runtime_types.push(AwbcRuntimeType::unit());
        program.signatures[0].params.push(AwbcTypeId(0));
        program.functions[0]
            .input_ownership
            .push(AwbcFunctionInputOwnership::parameter(
                manual_awbc_formal_identity(
                    "arcweft-core.src.awbc.fiber.one_unit_parameter_entry_program.input-a",
                ),
                0,
                crate::plan::RuntimeFunctionParameterPassing::Value,
            ));
        program.frame_layouts[0].slots.push(AwbcFrameSlot {
            name: None,
            ty: AwbcTypeId(0),
            role: AwbcFrameSlotRole::Parameter,
            scope_depth: 0,
        });
        program
    }

    #[test]
    fn snapshot_frame_headers_are_admitted_before_any_value_construction() {
        let program = one_unit_parameter_entry_program();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber
            .bind_function_argument_values_owned(&program, vec![RuntimeValue::Unit])
            .unwrap();
        let image = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                (owner).clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        image
            .clone()
            .into_live_for_program(&owner)
            .unwrap()
            .validate_for_program(&program)
            .unwrap();
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        for failure in [
            FiberStateError::UnknownFunction(99),
            FiberStateError::InvalidFrame,
        ] {
            let mut candidate = image.clone();
            let mut later = candidate.frames[0].clone();
            match failure {
                FiberStateError::UnknownFunction(_) => later.function = AwbcFunctionId(99),
                FiberStateError::InvalidFrame => later.layout = AwbcFrameLayoutId(99),
                _ => unreachable!(),
            }
            candidate.frames.push(later);
            candidate.frames[0].registers[0] =
                AwbcRuntimeValueSnapshot::Callable(crate::value::AwbcRuntimeCallableSnapshot {
                    state: crate::runtime_id::RuntimeCallableStateId::from_zero_based(0).unwrap(),
                    retained_order: crate::value::RuntimeInputOrder::canonical(0),
                    retained: vec![],
                })
                .into();
            let expected = AwbcRuntimeValueSnapshotError::Fiber(Box::new(failure));
            assert_eq!(
                candidate.clone().into_live_for_program(&owner).unwrap_err(),
                expected
            );
            assert_eq!(
                fiber.replace_from_snapshot(candidate, &owner),
                Err(FiberStateError::Snapshot(expected))
            );
            assert_eq!(
                fiber
                    .checkpoint(
                        &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                            (owner).clone(),
                            crate::entry::RuntimeSchemaLimits::engine_default()
                        )
                    )
                    .unwrap(),
                before
            );
        }
        let mut malformed_live = fiber;
        malformed_live.frames[0].function = AwbcFunctionId(99);
        assert_eq!(
            AwbcFiberStateSnapshot::from_live(
                &malformed_live,
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default()
                )
            )
            .unwrap_err(),
            AwbcRuntimeValueSnapshotError::Fiber(Box::new(FiberStateError::UnknownFunction(99)))
        );
        let foreign = RuntimeProgramOwner::Plan(std::sync::Arc::new(
            crate::plan::RuntimePlanBuilder::default().finish().unwrap(),
        ));
        assert_eq!(
            image.into_live_for_program(&foreign).unwrap_err(),
            AwbcRuntimeValueSnapshotError::MissingFiberOwner
        );
    }

    #[test]
    fn frame_order_survives_json_restore_and_rejects_wrong_arity_before_values() {
        let mut program = one_unit_parameter_entry_program();
        program.signatures[0].params.push(AwbcTypeId(0));
        let second_slot = program.frame_layouts[0].slots[0].clone();
        program.frame_layouts[0].slots.push(second_slot);
        program.functions[0]
            .input_ownership
            .push(AwbcFunctionInputOwnership::parameter(
                manual_awbc_formal_identity("arcweft-core.fixture.awbc.frame-order.second"),
                1,
                crate::plan::RuntimeFunctionParameterPassing::Value,
            ));
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber
            .bind_function_argument_values_owned(
                &program,
                vec![RuntimeValue::Unit, RuntimeValue::Unit],
            )
            .unwrap();
        fiber.frames[0].input_order =
            std::sync::Arc::new(crate::value::RuntimeInputOrder::try_new([1, 0]).unwrap());
        let saved = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                owner.clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        let decoded: AwbcFiberStateSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        let restored = decoded.into_live_for_program(&owner).unwrap();
        assert_eq!(restored.frames[0].input_order.slots(), [1, 0]);
        let mut malformed = saved.clone();
        malformed.frames[0].input_order =
            std::sync::Arc::new(crate::value::RuntimeInputOrder::canonical(1));
        malformed.frames[0].registers[0] =
            AwbcRuntimeValueSnapshot::Callable(crate::value::AwbcRuntimeCallableSnapshot {
                state: crate::runtime_id::RuntimeCallableStateId::from_zero_based(999).unwrap(),
                retained: vec![],
                retained_order: crate::value::RuntimeInputOrder::canonical(0),
            })
            .into();
        assert_eq!(
            malformed.into_live_for_program(&owner).unwrap_err(),
            crate::value::AwbcRuntimeValueSnapshotError::InputOrder(
                crate::value::RuntimeInputOrderError::Arity {
                    actual: 1,
                    expected: 2
                }
            )
        );
        let mut wire = serde_json::to_value(&saved).unwrap();
        wire["frames"][0]
            .as_object_mut()
            .unwrap()
            .remove("input_order");
        assert!(serde_json::from_value::<AwbcFiberStateSnapshot>(wire).is_err());
        let error = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                owner,
                crate::entry::RuntimeSchemaLimits {
                    max_metadata_bytes: 0,
                    ..crate::entry::RuntimeSchemaLimits::engine_default()
                },
            ),
        )
        .unwrap_err();
        assert_eq!(
            error,
            crate::value::AwbcRuntimeValueSnapshotError::Resource(
                crate::entry::RuntimeSchemaError::BudgetExceeded {
                    budget: "metadata_bytes"
                },
            )
        );
        assert_eq!(fiber.frames[0].input_order.slots(), [1, 0]);
    }

    #[test]
    fn live_and_inert_fibers_share_retained_nodes_before_admitted_projection() {
        use crate::entry::{RuntimeSchemaError, RuntimeSchemaLimits};
        use crate::value::RuntimeRetainedValueAdmission;
        let program = one_unit_parameter_entry_program();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let make = || {
            let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
            fiber
                .bind_function_argument_values_owned(&program, vec![RuntimeValue::Unit])
                .unwrap();
            fiber
        };
        let fibers = [make(), make()];
        let images: Vec<_> = fibers
            .iter()
            .map(|fiber| {
                AwbcFiberStateSnapshot::from_live(
                    fiber,
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default(),
                    ),
                )
                .unwrap()
            })
            .collect();
        let before = serde_json::to_vec(&images).unwrap();
        let mut live = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits {
                max_nodes: 1,
                ..RuntimeSchemaLimits::engine_default()
            },
        );
        fibers[0].admit_retained(&mut live).unwrap();
        let error = fibers[1].admit_retained(&mut live).unwrap_err();
        assert_eq!(
            error,
            AwbcRuntimeValueSnapshotError::ProgramType(Box::new(
                crate::program_types::RuntimeProgramTypeError::Resource(Box::new(
                    RuntimeSchemaError::BudgetExceeded { budget: "nodes" },
                )),
            ))
        );
        assert_eq!(fibers[0].admit_retained(&mut live).unwrap_err(), error);
        let mut inert = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits {
                max_nodes: 1,
                ..RuntimeSchemaLimits::engine_default()
            },
        );
        images[0].admit_retained(&mut inert).unwrap();
        assert_eq!(images[1].admit_retained(&mut inert).unwrap_err(), error);
        assert_eq!(serde_json::to_vec(&images).unwrap(), before);
        let mut exact = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits {
                max_nodes: 2,
                ..RuntimeSchemaLimits::engine_default()
            },
        );
        for fiber in &fibers {
            fiber.admit_retained(&mut exact).unwrap();
        }
        let projected: Vec<_> = fibers
            .iter()
            .map(|fiber| AwbcFiberStateSnapshot::from_admitted_live(fiber, &owner).unwrap())
            .collect();
        assert_eq!(projected, images);
        let mut exact = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits {
                max_nodes: 2,
                ..RuntimeSchemaLimits::engine_default()
            },
        );
        for image in &projected {
            image.admit_retained(&mut exact).unwrap();
        }
        for (image, original) in projected.into_iter().zip(fibers) {
            assert_eq!(
                image.into_admitted_live_for_program(&owner).unwrap(),
                original
            );
        }
    }

    #[test]
    fn enclosing_retained_admission_keeps_fiber_nodes_and_first_failure() {
        let program = one_unit_parameter_entry_program();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber
            .bind_function_argument_values_owned(&program, vec![RuntimeValue::Unit])
            .unwrap();
        let image = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                (owner).clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        let before = serde_json::to_vec(&image).unwrap();
        let limits = crate::entry::RuntimeSchemaLimits {
            max_nodes: 1,
            ..crate::entry::RuntimeSchemaLimits::engine_default()
        };
        let mut admission = crate::value::RuntimeRetainedValueAdmission::for_program(owner, limits);
        image.admit_retained(&mut admission).unwrap();
        let failure = admission.validate(&RuntimeValue::Unit).unwrap_err();
        assert!(matches!(
            failure,
            crate::value::AwbcRuntimeValueSnapshotError::Resource(_)
        ));
        assert_eq!(image.admit_retained(&mut admission).unwrap_err(), failure);
        assert_eq!(
            admission.validate_metadata_string("later").unwrap_err(),
            failure
        );
        assert_eq!(serde_json::to_vec(&image).unwrap(), before);

        let mut standalone = crate::value::RuntimeRetainedValueAdmission::standalone(limits);
        let missing = image.admit_retained(&mut standalone).unwrap_err();
        assert!(matches!(
            missing,
            crate::value::AwbcRuntimeValueSnapshotError::MissingFiberOwner
        ));
        assert_eq!(
            standalone.validate(&RuntimeValue::Unit).unwrap_err(),
            missing
        );
    }

    #[test]
    fn value_free_return_metadata_uses_the_enclosing_work_allowance() {
        let mut program = zero_parameter_entry_program();
        let mut function = program.functions[0].clone();
        function.definition =
            crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                *blake3::hash(b"arcweft.fiber-bank.return-metadata.definition.v1\0").as_bytes(),
            );
        function.kind = AwbcFunctionKind::Ordinary;
        function.blocks = AwbcTableRange::new(1, 1);
        function.entry_block = AwbcBlockId(1);
        program.functions.push(function);
        let mut block = program.blocks[0].clone();
        block.owner = AwbcFunctionId(1);
        program.blocks.push(block);
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber
            .push_call_frame_at(
                &program,
                AwbcFunctionId(1),
                FiberReturnPoint::ordinary(fiber.cursor, None),
                &[],
            )
            .unwrap();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program));
        let image = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                (owner).clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        let limits = crate::entry::RuntimeSchemaLimits {
            max_nodes: 0,
            max_encoded_bytes: 0,
            ..crate::entry::RuntimeSchemaLimits::engine_default()
        };
        image
            .admit_retained(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    owner.clone(),
                    limits,
                ),
            )
            .unwrap();
        let mut exhausted = crate::value::RuntimeRetainedValueAdmission::for_program(
            owner,
            crate::entry::RuntimeSchemaLimits {
                max_validation_work: 4,
                ..limits
            },
        );
        let error = image.admit_retained(&mut exhausted).unwrap_err();
        assert!(matches!(
            error,
            crate::value::AwbcRuntimeValueSnapshotError::Resource(
                crate::entry::RuntimeSchemaError::ValidationWork {
                    limit: 4,
                    consumed: 5,
                    ..
                }
            )
        ));
        assert_eq!(
            exhausted.validate_metadata_string("later").unwrap_err(),
            error
        );
    }

    #[test]
    fn snapshot_terminal_shape_and_result_row_precede_callable_construction() {
        let mut program = zero_parameter_entry_program();
        let result_type = AwbcTypeId(u32::try_from(program.runtime_types.len()).unwrap());
        program.runtime_types.push(AwbcRuntimeType::new(
            crate::pattern::RuntimeCheckedType::Bool.semantic_identity_digest(),
            AwbcRuntimeTypeShape::Bool,
        ));
        program.signatures[0].result = Some(result_type);
        program.frame_layouts[0]
            .slots
            .push(super::super::schema::AwbcFrameSlot {
                name: None,
                ty: result_type,
                role: AwbcFrameSlotRole::Local,
                scope_depth: 0,
            });
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber.mark_returned(Some(RuntimeValue::Bool(true))).unwrap();
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        let mut forged = (*before.state).clone();
        forged.terminal = Some(FiberTerminalValue::Returned(Some(
            AwbcRuntimeValueSnapshot::Callable(crate::value::AwbcRuntimeCallableSnapshot {
                state: crate::runtime_id::RuntimeCallableStateId::from_zero_based(0).unwrap(),
                retained_order: crate::value::RuntimeInputOrder::canonical(0),
                retained: vec![],
            }),
        )));
        forged.return_summary = Some("function/0".into());
        assert!(matches!(
            forged.clone().into_live_for_program(&owner),
            Err(AwbcRuntimeValueSnapshotError::ProgramType(_))
        ));
        assert!(fiber.replace_from_snapshot(forged.clone(), &owner).is_err());
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
        forged.status = FiberStatus::Running;
        assert_eq!(
            forged.into_live_for_program(&owner).unwrap_err(),
            AwbcRuntimeValueSnapshotError::Fiber(Box::new(FiberStateError::InvalidTerminalShape {
                status: FiberStatus::Running,
            }))
        );
    }

    #[test]
    fn inert_return_summary_is_checked_before_restoration_and_replacement() {
        let mut program = zero_parameter_entry_program();
        let result_type = AwbcTypeId(u32::try_from(program.runtime_types.len()).unwrap());
        program.runtime_types.push(AwbcRuntimeType::new(
            crate::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
            AwbcRuntimeTypeShape::String,
        ));
        program.signatures[0].result = Some(result_type);
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber.status = FiberStatus::Returned;
        fiber.terminal = Some(FiberTerminalValue::Returned(Some(RuntimeValue::String(
            "original".into(),
        ))));
        fiber.return_summary = Some("original".into());
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        let mut forged = (*before.state).clone();
        forged.return_summary = Some("forged".into());
        let mismatch =
            AwbcRuntimeValueSnapshotError::Fiber(Box::new(FiberStateError::ReturnSummaryMismatch));
        assert_eq!(forged.validate_for_program(&owner), Err(mismatch.clone()));
        assert_eq!(
            forged.clone().into_live_for_program(&owner).unwrap_err(),
            mismatch
        );
        assert_eq!(
            fiber.replace_from_snapshot(forged, &owner),
            Err(FiberStateError::Snapshot(mismatch))
        );
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
    }

    fn stream_entry_program() -> AwbcProgram {
        let mut program = zero_parameter_entry_program();
        let item_type = AwbcTypeId(u32::try_from(program.runtime_types.len()).unwrap());
        program.runtime_types.push(AwbcRuntimeType::new(
            crate::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
            AwbcRuntimeTypeShape::String,
        ));
        program
            .stream_plans
            .push(super::super::schema::AwbcStreamPlan {
                public_id: AwbcStringId(0),
                item_type,
                error_type: item_type,
                transform: AwbcFunctionId(0),
            });
        program.frame_layouts[0].slots.push(AwbcFrameSlot {
            name: None,
            ty: item_type,
            role: AwbcFrameSlotRole::Local,
            scope_depth: 0,
        });
        program
    }

    #[test]
    fn snapshot_stream_inputs_precede_callable_construction_and_preserve_replacement() {
        let program = stream_entry_program();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber.streams[0]
            .queue
            .push(RuntimeValue::String("cause".into()));
        fiber.streams[0].emitted_count = 1;
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        let restored = (*before.state)
            .clone()
            .into_live_for_program(&owner)
            .unwrap();
        assert_eq!(
            AwbcFiberStateSnapshot::from_live(
                &restored,
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default()
                )
            )
            .unwrap(),
            *before.state
        );
        let mut forged = (*before.state).clone();
        forged.streams[0].queue[0] =
            AwbcRuntimeValueSnapshot::Callable(crate::value::AwbcRuntimeCallableSnapshot {
                state: crate::runtime_id::RuntimeCallableStateId::from_zero_based(0).unwrap(),
                retained_order: crate::value::RuntimeInputOrder::canonical(0),
                retained: vec![],
            });
        assert!(matches!(
            forged.clone().into_live_for_program(&owner),
            Err(crate::value::AwbcRuntimeValueSnapshotError::ProgramType(_))
        ));
        assert!(fiber.replace_from_snapshot(forged, &owner).is_err());
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
        fiber.streams[0].queue[0] = RuntimeValue::Bool(true);
        assert!(matches!(
            AwbcFiberStateSnapshot::from_live(
                &fiber,
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default()
                )
            ),
            Err(crate::value::AwbcRuntimeValueSnapshotError::ProgramType(_))
        ));
    }

    #[test]
    fn vm_stream_yield_and_close_use_indexed_custody_without_saturation_or_discard() {
        use super::super::vm::{VmExit, VmObservation, VmStepOptions, step};
        let mut program = stream_entry_program();
        program.instructions = vec![
            AwbcInstruction::StreamYield {
                stream: AwbcStreamPlanId(0),
                value: AwbcRegisterId(0),
            },
            AwbcInstruction::StreamClose {
                stream: AwbcStreamPlanId(0),
            },
        ];
        program.blocks[0].instructions = AwbcTableRange::new(0, 2);
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber
            .active_frame_mut()
            .unwrap()
            .set_register(AwbcRegisterId(0), RuntimeValue::String("cause".into()))
            .unwrap();
        let output = step(
            &program,
            &mut fiber,
            VmStepOptions {
                max_instructions: 8,
            },
        )
        .unwrap();
        assert!(matches!(output.exit, VmExit::Returned(None)));
        assert!(output.observations.iter().any(|observation| matches!(observation,
            VmObservation::StreamYield { stream: AwbcStreamPlanId(0), value: RuntimeValue::String(value) } if value == "cause")));
        assert_eq!(
            output
                .observations
                .iter()
                .filter(|observation| matches!(observation, VmObservation::StreamClose(_)))
                .count(),
            1
        );
        assert_eq!(
            fiber.streams[0].queue,
            vec![RuntimeValue::String("cause".into())]
        );
        assert_eq!(fiber.streams[0].emitted_count, 1);
        assert!(fiber.streams[0].closed);
        for case in 0..4 {
            let mut program = program.clone();
            let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
            fiber
                .active_frame_mut()
                .unwrap()
                .set_register(AwbcRegisterId(0), RuntimeValue::String("retained".into()))
                .unwrap();
            match case {
                0 => fiber.streams[0].emitted_count = u64::MAX,
                1 => fiber.streams[0].closed = true,
                2 => fiber.streams.clear(),
                _ => program.frame_layouts[0].slots[0].ty = AwbcTypeId(0),
            }
            let output = step(
                &program,
                &mut fiber,
                VmStepOptions {
                    max_instructions: 8,
                },
            )
            .unwrap();
            let VmExit::Trapped(trap) = output.exit else {
                panic!("rejected yield must trap before custody commit");
            };
            assert_eq!(trap.code, AwbcTrapCode::InternalInvariant);
            assert_eq!(fiber.status, FiberStatus::Trapped);
            assert!(!output.observations.iter().any(|observation| matches!(
                observation,
                VmObservation::StreamYield { .. } | VmObservation::StreamClose(_)
            )));
            assert_eq!(
                fiber
                    .active_frame()
                    .unwrap()
                    .register(AwbcRegisterId(0))
                    .unwrap(),
                &RuntimeValue::String("retained".into())
            );
            assert!(fiber.streams.iter().all(|stream| stream.queue.is_empty()));
            if case == 0 {
                assert_eq!(fiber.streams[0].emitted_count, u64::MAX);
            }
        }
    }

    #[test]
    fn snapshot_register_types_precede_callable_construction_and_live_capture() {
        let program = one_unit_parameter_entry_program();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber
            .bind_function_argument_values_owned(&program, vec![RuntimeValue::Unit])
            .unwrap();
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        let mut candidate = before.state.as_ref().clone();
        candidate.frames[0].registers[0] =
            AwbcRuntimeValueSnapshot::Callable(crate::value::AwbcRuntimeCallableSnapshot {
                state: crate::runtime_id::RuntimeCallableStateId::from_zero_based(999).unwrap(),
                retained_order: crate::value::RuntimeInputOrder::canonical(0),
                retained: vec![],
            })
            .into();
        let crate::value::AwbcRuntimeValueSnapshotError::ProgramType(error) =
            candidate.clone().into_live_for_program(&owner).unwrap_err()
        else {
            panic!("original type admission precedes constructor lookup")
        };
        assert!(
            matches!(*error, crate::program_types::RuntimeProgramTypeError::AwbcValue(error)
            if matches!(&*error, crate::awbc::value_admission::AwbcValueAdmissionError::Value { source: crate::entry::RuntimeSchemaError::Type { path, .. }, .. } if path == "frames[0].registers[0]"))
        );
        assert!(fiber.replace_from_snapshot(candidate, &owner).is_err());
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
        fiber.frames[0].registers[0] = RuntimeValue::Bool(true).into();
        assert!(matches!(
            AwbcFiberStateSnapshot::from_live(
                &fiber,
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default()
                )
            ),
            Err(crate::value::AwbcRuntimeValueSnapshotError::ProgramType(_))
        ));
    }

    fn format_entry_program() -> AwbcProgram {
        let mut program = zero_parameter_entry_program();
        program.runtime_types = vec![
            AwbcRuntimeType::unit(),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x51; 32]),
                AwbcRuntimeTypeShape::String,
            ),
        ];
        program.frame_layouts[0].slots.push(AwbcFrameSlot {
            name: None,
            ty: AwbcTypeId(0),
            role: AwbcFrameSlotRole::Local,
            scope_depth: 0,
        });
        program.frame_layouts[0].slots.push(AwbcFrameSlot {
            name: None,
            ty: AwbcTypeId(1),
            role: AwbcFrameSlotRole::Local,
            scope_depth: 0,
        });
        program.frame_layouts.push(AwbcFrameLayout {
            scopes: Vec::new(),
            slots: vec![AwbcFrameSlot {
                name: None,
                ty: AwbcTypeId(0),
                role: AwbcFrameSlotRole::Parameter,
                scope_depth: 0,
            }],
            max_scope_depth: 0,
        });
        program.signatures.push(AwbcSignature {
            params: vec![AwbcTypeId(0)],
            result: Some(AwbcTypeId(0)),
            effects: Default::default(),
        });
        program.signatures.push(AwbcSignature {
            params: vec![AwbcTypeId(0)],
            result: Some(AwbcTypeId(1)),
            effects: Default::default(),
        });
        for (declaration, function_id, signature_id) in
            [("format.value", 1, 1), ("format.style", 2, 2)]
        {
            program.functions.push(AwbcFunction {
                definition: crate::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    *blake3::hash(
                        format!("arcweft.core.fiber.format_entry_program.{declaration}.v1\0")
                            .as_bytes(),
                    )
                    .as_bytes(),
                ),
                semantic_role: crate::plan::RuntimeFunctionSemanticRole::Ordinary,
                public_id: None,
                kind: AwbcFunctionKind::Synthetic,
                signature: AwbcSignatureId(signature_id),
                type_context: None,
                input_ownership: vec![AwbcFunctionInputOwnership::capture(
                    manual_awbc_capture_origin(
                        "arcweft-core.src.awbc.fiber.format_entry_program.input-a",
                    ),
                    0,
                    crate::plan::RuntimeFunctionCaptureMode::Move,
                )],
                frame_layout: AwbcFrameLayoutId(1),
                blocks: AwbcTableRange::new(function_id, 1),
                entry_block: AwbcBlockId(function_id),
                flags: AwbcFunctionFlags::default(),
            });
            program.blocks.push(AwbcBlock {
                owner: AwbcFunctionId(function_id),
                instructions: AwbcTableRange::default(),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::Return,
                source_map: None,
            });
        }
        program.instructions.push(AwbcInstruction::FormatContent {
            destination: AwbcRegisterId(1),
            template: crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
                .unwrap(),
            attempt: None,
            attempt_operands: Vec::new(),
            project_method: None,
            project_option: false,
            project_result: None,
            operands: vec![
                AwbcFormatOperand {
                    parameter: crate::value::RuntimeFmtParameterId::Value,
                    function: AwbcFunctionId(1),
                    captures: vec![AwbcRegisterId(0)],
                },
                AwbcFormatOperand {
                    parameter: crate::value::RuntimeFmtParameterId::Style,
                    function: AwbcFunctionId(2),
                    captures: vec![AwbcRegisterId(0)],
                },
            ],
        });
        program.blocks[0].instructions = AwbcTableRange::new(0, 1);
        program
    }

    fn format_operand_return(site: FiberCursor, ordinal: usize) -> FiberReturnPoint {
        FiberReturnPoint {
            cursor: site,
            destination: None,
            continuation: FiberReturnContinuation::FormatOperand { site, ordinal },
        }
    }

    fn character_dialogue_target_program() -> (AwbcProgram, crate::value::RuntimeOpaqueValue) {
        let mut program = zero_parameter_entry_program();
        program.strings.push("std.character_dialogue".to_owned());
        let declared_identity = RuntimeSemanticTypeId::from_bytes([0x41; 32]);
        program.runtime_types.push(AwbcRuntimeType::new(
            declared_identity,
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(1),
                admission: crate::pattern::RuntimeOpaqueTypeAdmission::ProducerWide,
                value_class: crate::value::RuntimeOpaqueValueClass::Plain,
                persistence: crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
                arguments: Vec::new(),
            },
        ));
        let producer = crate::value::RuntimeCharacterDialogueProducerId::get();
        let value_identity = RuntimeSemanticTypeId::from_bytes([0x42; 32]);
        let owner = crate::pattern::RuntimeOpaqueTypeOwner::exact_with(
            producer,
            value_identity,
            crate::value::RuntimeOpaqueValueClass::Plain,
            crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
        );
        let target = crate::value::RuntimeOpaqueValue::new_exact(&owner, RuntimeValue::Unit);
        (program, target)
    }

    fn bundle_image_handle_value() -> RuntimeValue {
        let artifact = crate::value::RuntimeBundleAssetArtifactDigest::try_from_bytes([0x31; 32])
            .expect("fixture artifact digest is nonzero");
        let context = crate::value::RuntimeBundleAssetContext::new(
            crate::task::GenerationId::new(0),
            artifact,
        );
        let resource = crate::value::RuntimeBundleAssetResourceId::try_new("asset.bg.room")
            .expect("fixture asset identity is canonical");
        let content = crate::value::RuntimeAssetContentDigest::try_for_bytes(b"image")
            .expect("fixture content digest fits");
        let binding = crate::value::RuntimeBundleAssetBinding::try_new(context, resource, content)
            .expect("fixture asset binding is valid");
        crate::value::RuntimeImageHandleValue::from_binding(binding)
            .into_runtime_value()
            .expect("fixture ImageHandle is standard-owned")
    }

    #[test]
    fn fiber_value_visitor_finds_asset_handles_nested_in_register_values() {
        let program = zero_parameter_entry_program();
        let mut fiber = FiberState::for_entry(&program, crate::awbc::schema::AwbcEntryId(0), 0, 64)
            .expect("fixture fiber starts");
        fiber.frames[0]
            .registers
            .push(RuntimeValue::Tuple(vec![bundle_image_handle_value()]).into());
        let mut roles = Vec::new();

        fiber
            .visit_runtime_values(|value| {
                if let Some(role) = crate::value::runtime_bundle_asset_opaque_role(value) {
                    roles.push(role);
                }
                Ok::<_, ()>(())
            })
            .expect("fiber runtime values visit");

        assert_eq!(
            roles,
            vec![crate::value::RuntimeBundleAssetOpaqueRole::ImageHandle]
        );
    }

    #[test]
    fn dialogue_target_is_admitted_by_its_selected_awbc_type_row() {
        let (program, target) = character_dialogue_target_program();
        let target_value = RuntimeValue::Opaque(target.clone());
        assert!(
            program
                .opaque_owner(AwbcTypeId(2))
                .expect("target type reifies")
                .is_some()
        );
        assert!(
            program
                .accepts_value(
                    AwbcTypeId(2),
                    &target_value,
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                )
                .is_ok()
        );
        assert!(dialogue_target_matches_program(
            &program,
            AwbcTypeId(2),
            &target_value,
        ));
        assert!(!dialogue_target_matches_program(
            &program,
            AwbcTypeId(0),
            &RuntimeValue::Opaque(target),
        ));
        let foreign_owner = crate::pattern::RuntimeOpaqueTypeOwner::exact_with(
            crate::pattern::RuntimeOpaqueTypeProducerId::try_new("fixture.foreign")
                .expect("foreign producer ID"),
            RuntimeSemanticTypeId::from_bytes([0x43; 32]),
            crate::value::RuntimeOpaqueValueClass::Plain,
            crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
        );
        let foreign =
            crate::value::RuntimeOpaqueValue::new_exact(&foreign_owner, RuntimeValue::Unit);
        assert!(!dialogue_target_matches_program(
            &program,
            AwbcTypeId(2),
            &RuntimeValue::Opaque(foreign),
        ));
    }

    #[test]
    fn inert_dialogue_binding_codec_rejects_unknown_fields() {
        let binding = RuntimeDialogueValueBinding {
            slot: crate::runtime_id::RuntimeDialogueValueSlotId::from_zero_based(0).unwrap(),
            role: crate::plan::RuntimeDialogueValueRole::Interpolation,
            value: AwbcRuntimeValueSnapshot::String("retained".into()),
        };
        let mut encoded = serde_json::to_value(&binding).expect("inert binding encodes");
        let restored: RuntimeDialogueValueBinding<AwbcRuntimeValueSnapshot> =
            serde_json::from_value(encoded.clone()).expect("closed binding codec round trips");
        assert_eq!(restored, binding);
        encoded
            .as_object_mut()
            .unwrap()
            .insert("unrecognized".into(), serde_json::Value::Null);
        let error =
            serde_json::from_value::<RuntimeDialogueValueBinding<AwbcRuntimeValueSnapshot>>(
                encoded,
            )
            .expect_err("nested retained binding rejects unknown fields");
        assert!(error.is_data());
    }

    #[test]
    fn dialogue_fiber_suspension_snapshot_preserves_exact_target_and_type() {
        let (program, target) = character_dialogue_target_program();
        crate::program_types::RuntimeProgramValueType::Awbc {
            program: &program,
            ty: AwbcTypeId(2),
        }
        .validate_view(
            target.view(),
            None,
            &mut crate::entry::schema::value_encoding::ValueResourceAdmission::live(
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .expect("original opaque row admits the target before projection");
        let reason = FiberSuspensionReason::Dialogue {
            target: target.clone(),
            target_type: AwbcTypeId(2),
            content: AwbcContentUnitId(0),
            values: Box::new([]),
            effects: Box::new([]),
            line_task_captures: Box::new([]),
            result: AwbcDialogueResultTarget {
                ty: AwbcTypeId(0),
                pattern: AwbcPatternId(0),
                destination: AwbcRegisterId(0),
            },
        };
        let snapshot = reason
            .snapshot_admitted(&crate::task::RuntimeProgramOwner::Awbc(
                std::sync::Arc::new(program.clone()),
            ))
            .expect("dialogue target snapshots explicitly");
        let encoded = serde_json::to_vec(&snapshot).expect("snapshot serializes");
        let decoded = serde_json::from_slice::<
            FiberSuspensionReason<
                AwbcRuntimeValueSnapshot,
                AwbcRuntimeValueSnapshot,
                crate::task::RuntimeNeedHandleSaveSnapshot,
            >,
        >(&encoded)
        .expect("snapshot decodes");
        let FiberSuspensionReason::Dialogue { target: saved, .. } = &decoded else {
            panic!("inert codec retains the target");
        };
        crate::program_types::RuntimeProgramValueType::Awbc {
            program: &program,
            ty: AwbcTypeId(2),
        }
        .validate_view(
            saved.view(),
            None,
            &mut crate::entry::schema::value_encoding::ValueResourceAdmission::snapshot(
                crate::entry::RuntimeSchemaLimits::engine_default(),
                crate::entry::schema::value_encoding::ValueAdmissionOrigin::InertSnapshot,
            ),
        )
        .expect("original opaque row admits the inert target before construction");
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program));
        let restored = decoded
            .into_live_admitted(&owner)
            .expect("target restores under selected AWBC owner");
        assert_eq!(restored, reason);
        let FiberSuspensionReason::Dialogue {
            target: restored_target,
            target_type,
            ..
        } = restored
        else {
            unreachable!("fixture is a dialogue suspension")
        };
        assert_eq!(restored_target, target);
        assert_eq!(target_type, AwbcTypeId(2));
    }

    #[test]
    fn fiber_snapshot_validation_enforces_agent_structural_nesting() {
        fn nested_predicate(depth: usize) -> RuntimeValue {
            let mut predicate = crate::value::RuntimeAgentPredicate::DiagnosticsHasError;
            for _ in 0..depth {
                predicate = crate::value::RuntimeAgentPredicate::Not {
                    predicate: Box::new(predicate),
                };
            }
            RuntimeValue::Agent(crate::value::RuntimeAgentValue::Predicate(predicate))
        }

        assert!(
            validate_nested_runtime_value(&AwbcProgram::default(), &nested_predicate(64), 0)
                .is_ok()
        );
        assert!(matches!(
            validate_nested_runtime_value(&AwbcProgram::default(), &nested_predicate(65), 0),
            Err(FiberStateError::InvalidRuntimeCallable { .. })
        ));
    }

    #[test]
    fn fiber_snapshot_validation_rejects_invalid_cursor_shape() {
        let program = zero_parameter_entry_program();
        let mut fiber = FiberState::for_entry(&program, Default::default(), 0, 64).unwrap();
        fiber.validate_for_program(&program).unwrap();

        fiber.cursor.instruction_offset = 1;
        assert_eq!(
            fiber.validate_for_program(&program),
            Err(FiberStateError::InvalidFrame)
        );
    }

    #[test]
    fn bind_function_argument_values_commits_valid_positional_values() {
        let program = one_unit_parameter_entry_program();
        let mut fiber = FiberState::for_entry(&program, Default::default(), 0, 64).unwrap();

        fiber
            .bind_function_argument_values(&program, &[RuntimeValue::Unit])
            .expect("valid positional value binds");

        assert_eq!(
            fiber.active_frame().unwrap().registers,
            vec![RuntimePlaceStorage::from(RuntimeValue::Unit)]
        );
    }

    #[test]
    fn bind_function_argument_values_rejects_arity_and_type_without_mutation() {
        let program = one_unit_parameter_entry_program();
        let mut fiber = FiberState::for_entry(&program, Default::default(), 0, 64).unwrap();
        let checkpoint_owner =
            crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (checkpoint_owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();

        assert_eq!(
            fiber.bind_function_argument_values(&program, &[]),
            Err(FiberStateError::ArgumentCount {
                expected: 1,
                actual: 0,
            })
        );
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );

        assert!(matches!(
            fiber.bind_function_argument_values(&program, &[RuntimeValue::Bool(true)]),
            Err(FiberStateError::ArgumentType { .. })
        ));
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
    }

    #[test]
    fn await_progress_resume_returns_the_owned_need_to_its_rewait_register() {
        let mut program = one_unit_parameter_entry_program();
        program.runtime_types = vec![
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x41; 32]),
                AwbcRuntimeTypeShape::Need(AwbcTypeId(1)),
            ),
            AwbcRuntimeType::unit(),
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([0x42; 32]),
                AwbcRuntimeTypeShape::Progress,
            ),
        ];
        program.frame_layouts[0].slots.push(AwbcFrameSlot {
            name: None,
            ty: AwbcTypeId(2),
            role: AwbcFrameSlotRole::Temporary,
            scope_depth: 0,
        });
        program.functions[0].blocks = AwbcTableRange::new(0, 4);
        program.blocks[0].terminator = AwbcTerminator::Jump {
            target: AwbcBlockId(1),
        };
        program.blocks[0].safe_point = AwbcSafePointKind::FlowEntry;
        program.blocks.extend([
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::default(),
                terminator: AwbcTerminator::Await {
                    handle: AwbcRegisterId(0),
                    binding: None,
                    observer: Some(crate::awbc::schema::AwbcAwaitObserverResume {
                        destination: AwbcRegisterId(1),
                        resume: AwbcResumePointId(1),
                    }),
                    resume: AwbcResumePointId(0),
                },
                safe_point: AwbcSafePointKind::LoopBackedge,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::default(),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::Await,
                source_map: None,
            },
            AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::default(),
                terminator: AwbcTerminator::Jump {
                    target: AwbcBlockId(1),
                },
                safe_point: AwbcSafePointKind::Await,
                source_map: None,
            },
        ]);
        program.resume_points = vec![
            AwbcResumePoint {
                function: AwbcFunctionId(0),
                block: AwbcBlockId(2),
                frame_layout: AwbcFrameLayoutId(0),
                kind: AwbcSafePointKind::Await,
            },
            AwbcResumePoint {
                function: AwbcFunctionId(0),
                block: AwbcBlockId(3),
                frame_layout: AwbcFrameLayoutId(0),
                kind: AwbcSafePointKind::Await,
            },
        ];
        program.flow_executables.push(AwbcFlowExecutable {
            metadata: crate::entry::RuntimeFlowExecutable {
                flow: program.flow_bindings[0].flow.clone(),
                contract: crate::entry::FlowContractHash::from_bytes([0x51; 32]),
                controller: None,
            },
            function: AwbcFunctionId(0),
        });
        program
            .verify(Default::default(), Default::default())
            .expect("observer backedge has its Need handle on the progress edge");

        let need = crate::tests::reusable_need_with_outcome(
            "need.progress",
            crate::task::TaskOutcomeContract::program(program.runtime_types[1].semantic_identity()),
        );
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 1, 64).unwrap();
        fiber
            .bind_function_argument_values_owned(
                &program,
                vec![RuntimeValue::NeedHandle(need.clone())],
            )
            .unwrap();
        let first = crate::awbc::vm::step(&program, &mut fiber, Default::default()).unwrap();
        assert!(matches!(
            fiber.suspension.as_ref().map(|s| &s.reason),
            Some(FiberSuspensionReason::Await { .. })
        ));
        assert_eq!(
            first.exit,
            crate::awbc::vm::VmExit::Suspended(fiber.suspension.as_ref().unwrap().notice())
        );
        assert!(
            fiber
                .active_frame()
                .unwrap()
                .register(AwbcRegisterId(0))
                .is_err()
        );
        let checkpoint_owner =
            crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let missing_progress = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (checkpoint_owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        let mut live_request_count = 0;
        fiber
            .visit_runtime_values(|value| {
                if let RuntimeValue::String(value) = value {
                    assert_eq!(value, "need.progress");
                    live_request_count += 1;
                }
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
        assert_eq!(live_request_count, 1);
        let mut inert_request_count = 0;
        missing_progress
            .state
            .visit_saved_value_roots(|value| {
                if let crate::value::AwbcRuntimeValueSnapshot::String(value) = value {
                    assert_eq!(value, "need.progress");
                    inert_request_count += 1;
                }
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
        assert_eq!(inert_request_count, live_request_count);
        assert!(matches!(
            fiber.resume_await_observer_at(&program, AwbcResumePointId(1)),
            Err(FiberStateError::InvalidRuntimeValue { .. })
        ));
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            missing_progress
        );

        fiber
            .active_frame_mut()
            .unwrap()
            .set_register(
                AwbcRegisterId(0),
                RuntimeValue::NeedHandle(crate::tests::reusable_need_with_outcome(
                    "need.occupied",
                    crate::task::TaskOutcomeContract::program(
                        program.runtime_types[1].semantic_identity(),
                    ),
                )),
            )
            .unwrap();
        fiber
            .active_frame_mut()
            .unwrap()
            .set_register(
                AwbcRegisterId(1),
                RuntimeValue::Progress(crate::value::Progress::new(0.5).unwrap()),
            )
            .unwrap();
        assert!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .is_err()
        );
        let occupied_cursor = fiber.cursor;
        let occupied_status = fiber.status;
        let occupied_budget = fiber.budget;
        let RuntimeValue::NeedHandle(occupied_need) = fiber
            .active_frame()
            .unwrap()
            .register(AwbcRegisterId(0))
            .unwrap()
        else {
            unreachable!("occupied Need");
        };
        let occupied_correlation = occupied_need.correlation();
        assert!(matches!(
            fiber.resume_await_observer_at(&program, AwbcResumePointId(1)),
            Err(FiberStateError::InvalidRuntimeValue { .. })
        ));
        assert_eq!(fiber.cursor, occupied_cursor);
        assert_eq!(fiber.status, occupied_status);
        assert_eq!(fiber.budget, occupied_budget);
        let RuntimeValue::NeedHandle(retained_need) = fiber
            .active_frame()
            .unwrap()
            .register(AwbcRegisterId(0))
            .unwrap()
        else {
            unreachable!("occupied Need remains");
        };
        assert_eq!(retained_need.correlation(), occupied_correlation);
        assert_eq!(
            fiber
                .active_frame()
                .unwrap()
                .register(AwbcRegisterId(1))
                .unwrap(),
            &RuntimeValue::Progress(crate::value::Progress::new(0.5).unwrap())
        );
        fiber
            .active_frame_mut()
            .unwrap()
            .clear_register(AwbcRegisterId(0))
            .unwrap();

        fiber
            .resume_await_observer_at(&program, AwbcResumePointId(1))
            .unwrap();
        assert_eq!(
            fiber.active_frame().unwrap().register(AwbcRegisterId(0)),
            Ok(&RuntimeValue::NeedHandle(need.clone()))
        );
        assert!(fiber.suspension.is_none());

        let second = crate::awbc::vm::step(&program, &mut fiber, Default::default()).unwrap();
        assert!(matches!(
            fiber.suspension.as_ref().map(|s| &s.reason),
            Some(FiberSuspensionReason::Await {
                target: FiberAwaitTarget::Need { need: id, .. },
                ..
            }) if *id == need
        ));
        assert_eq!(
            second.exit,
            crate::awbc::vm::VmExit::Suspended(fiber.suspension.as_ref().unwrap().notice())
        );
        assert!(
            fiber
                .active_frame()
                .unwrap()
                .register(AwbcRegisterId(0))
                .is_err()
        );
        fiber.resume_at(&program, AwbcResumePointId(0)).unwrap();
        assert!(
            fiber
                .active_frame()
                .unwrap()
                .register(AwbcRegisterId(0))
                .is_err()
        );
    }

    #[test]
    fn commit_yielded_instruction_advances_exact_observation() {
        let program = zero_parameter_entry_program();
        let mut fiber = FiberState::for_entry(&program, Default::default(), 0, 64).unwrap();
        let observed = fiber.cursor;

        fiber
            .commit_yielded_instruction(observed)
            .expect("exact running cursor commits");

        assert_eq!(fiber.cursor.instruction_offset, 1);
    }

    #[test]
    fn commit_yielded_instruction_rejects_stale_cursor_without_mutation() {
        let program = zero_parameter_entry_program();
        let mut fiber = FiberState::for_entry(&program, Default::default(), 0, 64).unwrap();
        let stale = FiberCursor {
            instruction_offset: 1,
            ..fiber.cursor
        };
        let checkpoint_owner =
            crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (checkpoint_owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();

        assert!(matches!(
            fiber.commit_yielded_instruction(stale),
            Err(FiberStateError::StaleCursor { .. })
        ));
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
    }

    #[test]
    fn commit_yielded_instruction_rejects_offset_overflow_without_mutation() {
        let program = zero_parameter_entry_program();
        let mut fiber = FiberState::for_entry(&program, Default::default(), 0, 64).unwrap();
        let valid_cursor = fiber.cursor;
        let checkpoint_owner =
            crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (checkpoint_owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        fiber.cursor.instruction_offset = u32::MAX;
        let observed = fiber.cursor;
        assert!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .is_err()
        );

        assert!(matches!(
            fiber.commit_yielded_instruction(observed),
            Err(FiberStateError::InstructionOffsetOverflow { cursor }) if cursor == observed
        ));
        assert_eq!(fiber.cursor, observed);
        fiber.cursor = valid_cursor;
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
    }

    #[test]
    fn format_operand_results_survive_snapshot_and_visit() {
        let program = format_entry_program();
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber.frames[0].registers[0] = RuntimeValue::Unit.into();
        let site = fiber.cursor;
        fiber
            .begin_format_content(&program, &RuntimeFormatContext::default())
            .unwrap();
        fiber
            .push_call_frame_with_continuation(
                &program,
                AwbcFunctionId(1),
                format_operand_return(site, 0),
                &[RuntimeValue::Unit],
            )
            .unwrap();
        fiber.validate_for_program(&program).unwrap();
        assert!(
            !fiber
                .finish_return(&program, Some(RuntimeValue::Unit))
                .unwrap()
        );
        assert_eq!(fiber.cursor, site);
        assert_eq!(fiber.format_content_state().unwrap().next_operand(), 1);

        fiber
            .push_call_frame_with_continuation(
                &program,
                AwbcFunctionId(2),
                format_operand_return(site, 1),
                &[RuntimeValue::Unit],
            )
            .unwrap();
        assert!(
            !fiber
                .finish_return(&program, Some(RuntimeValue::String("long".to_owned())))
                .unwrap()
        );
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let snapshot = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone())),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        let encoded = serde_json::to_vec(&snapshot).unwrap();
        let decoded = serde_json::from_slice::<AwbcFiberStateSnapshot>(&encoded).unwrap();
        let mut restored = decoded.into_live_for_program(&owner).unwrap();
        restored.validate_for_program(&program).unwrap();
        let mut strings = Vec::new();
        restored
            .visit_runtime_values(|value| {
                if let RuntimeValue::String(value) = value {
                    strings.push(value.clone());
                }
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(strings, ["long"]);
        let mut formatter_values = Vec::new();
        restored
            .visit_formatter_operand_values(|frame, site, ordinal, value| {
                formatter_values.push((frame, site, ordinal, value.clone()));
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(
            formatter_values,
            [
                (restored.frames[0].instance, site, 0, RuntimeValue::Unit),
                (
                    restored.frames[0].instance,
                    site,
                    1,
                    RuntimeValue::String("long".to_owned())
                ),
            ]
        );
        let complete = restored.take_completed_format_content(&program).unwrap();
        assert_eq!(complete.values().len(), 2);
        assert_eq!(complete.first_recoverable(), None);
        assert!(restored.active_frame().unwrap().format.is_none());
    }

    #[test]
    fn format_operand_recovery_unwinds_nested_call_without_consuming_another_operand() {
        let program = format_entry_program();
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber.frames[0].registers[0] = RuntimeValue::Unit.into();
        let site = fiber.cursor;
        fiber
            .begin_format_content(&program, &RuntimeFormatContext::default())
            .unwrap();
        fiber
            .push_call_frame_with_continuation(
                &program,
                AwbcFunctionId(1),
                format_operand_return(site, 0),
                &[RuntimeValue::Unit],
            )
            .unwrap();
        let nested_site = fiber.cursor;
        fiber
            .push_call_frame_at(
                &program,
                AwbcFunctionId(2),
                FiberReturnPoint::ordinary(nested_site, None),
                &[RuntimeValue::Unit],
            )
            .unwrap();
        assert!(
            fiber
                .recover_format_operand(&program, "operand failed".to_owned())
                .unwrap()
        );
        assert_eq!(fiber.frames.len(), 1);
        assert_eq!(fiber.cursor, site);
        let state = fiber.format_content_state().unwrap();
        assert_eq!(state.next_operand(), 1);
        assert_eq!(state.values(), &[None, None]);
        assert_eq!(state.first_recoverable(), Some("operand failed"));
        fiber.validate_for_program(&program).unwrap();
        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let snapshot = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone())),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        let restored = snapshot.into_live_for_program(&owner).unwrap();
        restored.validate_for_program(&program).unwrap();
        assert_eq!(
            restored.format_content_state().unwrap().first_recoverable(),
            Some("operand failed")
        );
        assert!(
            !fiber
                .recover_format_operand(&program, "unrelated".to_owned())
                .unwrap()
        );
    }

    #[test]
    fn format_operand_recovery_preserves_pending_cleanup_for_normal_unwind() {
        let mut program = format_entry_program();
        // This fixture retains a real cleanup under the original Unit-input
        // signature, so capture admission can validate its declared effect.
        program
            .effect_plans
            .push(super::super::schema::AwbcEffectPlan {
                signature: program.functions[1].signature,
                capability: None,
                payload: crate::awbc::schema::AwbcEffectPayload::Log(Vec::new()),
                resources: Vec::new(),
            });
        let cleanup_key =
            super::super::schema::AwbcStringId(u32::try_from(program.strings.len()).unwrap());
        program.strings.push("cleanup".to_owned());
        let cleanup_offset = u32::try_from(program.instructions.len()).unwrap();
        program.instructions.push(AwbcInstruction::RegisterCleanup {
            key: cleanup_key,
            effect: AwbcEffectPlanId(0),
            args: vec![AwbcRegisterId(0)],
        });
        program.blocks[1].instructions =
            super::super::schema::AwbcTableRange::new(cleanup_offset, 1);
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber.frames[0].registers[0] = RuntimeValue::Unit.into();
        let site = fiber.cursor;
        fiber
            .begin_format_content(&program, &RuntimeFormatContext::default())
            .unwrap();
        fiber
            .push_call_frame_with_continuation(
                &program,
                AwbcFunctionId(1),
                format_operand_return(site, 0),
                &[RuntimeValue::Unit],
            )
            .unwrap();
        fiber
            .active_frame_mut()
            .unwrap()
            .root_cleanups
            .push(FiberScopeCleanup {
                source: FiberCursor {
                    function: AwbcFunctionId(1),
                    block: AwbcBlockId(1),
                    instruction_offset: 0,
                },
                args: vec![RuntimeValue::Unit],
            });
        let checkpoint_owner =
            crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let before = fiber
            .checkpoint(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    (checkpoint_owner).clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .unwrap();
        assert!(
            !fiber
                .recover_format_operand(&program, "failure".to_owned())
                .unwrap()
        );
        assert_eq!(
            fiber
                .checkpoint(
                    &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                        (checkpoint_owner).clone(),
                        crate::entry::RuntimeSchemaLimits::engine_default()
                    )
                )
                .unwrap(),
            before
        );
        let output = crate::awbc::vm::cancel_fiber(&program, &mut fiber).unwrap();
        assert!(output.observations.iter().any(|observation| matches!(
            observation,
            crate::awbc::vm::VmObservation::Effect {
                effect: AwbcEffectPlanId(0),
                args,
            } if args == &[RuntimeValue::Unit]
        )));
    }

    #[test]
    fn format_snapshot_rejects_wrong_site_ordinal_function_capture_and_value_type() {
        let program = format_entry_program();
        let mut fiber = FiberState::for_entry(&program, AwbcEntryId(0), 0, 64).unwrap();
        fiber.frames[0].registers[0] = RuntimeValue::Unit.into();
        let site = fiber.cursor;
        fiber
            .begin_format_content(&program, &RuntimeFormatContext::default())
            .unwrap();
        fiber
            .push_call_frame_with_continuation(
                &program,
                AwbcFunctionId(1),
                format_operand_return(site, 0),
                &[RuntimeValue::Unit],
            )
            .unwrap();
        fiber.validate_for_program(&program).unwrap();

        let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone()));
        let mut wrong_ordinal = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone())),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        wrong_ordinal.frames[1]
            .return_to
            .as_mut()
            .unwrap()
            .continuation = AwbcFiberReturnContinuationSnapshot::FormatOperand { site, ordinal: 1 };
        assert_eq!(
            wrong_ordinal.into_live_for_program(&owner).unwrap_err(),
            crate::value::AwbcRuntimeValueSnapshotError::from(FiberStateError::InvalidFrame)
        );

        let mut wrong_site = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone())),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        wrong_site.frames[1]
            .return_to
            .as_mut()
            .unwrap()
            .continuation = AwbcFiberReturnContinuationSnapshot::FormatOperand {
            site: FiberCursor {
                instruction_offset: 1,
                ..site
            },
            ordinal: 0,
        };
        assert_eq!(
            wrong_site.into_live_for_program(&owner).unwrap_err(),
            crate::value::AwbcRuntimeValueSnapshotError::from(FiberStateError::InvalidFrame)
        );

        let mut wrong_function = AwbcFiberStateSnapshot::from_live(
            &fiber,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                crate::task::RuntimeProgramOwner::Awbc(std::sync::Arc::new(program.clone())),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
        .unwrap();
        wrong_function.frames[1].function = AwbcFunctionId(2);
        wrong_function.cursor.function = AwbcFunctionId(2);
        wrong_function.cursor.block = AwbcBlockId(2);
        assert_eq!(
            wrong_function.into_live_for_program(&owner).unwrap_err(),
            crate::value::AwbcRuntimeValueSnapshotError::from(FiberStateError::InvalidFrame)
        );

        let mut wrong_capture_program = program.clone();
        let AwbcInstruction::FormatContent { operands, .. } =
            &mut wrong_capture_program.instructions[0]
        else {
            unreachable!()
        };
        operands[0].captures[0] = AwbcRegisterId(1);
        assert_eq!(
            fiber.validate_for_program(&wrong_capture_program),
            Err(FiberStateError::InvalidFrame)
        );

        let mut wrong_value = fiber;
        wrong_value
            .finish_return(&program, Some(RuntimeValue::Unit))
            .unwrap();
        wrong_value
            .active_frame_mut()
            .unwrap()
            .format
            .as_mut()
            .unwrap()
            .storage
            .values[0] = Some(RuntimeValue::String("wrong".to_owned()));
        assert!(matches!(
            wrong_value.validate_for_program(&program),
            Err(FiberStateError::Snapshot(
                crate::value::AwbcRuntimeValueSnapshotError::ProgramType(_)
            ))
        ));
    }
}

#[cfg(test)]
fn manual_awbc_formal_identity(declaration: &str) -> crate::plan::RuntimeFunctionParameterIdentity {
    let mut hash = blake3::Hasher::new();
    hash.update(b"arcweft.manual-awbc-formal.v1\0");
    hash.update(declaration.as_bytes());
    crate::plan::RuntimeFunctionParameterIdentity::from_accepted_identity(
        *hash.finalize().as_bytes(),
    )
}

#[cfg(test)]
fn manual_awbc_capture_origin(declaration: &str) -> crate::plan::RuntimeLocalOrigin {
    let mut hash = blake3::Hasher::new();
    hash.update(b"arcweft.manual-awbc-capture.v1\0");
    hash.update(declaration.as_bytes());
    crate::plan::RuntimeLocalOrigin::Binding(*hash.finalize().as_bytes())
}
