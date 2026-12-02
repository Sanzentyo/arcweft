use crate::awbc::schema::AwbcTypeId;
use crate::effect::LineEffectRequest;
use crate::entry::RuntimeCallableExecutableCode;
use crate::line_task::{ChildCancelPolicy, ChildJoinPolicy, LineTaskGroup, LineTaskWorkTag};
use crate::observation::RuntimeObservationState;
use crate::pattern::RuntimePattern;
use crate::plan::code::RuntimeCodeOwner;
use crate::plan::{
    EntryRuntimeId, FlowEvent, FlowOp, FlowRuntimeId, RuntimeEntryTarget,
    RuntimeFunctionInputSource, RuntimeFunctionSiteBody, RuntimePlan,
};
use crate::pure::{RuntimeCallBackend, VmRuntimePureCallBackend};
use crate::root::{
    RootCallableEvaluationError, RootEventInput, RootRuntime, RootRuntimeError,
    RootStartupContract, RuntimeCommandEnvelope,
};
use crate::runtime_id::{DialogueActivationId, RuntimePersistentFiberId};
use crate::runtime_id::{RuntimeFormatAttemptId, RuntimePlanTypeId};
use crate::step::{
    RuntimeDiagnostic, RuntimeDiagnosticCategory, RuntimeStepInput, RuntimeStepMode,
    RuntimeStepOptions, RuntimeStepOutput, RuntimeStepResult, RuntimeStepStats,
    RuntimeStepStopReason,
};
use crate::stream::{
    RuntimeStreamEvent, StreamMatchArm, StreamOp, StreamRuntimeId, StreamRuntimeState,
};
use crate::task::{
    CancelScopeId, GenerationId, NeedId, NeedProducerOwnedTaskEventDisposition,
    NeedProducerRegistry, RuntimeNeedPublication, TaskCorrelation, TaskEvent, TaskEventKind,
    TaskId, TaskKey, TaskPolicy, TaskPriority, TaskPublicationCursor, TaskSpec,
    normalize_runtime_need_states,
};
use crate::value::{
    RuntimeCallableValue, RuntimeCallableZeroArgInvocationProof,
    RuntimeDialogueContentEffectBinding, RuntimeEnv, RuntimeEvalError, RuntimeExpr,
    RuntimeExprMatchArm, RuntimeFlowParameterBinding, RuntimeIterator, RuntimeLocalBinding,
    RuntimePayload, RuntimeSeq, RuntimeValue, evaluate_binary, evaluate_unary,
    runtime_sequence_dense_i64, runtime_sequence_from_literal_values,
    runtime_sequence_repeat_value, runtime_sequence_values, runtime_value_into_sequence_values,
    runtime_value_label, sum_i64_sequence_ref,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use thiserror::Error;
mod action;
pub use action::{ActionWaitingStatus, NativeActionReceiveState};
pub mod aot;
pub mod audio;
#[cfg(test)]
mod child_poll_tests;
mod choice;
pub use choice::ChoiceState;
mod code_cursor;
mod defer;
mod duration_wait;
pub use code_cursor::NativeCodeCursor;
use code_cursor::NativeSourceOperation;
pub mod dialogue;
pub mod eval;
mod fanout;
mod frame_progress;
mod function_scope;
pub use fanout::ProgramFanoutState;
mod host_call;
pub use host_call::HostCallState;
mod numeric_map;
mod presentation;
#[cfg(test)]
mod presentation_tests;
mod registry;
mod rollback;
mod root;
mod save;
pub use save::{NativeEngineSaveError, NativeEngineSaveSnapshot};
#[cfg(test)]
mod root_initialization_tests;
pub(crate) use eval::evaluate_runtime_call;
pub mod flow;
pub mod line;
pub mod program;
pub mod stream;
pub mod suspend;
mod thread;
mod timeout;
mod work;
use work::NativePendingWorkRollbackImage;
pub use work::{NativePendingWork, NativePendingWorkView, NativeRuntimeContinuationKind};

/// Ephemeral charge for the currently dispatched native operation. The driver
/// reserves that dispatch first; physical bodies may consume only its actual
/// remaining step budget. It is cleared before the next operation/host return.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
struct NativeScalarStepCharge {
    mode: RuntimeStepMode,
    fiber: FlowFiberId,
    remaining: usize,
    charged: usize,
}
/// One native root result authority. Function roots are internal deterministic
/// invocations of the exact admitted site; program roots retain their public
/// program binding. Task roots retain their exact accepted launch. Each uses
/// the same frame, transaction and value custody.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum NativeInvocationRoot {
    Program(arcweft_id::runtime_program::RuntimePureProgramId),
    Function(
        #[serde(with = "crate::plan::code::function_coordinate")]
        crate::runtime_id::RuntimeFunctionSiteId,
    ),
    Task(TaskCorrelation),
}

/// The original main launch remains fixed across Flow transfers and returns.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
enum NativeMainLaunch {
    Dormant,
    Standalone,
    Flow(FlowRuntimeId),
    Entry(crate::entry::ActiveEntrySnapshotV1),
    Invocation(NativeInvocationRoot),
}

/// Native execution ownership shared by live state and inert rollback storage.
/// Storage parameters do not grant live Clone or a wire reader.
///
/// ```compile_fail
/// use arcweft_core::engine::Engine;
/// fn copy(engine: &Engine) { let _: Engine = engine.clone(); }
/// ```
/// ```compile_fail
/// use arcweft_core::engine::Engine;
/// let _: Engine = serde_json::from_str("{}").unwrap();
/// ```
/// ```compile_fail
/// use arcweft_core::engine::Engine;
/// fn write(engine: &Engine) { let _ = serde_json::to_vec(engine); }
/// ```
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "N: serde::Serialize, P: crate::value::InertRuntimeValueStorage, R: serde::Serialize, F: serde::Serialize, D: serde::Serialize, Actions: serde::Serialize, Presentation: serde::Serialize",
        deserialize = "N: serde::Deserialize<'de>, P: crate::value::InertRuntimeValueStorage, R: serde::Deserialize<'de>, F: serde::Deserialize<'de>, D: serde::Deserialize<'de>, Actions: serde::Deserialize<'de>, Presentation: serde::Deserialize<'de>, Program: Default"
    )
)]
pub struct Engine<
    N = NeedProducerRegistry,
    P = RuntimePayload,
    R = RootRuntime,
    F = NativeFlowExecutionFrame,
    D = dialogue::DialogueActivationStore,
    Actions = crate::action::RuntimeActionMailbox<P>,
    Presentation = crate::presentation::resources::PresentationBanks<
        crate::presentation::resources::PresentationBody<P>,
    >,
    Program = Arc<RuntimePlan>,
> {
    #[serde(skip)]
    evaluation_stats: crate::pure::PureFunctionStats,
    #[serde(skip)]
    plan: Program,
    format_context: crate::value::RuntimeFormatContext,
    generation: GenerationId,
    need_producers: N,
    actions: Actions,
    presentation: Option<Presentation>,
    #[serde(skip)]
    task_request_quota_remaining: usize,
    #[serde(skip)]
    scalar_step_charge: Option<NativeScalarStepCharge>,
    #[serde(with = "save::ordered_rows")]
    need_publications: BTreeMap<crate::task::TaskCorrelation, VecDeque<RuntimeNeedPublication<P>>>,
    #[serde(with = "save::ordered_rows")]
    latest_need_publications:
        BTreeMap<crate::task::TaskCorrelation, crate::task::RuntimeNeedPublicationRollbackImage>,
    #[serde(with = "save::ordered_rows")]
    need_publication_frontiers: BTreeMap<crate::task::TaskCorrelation, TaskPublicationCursor>,
    main_launch: NativeMainLaunch,
    root: Option<R>,
    fiber: FlowFiber<F>,
    /// The actual main owner remains in the session while a selected child
    /// occupies the execution slot. It participates in admission and rollback.
    parked_main: Option<FlowFiber<F>>,
    child_fibers: VecDeque<FlowFiber<F>>,
    next_fiber_id: u64,
    next_scheduled_scope_sequence: u64,
    flow_defer_frontier: crate::scope::RuntimeDeferRegistrationFrontier,
    #[serde(with = "save::ordered_rows")]
    dialogue_occurrences: BTreeMap<
        (
            RuntimePersistentFiberId,
            crate::runtime_id::RuntimeDialogueContentPlanId,
        ),
        u64,
    >,
    dialogue_activations: D,
    dialogue_effect_callback_activations:
        BTreeSet<crate::runtime_id::RuntimeDialogueEffectCallbackActivationId>,
    run_child_next: bool,
    #[serde(skip)]
    pure_i64_batch_inputs: Vec<i64>,
    #[serde(skip)]
    pure_i64_batch_outputs: Vec<i64>,
    #[serde(skip)]
    pure_helper_i64_call_shapes: Vec<bool>,
    audio_epoch: u64,
    next_audio_sequence: u64,
    next_host_call_sequence: u64,
}

/// Inert, in-memory rollback of every mutable native Engine owner. Runtime
/// values enter the image through the sealed value snapshot authority; the
/// image may coexist with a live Engine because it carries no live values.
type NativeEngineRollbackImage = Engine<
    crate::task::NeedProducerRegistryImage,
    crate::value::AwbcRuntimeValueSnapshot,
    crate::root::RootRuntimeRollbackImage,
    NativeFlowExecutionFrameRollbackImage,
    dialogue::DialogueActivationStoreRollbackImage,
>;

impl<N, P, R, F, D> Engine<N, P, R, F, D> {
    fn main_fiber(&self) -> &FlowFiber<F> {
        self.parked_main.as_ref().unwrap_or(&self.fiber)
    }
    fn session_fibers(&self) -> impl Iterator<Item = &FlowFiber<F>> {
        std::iter::once(&self.fiber)
            .chain(&self.parked_main)
            .chain(&self.child_fibers)
    }
    fn session_children(&self) -> impl Iterator<Item = &FlowFiber<F>> {
        self.session_fibers().filter(|fiber| fiber.id.0 != 0)
    }

    fn session_frame<'a>(&self, fiber: &'a FlowFiber<F>, suspended: Option<&'a F>) -> &'a F {
        match suspended {
            Some(frame) if fiber.id == self.fiber.id => frame,
            _ => &fiber.frame,
        }
    }
}

impl<N: Clone, R: Clone, F: Clone, Actions: Clone, Presentation: Clone, Program: Clone> Clone
    for Engine<
        N,
        crate::value::AwbcRuntimeValueSnapshot,
        R,
        F,
        dialogue::DialogueActivationStoreRollbackImage,
        Actions,
        Presentation,
        Program,
    >
{
    fn clone(&self) -> Self {
        Self {
            evaluation_stats: self.evaluation_stats.clone(),
            plan: self.plan.clone(),
            format_context: self.format_context.clone(),
            generation: self.generation,
            need_producers: self.need_producers.clone(),
            actions: self.actions.clone(),
            presentation: self.presentation.clone(),
            task_request_quota_remaining: self.task_request_quota_remaining,
            scalar_step_charge: self.scalar_step_charge,
            need_publications: self.need_publications.clone(),
            latest_need_publications: self.latest_need_publications.clone(),
            need_publication_frontiers: self.need_publication_frontiers.clone(),
            main_launch: self.main_launch.clone(),
            root: self.root.clone(),
            fiber: self.fiber.clone(),
            parked_main: self.parked_main.clone(),
            child_fibers: self.child_fibers.clone(),
            next_fiber_id: self.next_fiber_id,
            next_scheduled_scope_sequence: self.next_scheduled_scope_sequence,
            flow_defer_frontier: self.flow_defer_frontier,
            dialogue_occurrences: self.dialogue_occurrences.clone(),
            dialogue_activations: self.dialogue_activations.clone(),
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
            run_child_next: self.run_child_next,
            pure_i64_batch_inputs: self.pure_i64_batch_inputs.clone(),
            pure_i64_batch_outputs: self.pure_i64_batch_outputs.clone(),
            pure_helper_i64_call_shapes: self.pure_helper_i64_call_shapes.clone(),
            audio_epoch: self.audio_epoch,
            next_audio_sequence: self.next_audio_sequence,
            next_host_call_sequence: self.next_host_call_sequence,
        }
    }
}

pub(super) struct NativeLineTaskExecutionBatch {
    /// New children staged for commit; already-runnable children stay in Engine.
    child_fibers: VecDeque<FlowFiber>,
    closing_existing: BTreeSet<FlowFiberId>,
    next_fiber_id: u64,
    run_child_next: bool,
    dialogue_effect_callback_activations:
        BTreeSet<crate::runtime_id::RuntimeDialogueEffectCallbackActivationId>,
}

struct NativePreparedLineTaskCommands {
    scheduled: crate::line_task::RuntimeScheduledCompletionStage,
    packets: BTreeMap<
        crate::runtime_id::RuntimeLineHandleToken,
        crate::line_task::RuntimePreparedScheduledPacketTake,
    >,
    next_fiber_id: u64,
    work: VecDeque<(LineTaskWorkTag, VecDeque<NativePendingWork>)>,
}

struct NativePreparedDeferredLineChild {
    type_instantiation: Option<Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
    site_id: crate::runtime_id::RuntimeFunctionSiteId,
    capture_destinations: BTreeMap<
        crate::runtime_id::RuntimeLineHandleToken,
        crate::runtime_id::RuntimeLocalDeclarationId,
    >,
    ordinal: u64,
    allocated: std::num::NonZeroU64,
    next_fiber_id: u64,
    pending_ops: VecDeque<NativePendingWork>,
}

impl NativePreparedDeferredLineChild {
    fn received_handle_slots(
        &self,
        activation: &DialogueActivationId,
    ) -> BTreeMap<
        crate::runtime_id::RuntimeLineHandleToken,
        crate::value::ownership::RuntimeOwnedSlotId,
    > {
        self.capture_destinations
            .iter()
            .filter(|(token, _)| token.activation() != activation)
            .map(|(token, local)| {
                (
                    token.clone(),
                    crate::value::ownership::RuntimeOwnedSlotId::native_dialogue_local(
                        crate::runtime_id::ExecutionInstanceId::from_allocated(self.allocated),
                        *activation,
                        *local,
                    ),
                )
            })
            .collect()
    }
}

pub(super) struct NativePreparedDialogueEffectCallback {
    type_instantiation: Option<Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
    key: crate::runtime_id::RuntimeDialogueEffectCallbackActivationId,
    ordinal: u64,
    allocated: std::num::NonZeroU64,
    site: crate::runtime_id::RuntimeFunctionSiteId,
    invocation: RuntimeCallableZeroArgInvocationProof,
    pending_ops: VecDeque<NativePendingWork>,
}

/// Executor identity and its current owned execution frame.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct FlowFiber<F = NativeFlowExecutionFrame> {
    pub frame: F,
    pub id: FlowFiberId,
    pub(crate) parent: Option<FlowFiberId>,
    pub(crate) launch: FlowFiberLaunch,
    pub persistent_id: RuntimePersistentFiberId,
    pub execution: crate::runtime_id::ExecutionInstanceId,
    pub(crate) owner: FlowFiberOwner,
}

impl FlowFiber {
    fn program_cancellation_requested(&self) -> bool {
        self.launch.program_cancellation_requested()
    }

    fn requests_scope_close(&self) -> bool {
        self.owner.requests_scope_close() || self.program_cancellation_requested()
    }

    /// Binds resources to this exact reached execution frame, never caller-
    /// supplied coordinates or a scope name reconstructed from source text.
    pub(crate) fn bind_presentation_scope<V>(
        &mut self,
        ledger: &mut crate::presentation::resources::PresentationLedger<V>,
    ) -> Result<
        crate::presentation::resources::PresentationScopeOwner,
        crate::presentation::RuntimePresentationError,
    > {
        if self.execution.get().get() != self.persistent_id.get() {
            return Err(crate::presentation::RuntimePresentationError::Execution);
        }
        ledger.bind_scope(
            &self.frame.program,
            self.execution,
            self.persistent_id,
            self.frame
                .env
                .presentation_scope_target(self.frame.presentation_bank)?,
        )
    }

    pub(crate) fn release_presentation_scope<V>(
        &mut self,
        ledger: &mut crate::presentation::resources::PresentationLedger<V>,
    ) -> Result<
        Vec<crate::presentation::resources::PresentationRetirement<V>>,
        crate::presentation::RuntimePresentationError,
    > {
        ledger.exit_bound_scope(
            &self.frame.program,
            self.execution,
            self.persistent_id,
            self.frame
                .env
                .presentation_scope_target(self.frame.presentation_bank)?,
        )
    }
}

impl<F> FlowFiber<F> {
    fn map_frame<T>(self, map: impl FnOnce(F) -> T) -> FlowFiber<T> {
        self.try_map_frame(|frame| Ok::<_, std::convert::Infallible>(map(frame)))
            .unwrap_or_else(|never| match never {})
    }

    fn try_map_frame<T, E>(self, map: impl FnOnce(F) -> Result<T, E>) -> Result<FlowFiber<T>, E> {
        let Self {
            frame,
            id,
            parent,
            launch,
            persistent_id,
            execution,
            owner,
        } = self;
        Ok(FlowFiber {
            frame: map(frame)?,
            id,
            parent,
            launch,
            persistent_id,
            execution,
            owner,
        })
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum FlowFiberLaunch {
    Local,
    Program {
        task: TaskCorrelation,
        origin: NativeProgramTaskOrigin,
        cancellation: crate::task::ProgramTaskCancellation,
    },
}

impl FlowFiberLaunch {
    fn program_cancellation_requested(&self) -> bool {
        matches!(self, Self::Program { cancellation, .. } if cancellation.requested())
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeProgramTaskOrigin {
    source: NativeSourceOperation,
    role: NativeProgramTaskRole,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
enum NativeProgramTaskRole {
    Body,
    FanoutWorker,
}

/// Budgeted native execution state shared by root, child and dialogue execution.
/// A dialogue transaction owns its frame while the enclosing fiber is suspended;
/// executing it borrows that fiber's identity without creating another fiber.
///
/// ```compile_fail
/// use arcweft_core::engine::NativeFlowExecutionFrame;
/// fn copy(value: &NativeFlowExecutionFrame) { let _: NativeFlowExecutionFrame = value.clone(); }
/// ```
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: crate::value::InertRuntimeValueStorage, P: crate::value::InertRuntimeValueStorage, RuntimeEnv<V, G>: serde::Serialize, O: serde::Serialize, C: serde::Serialize, A: serde::Serialize, S: serde::Serialize",
        deserialize = "V: crate::value::InertRuntimeValueStorage, P: crate::value::InertRuntimeValueStorage, RuntimeEnv<V, G>: serde::Deserialize<'de>, O: serde::Deserialize<'de>, C: serde::Deserialize<'de>, A: serde::Deserialize<'de>, S: serde::Deserialize<'de>, Program: Default"
    )
)]
pub struct NativeFlowExecutionFrame<
    V = RuntimeValue,
    P = RuntimePayload,
    O = NativePendingWork,
    C = FlowControlStackEntry,
    A = AwaitState,
    S = FlowFiberStatus,
    G = crate::presentation::RuntimePresentationScopeBinding,
    Program = crate::task::RuntimeProgramOwner,
> {
    /// Immutable code and type authority retained by this execution frame.
    #[serde(skip)]
    pub(crate) program: Program,
    /// The activation owns presentation even while borrowing its parent fiber.
    pub(crate) presentation_bank: crate::runtime_id::RuntimePresentationBankId,
    pub line_cursor: usize,
    pub(crate) pending_ops: VecDeque<O>,
    pub(crate) control_stack: Vec<C>,
    pub await_observer: Option<Box<A>>,
    pub root_cleanups: Vec<FlowScopeCleanup>,
    pub env: RuntimeEnv<V, G>,
    pub observations: RuntimeObservationState<P>,
    #[serde(with = "crate::stream::retained_states")]
    pub stream_states: BTreeMap<StreamRuntimeId, StreamRuntimeState<P>>,
    /// The terminal value remains with the exact fiber that returned it.
    pub(crate) invocation_result: Option<(NativeInvocationRoot, V)>,
    /// Terminal cancellation selection awaiting the owning activation transaction.
    pub(crate) selected_dialogue_result: Option<V>,
    /// The reached line child owns an issued operation until its exact receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_child_line_operation: Option<dialogue::PendingLineOperation<V>>,
    pub(crate) lexical_exit: Option<defer::NativeLexicalExit<V>>,
    pub status: S,
}

type FlowFiberRollbackImage = FlowFiber<NativeFlowExecutionFrameRollbackImage>;

type NativeFlowExecutionFrameRollbackImage<Program = crate::task::RuntimeProgramOwner> =
    NativeFlowExecutionFrame<
        crate::value::AwbcRuntimeValueSnapshot,
        crate::value::AwbcRuntimeValueSnapshot,
        NativePendingWorkRollbackImage,
        FlowControlStackEntryRollbackImage,
        AwaitStateRollbackImage,
        FlowFiberStatusRollbackImage,
        crate::presentation::RuntimePresentationScopeSnapshot,
        Program,
    >;

impl NativeFlowExecutionFrameRollbackImage<()> {
    fn bind_program(
        self,
        program: crate::task::RuntimeProgramOwner,
    ) -> NativeFlowExecutionFrameRollbackImage {
        self.with_program(program)
    }
}

impl<Program> NativeFlowExecutionFrameRollbackImage<Program> {
    fn with_program<T>(self, program: T) -> NativeFlowExecutionFrameRollbackImage<T> {
        let Self {
            program: _,
            presentation_bank,
            line_cursor,
            pending_ops,
            control_stack,
            await_observer,
            root_cleanups,
            env,
            observations,
            stream_states,
            invocation_result,
            selected_dialogue_result,
            pending_child_line_operation,
            lexical_exit,
            status,
        } = self;
        NativeFlowExecutionFrameRollbackImage {
            program,
            presentation_bank,
            line_cursor,
            pending_ops,
            control_stack,
            await_observer,
            root_cleanups,
            env,
            observations,
            stream_states,
            invocation_result,
            selected_dialogue_result,
            pending_child_line_operation,
            lexical_exit,
            status,
        }
    }
}

impl<Program: Clone> Clone for NativeFlowExecutionFrameRollbackImage<Program> {
    fn clone(&self) -> Self {
        Self {
            program: self.program.clone(),
            presentation_bank: self.presentation_bank,
            line_cursor: self.line_cursor,
            pending_ops: self.pending_ops.clone(),
            control_stack: self.control_stack.clone(),
            await_observer: self.await_observer.clone(),
            root_cleanups: self.root_cleanups.clone(),
            env: self.env.clone(),
            observations: self.observations.clone(),
            stream_states: self.stream_states.clone(),
            invocation_result: self.invocation_result.clone(),
            selected_dialogue_result: self.selected_dialogue_result.clone(),
            pending_child_line_operation: self.pending_child_line_operation.clone(),
            lexical_exit: self.lexical_exit.clone(),
            status: self.status.clone(),
        }
    }
}

impl FlowFiber {
    #[cfg(test)]
    fn inert_rollback_image(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<FlowFiberRollbackImage, String> {
        self.frame
            .admit_owned_values(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    owner.clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
                None,
            )
            .map_err(|error| error.to_string())?;
        self.snapshot_with_admitted_values(owner)
    }

    fn snapshot_with_admitted_values(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<FlowFiberRollbackImage, String> {
        self.snapshot_with_admitted_frame(&self.frame, owner)
    }

    fn snapshot_with_admitted_frame(
        &self,
        frame: &NativeFlowExecutionFrame,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<FlowFiberRollbackImage, String> {
        Ok(FlowFiberRollbackImage {
            frame: frame.snapshot_with_admitted_values(owner)?,
            id: self.id,
            parent: self.parent,
            launch: self.launch.clone(),
            persistent_id: self.persistent_id,
            execution: self.execution,
            owner: self.owner.clone(),
        })
    }

    fn from_rollback_image(
        image: FlowFiberRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        image.try_map_frame(|frame| {
            NativeFlowExecutionFrame::from_image_with_admitted_values(frame, owner)
        })
    }
}

impl<V, P, O, C, A, S, G> NativeFlowExecutionFrame<V, P, O, C, A, S, G> {
    /// Borrows the exact original executable retained by this frame.
    pub const fn program_owner(&self) -> &crate::task::RuntimeProgramOwner {
        &self.program
    }

    fn ensure_program_owner(&self, owner: &crate::task::RuntimeProgramOwner) -> Result<(), String> {
        if self.program.same_program(owner) {
            Ok(())
        } else {
            Err("execution frame belongs to a different original executable".into())
        }
    }
}

impl NativeFlowExecutionFrame {
    fn owned_local_slot(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        local: crate::runtime_id::RuntimeLocalDeclarationId,
    ) -> crate::value::ownership::RuntimeOwnedSlotId {
        match self.presentation_bank {
            crate::runtime_id::RuntimePresentationBankId::Root => {
                crate::value::ownership::RuntimeOwnedSlotId::environment_local(execution, local)
            }
            crate::runtime_id::RuntimePresentationBankId::Dialogue { activation } => {
                crate::value::ownership::RuntimeOwnedSlotId::NativeDialogueLocal {
                    execution,
                    activation,
                    local: crate::runtime_id::RuntimeLocalSlotId::from_allocated(
                        std::num::NonZeroU64::from(local.get()),
                    ),
                }
            }
        }
    }
    /// Borrows queued original-code coordinates in dispatch order. Runtime
    /// continuation values stay opaque and are never copied for inspection.
    pub fn source_positions(&self) -> impl Iterator<Item = &NativeCodeCursor> {
        self.pending_ops
            .iter()
            .filter_map(NativePendingWork::position)
    }

    /// Counts logical queued operations independently from range compression.
    pub fn pending_operation_count(&self) -> usize {
        self.pending_ops
            .iter()
            .try_fold(0_usize, |total, work| {
                total.checked_add(work.logical_pending_count()?)
            })
            .expect("native work counts are bounded before queue mutation")
    }

    /// Borrows actual source rows or runtime continuation kinds under this
    /// frame's retained original executable. Inspection creates no values.
    pub fn pending_work(
        &self,
    ) -> impl Iterator<
        Item = Result<NativePendingWorkView<'_>, crate::value::AwbcRuntimeValueSnapshotError>,
    > {
        self.pending_ops.iter().flat_map(|work| {
            let (views, failure) = match &self.program {
                crate::task::RuntimeProgramOwner::Plan(plan) => match work.views(plan) {
                    Ok(views) => (Some(views), None),
                    Err(error) => (None, Some(error)),
                },
                crate::task::RuntimeProgramOwner::Awbc(_) => (
                    None,
                    Some(crate::value::AwbcRuntimeValueSnapshotError::Message {
                        message: "native queued work has no original Plan executable".into(),
                    }),
                ),
            };
            views
                .into_iter()
                .flatten()
                .map(Ok)
                .chain(failure.into_iter().map(Err))
        })
    }

    fn active_function(&self) -> Option<&FunctionCallFrame> {
        self.control_stack
            .iter()
            .rev()
            .find_map(|entry| match &entry.kind {
                FlowControlStackEntryKind::FunctionCall(frame) => Some(frame),
                _ => None,
            })
    }

    #[cfg(test)]
    fn inert_rollback_image(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<NativeFlowExecutionFrameRollbackImage, String> {
        self.admit_owned_values(
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                owner.clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
            None,
        )
        .map_err(|error| error.to_string())?;
        self.snapshot_with_admitted_values(owner)
    }

    fn snapshot_with_admitted_values(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<NativeFlowExecutionFrameRollbackImage, String> {
        self.snapshot_detached_with_admitted_values(owner)
            .map(|frame| frame.bind_program(owner.clone()))
    }

    fn snapshot_detached_with_admitted_values(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<NativeFlowExecutionFrameRollbackImage<()>, String> {
        self.ensure_program_owner(owner)?;
        Ok(NativeFlowExecutionFrameRollbackImage {
            program: (),
            presentation_bank: self.presentation_bank,
            line_cursor: self.line_cursor,
            pending_ops: self
                .pending_ops
                .iter()
                .map(|op| NativePendingWorkRollbackImage::from_admitted_live(op, owner))
                .collect::<Result<_, String>>()?,
            control_stack: self
                .control_stack
                .iter()
                .map(|entry| entry.inert_rollback_image(owner))
                .collect::<Result<_, String>>()?,
            await_observer: self
                .await_observer
                .as_ref()
                .map(|state| state.snapshot_with_admitted_values(owner).map(Box::new))
                .transpose()?,
            root_cleanups: self.root_cleanups.clone(),
            env: self.env.snapshot_admitted(owner)?,
            observations:
                crate::observation::RuntimeObservationSaveSnapshot::from_admitted_live_for_program(
                    &self.observations,
                    owner,
                )?,
            stream_states: self
                .stream_states
                .iter()
                .map(|(id, state)| Ok((id.clone(), state.snapshot_admitted(owner)?)))
                .collect::<Result<_, String>>()?,
            invocation_result: self
                .invocation_result
                .as_ref()
                .map(|(program, value)| {
                    crate::value::AwbcRuntimeValueSnapshot::from_admitted_runtime_value(
                        value, owner,
                    )
                    .map(|snapshot| (*program, snapshot))
                    .map_err(|error| error.to_string())
                })
                .transpose()?,
            selected_dialogue_result: self
                .selected_dialogue_result
                .as_ref()
                .map(|value| {
                    crate::value::AwbcRuntimeValueSnapshot::from_admitted_runtime_value(
                        value, owner,
                    )
                    .map_err(|error| error.to_string())
                })
                .transpose()?,
            pending_child_line_operation: self
                .pending_child_line_operation
                .as_ref()
                .map(|pending| dialogue::PendingLineOperation::from_live(pending, owner))
                .transpose()?,
            lexical_exit: self
                .lexical_exit
                .as_ref()
                .map(|exit| exit.snapshot(owner))
                .transpose()?,
            status: self.status.snapshot_with_admitted_values(owner)?,
        })
    }

    #[cfg(test)]
    fn from_rollback_image(
        image: NativeFlowExecutionFrameRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        image
            .admit_owned_values(
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    owner.clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
                None,
            )
            .map_err(|error| error.to_string())?;
        Self::from_image_with_admitted_values(image, owner)
    }

    fn from_image_with_admitted_values(
        image: NativeFlowExecutionFrameRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        image.ensure_program_owner(owner)?;
        Ok(Self {
            program: image.program,
            presentation_bank: image.presentation_bank,
            line_cursor: image.line_cursor,
            pending_ops: image
                .pending_ops
                .into_iter()
                .map(|op| op.into_admitted_live(owner))
                .collect::<Result<_, String>>()?,
            control_stack: image
                .control_stack
                .into_iter()
                .map(|entry| FlowControlStackEntry::from_rollback_image(entry, owner))
                .collect::<Result<_, String>>()?,
            await_observer: image
                .await_observer
                .map(|state| {
                    AwaitState::from_image_with_admitted_values(*state, owner).map(Box::new)
                })
                .transpose()?,
            root_cleanups: image.root_cleanups,
            env: image.env.into_admitted_live(owner)?,
            observations: image.observations.into_admitted_live_for_program(owner)?,
            stream_states: image
                .stream_states
                .into_iter()
                .map(|(id, state)| Ok((id, StreamRuntimeState::from_rollback_image(state, owner)?)))
                .collect::<Result<_, String>>()?,
            invocation_result: image
                .invocation_result
                .map(|(root, value)| {
                    value
                        .into_admitted_runtime_value(owner)
                        .map(|value| (root, value))
                        .map_err(|error| error.to_string())
                })
                .transpose()?,
            selected_dialogue_result: image
                .selected_dialogue_result
                .map(|saved| {
                    saved
                        .into_admitted_runtime_value(owner)
                        .map_err(|error| error.to_string())
                })
                .transpose()?,
            pending_child_line_operation: image
                .pending_child_line_operation
                .map(|pending| pending.into_live(owner))
                .transpose()?,
            lexical_exit: image
                .lexical_exit
                .map(|exit| exit.into_live(owner))
                .transpose()?,
            status: FlowFiberStatus::from_image_with_admitted_values(image.status, owner)?,
        })
    }
}

/// Stable executor-local identity. It is allocated independently from a
/// plan node so an old child completion cannot be attributed to a later run.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Deserialize,
    serde::Serialize,
)]
pub struct FlowFiberId(u64);

impl FlowFiberId {
    #[must_use]
    pub(crate) const fn from_executor_ordinal(ordinal: u64) -> Self {
        Self(ordinal)
    }

    fn matches_persistent(self, persistent: RuntimePersistentFiberId) -> bool {
        self.0.checked_add(1) == Some(persistent.get())
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum FlowFiberOwner {
    Executor,
    FlowDefer {
        scope: usize,
        registration: crate::runtime_id::RuntimeDeferRegistrationId,
        site: crate::runtime_id::RuntimeDeferSiteId,
    },
    RootReducer {
        entry: EntryRuntimeId,
    },
    LineTask(LineTaskFiberOwner),
    DialogueEffectCallback {
        activation: crate::runtime_id::RuntimeDialogueEffectCallbackActivationId,
        closing: bool,
    },
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LineTaskFiberOwner {
    pub(crate) tag: LineTaskWorkTag,
    pub(crate) join_policy: ChildJoinPolicy,
    pub(crate) cancel_policy: ChildCancelPolicy,
    pub(crate) closing: bool,
    pub(crate) defer_parent: Option<defer::NativeDeferParent>,
}

impl FlowFiberOwner {
    fn owns_flow_defers(&self) -> bool {
        matches!(self, Self::Executor | Self::FlowDefer { .. })
    }

    fn has_joined_work(&self) -> bool {
        !matches!(
            self,
            Self::LineTask(LineTaskFiberOwner {
                join_policy: ChildJoinPolicy::Detached,
                ..
            })
        )
    }

    fn requests_scope_close(&self) -> bool {
        matches!(
            self,
            Self::LineTask(LineTaskFiberOwner { closing: true, .. })
                | Self::DialogueEffectCallback { closing: true, .. }
        )
    }

    fn dialogue_activation(&self) -> Option<&DialogueActivationId> {
        match self {
            Self::LineTask(owner) => Some(owner.tag.activation_id()),
            Self::DialogueEffectCallback { activation, .. } => Some(activation.dialogue()),
            Self::Executor | Self::FlowDefer { .. } | Self::RootReducer { .. } => None,
        }
    }
}

fn flow_fiber_line_handle_tokens(
    fiber: &FlowFiber,
) -> Result<BTreeSet<crate::runtime_id::RuntimeLineHandleToken>, crate::line_task::LineRuntimeError>
{
    let mut tokens = flow_fiber_line_handle_owners(fiber)?
        .into_keys()
        .collect::<BTreeSet<_>>();
    if let Some(selected) = &fiber.frame.selected_dialogue_result {
        for handle in selected
            .view()
            .line_handle_projection()
            .map_err(|_| crate::line_task::LineRuntimeError::InvalidHandlePayload)?
        {
            tokens.insert(handle.token().clone());
        }
    }
    if let Some(value) = fiber
        .frame
        .lexical_exit
        .as_ref()
        .filter(|exit| exit.action.pending_return_value().is_none())
        .and_then(|exit| exit.action.value())
    {
        for handle in value
            .view()
            .line_handle_projection()
            .map_err(|_| crate::line_task::LineRuntimeError::InvalidHandlePayload)?
        {
            if !tokens.insert(handle.token().clone()) {
                return Err(crate::line_task::LineRuntimeError::DuplicateHandleOccurrence);
            }
        }
    }
    Ok(tokens)
}

fn flow_fiber_line_handle_owners(
    fiber: &FlowFiber,
) -> Result<
    BTreeMap<
        crate::runtime_id::RuntimeLineHandleToken,
        crate::value::ownership::RuntimeOwnedSlotId,
    >,
    crate::line_task::LineRuntimeError,
> {
    let mut owners = BTreeMap::new();
    for (local, value) in fiber.frame.env.bindings() {
        let owner = fiber.frame.owned_local_slot(fiber.execution, local);
        for handle in value
            .view()
            .line_handle_projection()
            .map_err(|_| crate::line_task::LineRuntimeError::InvalidHandlePayload)?
        {
            if owners.insert(handle.token().clone(), owner).is_some() {
                return Err(crate::line_task::LineRuntimeError::DuplicateHandleOccurrence);
            }
        }
    }
    for (frame_index, entry) in fiber.frame.control_stack.iter().enumerate() {
        if let FlowControlStackEntryKind::Scope { defers, .. } = &entry.kind {
            for registration in &defers.deferred {
                for (ordinal, value) in registration.packet.captures().iter().enumerate() {
                    let ordinal = u32::try_from(ordinal)
                        .map_err(|_| crate::line_task::LineRuntimeError::OwnedSlotOverflow)?;
                    let owner = if let Some(activation) = fiber.owner.dialogue_activation() {
                        crate::value::ownership::RuntimeOwnedSlotId::LineDeferCapture {
                            execution: fiber.execution,
                            activation: *activation,
                            registration: registration.packet.id(),
                            ordinal,
                        }
                    } else {
                        crate::value::ownership::RuntimeOwnedSlotId::NativeDeferCapture {
                            execution: fiber.execution,
                            fiber: fiber.persistent_id,
                            registration: registration.packet.id(),
                            ordinal,
                        }
                    };
                    for handle in value
                        .view()
                        .line_handle_projection()
                        .map_err(|_| crate::line_task::LineRuntimeError::InvalidHandlePayload)?
                    {
                        if owners.insert(handle.token().clone(), owner).is_some() {
                            return Err(
                                crate::line_task::LineRuntimeError::DuplicateHandleOccurrence,
                            );
                        }
                    }
                }
            }
        }
        let FlowControlStackEntryKind::FormatAttempt(frame) = &entry.kind else {
            continue;
        };
        let frame_index = u32::try_from(frame_index)
            .map_err(|_| crate::line_task::LineRuntimeError::OwnedSlotOverflow)?;
        for (ordinal, value) in frame.values.iter().enumerate() {
            let Some(value) = value else {
                continue;
            };
            let ordinal = u32::try_from(ordinal)
                .map_err(|_| crate::line_task::LineRuntimeError::OwnedSlotOverflow)?;
            let owner = crate::value::ownership::RuntimeOwnedSlotId::NativeFormatOperand {
                execution: fiber.execution,
                fiber: fiber.persistent_id,
                frame: frame_index,
                attempt: frame.attempt,
                ordinal,
            };
            for handle in value
                .view()
                .line_handle_projection()
                .map_err(|_| crate::line_task::LineRuntimeError::InvalidHandlePayload)?
            {
                if owners.insert(handle.token().clone(), owner).is_some() {
                    return Err(crate::line_task::LineRuntimeError::DuplicateHandleOccurrence);
                }
            }
        }
    }
    use crate::value::ownership::RuntimeOwnedSlotId;
    let result = fiber.frame.invocation_result.as_ref().map(|(_, value)| {
        (
            RuntimeOwnedSlotId::ProgramResult {
                execution: fiber.execution,
                fiber: fiber.persistent_id,
            },
            value,
        )
    });
    let pending_return = fiber
        .frame
        .lexical_exit
        .as_ref()
        .and_then(|exit| exit.action.pending_return_value())
        .map(|value| {
            (
                RuntimeOwnedSlotId::NativePendingReturn {
                    execution: fiber.execution,
                    fiber: fiber.persistent_id,
                },
                value,
            )
        });
    let pending_flow_inputs = fiber
        .frame
        .lexical_exit
        .as_ref()
        .and_then(|exit| match &exit.action {
            defer::NativeLexicalExitAction::Goto { transfer, .. } => {
                Some(transfer.arguments.as_ref())
            }
            _ => None,
        })
        .into_iter()
        .flatten()
        .map(|argument| {
            (
                RuntimeOwnedSlotId::NativePendingFlowInput {
                    execution: fiber.execution,
                    fiber: fiber.persistent_id,
                    parameter: argument.parameter,
                },
                &argument.value,
            )
        });
    for (owner, value) in result
        .into_iter()
        .chain(pending_return)
        .chain(pending_flow_inputs)
    {
        for handle in value
            .view()
            .line_handle_projection()
            .map_err(|_| crate::line_task::LineRuntimeError::InvalidHandlePayload)?
        {
            if owners.insert(handle.token().clone(), owner).is_some() {
                return Err(crate::line_task::LineRuntimeError::DuplicateHandleOccurrence);
            }
        }
    }
    Ok(owners)
}

/// The line's ledger owns only locally issued handles outside pending packets.
/// Received handles are reconciled through the published issuer inventory.
fn line_child_owned_tokens(
    fiber: &FlowFiber,
) -> Result<BTreeSet<crate::runtime_id::RuntimeLineHandleToken>, crate::line_task::LineRuntimeError>
{
    let activation = fiber
        .owner
        .dialogue_activation()
        .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
    let physical = flow_fiber_line_handle_owners(fiber)?;
    Ok(flow_fiber_line_handle_tokens(fiber)?
        .into_iter()
        .filter(|token| {
            token.activation() == activation
                && !physical.get(token).is_some_and(|slot| {
                    matches!(
                        slot,
                        crate::value::ownership::RuntimeOwnedSlotId::LineDeferCapture { .. }
                    )
                })
        })
        .collect())
}

/// Opaque control frame retained by the native executor. Its kind and mutation
/// remain owned by that executor; the public frame storage role carries it.
#[derive(Debug, PartialEq)]
pub struct FlowControlStackEntry {
    pub(crate) kind: FlowControlStackEntryKind,
}

/// One deterministic cleanup effect registered against a lexical flow scope.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct FlowScopeCleanup {
    source: NativeSourceOperation,
}

impl FlowScopeCleanup {
    fn declaration<'a>(&self, plan: &'a RuntimePlan) -> Option<(&'a str, &'a LineEffectRequest)> {
        match self.source.operation(plan)? {
            FlowOp::RegisterCleanup { key, effect } => Some((key, effect)),
            _ => None,
        }
    }
}

/// Structured frame kind for the minimal flow executor.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: crate::value::InertRuntimeValueStorage, Function: serde::Serialize, Format: serde::Serialize",
        deserialize = "V: crate::value::InertRuntimeValueStorage, Function: serde::Deserialize<'de>, Format: serde::Deserialize<'de>"
    )
)]
pub(crate) enum FlowControlStackEntryKind<
    Function = FunctionCallFrame,
    Format = NativeFormatAttemptFrame,
    V = RuntimeValue,
> {
    Scope {
        origin: crate::scope::RuntimeScopeFrameOrigin,
        cleanups: Vec<FlowScopeCleanup>,
        match_guard: Option<flow::match_guard::NativeMatchGuardContinuation>,
        defers: defer::NativeLexicalDeferScope<V>,
    },
    Loop {
        source: NativeSourceOperation,
    },
    While {
        source: NativeSourceOperation,
    },
    WhileLet {
        source: NativeSourceOperation,
    },
    For {
        source: NativeSourceOperation,
    },
    /// One source-ordered formatter occurrence. The frame remains the sole
    /// outcome authority until its matching FormatContent expression consumes it.
    FormatAttempt(Format),
    /// Typed function-call return boundary. The callee's scope and any nested
    /// loop/scope frames are unwound before the returned value is admitted to
    /// the caller's result pattern.
    FunctionCall(Function),
}

impl<F, A, V> FlowControlStackEntryKind<F, A, V> {
    fn loop_source(&self) -> Option<&NativeSourceOperation> {
        match self {
            Self::Loop { source }
            | Self::While { source }
            | Self::WhileLet { source }
            | Self::For { source } => Some(source),
            _ => None,
        }
    }
}

impl<O, P, V>
    FlowControlStackEntryKind<FunctionCallFrame<O, P>, NativeFormatAttemptFrame<V, O>, V>
{
    fn owns_runtime_scope(&self) -> bool {
        match self {
            Self::Scope { .. } => true,
            Self::FunctionCall(frame) => frame.function_scope,
            Self::FormatAttempt(frame) => frame.active.is_some(),
            Self::Loop { .. } | Self::While { .. } | Self::WhileLet { .. } | Self::For { .. } => {
                false
            }
        }
    }
}

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: crate::value::InertRuntimeValueStorage, O: serde::Serialize",
        deserialize = "V: crate::value::InertRuntimeValueStorage, O: serde::Deserialize<'de>"
    )
)]
pub(crate) struct NativeFormatAttemptFrame<V = RuntimeValue, O = NativePendingWork> {
    pub(crate) attempt: RuntimeFormatAttemptId,
    pub(crate) context: crate::value::RuntimeFormatContext,
    pub(crate) values: Vec<Option<V>>,
    pub(crate) first_recoverable: Option<String>,
    pub(crate) next_operand: usize,
    pub(crate) active: Option<NativeFormatOperandFrame<O>>,
}

type NativeFormatAttemptRollbackImage = NativeFormatAttemptFrame<
    crate::value::AwbcRuntimeValueSnapshot,
    NativePendingWorkRollbackImage,
>;

type NativeFormatOperandRollbackImage = NativeFormatOperandFrame<NativePendingWorkRollbackImage>;

impl Clone for NativeFormatAttemptRollbackImage {
    fn clone(&self) -> Self {
        Self {
            attempt: self.attempt,
            context: self.context.clone(),
            values: self.values.clone(),
            first_recoverable: self.first_recoverable.clone(),
            next_operand: self.next_operand,
            active: self.active.clone(),
        }
    }
}

impl Clone for NativeFormatOperandRollbackImage {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            caller_pending_ops: self.caller_pending_ops.clone(),
        }
    }
}

impl NativeFormatAttemptFrame {
    fn inert_rollback_image(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<NativeFormatAttemptRollbackImage, String> {
        Ok(NativeFormatAttemptRollbackImage {
            attempt: self.attempt,
            context: self.context.clone(),
            values: self
                .values
                .iter()
                .map(|value| {
                    value
                        .as_ref()
                        .map(|value| {
                            crate::value::AwbcRuntimeValueSnapshot::from_admitted_runtime_value(
                                value, owner,
                            )
                            .map_err(|error| error.to_string())
                        })
                        .transpose()
                })
                .collect::<Result<_, String>>()?,
            first_recoverable: self.first_recoverable.clone(),
            next_operand: self.next_operand,
            active: self
                .active
                .as_ref()
                .map(
                    |active| -> Result<NativeFormatOperandRollbackImage, String> {
                        Ok(NativeFormatOperandRollbackImage {
                            source: active.source.clone(),
                            caller_pending_ops: active
                                .caller_pending_ops
                                .iter()
                                .map(|op| {
                                    NativePendingWorkRollbackImage::from_admitted_live(op, owner)
                                })
                                .collect::<Result<_, String>>()?,
                        })
                    },
                )
                .transpose()?,
        })
    }

    fn from_rollback_image(
        image: NativeFormatAttemptRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        Ok(Self {
            attempt: image.attempt,
            context: image.context,
            values: image
                .values
                .into_iter()
                .map(|value| {
                    value
                        .map(|saved| {
                            saved
                                .into_admitted_runtime_value(owner)
                                .map_err(|error| error.to_string())
                        })
                        .transpose()
                })
                .collect::<Result<_, String>>()?,
            first_recoverable: image.first_recoverable,
            next_operand: image.next_operand,
            active: image
                .active
                .map(|active| -> Result<NativeFormatOperandFrame, String> {
                    Ok(NativeFormatOperandFrame {
                        source: active.source,
                        caller_pending_ops: active
                            .caller_pending_ops
                            .into_iter()
                            .map(|op| op.into_admitted_live(owner))
                            .collect::<Result<_, String>>()?,
                    })
                })
                .transpose()?,
        })
    }
}

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeFormatOperandFrame<O = NativePendingWork> {
    pub(super) source: NativeSourceOperation,
    pub(crate) caller_pending_ops: VecDeque<O>,
}

/// One invocation frame shared by direct and value-based function calls.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FunctionCallFrame<
    O = NativePendingWork,
    P = crate::value::RuntimeCallablePendingGroup,
> {
    #[serde(with = "crate::plan::code::function_coordinate")]
    site: crate::runtime_id::RuntimeFunctionSiteId,
    #[serde(with = "crate::program_types::effect_instantiation_lease")]
    type_instantiation: Option<Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
    function_scope: bool,
    caller_pending_ops: VecDeque<O>,
    continuation: FunctionReturnContinuation<P>,
}

type FunctionCallFrameRollbackImage =
    FunctionCallFrame<NativePendingWorkRollbackImage, crate::value::RuntimeCallablePendingSnapshot>;

impl<O, P> FunctionCallFrame<O, P> {
    fn original_caller_result<'plan>(
        &self,
        plan: &'plan RuntimePlan,
    ) -> Option<&'plan RuntimePattern> {
        self.continuation.call_source()?.call_result(plan)
    }
}

impl Clone for FunctionCallFrameRollbackImage {
    fn clone(&self) -> Self {
        Self {
            site: self.site,
            type_instantiation: self.type_instantiation.clone(),
            function_scope: self.function_scope,
            caller_pending_ops: self.caller_pending_ops.clone(),
            continuation: self.continuation.clone(),
        }
    }
}

type FlowControlStackEntryRollbackImage = FlowControlStackEntryKind<
    FunctionCallFrameRollbackImage,
    NativeFormatAttemptRollbackImage,
    crate::value::AwbcRuntimeValueSnapshot,
>;

impl Clone for FlowControlStackEntryRollbackImage {
    fn clone(&self) -> Self {
        match self {
            Self::Scope {
                origin,
                cleanups,
                match_guard,
                defers,
            } => Self::Scope {
                origin: *origin,
                cleanups: cleanups.clone(),
                match_guard: match_guard.clone(),
                defers: defers.clone(),
            },
            Self::Loop { source } => Self::Loop {
                source: source.clone(),
            },
            Self::While { source } => Self::While {
                source: source.clone(),
            },
            Self::WhileLet { source } => Self::WhileLet {
                source: source.clone(),
            },
            Self::For { source } => Self::For {
                source: source.clone(),
            },
            Self::FormatAttempt(frame) => Self::FormatAttempt(frame.clone()),
            Self::FunctionCall(frame) => Self::FunctionCall(frame.clone()),
        }
    }
}

impl FlowControlStackEntry {
    fn inert_rollback_image(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<FlowControlStackEntryRollbackImage, String> {
        Ok(match &self.kind {
            FlowControlStackEntryKind::FormatAttempt(frame) => {
                FlowControlStackEntryRollbackImage::FormatAttempt(
                    frame.inert_rollback_image(owner)?,
                )
            }
            FlowControlStackEntryKind::FunctionCall(frame) => {
                let continuation = frame.continuation.snapshot_with_admitted_packet(owner)?;
                FlowControlStackEntryRollbackImage::FunctionCall(FunctionCallFrameRollbackImage {
                    site: frame.site,
                    type_instantiation: frame.type_instantiation.clone(),
                    function_scope: frame.function_scope,
                    caller_pending_ops: frame
                        .caller_pending_ops
                        .iter()
                        .map(|op| NativePendingWorkRollbackImage::from_admitted_live(op, owner))
                        .collect::<Result<_, String>>()?,
                    continuation,
                })
            }
            FlowControlStackEntryKind::Scope {
                origin,
                cleanups,
                match_guard,
                defers,
            } => FlowControlStackEntryRollbackImage::Scope {
                origin: *origin,
                cleanups: cleanups.clone(),
                match_guard: match_guard.clone(),
                defers: defer::NativeLexicalDeferScopeImage::from_live(defers, owner)?,
            },
            FlowControlStackEntryKind::Loop { source } => {
                FlowControlStackEntryRollbackImage::Loop {
                    source: source.clone(),
                }
            }
            FlowControlStackEntryKind::While { source } => {
                FlowControlStackEntryRollbackImage::While {
                    source: source.clone(),
                }
            }
            FlowControlStackEntryKind::WhileLet { source } => {
                FlowControlStackEntryRollbackImage::WhileLet {
                    source: source.clone(),
                }
            }
            FlowControlStackEntryKind::For { source } => FlowControlStackEntryRollbackImage::For {
                source: source.clone(),
            },
        })
    }

    fn from_rollback_image(
        image: FlowControlStackEntryRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        let kind = match image {
            FlowControlStackEntryRollbackImage::Scope {
                origin,
                cleanups,
                match_guard,
                defers,
            } => FlowControlStackEntryKind::Scope {
                origin,
                cleanups,
                match_guard,
                defers: defers.into_live(owner)?,
            },
            FlowControlStackEntryRollbackImage::Loop { source } => {
                FlowControlStackEntryKind::Loop { source }
            }
            FlowControlStackEntryRollbackImage::While { source } => {
                FlowControlStackEntryKind::While { source }
            }
            FlowControlStackEntryRollbackImage::WhileLet { source } => {
                FlowControlStackEntryKind::WhileLet { source }
            }
            FlowControlStackEntryRollbackImage::For { source } => {
                FlowControlStackEntryKind::For { source }
            }
            FlowControlStackEntryRollbackImage::FormatAttempt(frame) => {
                FlowControlStackEntryKind::FormatAttempt(
                    NativeFormatAttemptFrame::from_rollback_image(frame, owner)?,
                )
            }
            FlowControlStackEntryRollbackImage::FunctionCall(FunctionCallFrameRollbackImage {
                site,
                type_instantiation,
                function_scope,
                caller_pending_ops,
                continuation,
            }) => {
                let continuation = FunctionReturnContinuation::from_image_with_admitted_packet(
                    continuation,
                    owner,
                )?;
                FlowControlStackEntryKind::FunctionCall(FunctionCallFrame {
                    site,
                    type_instantiation,
                    function_scope,
                    caller_pending_ops: caller_pending_ops
                        .into_iter()
                        .map(|op| op.into_admitted_live(owner))
                        .collect::<Result<_, String>>()?,
                    continuation,
                })
            }
        };
        Ok(Self { kind })
    }
}

impl FunctionCallFrame {
    fn new(
        site: crate::runtime_id::RuntimeFunctionSiteId,
        continuation: FunctionReturnContinuation,
    ) -> Self {
        Self {
            site,
            type_instantiation: None,
            function_scope: false,
            caller_pending_ops: VecDeque::new(),
            continuation,
        }
    }
}

/// The caller operation resumed after an invocation returns. A default
/// resumes its materialization plan without reevaluating source operands.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum FunctionReturnContinuation<P = crate::value::RuntimeCallablePendingGroup> {
    /// A synchronous expression body returns to its live evaluator. The
    /// original site and caller queue still belong to the same call frame.
    #[serde(skip)]
    Expression,
    RootInitializer {
        entry: EntryRuntimeId,
    },
    RootReducer {
        entry: EntryRuntimeId,
    },
    Program {
        program: arcweft_id::runtime_program::RuntimePureProgramId,
    },
    Function {
        #[serde(with = "crate::plan::code::function_coordinate")]
        site: crate::runtime_id::RuntimeFunctionSiteId,
    },
    CallableDefault {
        pending: P,
        source: NativeSourceOperation,
    },
    Bind {
        source: NativeSourceOperation,
    },
}

type FunctionReturnContinuationRollbackImage =
    FunctionReturnContinuation<crate::value::RuntimeCallablePendingSnapshot>;

impl<P> FunctionReturnContinuation<P> {
    /// A nested invocation resumes the same task instead of ending its work.
    const fn returns_to_caller(&self) -> bool {
        matches!(self, Self::Expression) || self.call_source().is_some()
    }

    const fn call_source(&self) -> Option<&NativeSourceOperation> {
        match self {
            Self::CallableDefault { source, .. } | Self::Bind { source } => Some(source),
            _ => None,
        }
    }
}

impl Clone for FunctionReturnContinuationRollbackImage {
    fn clone(&self) -> Self {
        match self {
            Self::Expression => Self::Expression,
            Self::RootInitializer { entry } => Self::RootInitializer {
                entry: entry.clone(),
            },
            Self::RootReducer { entry } => Self::RootReducer {
                entry: entry.clone(),
            },
            Self::Program { program } => Self::Program { program: *program },
            Self::Function { site } => Self::Function { site: *site },
            Self::CallableDefault { pending, source } => Self::CallableDefault {
                pending: pending.clone(),
                source: source.clone(),
            },
            Self::Bind { source } => Self::Bind {
                source: source.clone(),
            },
        }
    }
}

impl FunctionReturnContinuation {
    fn snapshot_with_admitted_packet(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<FunctionReturnContinuationRollbackImage, String> {
        Ok(match self {
            Self::Expression => {
                return Err(
                    "a synchronous expression invocation has no suspended return continuation"
                        .into(),
                );
            }
            Self::RootInitializer { entry } => {
                FunctionReturnContinuationRollbackImage::RootInitializer {
                    entry: entry.clone(),
                }
            }
            Self::RootReducer { entry } => FunctionReturnContinuationRollbackImage::RootReducer {
                entry: entry.clone(),
            },
            Self::Program { program } => {
                FunctionReturnContinuationRollbackImage::Program { program: *program }
            }
            Self::Function { site } => {
                FunctionReturnContinuationRollbackImage::Function { site: *site }
            }
            Self::CallableDefault { pending, source } => {
                FunctionReturnContinuationRollbackImage::CallableDefault {
                    pending: crate::value::RuntimeCallablePendingSnapshot::from_live_admitted(
                        pending, owner,
                    )
                    .map_err(|error| error.to_string())?,
                    source: source.clone(),
                }
            }
            Self::Bind { source } => FunctionReturnContinuationRollbackImage::Bind {
                source: source.clone(),
            },
        })
    }

    #[cfg(test)]
    fn from_rollback_image(
        image: FunctionReturnContinuationRollbackImage,
        site: crate::runtime_id::RuntimeFunctionSiteId,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        image
            .admit_header_and_packet(
                site,
                &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                    owner.clone(),
                    crate::entry::RuntimeSchemaLimits::engine_default(),
                ),
            )
            .map_err(|error| error.to_string())?;
        Self::from_image_with_admitted_packet(image, owner)
    }

    fn from_image_with_admitted_packet(
        image: FunctionReturnContinuationRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        Ok(match image {
            FunctionReturnContinuationRollbackImage::Expression => {
                return Err(
                    "a synchronous expression invocation cannot resume without its live evaluator"
                        .into(),
                );
            }
            FunctionReturnContinuationRollbackImage::RootInitializer { entry } => {
                Self::RootInitializer { entry }
            }
            FunctionReturnContinuationRollbackImage::RootReducer { entry } => {
                Self::RootReducer { entry }
            }
            FunctionReturnContinuationRollbackImage::Program { program } => {
                Self::Program { program }
            }
            FunctionReturnContinuationRollbackImage::Function { site: target } => {
                Self::Function { site: target }
            }
            FunctionReturnContinuationRollbackImage::CallableDefault { pending, source } => {
                Self::CallableDefault {
                    pending: pending
                        .into_live_admitted(owner)
                        .map_err(|error| error.to_string())?,
                    source,
                }
            }
            FunctionReturnContinuationRollbackImage::Bind { source } => Self::Bind { source },
        })
    }
}

/// Failure to select an explicit flow program before execution.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum EngineStartError {
    #[error("runtime flow `{flow}` does not exist")]
    MissingFlow { flow: String },
    #[error("runtime entry `{entry}` does not exist")]
    MissingEntry { entry: String },
    #[error("runtime entry `{entry}` does not select one flow")]
    EntryDoesNotSelectFlow { entry: String },
    #[error("runtime engine already has a selected flow")]
    AlreadyStarted,
    #[error("runtime Flow invocation is invalid: {message}")]
    InvalidFlowInvocation { message: String },
    #[error("runtime entry `{entry}` failed root startup validation: {message}")]
    InvalidRootStartup { entry: String, message: String },
}

/// Execution phase of the sole dialogue activation owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum DialogueRuntimePhase {
    Activating,
    Ready,
    Closing,
    Publishing,
}

/// Published projection of a suspended dialogue activation.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueExecutionStatus {
    activation: DialogueActivationId,
    phase: DialogueRuntimePhase,
}

impl DialogueExecutionStatus {
    pub(crate) const fn new(activation: DialogueActivationId, phase: DialogueRuntimePhase) -> Self {
        Self { activation, phase }
    }

    #[must_use]
    pub const fn activation(&self) -> &DialogueActivationId {
        &self.activation
    }

    #[must_use]
    pub const fn phase(&self) -> DialogueRuntimePhase {
        self.phase
    }

    /// Only the reveal phase accepts presentation progression.
    #[must_use]
    pub const fn waiting_presentation_activation(&self) -> Option<&DialogueActivationId> {
        match self.phase {
            DialogueRuntimePhase::Ready => Some(&self.activation),
            DialogueRuntimePhase::Activating
            | DialogueRuntimePhase::Closing
            | DialogueRuntimePhase::Publishing => None,
        }
    }
}

/// High-level flow status for the minimal runtime spine.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub enum FlowFiberStatus<A = AwaitState, M = WaitingManyStatus, H = HostCallState, C = ChoiceState>
{
    Running,
    ActionWaiting(ActionWaitingStatus),
    DurationWaiting(crate::time::LogicalWait),
    Dialogue(DialogueExecutionStatus),
    NeedWaiting(Box<A>),
    WaitingMany(M),
    HostCall(H),
    Choice(C),
    Done(FlowExit),
    Failed(String),
}

type FlowFiberStatusRollbackImage = FlowFiberStatus<
    AwaitStateRollbackImage,
    WaitingManyStatus<AwaitManyStateRollbackImage, fanout::ProgramFanoutRollbackImage>,
    host_call::NativeHostCallContinuation,
    choice::NativeChoiceContinuation,
>;

impl Clone for WaitingManyStatus<AwaitManyStateRollbackImage, fanout::ProgramFanoutRollbackImage> {
    fn clone(&self) -> Self {
        match self {
            Self::Native(state) => Self::Native(state.clone()),
            Self::Program(state) => Self::Program(state.clone()),
            Self::Observed(progress) => Self::Observed(progress.clone()),
        }
    }
}

impl Clone for FlowFiberStatusRollbackImage {
    fn clone(&self) -> Self {
        match self {
            Self::Running => Self::Running,
            Self::ActionWaiting(state) => Self::ActionWaiting(state.clone()),
            Self::DurationWaiting(wait) => Self::DurationWaiting(*wait),
            Self::Dialogue(activation) => Self::Dialogue(activation.clone()),
            Self::NeedWaiting(state) => Self::NeedWaiting(state.clone()),
            Self::WaitingMany(state) => Self::WaitingMany(state.clone()),
            Self::HostCall(state) => Self::HostCall(state.clone()),
            Self::Choice(state) => Self::Choice(state.clone()),
            Self::Done(exit) => Self::Done(exit.clone()),
            Self::Failed(message) => Self::Failed(message.clone()),
        }
    }
}

impl FlowFiberStatus {
    fn snapshot_with_admitted_values(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<FlowFiberStatusRollbackImage, String> {
        Ok(match self {
            Self::Running => FlowFiberStatusRollbackImage::Running,
            Self::ActionWaiting(state) => {
                FlowFiberStatusRollbackImage::ActionWaiting(state.clone())
            }
            Self::DurationWaiting(wait) => FlowFiberStatusRollbackImage::DurationWaiting(*wait),
            Self::Dialogue(activation) => {
                FlowFiberStatusRollbackImage::Dialogue(activation.clone())
            }
            Self::NeedWaiting(state) => FlowFiberStatusRollbackImage::NeedWaiting(Box::new(
                state.snapshot_with_admitted_values(owner)?,
            )),
            Self::WaitingMany(WaitingManyStatus::Native(state)) => {
                FlowFiberStatusRollbackImage::WaitingMany(WaitingManyStatus::Native(Box::new(
                    state.snapshot_with_admitted_values(owner)?,
                )))
            }
            Self::WaitingMany(WaitingManyStatus::Observed(progress)) => {
                FlowFiberStatusRollbackImage::WaitingMany(WaitingManyStatus::Observed(
                    progress.clone(),
                ))
            }
            Self::WaitingMany(WaitingManyStatus::Program(state)) => {
                FlowFiberStatusRollbackImage::WaitingMany(WaitingManyStatus::Program(Box::new(
                    state.snapshot_with_admitted_values(owner)?,
                )))
            }
            Self::HostCall(state) => FlowFiberStatusRollbackImage::HostCall(
                state
                    .continuation()
                    .cloned()
                    .ok_or("observed HostCall has no Native continuation")?,
            ),
            Self::Choice(state) => FlowFiberStatusRollbackImage::Choice(
                state
                    .continuation()
                    .cloned()
                    .ok_or("observed Choice has no Native continuation")?,
            ),
            Self::Done(exit) => FlowFiberStatusRollbackImage::Done(exit.clone()),
            Self::Failed(message) => FlowFiberStatusRollbackImage::Failed(message.clone()),
        })
    }

    fn from_image_with_admitted_values(
        image: FlowFiberStatusRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        Ok(match image {
            FlowFiberStatusRollbackImage::Running => Self::Running,
            FlowFiberStatusRollbackImage::ActionWaiting(state) => Self::ActionWaiting(state),
            FlowFiberStatusRollbackImage::DurationWaiting(wait) => Self::DurationWaiting(wait),
            FlowFiberStatusRollbackImage::Dialogue(activation) => Self::Dialogue(activation),
            FlowFiberStatusRollbackImage::NeedWaiting(state) => Self::NeedWaiting(Box::new(
                AwaitState::from_image_with_admitted_values(*state, owner)?,
            )),
            FlowFiberStatusRollbackImage::WaitingMany(WaitingManyStatus::Native(state)) => {
                Self::WaitingMany(WaitingManyStatus::Native(Box::new(
                    AwaitManyState::from_image_with_admitted_values(*state, owner)?,
                )))
            }
            FlowFiberStatusRollbackImage::WaitingMany(WaitingManyStatus::Observed(progress)) => {
                Self::WaitingMany(WaitingManyStatus::Observed(progress))
            }
            FlowFiberStatusRollbackImage::WaitingMany(WaitingManyStatus::Program(state)) => {
                Self::WaitingMany(WaitingManyStatus::Program(Box::new(
                    ProgramFanoutState::from_image_with_admitted_values(*state, owner)?,
                )))
            }
            FlowFiberStatusRollbackImage::HostCall(state) => {
                Self::HostCall(state.into_admitted_live(owner)?)
            }
            FlowFiberStatusRollbackImage::Choice(state) => {
                Self::Choice(state.into_admitted_live(owner)?)
            }
            FlowFiberStatusRollbackImage::Done(exit) => Self::Done(exit),
            FlowFiberStatusRollbackImage::Failed(message) => Self::Failed(message),
        })
    }
}

type StreamRuntimeStateRollbackImage = StreamRuntimeState<crate::value::AwbcRuntimeValueSnapshot>;

impl StreamRuntimeState {
    fn snapshot_admitted(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<StreamRuntimeStateRollbackImage, String> {
        Ok(StreamRuntimeStateRollbackImage {
            id: self.id.clone(),
            queue: self
                .queue
                .iter()
                .map(|value| {
                    crate::value::AwbcRuntimeValueSnapshot::from_admitted_runtime_value(
                        value.value(),
                        owner,
                    )
                    .map_err(|error| error.to_string())
                })
                .collect::<Result<_, String>>()?,
            closed: self.closed,
            emitted_count: self.emitted_count,
        })
    }

    fn from_rollback_image(
        image: StreamRuntimeStateRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        Ok(Self {
            id: image.id,
            queue: image
                .queue
                .into_iter()
                .map(|saved| {
                    saved
                        .into_admitted_runtime_value(owner)
                        .map(RuntimePayload)
                        .map_err(|error| error.to_string())
                })
                .collect::<Result<_, String>>()?,
            closed: image.closed,
            emitted_count: image.emitted_count,
        })
    }
}

/// String presentation style for high-level runtime flow status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlowStatusLabelStyle {
    /// Stable runtime-facing status used by host/bundle/player observations.
    Runtime,
    /// Existing CLI/debug spelling that preserves `FlowExit`'s `Debug` form.
    Debug,
    /// Coarse status used when only the status kind should be exposed.
    Compact,
}

/// Suspended `await ... with` state, including the original function context
/// retained while a Pending observer enters another function.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "H: serde::Serialize, P: serde::Serialize",
        deserialize = "H: serde::Deserialize<'de>, P: serde::Deserialize<'de>"
    )
)]
pub struct AwaitState<H = crate::task::RuntimeNeedHandle, P = RuntimeNeedPublication> {
    pub(crate) source_context: crate::value::RuntimeScopeFunctionContext,
    pub source: AwaitSource,
    pub handle: H,
    /// Last observed publication from the original producer.
    pub observed_through: Option<crate::task::RuntimeNeedPublicationCursor>,
    pub queued: VecDeque<P>,
}

impl<H, P> AwaitState<H, P> {
    pub(crate) fn host_observed_through(&self) -> Option<TaskPublicationCursor> {
        match self.observed_through {
            Some(crate::task::RuntimeNeedPublicationCursor::Task(cursor)) => Some(cursor),
            _ => None,
        }
    }
}

type AwaitStateRollbackImage = AwaitState<
    crate::task::RuntimeNeedHandleSaveSnapshot,
    crate::task::RuntimeNeedPublicationRollbackImage,
>;

impl Clone for AwaitStateRollbackImage {
    fn clone(&self) -> Self {
        Self {
            source_context: self.source_context.clone(),
            source: self.source.clone(),
            handle: self.handle.clone(),
            observed_through: self.observed_through,
            queued: self.queued.clone(),
        }
    }
}

impl AwaitState {
    #[cfg(test)]
    fn inert_rollback_image(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<AwaitStateRollbackImage, String> {
        rollback::SuspendedValues::admit_suspended_values(
            self,
            &mut crate::value::RuntimeRetainedValueAdmission::for_program(
                owner.clone(),
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
            None,
        )
        .map_err(|error| error.to_string())?;
        self.snapshot_with_admitted_values(owner)
    }

    fn snapshot_with_admitted_values(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<AwaitStateRollbackImage, String> {
        Ok(AwaitStateRollbackImage {
            source_context: self.source_context.clone(),
            source: self.source.clone(),
            handle: crate::task::RuntimeNeedHandleSaveSnapshot::from_live_admitted(
                &self.handle,
                Some(owner),
            )
            .map_err(|error| error.to_string())?,
            observed_through: self.observed_through,
            queued: self
                .queued
                .iter()
                .map(|publication| publication.snapshot_admitted(owner))
                .collect::<Result<_, String>>()?,
        })
    }

    fn from_image_with_admitted_values(
        image: AwaitStateRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        Ok(Self {
            source_context: image.source_context,
            source: image.source,
            handle: image
                .handle
                .into_live_admitted(owner)
                .map_err(|error| error.to_string())?,
            observed_through: image.observed_through,
            queued: image
                .queued
                .into_iter()
                .map(|publication| {
                    RuntimeNeedPublication::from_admitted_rollback_image(publication, owner)
                })
                .collect::<Result<_, String>>()?,
        })
    }
}

/// Typed Ready payload identity carried by a suspended Await across execution
/// tiers. Plan and AWBC type IDs are kept in their owning domains.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AwaitItemType {
    Plan(RuntimePlanTypeId),
    Awbc(AwbcTypeId),
}

/// The source of an Await status. Native execution retains its original opcode;
/// an AWBC observation exposes its own checked type without inventing Plan code.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub enum AwaitSource {
    Native(NativeAwaitSource),
    Awbc(AwbcTypeId),
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativeAwaitSource {
    operation: code_cursor::NativeSourceOperation,
    #[serde(with = "await_item_coordinate")]
    item_type: RuntimePlanTypeId,
}

mod await_item_coordinate {
    use crate::runtime_id::RuntimePlanTypeId;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::num::NonZeroU32;

    pub(super) fn serialize<S: Serializer>(
        value: &RuntimePlanTypeId,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.get().serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<RuntimePlanTypeId, D::Error> {
        NonZeroU32::deserialize(deserializer).map(RuntimePlanTypeId::from_accepted_ordinal)
    }
}

impl<H, P> AwaitState<H, P> {
    pub const fn item_type(&self) -> AwaitItemType {
        match &self.source {
            AwaitSource::Native(source) => AwaitItemType::Plan(source.item_type),
            AwaitSource::Awbc(item) => AwaitItemType::Awbc(*item),
        }
    }
}

/// Suspended bounded fanout await state.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "H: serde::Serialize, V: crate::value::InertRuntimeValueStorage, P: crate::value::InertRuntimeValueStorage",
        deserialize = "H: serde::Deserialize<'de>, V: crate::value::InertRuntimeValueStorage, P: crate::value::InertRuntimeValueStorage"
    )
)]
pub struct AwaitManyState<H = crate::task::RuntimeNeedHandle, V = RuntimeValue, P = RuntimePayload>
{
    source: NativeSourceOperation,
    pub(crate) source_context: crate::value::RuntimeScopeFunctionContext,
    pub base: H,
    pub captured: Vec<V>,
    pub items: Vec<V>,
    pub next_index: usize,
    pub in_flight: Vec<AwaitManyInFlight<H>>,
    pub results: Vec<Option<P>>,
}

type AwaitManyStateRollbackImage = AwaitManyState<
    crate::task::RuntimeNeedHandleSaveSnapshot,
    crate::value::AwbcRuntimeValueSnapshot,
    crate::value::AwbcRuntimeValueSnapshot,
>;

impl Clone for AwaitManyStateRollbackImage {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            source_context: self.source_context.clone(),
            base: self.base.clone(),
            captured: self.captured.clone(),
            items: self.items.clone(),
            next_index: self.next_index,
            in_flight: self.in_flight.clone(),
            results: self.results.clone(),
        }
    }
}

impl AwaitManyState {
    fn snapshot_with_admitted_values(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<AwaitManyStateRollbackImage, String> {
        let image = |value: &RuntimeValue| {
            crate::value::AwbcRuntimeValueSnapshot::from_admitted_runtime_value(value, owner)
                .map_err(|error| error.to_string())
        };
        Ok(AwaitManyStateRollbackImage {
            source: self.source.clone(),
            source_context: self.source_context.clone(),
            base: crate::task::RuntimeNeedHandleSaveSnapshot::from_live_admitted(
                &self.base,
                Some(owner),
            )
            .map_err(|error| error.to_string())?,
            captured: self.captured.iter().map(image).collect::<Result<_, _>>()?,
            items: self
                .items
                .iter()
                .map(image)
                .collect::<Result<_, String>>()?,
            next_index: self.next_index,
            in_flight: self
                .in_flight
                .iter()
                .map(|flight| {
                    Ok(AwaitManyInFlight {
                        index: flight.index,
                        observed_through: flight.observed_through,
                        handle: crate::task::RuntimeNeedHandleSaveSnapshot::from_live_admitted(
                            &flight.handle,
                            Some(owner),
                        )
                        .map_err(|error| error.to_string())?,
                    })
                })
                .collect::<Result<_, String>>()?,
            results: self
                .results
                .iter()
                .map(|result| {
                    result
                        .as_ref()
                        .map(|value| image(value.value()))
                        .transpose()
                })
                .collect::<Result<_, String>>()?,
        })
    }

    fn from_image_with_admitted_values(
        image: AwaitManyStateRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        let value = |saved: crate::value::AwbcRuntimeValueSnapshot| {
            saved
                .into_admitted_runtime_value(owner)
                .map_err(|error| error.to_string())
        };
        Ok(Self {
            source: image.source,
            source_context: image.source_context,
            base: image
                .base
                .into_live_admitted(owner)
                .map_err(|error| error.to_string())?,
            captured: image
                .captured
                .into_iter()
                .map(value)
                .collect::<Result<_, _>>()?,
            items: image
                .items
                .into_iter()
                .map(value)
                .collect::<Result<_, String>>()?,
            next_index: image.next_index,
            in_flight: image
                .in_flight
                .into_iter()
                .map(|flight| {
                    Ok(AwaitManyInFlight {
                        index: flight.index,
                        observed_through: flight.observed_through,
                        handle: flight
                            .handle
                            .into_live_admitted(owner)
                            .map_err(|error| error.to_string())?,
                    })
                })
                .collect::<Result<_, String>>()?,
            results: image
                .results
                .into_iter()
                .map(|result| {
                    result
                        .map(|saved| value(saved).map(RuntimePayload))
                        .transpose()
                })
                .collect::<Result<_, String>>()?,
        })
    }
}

/// One in-flight child task inside a bounded fanout await.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AwaitManyInFlight<H = crate::task::RuntimeNeedHandle> {
    pub index: usize,
    pub handle: H,
    pub observed_through: Option<TaskPublicationCursor>,
}

/// Shared status projection for both native and Product AwaitMany execution.
/// Native retains its complete continuation; Product reports a display-only
/// summary while its verified AWBC fiber remains the continuation authority.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub enum WaitingManyStatus<S = AwaitManyState, P = ProgramFanoutState> {
    Native(Box<S>),
    Program(Box<P>),
    Observed(AwaitManyProgress),
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AwaitManyProgress {
    pub task: TaskId,
    pub completed: usize,
    pub total: usize,
}

impl WaitingManyStatus {
    fn runtime_status_label(&self) -> String {
        match self {
            Self::Native(state) => format!(
                "waiting_many {} {}/{}",
                state.base.correlation().task_id,
                state.results.iter().filter(|value| value.is_some()).count(),
                state.results.len()
            ),
            Self::Observed(progress) => format!(
                "waiting_many {} {}/{}",
                progress.task, progress.completed, progress.total
            ),
            Self::Program(state) => format!(
                "waiting_many {} {}/{}",
                state.base.correlation().task_id,
                state
                    .results
                    .iter()
                    .filter(|result| result.is_some())
                    .count(),
                state.results.len()
            ),
        }
    }

    fn debug_status_label(&self) -> String {
        self.runtime_status_label()
    }
}

/// Terminal flow result observed by the minimal runtime.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum FlowExit {
    Done,
    Return(String),
}

impl FlowFiberStatus {
    pub fn status_label(&self, style: FlowStatusLabelStyle) -> String {
        match style {
            FlowStatusLabelStyle::Runtime => self.runtime_status_label(),
            FlowStatusLabelStyle::Debug => self.debug_status_label(),
            FlowStatusLabelStyle::Compact => self.compact_status_label(),
        }
    }

    fn runtime_status_label(&self) -> String {
        match self {
            Self::Running => "running".to_owned(),
            Self::ActionWaiting(_) => "action_waiting".to_owned(),
            Self::DurationWaiting(wait) => {
                format!("duration_waiting {}ns", wait.remaining().as_nanos())
            }
            Self::Dialogue(_) => "dialogue".to_owned(),
            Self::NeedWaiting(state) => format!("need_waiting {}", state.handle.need_id()),
            Self::WaitingMany(state) => state.runtime_status_label(),
            Self::HostCall(state) => format!("host_call {}", state.id.0),
            Self::Choice(state) => {
                format!("choice {}", state.id().unwrap_or("-"))
            }
            Self::Done(exit) => exit.runtime_status_label(),
            Self::Failed(message) => format!("failed {message}"),
        }
    }

    fn debug_status_label(&self) -> String {
        match self {
            Self::Running => "running".to_owned(),
            Self::ActionWaiting(_) => "action_waiting".to_owned(),
            Self::DurationWaiting(wait) => {
                format!("duration_waiting {}ns", wait.remaining().as_nanos())
            }
            Self::Dialogue(_) => "dialogue".to_owned(),
            Self::NeedWaiting(state) => format!("need_waiting {}", state.handle.need_id()),
            Self::WaitingMany(state) => state.debug_status_label(),
            Self::HostCall(state) => format!("host_call {}", state.id.0),
            Self::Choice(state) => {
                format!("choice {}", state.id().unwrap_or("-"))
            }
            Self::Done(exit) => format!("done {exit:?}"),
            Self::Failed(message) => format!("failed {message}"),
        }
    }

    fn compact_status_label(&self) -> String {
        match self {
            Self::Running => "running".to_owned(),
            Self::ActionWaiting(_) => "action_waiting".to_owned(),
            Self::DurationWaiting(_) => "duration_waiting".to_owned(),
            Self::Dialogue(_) => "dialogue".to_owned(),
            Self::NeedWaiting(_) => "need_waiting".to_owned(),
            Self::WaitingMany(_) => "waiting_many".to_owned(),
            Self::HostCall(_) => "host_call".to_owned(),
            Self::Choice(_) => "choice".to_owned(),
            Self::Done(exit) => exit.compact_status_label(),
            Self::Failed(message) => format!("failed:{message}"),
        }
    }
}

impl FlowExit {
    fn runtime_status_label(&self) -> String {
        match self {
            Self::Done => "done".to_owned(),
            Self::Return(value) => format!("done return {value}"),
        }
    }

    fn compact_status_label(&self) -> String {
        match self {
            Self::Done => "done".to_owned(),
            Self::Return(value) => format!("done return {value}"),
        }
    }
}

impl NativeFlowExecutionFrame {
    fn new(program: crate::task::RuntimeProgramOwner) -> Self {
        Self {
            program,
            presentation_bank: crate::runtime_id::RuntimePresentationBankId::Root,
            line_cursor: 0,
            pending_ops: VecDeque::new(),
            control_stack: Vec::new(),
            await_observer: None,
            root_cleanups: Vec::new(),
            env: RuntimeEnv::default(),
            observations: RuntimeObservationState::default(),
            stream_states: BTreeMap::new(),
            invocation_result: None,
            selected_dialogue_result: None,
            pending_child_line_operation: None,
            lexical_exit: None,
            status: FlowFiberStatus::Done(FlowExit::Done),
        }
    }

    fn running(program: crate::task::RuntimeProgramOwner, env: RuntimeEnv) -> Self {
        Self {
            env,
            status: FlowFiberStatus::Running,
            ..Self::new(program)
        }
    }
}

fn pure_helper_i64_call_shapes(plan: &RuntimePlan) -> Vec<bool> {
    plan.pure_helpers
        .iter()
        .map(eval::pure_helper_has_i64_call_shape)
        .collect()
}

impl Engine {
    fn inert_rollback_image(&self) -> Result<NativeEngineRollbackImage, String> {
        self.inert_rollback_image_with_dialogue(
            None,
            crate::entry::RuntimeSchemaLimits::engine_default(),
        )
        .map(|(image, _)| image)
    }

    fn inert_rollback_image_with_dialogue(
        &self,
        transaction: Option<&dialogue::DialogueActivationTransaction>,
        limits: crate::entry::RuntimeSchemaLimits,
    ) -> Result<
        (
            NativeEngineRollbackImage,
            crate::value::RuntimeRetainedValueAdmission,
        ),
        String,
    > {
        let inline = self.inline_dialogue_execution();
        let suspended = inline.suspended_frame();
        self.dialogue_activations
            .validate_parent_allocations(self.next_fiber_id)?;
        inline.validate_parent_allocations(self.next_fiber_id, limits)?;
        if let Some(transaction) = transaction {
            transaction.validate_parent_allocation(self.next_fiber_id)?;
        }
        let owner = crate::task::RuntimeProgramOwner::Plan(Arc::clone(&self.plan));
        let mut admission =
            crate::value::RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        self.admit_live_fiber_values(&mut admission, None, transaction)
            .map_err(|error| error.to_string())?;
        let dialogue_activations = self.dialogue_activations.inert_rollback_image(
            &owner,
            &mut admission,
            Some(inline),
            transaction,
        )?;
        let publication_image =
            |publication: &RuntimeNeedPublication| publication.snapshot_admitted(&owner);
        let image = NativeEngineRollbackImage {
            evaluation_stats: self.evaluation_stats.clone(),
            plan: Arc::clone(&self.plan),
            format_context: self.format_context.clone(),
            generation: self.generation,
            need_producers: self
                .need_producers
                .snapshot_admitted(&owner)
                .map_err(|error| error.to_string())?,
            actions: self
                .actions
                .snapshot_admitted(&owner)
                .map_err(|error| error.to_string())?,
            presentation: self
                .presentation
                .as_ref()
                .map(|ledger| ledger.snapshot_admitted())
                .transpose()
                .map_err(|error| error.to_string())?,
            task_request_quota_remaining: self.task_request_quota_remaining,
            scalar_step_charge: self.scalar_step_charge,
            need_publications: self
                .need_publications
                .iter()
                .map(|(need, queue)| {
                    Ok((
                        need.clone(),
                        queue
                            .iter()
                            .map(publication_image)
                            .collect::<Result<_, String>>()?,
                    ))
                })
                .collect::<Result<_, String>>()?,
            latest_need_publications: self.latest_need_publications.clone(),
            need_publication_frontiers: self.need_publication_frontiers.clone(),
            main_launch: self.main_launch.clone(),
            root: self
                .root
                .as_ref()
                .map(|root| root.snapshot_admitted(&owner))
                .transpose()?,
            fiber: self
                .fiber
                .snapshot_with_admitted_frame(self.session_frame(&self.fiber, suspended), &owner)?,
            parked_main: self
                .parked_main
                .as_ref()
                .map(|fiber| fiber.snapshot_with_admitted_values(&owner))
                .transpose()?,
            child_fibers: self
                .child_fibers
                .iter()
                .map(|child| child.snapshot_with_admitted_values(&owner))
                .collect::<Result<_, String>>()?,
            next_fiber_id: self.next_fiber_id,
            next_scheduled_scope_sequence: self.next_scheduled_scope_sequence,
            flow_defer_frontier: self.flow_defer_frontier,
            dialogue_occurrences: self.dialogue_occurrences.clone(),
            dialogue_activations,
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
            run_child_next: self.run_child_next,
            pure_i64_batch_inputs: self.pure_i64_batch_inputs.clone(),
            pure_i64_batch_outputs: self.pure_i64_batch_outputs.clone(),
            pure_helper_i64_call_shapes: self.pure_helper_i64_call_shapes.clone(),
            audio_epoch: self.audio_epoch,
            next_audio_sequence: self.next_audio_sequence,
            next_host_call_sequence: self.next_host_call_sequence,
        };
        Ok((image, admission))
    }

    fn from_rollback_image(
        image: NativeEngineRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, String> {
        image
            .dialogue_activations
            .validate_parent_allocations(image.next_fiber_id)?;
        image.admit_rollback_values(owner, crate::entry::RuntimeSchemaLimits::engine_default())?;
        Self::from_admitted_rollback_image(
            image,
            owner,
            crate::task::NeedProducerRestorePolicy::Rollback,
        )
    }

    fn from_admitted_rollback_image(
        image: NativeEngineRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
        policy: crate::task::NeedProducerRestorePolicy,
    ) -> Result<Self, String> {
        let (dialogue_activations, inline_order) =
            dialogue::DialogueActivationStore::from_admitted_rollback_image(
                image.dialogue_activations,
                owner,
            )?;
        let mut restored = Self {
            evaluation_stats: image.evaluation_stats,
            plan: image.plan,
            format_context: image.format_context,
            generation: image.generation,
            need_producers: NeedProducerRegistry::from_admitted_image(
                image.need_producers,
                owner,
                policy,
            )?,
            actions: image
                .actions
                .into_live_admitted(owner)
                .map_err(|error| error.to_string())?,
            presentation: image
                .presentation
                .map(|ledger| ledger.into_admitted_live(owner))
                .transpose()
                .map_err(|error| error.to_string())?,
            task_request_quota_remaining: image.task_request_quota_remaining,
            scalar_step_charge: image.scalar_step_charge,
            need_publications: image
                .need_publications
                .into_iter()
                .map(|(need, queue)| {
                    Ok((
                        need,
                        queue
                            .into_iter()
                            .map(|publication| {
                                RuntimeNeedPublication::from_admitted_rollback_image(
                                    publication,
                                    owner,
                                )
                            })
                            .collect::<Result<_, String>>()?,
                    ))
                })
                .collect::<Result<_, String>>()?,
            latest_need_publications: image.latest_need_publications,
            need_publication_frontiers: image.need_publication_frontiers,
            main_launch: image.main_launch,
            root: image
                .root
                .map(|root| RootRuntime::from_admitted_rollback_image(root, owner))
                .transpose()?,
            fiber: FlowFiber::from_rollback_image(image.fiber, owner)?,
            parked_main: image
                .parked_main
                .map(|fiber| FlowFiber::from_rollback_image(fiber, owner))
                .transpose()?,
            child_fibers: image
                .child_fibers
                .into_iter()
                .map(|child| FlowFiber::from_rollback_image(child, owner))
                .collect::<Result<_, String>>()?,
            next_fiber_id: image.next_fiber_id,
            next_scheduled_scope_sequence: image.next_scheduled_scope_sequence,
            flow_defer_frontier: image.flow_defer_frontier,
            dialogue_occurrences: image.dialogue_occurrences,
            dialogue_activations,
            dialogue_effect_callback_activations: image.dialogue_effect_callback_activations,
            run_child_next: image.run_child_next,
            pure_i64_batch_inputs: image.pure_i64_batch_inputs,
            pure_i64_batch_outputs: image.pure_i64_batch_outputs,
            pure_helper_i64_call_shapes: image.pure_helper_i64_call_shapes,
            audio_epoch: image.audio_epoch,
            next_audio_sequence: image.next_audio_sequence,
            next_host_call_sequence: image.next_host_call_sequence,
        };
        restored
            .restore_inline_dialogues(&inline_order)
            .map_err(|error| error.to_string())?;
        Ok(restored)
    }

    #[must_use]
    pub const fn generation(&self) -> GenerationId {
        self.generation
    }

    #[must_use]
    pub fn recoverable_dispatches(&self) -> Vec<crate::task::RuntimeRecoverableTaskDispatch> {
        self.need_producers.recoverable_dispatches()
    }

    pub(crate) fn pending_voice_commands(
        &self,
    ) -> Vec<crate::presentation::RuntimeLineHostCommand> {
        self.dialogue_activations.pending_voice_commands()
    }

    pub(crate) fn pending_stage_commands(&self) -> Vec<crate::presentation::RuntimeStageCommand> {
        self.dialogue_activations.pending_stage_commands()
    }

    pub(crate) fn stage_actor_leases(
        &self,
    ) -> impl Iterator<Item = &crate::line_task::RuntimeHandleLease> {
        self.dialogue_activations.stage_actor_leases()
    }

    pub(crate) fn queued_stage_outcomes(
        &self,
    ) -> impl Iterator<Item = &crate::presentation::RuntimeStageCommandOutcome> {
        self.dialogue_activations.queued_stage_outcomes()
    }

    #[must_use]
    pub fn quiescence_blocking_needs(&self) -> Vec<crate::task::NeedId> {
        self.need_producers.quiescence_blocking_needs()
    }

    #[must_use]
    pub fn need_producer_generation_for_task(&self, task: &TaskId) -> Option<GenerationId> {
        self.need_producers.generation_for_task(task)
    }

    pub(crate) fn rebind_generation(&mut self, generation: GenerationId) {
        self.generation = generation;
    }

    /// Retains the exact executable type authority for an asynchronous host result.
    pub fn program_plan(&self) -> Arc<RuntimePlan> {
        Arc::clone(&self.plan)
    }

    /// Borrows the original presentation custody after frame-count admission.
    pub fn presentation_frame(
        &self,
        limits: crate::entry::RuntimeSchemaLimits,
    ) -> Result<
        crate::presentation::RuntimePresentationFrame<'_>,
        crate::presentation::RuntimePresentationFrameError,
    > {
        crate::presentation::RuntimePresentationFrame::try_new(self.presentation.as_ref(), limits)
    }

    pub(super) fn inspect_dialogue_activation(
        &self,
        content: crate::runtime_id::RuntimeDialogueContentPlanId,
    ) -> Result<DialogueActivationId, crate::line_task::LineRuntimeError> {
        let artifact = self
            .plan
            .artifact()
            .ok_or(crate::line_task::LineRuntimeError::UnboundArtifact)?;
        let key = (self.fiber.persistent_id, content);
        if !self.dialogue_occurrences.contains_key(&key)
            && self.dialogue_occurrences.len()
                >= crate::entry::RuntimeSchemaLimits::engine_default().max_sequence_items as usize
        {
            return Err(crate::line_task::LineRuntimeError::DialogueNamespaceCapacity);
        }
        let occurrence = self.dialogue_occurrences.get(&key).copied().unwrap_or(0);
        occurrence
            .checked_add(1)
            .ok_or(crate::line_task::LineRuntimeError::DialogueOccurrenceOverflow)?;
        Ok(DialogueActivationId::new(
            artifact,
            self.fiber.persistent_id,
            content,
            occurrence,
        ))
    }

    pub(super) fn commit_dialogue_activation(&mut self, activation: DialogueActivationId) {
        assert_eq!(activation.owner_fiber(), self.fiber.persistent_id);
        assert_eq!(Some(activation.artifact()), self.plan.artifact());
        let key = (activation.owner_fiber(), activation.content());
        assert_eq!(
            self.dialogue_occurrences.get(&key).copied().unwrap_or(0),
            activation.occurrence()
        );
        self.dialogue_occurrences.insert(
            key,
            activation
                .occurrence()
                .checked_add(1)
                .expect("exclusive producer retains its admitted occurrence"),
        );
    }

    /// Creates an engine without implicitly selecting a flow.
    ///
    /// Flow-bearing plans remain dormant until [`Self::start_flow`] or
    /// [`Self::start_entry`] is called. Plans that contain only line tasks,
    /// streams remain directly executable.
    pub fn new(plan: RuntimePlan) -> Self {
        Self::new_with_generation(plan, GenerationId::new(0))
    }

    /// Creates an engine bound to one host-owned generation slot. Runtime
    /// owners that can hot-swap plans must supply the active slot so stale
    /// task events cannot publish into a later generation.
    pub fn new_with_generation(
        plan: impl Into<Arc<RuntimePlan>>,
        generation: GenerationId,
    ) -> Self {
        Self::new_with_shared_plan(plan.into(), generation)
    }

    fn new_with_shared_plan(plan: Arc<RuntimePlan>, generation: GenerationId) -> Self {
        let main_launch = if plan.flows.is_empty() {
            NativeMainLaunch::Standalone
        } else {
            NativeMainLaunch::Dormant
        };
        let status = if plan.is_empty() {
            FlowFiberStatus::Done(FlowExit::Done)
        } else {
            FlowFiberStatus::Running
        };
        let stream_states = plan
            .stream_plans
            .iter()
            .map(|plan| {
                (
                    plan.id().clone(),
                    StreamRuntimeState::new(plan.id().clone()),
                )
            })
            .collect();
        let pure_helper_i64_call_shapes = pure_helper_i64_call_shapes(&plan);
        Self {
            evaluation_stats: crate::pure::PureFunctionStats::default(),
            plan: Arc::clone(&plan),
            format_context: crate::value::RuntimeFormatContext::default(),
            generation,
            need_producers: NeedProducerRegistry::default(),
            actions: crate::action::RuntimeActionMailbox::default(),
            presentation: None,
            task_request_quota_remaining: usize::MAX,
            scalar_step_charge: None,
            need_publications: BTreeMap::new(),
            latest_need_publications: BTreeMap::new(),
            need_publication_frontiers: BTreeMap::new(),
            main_launch,
            root: None,
            fiber: FlowFiber {
                frame: crate::engine::NativeFlowExecutionFrame {
                    program: crate::task::RuntimeProgramOwner::Plan(plan),
                    presentation_bank: crate::runtime_id::RuntimePresentationBankId::Root,
                    line_cursor: 0,
                    pending_ops: VecDeque::new(),
                    control_stack: Vec::new(),
                    await_observer: None,
                    root_cleanups: Vec::new(),
                    env: RuntimeEnv::default(),
                    observations: RuntimeObservationState::default(),
                    stream_states,
                    invocation_result: None,
                    selected_dialogue_result: None,
                    pending_child_line_operation: None,
                    lexical_exit: None,
                    status,
                },
                id: FlowFiberId::default(),
                parent: None,
                launch: crate::engine::FlowFiberLaunch::Local,
                persistent_id: RuntimePersistentFiberId::from_allocated(1),
                execution: crate::runtime_id::ExecutionInstanceId::from_allocated(
                    std::num::NonZeroU64::MIN,
                ),
                owner: FlowFiberOwner::Executor,
            },
            child_fibers: VecDeque::new(),
            next_fiber_id: 1,
            parked_main: None,
            next_scheduled_scope_sequence: 1,
            flow_defer_frontier: crate::scope::RuntimeDeferRegistrationFrontier::initial(),
            dialogue_occurrences: BTreeMap::new(),
            dialogue_activations: dialogue::DialogueActivationStore::default(),
            dialogue_effect_callback_activations: BTreeSet::new(),
            run_child_next: false,
            pure_i64_batch_inputs: Vec::new(),
            pure_i64_batch_outputs: Vec::new(),
            pure_helper_i64_call_shapes,
            audio_epoch: 0,
            next_audio_sequence: 0,
            next_host_call_sequence: 0,
        }
    }

    /// Selects the session locale for subsequent native `fmt` evaluations.
    pub fn set_format_context(&mut self, context: crate::value::RuntimeFormatContext) {
        self.format_context = context;
    }

    /// Actual expression evaluation counters from this Engine's interpreter.
    /// These counters are transactionally restored with its owning state.
    pub(crate) fn evaluation_stats(&self) -> &crate::pure::PureFunctionStats {
        &self.evaluation_stats
    }

    /// Transfers a detached completed value once. A resource-bearing value
    /// remains in this executor until its ledger can be transferred with it.
    pub fn take_program_result(
        &mut self,
    ) -> Result<
        Option<(
            arcweft_id::runtime_program::RuntimePureProgramId,
            RuntimeValue,
        )>,
        crate::value::ownership::RuntimeDetachedValueError,
    > {
        if let Some((_, value)) = &self.fiber.frame.invocation_result {
            value.validate_detached_custody()?;
        }
        let Some((NativeInvocationRoot::Program(_), _)) =
            self.fiber.frame.invocation_result.as_ref()
        else {
            return Ok(None);
        };
        Ok(self
            .fiber
            .frame
            .invocation_result
            .take()
            .map(|(root, value)| {
                let NativeInvocationRoot::Program(program) = root else {
                    unreachable!("the borrowed preflight selected this program result")
                };
                (program, value)
            }))
    }

    /// Borrows the completed result while this executor retains resource custody.
    pub fn program_result(
        &self,
    ) -> Option<(
        arcweft_id::runtime_program::RuntimePureProgramId,
        &RuntimeValue,
    )> {
        self.fiber
            .frame
            .invocation_result
            .as_ref()
            .and_then(|(root, value)| match root {
                NativeInvocationRoot::Program(id) => Some((*id, value)),
                NativeInvocationRoot::Function(_) | NativeInvocationRoot::Task(_) => None,
            })
    }

    #[must_use]
    pub const fn format_context(&self) -> &crate::value::RuntimeFormatContext {
        &self.format_context
    }

    /// Creates an engine and selects the requested flow exactly.
    pub fn for_flow(plan: RuntimePlan, flow: &FlowRuntimeId) -> Result<Self, EngineStartError> {
        Self::for_flow_with_generation(plan, flow, GenerationId::new(0))
    }

    /// Creates an engine, generation-bound, and selects the requested flow.
    pub fn for_flow_with_generation(
        plan: RuntimePlan,
        flow: &FlowRuntimeId,
        generation: GenerationId,
    ) -> Result<Self, EngineStartError> {
        let invocation = plan
            .seal_flow_invocation(flow.clone(), [])
            .map_err(|error| EngineStartError::InvalidFlowInvocation {
                message: error.to_string(),
            })?;
        Self::for_flow_invocation_with_generation(invocation, generation)
    }

    /// Creates an engine from one complete plan-owned Flow invocation.
    pub fn for_flow_invocation(
        invocation: crate::plan::RuntimeFlowInvocation,
    ) -> Result<Self, EngineStartError> {
        Self::for_flow_invocation_with_generation(invocation, GenerationId::new(0))
    }

    /// Creates an engine from one complete plan-owned Flow invocation and
    /// the host generation that owns any emitted Need producer tasks.
    pub fn for_flow_invocation_with_generation(
        invocation: crate::plan::RuntimeFlowInvocation,
        generation: GenerationId,
    ) -> Result<Self, EngineStartError> {
        Self::for_flow_invocation_with_need_context(
            invocation,
            generation,
            NeedProducerRegistry::default(),
        )
    }

    /// Transfers Need producer custody together with coordinate-addressed inputs.
    pub fn for_flow_invocation_with_need_context(
        invocation: crate::plan::RuntimeFlowInvocation,
        generation: GenerationId,
        need_producers: NeedProducerRegistry,
    ) -> Result<Self, EngineStartError> {
        let (plan, flow, bindings) = invocation.into_parts();
        for binding in &bindings {
            crate::value::visit_runtime_value_graph(&binding.value, |value| {
                if let RuntimeValue::NeedHandle(handle) = value
                    && need_producers.launch_for_handle(handle).is_none()
                {
                    return Err(EngineStartError::InvalidFlowInvocation {
                        message: "Flow Need input lacks its complete accepted producer context"
                            .to_owned(),
                    });
                }
                Ok(())
            })?;
        }
        let mut engine = Self::new_with_generation(plan, generation);
        engine.need_producers = need_producers;
        engine.start_flow_invocation(&flow, bindings)?;
        Ok(engine)
    }

    /// Creates an engine and selects the requested entry exactly.
    pub fn for_entry(plan: RuntimePlan, entry: &EntryRuntimeId) -> Result<Self, EngineStartError> {
        Self::for_entry_with_generation(plan, entry, GenerationId::new(0))
    }

    /// Creates a generation-bound engine and selects the requested entry.
    pub fn for_entry_with_generation(
        plan: RuntimePlan,
        entry: &EntryRuntimeId,
        generation: GenerationId,
    ) -> Result<Self, EngineStartError> {
        let mut engine = Self::new_with_generation(plan, generation);
        engine.start_entry(entry)?;
        Ok(engine)
    }

    /// Selects one flow before the first flow execution step.
    pub fn start_flow(&mut self, flow: &FlowRuntimeId) -> Result<(), EngineStartError> {
        self.start_flow_invocation(flow, Box::new([]))
    }

    fn start_flow_invocation(
        &mut self,
        flow: &FlowRuntimeId,
        bindings: Box<[RuntimeFlowParameterBinding]>,
    ) -> Result<(), EngineStartError> {
        if self.main_launch != NativeMainLaunch::Dormant {
            return Err(EngineStartError::AlreadyStarted);
        }
        self.flow_index(flow)
            .ok_or_else(|| EngineStartError::MissingFlow {
                flow: flow.canonical_label(),
            })?;
        let plan = Arc::clone(&self.plan);
        let declaration = plan
            .validate_flow_invocation(flow, &bindings)
            .map_err(|error| EngineStartError::InvalidFlowInvocation {
                message: error.to_string(),
            })?;
        let pending_ops = self
            .prepare_function_root_work(declaration.site())
            .map_err(|error| EngineStartError::InvalidFlowInvocation {
                message: error.to_string(),
            })?;
        let staged = declaration
            .stage_owned_inputs(
                crate::value::RuntimeCallableInvocation::positional_plan(
                    declaration.site(),
                    Vec::new(),
                    bindings.into_iter().map(|binding| binding.value).collect(),
                )
                .map_err(|error| EngineStartError::InvalidFlowInvocation {
                    message: error.to_string(),
                })?,
            )
            .map_err(|error| EngineStartError::InvalidFlowInvocation {
                message: error.to_string(),
            })?;
        self.fiber.frame.bind_root_function(
            declaration.site(),
            declaration.type_instantiation.clone(),
            staged,
        );
        self.fiber.frame.pending_ops = pending_ops;
        self.fiber.frame.status = FlowFiberStatus::Running;
        self.main_launch = NativeMainLaunch::Flow(flow.clone());
        Ok(())
    }

    /// Selects the single flow named by an exact entry identity.
    pub fn start_entry(&mut self, entry: &EntryRuntimeId) -> Result<(), EngineStartError> {
        if self.main_launch != NativeMainLaunch::Dormant {
            return Err(EngineStartError::AlreadyStarted);
        }
        let entry_spec = self
            .plan
            .entries
            .iter()
            .find(|candidate| candidate.id == *entry)
            .ok_or_else(|| EngineStartError::MissingEntry {
                entry: entry.canonical_label(),
            })?;
        let launch = NativeMainLaunch::Entry(crate::entry::ActiveEntrySnapshotV1 {
            id: entry.clone(),
            kind: entry_spec.kind.clone(),
            binding: entry_spec.binding,
        });
        let stateful = matches!(
            entry_spec.roles,
            crate::entry::RuntimeEntryRoles::Stateful(_)
        );
        let target = entry_spec.target.clone();
        let flow = match target {
            RuntimeEntryTarget::Flow(flow) | RuntimeEntryTarget::Controller(flow) => flow,
            RuntimeEntryTarget::Routes(_) => {
                return Err(EngineStartError::EntryDoesNotSelectFlow {
                    entry: entry.canonical_label(),
                });
            }
        };
        if stateful {
            let contract =
                RootStartupContract::from_runtime_plan(&self.plan, entry).map_err(|error| {
                    EngineStartError::InvalidRootStartup {
                        entry: entry.canonical_label(),
                        message: error.to_string(),
                    }
                })?;
            let root = RootRuntime::prepare(
                contract,
                crate::program_types::RuntimeProgramTypes::Plan(&self.plan),
            )
            .map_err(|error| EngineStartError::InvalidRootStartup {
                entry: entry.canonical_label(),
                message: error.to_string(),
            })?;
            let plan = Arc::clone(&self.plan);
            let callable = root.initializer_callable().map_err(|error| {
                EngineStartError::InvalidRootStartup {
                    entry: entry.canonical_label(),
                    message: error.to_string(),
                }
            })?;
            let site = plan
                .callable_executables
                .iter()
                .find_map(|executable| {
                    if executable.callable != callable.callable
                        || executable.contract != callable.contract
                    {
                        return None;
                    }
                    match executable.code {
                        RuntimeCallableExecutableCode::FunctionSite(site) => Some(site),
                        RuntimeCallableExecutableCode::ControllerFlow(_) => None,
                    }
                })
                .ok_or_else(|| EngineStartError::InvalidRootStartup {
                    entry: entry.canonical_label(),
                    message: RootRuntimeError::MissingInitializer(entry.canonical_label())
                        .to_string(),
                })?;
            let declaration =
                plan.validate_function_site_inputs(site, &[], &[])
                    .map_err(|error| EngineStartError::InvalidRootStartup {
                        entry: entry.canonical_label(),
                        message: error.to_string(),
                    })?;
            self.stage_admitted_function_site_call(
                declaration,
                crate::value::RuntimeCallableInvocation::positional_plan(
                    site,
                    Vec::new(),
                    Vec::new(),
                )
                .map_err(|error| EngineStartError::InvalidRootStartup {
                    entry: entry.canonical_label(),
                    message: error.to_string(),
                })?,
                FunctionCallFrame::new(
                    site,
                    FunctionReturnContinuation::RootInitializer {
                        entry: entry.clone(),
                    },
                ),
                None,
            )
            .map_err(|error| EngineStartError::InvalidRootStartup {
                entry: entry.canonical_label(),
                message: error.to_string(),
            })?;
            self.fiber.frame.status = FlowFiberStatus::Running;
            self.main_launch = launch;
            self.root = Some(root);
            return Ok(());
        }
        self.start_flow(&flow)?;
        self.main_launch = launch;
        Ok(())
    }

    #[must_use]
    pub const fn root(&self) -> Option<&RootRuntime> {
        self.root.as_ref()
    }

    pub(in crate::engine) fn complete_root_initializer(
        &mut self,
        entry: &EntryRuntimeId,
        value: RuntimeValue,
        output: &mut RuntimeStepOutput,
    ) -> Result<(), RuntimeEvalError> {
        let plan = Arc::clone(&self.plan);
        let root = self
            .root
            .as_ref()
            .ok_or(RootRuntimeError::SnapshotRoleMismatch("initializer root"))?;
        if root.active().entry != *entry {
            return Err(RootRuntimeError::SnapshotRoleMismatch("initializer entry").into());
        }
        let crate::root::RootPhase::Initializing { flow, .. } = &root.active().phase else {
            return Err(RootRuntimeError::InitializationAlreadyCompleted.into());
        };
        let flow_site = plan
            .flows
            .flow(flow)
            .ok_or_else(|| RootRuntimeError::MissingInitialFlowExecutable(entry.canonical_label()))?
            .function_site();
        // The complete Flow ingress is admitted while the return value is
        // still borrowed, before Root copies it for the two owning candidates.
        let declaration = plan.validate_function_site_input_refs(flow_site, &[], &[&value])?;
        let pending_ops = self.prepare_function_root_work(flow_site)?;
        let root = self
            .root
            .take()
            .ok_or(RootRuntimeError::SnapshotRoleMismatch("initializer root"))?;
        let startup = match root.complete_initialization(
            value,
            crate::program_types::RuntimeProgramTypes::Plan(&plan),
        ) {
            Ok(startup) => startup,
            Err(rejected) => {
                let crate::root::RejectedRootInitialization { root, error } = *rejected;
                self.root = Some(root);
                return Err(error.into());
            }
        };
        let prepared = startup.stage_flow(|_, binding| {
            let staged = declaration.stage_owned_inputs(
                crate::value::RuntimeCallableInvocation::positional_plan(
                    declaration.site(),
                    Vec::new(),
                    vec![binding.value],
                )?,
            )?;
            Ok::<_, RuntimeEvalError>((declaration.site(), declaration.type_instantiation, staged))
        });
        let (root, (site, instantiation, staged), outcome) = match prepared {
            Ok(prepared) => prepared,
            Err(rejected) => {
                let (root, error) = *rejected;
                self.root = Some(root);
                return Err(error);
            }
        };
        self.fiber
            .frame
            .bind_root_function(site, instantiation, staged);
        self.fiber.frame.pending_ops = pending_ops;
        self.fiber.frame.status = FlowFiberStatus::Running;
        self.root = Some(root);
        output.root_initializations.push(outcome);
        Ok(())
    }

    pub fn acknowledge_root_commands(
        &mut self,
        accepted: &[RuntimeCommandEnvelope],
    ) -> Result<(), RootRuntimeError> {
        match self.root.as_mut() {
            Some(root) => root.acknowledge_published_commands(accepted),
            None if accepted.is_empty() => Ok(()),
            None => Err(RootRuntimeError::CommandAcknowledgementMismatch),
        }
    }

    pub const fn fiber(&self) -> &FlowFiber {
        &self.fiber
    }

    /// Borrows the next contiguous range of authored operations. Runtime
    /// continuations, expression roots and function completion are boundaries;
    /// observers of all work use the frame's typed pending-work view.
    pub fn active_flow_operations(&self) -> impl DoubleEndedIterator<Item = &FlowOp> {
        self.original_operation_remainder(&self.plan)
            .into_iter()
            .flatten()
    }

    /// Remaining root code for the active frame, before any pending child work.
    pub(super) fn original_operation_remainder<'a>(
        &self,
        plan: &'a RuntimePlan,
    ) -> Option<&'a [FlowOp]> {
        self.fiber.frame.original_operation_remainder(plan)
    }

    pub(super) fn flow_index(&self, flow: &FlowRuntimeId) -> Option<usize> {
        self.plan.flows.position(flow)
    }

    pub fn child_fiber_count(&self) -> usize {
        self.child_fibers.len()
    }

    pub(crate) fn admit_host_call(
        &mut self,
        start: crate::step::RuntimeHostCallStart,
    ) -> Result<crate::step::RuntimeHostCallRequest, crate::task::NeedProducerAdmissionError> {
        crate::step::RuntimeHostCallRequest::admit_start(
            start,
            self.generation,
            &mut self.need_producers,
        )
    }

    fn latch_need_publications(
        &mut self,
        states: Vec<crate::task::RuntimeNeedState>,
        events: Vec<TaskEvent>,
        output: &mut RuntimeStepOutput,
    ) -> Vec<TaskEvent> {
        for state in states {
            if self
                .need_producers
                .launch_for_correlation(&state.correlation)
                .is_some()
            {
                match self.need_producers.publish_need_state(&state) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(error) => {
                        let message = format!("invalid Need publication: {error}");
                        self.fiber.frame.status = FlowFiberStatus::Failed(message.clone());
                        output.diagnostics.push(RuntimeDiagnostic::categorized(
                            RuntimeDiagnosticCategory::Host,
                            message,
                        ));
                        return events;
                    }
                }
            }
            let (correlation, cursor, state) = state.into_parts();
            let Some(cursor) = cursor else {
                continue;
            };
            if !self.enqueue_need_publication(
                RuntimeNeedPublication::State {
                    correlation,
                    state,
                    cursor,
                },
                output,
            ) {
                return events;
            }
        }
        let mut remaining = Vec::new();
        for event in events {
            let publication = self.need_producers.publication_for_task_event(&event);
            if publication.is_none()
                && !matches!(&event.kind, crate::task::TaskEventKind::ProgramTerminal(_))
            {
                if let Some(event) = self.latch_await_many_task_event(event, output) {
                    remaining.push(event);
                }
                if matches!(self.fiber.frame.status, FlowFiberStatus::Failed(_)) {
                    return remaining;
                }
                continue;
            }
            match self.need_producers.publish_task_event_owned(event) {
                Ok(NeedProducerOwnedTaskEventDisposition::Published) => {}
                Ok(NeedProducerOwnedTaskEventDisposition::Duplicate(_)) => continue,
                Ok(NeedProducerOwnedTaskEventDisposition::NotLocal(event)) => {
                    remaining.push(event);
                    continue;
                }
                Err(error) => {
                    let (reason, _rejected_event) = error.into_parts();
                    let message = format!("invalid Need task publication: {reason}");
                    self.fiber.frame.status = FlowFiberStatus::Failed(message.clone());
                    output.diagnostics.push(RuntimeDiagnostic::categorized(
                        RuntimeDiagnosticCategory::Host,
                        message,
                    ));
                    return remaining;
                }
            }
            if let Some(publication) = publication
                && !self.enqueue_need_publication(publication, output)
            {
                return remaining;
            }
        }
        remaining
    }

    fn enqueue_need_publication(
        &mut self,
        publication: RuntimeNeedPublication,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let need = publication.correlation();
        let cursor = publication.cursor();
        let image = match publication.inert_rollback_image(&crate::task::RuntimeProgramOwner::Plan(
            Arc::clone(&self.plan),
        )) {
            Ok(image) => image,
            Err(message) => {
                self.fiber.frame.status = FlowFiberStatus::Failed(message.clone());
                output.diagnostics.push(RuntimeDiagnostic::categorized(
                    RuntimeDiagnosticCategory::Host,
                    message,
                ));
                return false;
            }
        };
        if let Some(previous) = self.need_publication_frontiers.get(&need).copied() {
            match previous.compare_same_source(cursor) {
                Some(std::cmp::Ordering::Greater) => return true,
                Some(std::cmp::Ordering::Equal) => {
                    if self.latest_need_publications.get(&need) == Some(&image) {
                        return true;
                    }
                    let message = format!(
                        "Need {need:?} received conflicting publications at {:?}",
                        cursor
                    );
                    self.fiber.frame.status = FlowFiberStatus::Failed(message.clone());
                    output.diagnostics.push(RuntimeDiagnostic::categorized(
                        RuntimeDiagnosticCategory::Host,
                        message,
                    ));
                    return false;
                }
                Some(std::cmp::Ordering::Less) => {}
                None => {
                    let message = format!(
                        "Need {need:?} changed publication authority between external state and a local task"
                    );
                    self.fiber.frame.status = FlowFiberStatus::Failed(message.clone());
                    output.diagnostics.push(RuntimeDiagnostic::categorized(
                        RuntimeDiagnosticCategory::Host,
                        message,
                    ));
                    return false;
                }
            }
        }
        self.need_publication_frontiers.insert(need.clone(), cursor);
        self.latest_need_publications.insert(need.clone(), image);
        self.need_publications
            .entry(need)
            .or_default()
            .push_back(publication);
        true
    }

    pub fn step(
        &mut self,
        input: RuntimeStepInput,
        options: RuntimeStepOptions,
    ) -> RuntimeStepResult {
        let mut pure_backend = VmRuntimePureCallBackend::default();
        self.step_with_pure_backend(input, options, &mut pure_backend)
    }

    pub fn step_with_pure_backend(
        &mut self,
        mut input: RuntimeStepInput,
        options: RuntimeStepOptions,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> RuntimeStepResult {
        let mut output = RuntimeStepOutput::default();
        self.task_request_quota_remaining = options.max_new_task_requests;
        let mut executed_ops = 0;
        let pure_stats_before = pure_backend.stats();
        let pending_ops_before = self.pending_ops_len();
        let root_events_in = input.root_events.len();
        if let Some(error) = input
            .task_events
            .iter()
            .find_map(|packet| packet.event().inspect_host_ready_ownership().err())
            .or_else(|| {
                input
                    .need_states
                    .iter()
                    .find_map(|state| state.inspect_host_ready_ownership().err())
            })
            .or_else(|| {
                input
                    .host_call_results
                    .iter()
                    .find_map(|result| result.inspect_host_payload_ownership().err())
            })
        {
            let message = error.to_string();
            self.fiber.frame.status = FlowFiberStatus::Failed(message.clone());
            output.diagnostics.push(RuntimeDiagnostic::categorized(
                RuntimeDiagnosticCategory::Host,
                message,
            ));
            let stats = RuntimeStepStats {
                pending_ops_before,
                pending_ops_after: self.pending_ops_len(),
                child_fibers: self.child_fibers.len(),
                root_events_in,
                task_events_in: input.task_events.len(),
                diagnostics: output.diagnostics.len(),
                ..RuntimeStepStats::default()
            };
            return self.step_result(output, options, stats);
        }
        let deferred_root_events = std::mem::take(&mut input.deferred_root_events);
        let need_states = normalize_runtime_need_states(std::mem::take(&mut input.need_states));
        let need_states_in = need_states.len();
        output
            .requests
            .root_events_next_step
            .extend(deferred_root_events);
        let dialogue_content_events = std::mem::take(&mut input.dialogue_content_events);
        let dialogue_advances = std::mem::take(&mut input.dialogue_advances);
        let dialogue_input_actions = std::mem::take(&mut input.dialogue_input_actions);
        let line_outcomes = std::mem::take(&mut input.line_outcomes);
        let dialogue_ingress = match self.dialogue_activations.latch_step_input(
            input.dt,
            &dialogue_content_events,
            &dialogue_advances,
            &dialogue_input_actions,
            &line_outcomes,
        ) {
            Ok(receipt) => receipt,
            Err(error) => {
                let activation = error.activation().cloned();
                let source = error.into_source();
                if let Some(activation) = activation.filter(|activation| {
                    matches!(
                        &self.fiber.frame.status,
                        FlowFiberStatus::Dialogue(current) if current.activation() == activation
                    )
                }) {
                    match self.begin_dialogue_activation_transaction(&activation) {
                        Ok(transaction) => {
                            self.begin_dialogue_failure(transaction, source.into(), &mut output);
                        }
                        Err(begin_error) => self.fail_eval(begin_error, &mut output),
                    }
                } else {
                    let message = source.to_string();
                    output.diagnostics.push(RuntimeDiagnostic::categorized(
                        RuntimeDiagnosticCategory::Input,
                        message.clone(),
                    ));
                    self.fiber.frame.status = FlowFiberStatus::Failed(message);
                }
                let stats = RuntimeStepStats {
                    executed_ops,
                    pending_ops_before,
                    pending_ops_after: self.pending_ops_len(),
                    child_fibers: self.child_fibers.len(),
                    pure: pure_backend.stats().saturating_delta(pure_stats_before),
                    root_events_in,
                    root_transitions: output.root_transitions.len(),
                    root_commands: output.root_commands.len(),
                    root_events_deferred: output.requests.root_events_next_step.len(),
                    diagnostics: output.diagnostics.len(),
                    ..RuntimeStepStats::default()
                };
                return self.step_result(output, options, stats);
            }
        };
        for diagnostic in dialogue_ingress.into_diagnostics() {
            output.diagnostics.push(RuntimeDiagnostic::categorized(
                RuntimeDiagnosticCategory::Host,
                diagnostic.to_string(),
            ));
        }
        self.latch_duration_waits(input.dt);
        if !self.run_root_phase(std::mem::take(&mut input.root_events), &mut output) {
            let stats = RuntimeStepStats {
                executed_ops,
                pending_ops_before,
                pending_ops_after: self.pending_ops_len(),
                child_fibers: self.child_fibers.len(),
                pure: pure_backend.stats().saturating_delta(pure_stats_before),
                root_events_in,
                root_transitions: output.root_transitions.len(),
                root_commands: output.root_commands.len(),
                diagnostics: output.diagnostics.len(),
                ..RuntimeStepStats::default()
            };
            return self.step_result(output, options, stats);
        }
        let events = match self
            .need_producers
            .admit_task_ingress(std::mem::take(&mut input.task_events))
        {
            Ok(events) => events,
            Err(error) => {
                output.diagnostics.push(RuntimeDiagnostic::categorized(
                    RuntimeDiagnosticCategory::Host,
                    error.to_string(),
                ));
                Vec::new()
            }
        };
        let task_events_in = events.len();
        output.diagnostics.extend(events.iter().map(|event| {
            RuntimeDiagnostic::new(format!(
                "task {} sequence {} delivered",
                event.correlation.task_id, event.cursor.sequence.0
            ))
        }));
        let events = self.latch_need_publications(need_states, events, &mut output);
        self.latch_host_call_results(&mut input, &mut output);
        let local_work =
            self.need_producers.has_waiting_timeouts() && self.can_attempt_runtime_op();
        let mut timeout_step = match self.need_producers.begin_timeout_step(input.dt, local_work) {
            Ok(step) => Some(step).filter(|step| step.has_deferred_waits()),
            Err(error) => {
                self.fail_eval(error, &mut output);
                None
            }
        };
        match self
            .need_producers
            .reensure_pending_tasks(&mut output.requests.tasks)
        {
            Ok(replays) => output.requests.program_task_completions.extend(replays),
            Err(error) => {
                let message = error.to_string();
                self.fiber.frame.status = FlowFiberStatus::Failed(message.clone());
                output.diagnostics.push(RuntimeDiagnostic::categorized(
                    RuntimeDiagnosticCategory::Host,
                    message,
                ));
            }
        }
        self.step_stream_plans(&mut output, pure_backend);

        loop {
            while executed_ops < options.budget.max_ops {
                if !self.prepare_root_reducer(&mut output) || !self.can_attempt_runtime_op() {
                    break;
                }
                let consumed = self
                    .try_step_numeric_map_control(
                        options.budget.max_ops - executed_ops,
                        options.mode,
                        &mut output,
                        pure_backend,
                    )
                    .or_else(|| {
                        self.try_step_numeric_map_span(
                            options.budget.max_ops - executed_ops,
                            options.mode,
                            &mut output,
                            pure_backend,
                        )
                    })
                    .unwrap_or_else(|| {
                        let (_, control_ops) = self.with_scalar_operation_budget(
                            options.mode,
                            options.budget.max_ops - executed_ops - 1,
                            |engine| {
                                engine.step_runtime_op(
                                    &mut input,
                                    &events,
                                    &mut output,
                                    pure_backend,
                                )
                            },
                        );
                        1 + control_ops
                    });
                executed_ops += consumed;
                if self.should_return_to_host(options.mode, &output, executed_ops) {
                    break;
                }
            }
            let Some(step) = timeout_step.take() else {
                break;
            };
            if let Err(error) = self.need_producers.finish_timeout_step(step) {
                self.fail_eval(error, &mut output);
            }
            if self.should_return_to_host(options.mode, &output, executed_ops) {
                break;
            }
        }
        self.record_observations(&output.effects.line);
        let stats = RuntimeStepStats {
            executed_ops,
            pending_ops_before,
            pending_ops_after: self.pending_ops_len(),
            child_fibers: self.child_fibers.len(),
            pure: pure_backend.stats().saturating_delta(pure_stats_before),
            task_events_in,
            need_states_in,
            root_events_in,
            root_transitions: output.root_transitions.len(),
            root_commands: output.root_commands.len(),
            root_events_deferred: output.requests.root_events_next_step.len(),
            stream_events_emitted: output.effects.stream_events.len(),
            line_effects: output.effects.line.len(),
            audio_commands: output.requests.audio.len(),
            diagnostics: output.diagnostics.len(),
        };
        self.step_result(output, options, stats)
    }

    /// Carries the owning driver's remaining budget through the existing
    /// operation transaction. A body completion charges only after its actual
    /// physical result is produced; declines leave the original frame intact.
    fn with_scalar_operation_budget<R>(
        &mut self,
        mode: RuntimeStepMode,
        remaining: usize,
        action: impl FnOnce(&mut Self) -> R,
    ) -> (R, usize) {
        debug_assert!(self.scalar_step_charge.is_none());
        self.scalar_step_charge = Some(NativeScalarStepCharge {
            mode,
            fiber: self.fiber.id,
            remaining,
            charged: 0,
        });
        let result = action(self);
        let charged = self
            .scalar_step_charge
            .take()
            .map_or(0, |charge| charge.charged);
        (result, charged)
    }
    fn run_root_phase(
        &mut self,
        events: Vec<RootEventInput>,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let Some(root) = self.root.as_mut() else {
            if events.is_empty() {
                return true;
            }
            let message = "non-stateful runtime entry cannot accept root events".to_owned();
            output.diagnostics.push(RuntimeDiagnostic::categorized(
                RuntimeDiagnosticCategory::Input,
                message,
            ));
            return false;
        };
        let result = if root.active().pending_command_count() != 0 {
            Err(RootRuntimeError::PendingCommandsAwaitingDispatch)
        } else {
            root.ingress(
                events,
                crate::program_types::RuntimeProgramTypes::Plan(&self.plan),
            )
        };
        match result {
            Ok(()) => true,
            Err(error) => {
                let step_input_rejection = matches!(
                    &error,
                    RootRuntimeError::InvalidEvent(_)
                        | RootRuntimeError::EventQueueLimit { .. }
                        | RootRuntimeError::TransitionSequenceExhausted
                );
                let category = if step_input_rejection {
                    RuntimeDiagnosticCategory::Input
                } else {
                    RuntimeDiagnosticCategory::Internal
                };
                let message = error.to_string();
                output
                    .diagnostics
                    .push(RuntimeDiagnostic::categorized(category, message.clone()));
                if !step_input_rejection {
                    self.fiber.frame.status = FlowFiberStatus::Failed(message);
                }
                false
            }
        }
    }

    fn can_attempt_runtime_op(&self) -> bool {
        self.main_fiber_can_attempt_runtime_op() || self.next_child_fiber_index().is_some()
    }

    fn step_runtime_op(
        &mut self,
        input: &mut RuntimeStepInput,
        events: &[TaskEvent],
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        if self
            .child_fibers
            .front()
            .is_some_and(|fiber| matches!(fiber.owner, FlowFiberOwner::RootReducer { .. }))
        {
            self.step_next_child_fiber(input, events, output, pure_backend);
            return;
        }
        if self.run_child_next && self.step_next_child_fiber(input, events, output, pure_backend) {
            self.run_child_next = false;
            return;
        }
        self.run_child_next = true;
        if !self.main_fiber_can_attempt_runtime_op() {
            self.step_next_child_fiber(input, events, output, pure_backend);
            return;
        }
        if self.fiber.frame.scope_defer_exit_pending() {
            self.step_main_flow_transaction(output, pure_backend);
            return;
        }
        if let Err(error) = self.latch_active_await_observer_publications() {
            self.fail_eval(error, output);
            return;
        }
        if self.resume_suspended(input, events, output, pure_backend) {
            return;
        }
        if !matches!(self.fiber.frame.status, FlowFiberStatus::Running) {
            return;
        }
        if !self.fiber.frame.pending_ops.is_empty() || self.has_active_project_call() {
            self.step_main_flow_transaction(output, pure_backend);
        } else {
            self.step_line_only(input, output, pure_backend);
        }
    }

    fn step_main_flow_transaction(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        self.with_main_flow_transaction(
            output,
            pure_backend,
            |candidate, staged_output, backend, drop_policy| {
                match candidate.step_flow_defer_scope(staged_output, backend) {
                    Ok(true) => *drop_policy = Some(crate::effect::RuntimeDropPolicy::Default),
                    Ok(false) => candidate.step_flow(staged_output, backend, drop_policy),
                    Err(error) => candidate.fail_eval(error, staged_output),
                }
                1
            },
        );
    }
    fn with_main_flow_transaction<B: RuntimeCallBackend>(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut B,
        execute: impl FnOnce(
            &mut Self,
            &mut RuntimeStepOutput,
            &mut B,
            &mut Option<crate::effect::RuntimeDropPolicy>,
        ) -> usize,
    ) -> usize {
        let before = match self.published_line_handle_owners(None) {
            Ok(owners) => owners,
            Err(error) => {
                self.fail_eval(error, output);
                return 1;
            }
        };
        let image = match self.inert_rollback_image() {
            Ok(image) => image,
            Err(error) => {
                self.fail_eval(error, output);
                return 1;
            }
        };
        let mut candidate = std::mem::replace(
            self,
            Self::new_with_shared_plan(Arc::clone(&self.plan), self.generation),
        );
        let mut staged_output = RuntimeStepOutput::default();
        let mut drop_policy = None;
        let executed = execute(
            &mut candidate,
            &mut staged_output,
            pure_backend,
            &mut drop_policy,
        );
        let mut drops = candidate
            .fiber
            .frame
            .env
            .take_assignment_discard_authorization();
        if let Err(error) = drops.set_boundary(drop_policy) {
            drop(candidate);
            *self = Self::from_rollback_image(
                image,
                &crate::task::RuntimeProgramOwner::Plan(Arc::clone(&self.plan)),
            )
            .expect("a native Engine rollback image reconstructs its admitted owner");
            self.fail_eval(error, output);
            return 1;
        }
        let after = match candidate.published_line_handle_owners(None) {
            Ok(owners) => owners,
            Err(error) => {
                drop(candidate);
                *self = Self::from_rollback_image(
                    image,
                    &crate::task::RuntimeProgramOwner::Plan(Arc::clone(&self.plan)),
                )
                .expect("a native Engine rollback image reconstructs its admitted owner");
                self.fail_eval(error, output);
                return 1;
            }
        };
        let receipt = match candidate.dialogue_activations.reconcile_parent_fiber(
            candidate.published_receiver_execution(),
            &before,
            &after,
            &drops,
        ) {
            Ok(receipt) => receipt,
            Err(error) => {
                drop(candidate);
                *self = Self::from_rollback_image(
                    image,
                    &crate::task::RuntimeProgramOwner::Plan(Arc::clone(&self.plan)),
                )
                .expect("a native Engine rollback image reconstructs its admitted owner");
                self.fail_eval(error, output);
                return 1;
            }
        };
        staged_output
            .requests
            .line_commands
            .extend(receipt.into_commands());
        *self = candidate;
        output.merge(staged_output);
        executed
    }

    fn main_fiber_can_attempt_runtime_op(&self) -> bool {
        self.main_launch != NativeMainLaunch::Dormant
            && (self.fiber.frame.scope_defer_exit_pending()
                || !matches!(
                    self.fiber.frame.status,
                    FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
                ))
            && self.fiber_can_attempt_runtime_op(&self.fiber)
    }

    /// Joined work controls parent flow completion. Detached line work remains
    /// executor work but is intentionally excluded from this local join.
    pub(super) fn has_joined_work(&self) -> bool {
        self.has_joined_work_for(self.fiber.id)
    }

    fn has_joined_work_for(&self, parent: FlowFiberId) -> bool {
        self.child_fibers
            .iter()
            .any(|child| child.parent == Some(parent) && child.owner.has_joined_work())
    }

    pub(super) fn has_joined_dialogue_work(&self, activation: &DialogueActivationId) -> bool {
        self.child_fibers.iter().any(|child| {
            child.owner.dialogue_activation() == Some(activation) && child.owner.has_joined_work()
        })
    }

    /// Executor work controls scheduling. It includes detached line fibers so
    /// their scopes are still unwound by their owning executor.
    pub(super) fn has_executor_work(&self) -> bool {
        !self.child_fibers.is_empty()
    }

    /// Requests cancellation without deleting a queued child. Cancel-and-join
    /// transitions the owner into Closing; the scheduler subsequently enters
    /// that fiber and performs its lexical cleanup before reporting completion.
    pub(super) fn request_line_task_cancellation(&mut self, activation: &DialogueActivationId) {
        for child in &mut self.child_fibers {
            if let FlowFiberOwner::DialogueEffectCallback {
                activation: callback,
                closing,
            } = &mut child.owner
            {
                if callback.dialogue() == activation {
                    *closing = true;
                }
                continue;
            }
            let FlowFiberOwner::LineTask(owner) = &mut child.owner else {
                continue;
            };
            if owner.tag.activation_id() != activation {
                continue;
            }
            match owner.cancel_policy {
                ChildCancelPolicy::Finish => {}
                // Builder admission rejects Detach until it has a proved
                // ownership-transfer target. A malformed in-memory plan must
                // fail closed rather than silently changing ownership.
                ChildCancelPolicy::CancelAndJoin | ChildCancelPolicy::Detach => {
                    owner.closing = true;
                }
            }
        }
    }

    fn pending_ops_len(&self) -> usize {
        self.session_fibers()
            .try_fold(0_usize, |total, fiber| {
                total.checked_add(fiber.frame.pending_operation_count())
            })
            .expect("native frame work counts are bounded before queue mutation")
    }

    fn prepare_child_fiber(
        &self,
        pending_ops: VecDeque<NativePendingWork>,
        captures: &[crate::runtime_id::RuntimeLocalDeclarationId],
    ) -> Result<(FlowFiber, u64), RuntimeEvalError> {
        let ordinal = self.next_fiber_id;
        let next = ordinal
            .checked_add(1)
            .and_then(std::num::NonZeroU64::new)
            .ok_or(RuntimeEvalError::FiberIdentityOverflow)?;
        let env = self.fiber.frame.env.try_capture_unrestricted(captures)?;
        Ok((
            FlowFiber {
                frame: crate::engine::NativeFlowExecutionFrame {
                    program: self.fiber.frame.program.clone(),
                    presentation_bank: self.fiber.frame.presentation_bank,
                    line_cursor: 0,
                    pending_ops,
                    control_stack: Vec::new(),
                    await_observer: None,
                    root_cleanups: Vec::new(),
                    env,
                    observations: RuntimeObservationState::default(),
                    stream_states: BTreeMap::new(),
                    invocation_result: None,
                    selected_dialogue_result: None,
                    pending_child_line_operation: None,
                    lexical_exit: None,
                    status: FlowFiberStatus::Running,
                },
                id: FlowFiberId(ordinal),
                parent: Some(self.fiber.id),
                launch: crate::engine::FlowFiberLaunch::Local,
                persistent_id: RuntimePersistentFiberId::from_allocated(next.get()),
                execution: crate::runtime_id::ExecutionInstanceId::from_allocated(next),
                owner: FlowFiberOwner::Executor,
            },
            next.get(),
        ))
    }
    fn inspect_dialogue_effect_callback(
        &self,
        activation: &DialogueActivationId,
        site: crate::runtime_id::RuntimeDialogueEffectSiteId,
        callback: &RuntimeCallableValue,
        ordinal: u64,
    ) -> Result<NativePreparedDialogueEffectCallback, RuntimeEvalError> {
        callback.validate_for_owner(&crate::task::RuntimeProgramOwner::Plan(Arc::clone(
            &self.plan,
        )))?;
        if !callback.is_structured_executable_callback() {
            return Err(RuntimeEvalError::UnsupportedPure {
                name: "callable".to_owned(),
                reason: "dialogue reveal requires an executable zero-argument Unit callback"
                    .to_owned(),
            });
        }
        let (invocation, captures, arguments) = callback.inspect_zero_arg_plan_inputs()?;
        let crate::value::RuntimeCallableBodyReference::Plan(function) = invocation.body() else {
            unreachable!("borrowed native callback proof selected a plan body")
        };
        let declaration = self
            .plan
            .validate_function_site_input_refs(function, &captures, &arguments)?;
        if !matches!(declaration.body(), RuntimeFunctionSiteBody::Executable(_)) {
            return Err(
                crate::value::RuntimeCallableValueError::RequiresControlTransfer {
                    state: callback.state(),
                }
                .into(),
            );
        }
        for input in declaration.inputs() {
            let (values, position) = match input.source() {
                RuntimeFunctionInputSource::Capture { position }
                | RuntimeFunctionInputSource::CapturedParameter { position, .. } => {
                    (&captures, position as usize)
                }
                RuntimeFunctionInputSource::Parameter { position, .. } => {
                    (&arguments, position as usize)
                }
            };
            let value = values.get(position).copied().ok_or(
                crate::value::RuntimeFunctionApplyError::InvalidBoundArgumentPrefix {
                    site: function,
                },
            )?;
            if !crate::pattern::inspect_runtime_pattern_owned(
                &self.plan,
                input.pattern(),
                value,
                declaration.type_instantiation.as_deref(),
            )? {
                return Err(RuntimeEvalError::PatternMismatch(format!(
                    "function site {function} callback input {:?}",
                    input.source()
                )));
            }
        }
        let allocated = ordinal
            .checked_add(1)
            .and_then(std::num::NonZeroU64::new)
            .ok_or(RuntimeEvalError::FiberIdentityOverflow)?;
        Ok(NativePreparedDialogueEffectCallback {
            type_instantiation: declaration.type_instantiation.clone(),
            key: crate::runtime_id::RuntimeDialogueEffectCallbackActivationId::new(
                activation.clone(),
                site,
            ),
            ordinal,
            allocated,
            site: function,
            invocation,
            pending_ops: self.prepare_task_root_work(
                NativeCodeCursor::root(
                    &self.plan,
                    crate::plan::code::RuntimeCodeOwner::Function(function),
                )
                .expect("an admitted callback retains its original executable row"),
                true,
            )?,
        })
    }

    fn commit_dialogue_effect_callback(
        &self,
        parent: FlowFiberId,
        callback: RuntimeCallableValue,
        prepared: NativePreparedDialogueEffectCallback,
    ) -> FlowFiber {
        let invocation = callback.commit_zero_arg_invocation(prepared.invocation);
        assert!(matches!(
            invocation.body,
            crate::value::RuntimeCallableBodyReference::Plan(site) if site == prepared.site
        ));
        let site = self
            .plan
            .function_sites()
            .get(prepared.site)
            .expect("prepared callback function site remains present");
        let mut env = RuntimeEnv::default();
        env.push_function_scope(
            prepared.site,
            site.inputs().len(),
            prepared.type_instantiation.clone(),
            invocation
                .input_order
                .project(site.inputs().iter().map(|input| match input.source() {
                    RuntimeFunctionInputSource::Capture { position }
                    | RuntimeFunctionInputSource::CapturedParameter { position, .. } => {
                        position as usize
                    }
                    RuntimeFunctionInputSource::Parameter { position, .. } => {
                        invocation.captures.len() + position as usize
                    }
                }))
                .expect("prepared callback retains its original input order"),
        );
        let mut captures = invocation
            .captures
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>();
        let mut arguments = invocation
            .arguments
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>();
        for input in site.inputs() {
            let (values, position) = match input.source() {
                RuntimeFunctionInputSource::Capture { position }
                | RuntimeFunctionInputSource::CapturedParameter { position, .. } => {
                    (&mut captures, position)
                }
                RuntimeFunctionInputSource::Parameter { position, .. } => {
                    (&mut arguments, position)
                }
            };
            let value = values
                .get_mut(position as usize)
                .and_then(Option::take)
                .expect("prepared callback capture source remains present");
            let bindings = crate::pattern::match_runtime_pattern_owned(
                &self.plan,
                input.pattern(),
                value,
                prepared.type_instantiation.as_deref(),
            )
            .expect("prepared callback pattern remains valid")
            .expect("prepared callback pattern remains matched");
            env.bind_all(bindings);
        }
        let mut child = FlowFiber {
            frame: crate::engine::NativeFlowExecutionFrame {
                program: self.fiber.frame.program.clone(),
                presentation_bank: crate::runtime_id::RuntimePresentationBankId::Dialogue {
                    activation: *prepared.key.dialogue(),
                },
                line_cursor: 0,
                pending_ops: prepared.pending_ops,
                control_stack: Vec::new(),
                await_observer: None,
                root_cleanups: Vec::new(),
                env,
                observations: RuntimeObservationState::default(),
                stream_states: BTreeMap::new(),
                invocation_result: None,
                selected_dialogue_result: None,
                pending_child_line_operation: None,
                lexical_exit: None,
                status: FlowFiberStatus::Running,
            },
            id: FlowFiberId(prepared.ordinal),
            parent: Some(parent),
            launch: crate::engine::FlowFiberLaunch::Local,
            persistent_id: RuntimePersistentFiberId::from_allocated(prepared.allocated.get()),
            execution: crate::runtime_id::ExecutionInstanceId::from_allocated(prepared.allocated),
            owner: FlowFiberOwner::DialogueEffectCallback {
                activation: prepared.key,
                closing: false,
            },
        };
        child.frame.enter_function_body(prepared.site);
        child
    }

    fn take_dialogue_effect_callbacks(
        callbacks: &mut Box<[RuntimeDialogueContentEffectBinding]>,
        sites: &[crate::runtime_id::RuntimeDialogueEffectSiteId],
    ) -> Result<
        Vec<(
            crate::runtime_id::RuntimeDialogueEffectSiteId,
            RuntimeCallableValue,
        )>,
        RuntimeEvalError,
    > {
        let mut seen = std::collections::BTreeSet::new();
        for site in sites {
            if !seen.insert(*site) || !callbacks.iter().any(|callback| callback.site() == *site) {
                return Err(RuntimeEvalError::Effect(format!(
                    "dialogue effect site {site} has no available stored callback"
                )));
            }
        }
        let mut remaining = std::mem::take(callbacks).into_vec();
        let selected = sites
            .iter()
            .map(|site| {
                let index = remaining
                    .iter()
                    .position(|callback| callback.site() == *site)
                    .expect("all effect callback sites were preflighted before taking owners");
                remaining.remove(index).into_parts()
            })
            .collect();
        *callbacks = remaining.into_boxed_slice();
        Ok(selected)
    }

    pub(super) fn inspect_dialogue_effect_callbacks(
        &self,
        activation: &DialogueActivationId,
        callbacks: &[RuntimeDialogueContentEffectBinding],
        sites: &[crate::runtime_id::RuntimeDialogueEffectSiteId],
        first_ordinal: u64,
    ) -> Result<Vec<NativePreparedDialogueEffectCallback>, RuntimeEvalError> {
        let mut selected = BTreeSet::new();
        let mut keys = self.dialogue_effect_callback_activations.clone();
        let mut ordinal = first_ordinal;
        let mut prepared = Vec::with_capacity(sites.len());
        for site in sites {
            let callback = callbacks
                .iter()
                .find(|callback| callback.site() == *site)
                .ok_or_else(|| {
                    RuntimeEvalError::Effect(format!(
                        "dialogue effect site {site} has no available stored callback"
                    ))
                })?;
            if !selected.insert(*site) {
                return Err(RuntimeEvalError::Effect(format!(
                    "dialogue effect site {site} was selected twice"
                )));
            }
            let proof = self.inspect_dialogue_effect_callback(
                activation,
                *site,
                callback.callback(),
                ordinal,
            )?;
            if !keys.insert(proof.key.clone()) {
                return Err(RuntimeEvalError::Effect(format!(
                    "dialogue effect callback activation was already reserved: {:?}",
                    proof.key
                )));
            }
            ordinal = proof.allocated.get();
            prepared.push(proof);
        }
        Ok(prepared)
    }

    pub(super) fn commit_dialogue_effect_callbacks(
        &self,
        parent: FlowFiberId,
        batch: &mut NativeLineTaskExecutionBatch,
        callbacks: Vec<(
            crate::runtime_id::RuntimeDialogueEffectSiteId,
            RuntimeCallableValue,
        )>,
        prepared: Vec<NativePreparedDialogueEffectCallback>,
    ) {
        assert_eq!(callbacks.len(), prepared.len());
        for ((site, callback), proof) in callbacks.into_iter().zip(prepared) {
            assert_eq!(batch.next_fiber_id, proof.ordinal);
            assert_eq!(proof.key.site(), site);
            assert!(
                batch
                    .dialogue_effect_callback_activations
                    .insert(proof.key.clone())
            );
            batch.next_fiber_id = proof.allocated.get();
            let child = self.commit_dialogue_effect_callback(parent, callback, proof);
            batch.child_fibers.push_back(child);
            batch.run_child_next = true;
        }
    }

    fn inspect_line_task_commands(
        &self,
        transaction: &dialogue::DialogueActivationTransaction,
        activation: &crate::line_task::LineTaskActivation,
        captures: &[RuntimeLocalBinding],
        request_cancellation: bool,
    ) -> Result<NativePreparedLineTaskCommands, dialogue::DialogueExecutionError> {
        let activation_id = transaction.activation();
        let line = transaction.line();
        let mut scheduled = line.begin_scheduled_completion_stage();
        let mut completed = BTreeSet::new();
        for completion in &activation.scheduled_completions {
            line.stage_unstarted_scheduled_completion(&mut scheduled, completion)?;
            completed.insert(completion.token().clone());
        }
        if request_cancellation
            && self.child_fibers.iter().any(|child| {
                matches!(&child.owner,
                    FlowFiberOwner::LineTask(owner)
                        if owner.tag.activation_id() == activation_id
                            && owner.cancel_policy == ChildCancelPolicy::Detach)
            })
        {
            return Err(crate::line_task::LineRuntimeError::InvalidActivationOperation.into());
        }
        let mut packets = BTreeMap::new();
        let mut planned = Vec::new();
        let mut work = VecDeque::new();
        let group_id = transaction.frame().task_group;
        let group = self
            .plan
            .line_task_groups()
            .get(group_id.index())
            .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
        let mut next_fiber_id = self.next_fiber_id;
        for command in &activation.commands {
            match command {
                crate::line_task::LineTaskCommand::Run { tag, policy } => {
                    let body = group
                        .command_code_body(tag)
                        .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
                    let position = NativeCodeCursor::root(
                        &self.plan,
                        crate::plan::code::RuntimeCodeOwner::LineTask {
                            group: group_id,
                            body,
                        },
                    )
                    .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
                    let pending_ops = self.prepare_task_root_work(position, true)?;
                    if let Some(token) = tag.scheduled_token() {
                        if completed.contains(token) || packets.contains_key(token) {
                            return Err(crate::line_task::LineRuntimeError::InvalidScheduledCaptureTransition.into());
                        }
                        packets.insert(token.clone(), line.inspect_scheduled_packet_take(token)?);
                    } else if captures
                        .iter()
                        .any(|capture| !capture.value.ownership().permits_copy())
                    {
                        return Err(crate::line_task::LineRuntimeError::AffineGroupCapture.into());
                    }
                    next_fiber_id = next_fiber_id
                        .checked_add(1)
                        .ok_or(RuntimeEvalError::FiberIdentityOverflow)?;
                    planned.push((tag, policy.cancel));
                    work.push_back((tag.clone(), pending_ops));
                }
                crate::line_task::LineTaskCommand::Cancel { tag } => {
                    if self.child_fibers.iter().any(|child| {
                        matches!(&child.owner,
                            FlowFiberOwner::LineTask(owner)
                                if owner.tag == *tag
                                    && owner.cancel_policy == ChildCancelPolicy::Detach)
                    }) || planned.iter().any(|(planned_tag, cancel)| {
                        *planned_tag == tag && *cancel == ChildCancelPolicy::Detach
                    }) {
                        return Err(
                            crate::line_task::LineRuntimeError::InvalidActivationOperation.into(),
                        );
                    }
                }
            }
        }
        Ok(NativePreparedLineTaskCommands {
            scheduled,
            packets,
            next_fiber_id,
            work,
        })
    }

    pub(super) fn prepare_line_task_commands(
        &self,
        transaction: &mut dialogue::DialogueActivationTransaction,
        activation: crate::line_task::LineTaskActivation,
        captures: &[RuntimeLocalBinding],
        request_cancellation: bool,
    ) -> Result<NativeLineTaskExecutionBatch, dialogue::DialogueExecutionError> {
        let NativePreparedLineTaskCommands {
            scheduled,
            mut packets,
            next_fiber_id,
            mut work,
        } = self.inspect_line_task_commands(
            transaction,
            &activation,
            captures,
            request_cancellation,
        )?;
        let activation_id = transaction.activation().clone();
        let mut batch = NativeLineTaskExecutionBatch {
            child_fibers: VecDeque::new(),
            closing_existing: BTreeSet::new(),
            next_fiber_id: self.next_fiber_id,
            run_child_next: self.run_child_next,
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
        };
        if request_cancellation {
            for child in &self.child_fibers {
                let FlowFiberOwner::LineTask(owner) = &child.owner else {
                    continue;
                };
                if owner.tag.activation_id() != &activation_id {
                    continue;
                }
                match owner.cancel_policy {
                    ChildCancelPolicy::Finish => {}
                    ChildCancelPolicy::CancelAndJoin => {
                        batch.closing_existing.insert(child.id);
                    }
                    ChildCancelPolicy::Detach => unreachable!("cancel policy was preflighted"),
                }
            }
        }
        transaction
            .line_mut()
            .commit_scheduled_completion_stage(scheduled);
        for command in activation.commands {
            match command {
                crate::line_task::LineTaskCommand::Run { tag, policy } => {
                    let (prepared_tag, pending_ops) = work
                        .pop_front()
                        .expect("each Run command retains its prepared original code");
                    assert_eq!(prepared_tag, tag);
                    let selected_captures = if let Some(token) = tag.scheduled_token().cloned() {
                        let proof = packets
                            .remove(&token)
                            .expect("scheduled packet was preflighted once");
                        transaction
                            .line_mut()
                            .take_scheduled_capture_packet_prepared(proof)
                            .into_vec()
                    } else {
                        captures.to_vec()
                    };
                    let mut env = RuntimeEnv::default();
                    env.bind_all(selected_captures);
                    let ordinal = batch.next_fiber_id;
                    let allocated = ordinal
                        .checked_add(1)
                        .and_then(std::num::NonZeroU64::new)
                        .expect("fiber identity headroom was preflighted");
                    batch.next_fiber_id = batch
                        .next_fiber_id
                        .checked_add(1)
                        .expect("fiber identity headroom was preflighted");
                    batch.child_fibers.push_back(FlowFiber {
                        frame: crate::engine::NativeFlowExecutionFrame {
                            program: self.fiber.frame.program.clone(),
                            presentation_bank:
                                crate::runtime_id::RuntimePresentationBankId::Dialogue {
                                    activation: activation_id,
                                },
                            line_cursor: 0,
                            pending_ops,
                            control_stack: Vec::new(),
                            await_observer: None,
                            root_cleanups: Vec::new(),
                            env,
                            observations: RuntimeObservationState::default(),
                            stream_states: BTreeMap::new(),
                            invocation_result: None,
                            selected_dialogue_result: None,
                            pending_child_line_operation: None,
                            lexical_exit: None,
                            status: FlowFiberStatus::Running,
                        },
                        id: FlowFiberId(ordinal),
                        parent: Some(transaction.frame().parent),
                        launch: crate::engine::FlowFiberLaunch::Local,
                        persistent_id: RuntimePersistentFiberId::from_allocated(allocated.get()),
                        execution: crate::runtime_id::ExecutionInstanceId::from_allocated(
                            allocated,
                        ),
                        owner: FlowFiberOwner::LineTask(LineTaskFiberOwner {
                            tag,
                            join_policy: policy.join,
                            cancel_policy: policy.cancel,
                            closing: false,
                            defer_parent: None,
                        }),
                    });
                    batch.run_child_next = true;
                }
                crate::line_task::LineTaskCommand::Cancel { tag } => {
                    for child in &self.child_fibers {
                        let FlowFiberOwner::LineTask(owner) = &child.owner else {
                            continue;
                        };
                        if owner.tag == tag {
                            match owner.cancel_policy {
                                ChildCancelPolicy::Finish => {}
                                ChildCancelPolicy::CancelAndJoin => {
                                    batch.closing_existing.insert(child.id);
                                }
                                ChildCancelPolicy::Detach => {
                                    unreachable!("existing child cancellation was preflighted")
                                }
                            }
                        }
                    }
                    for child in &mut batch.child_fibers {
                        let FlowFiberOwner::LineTask(owner) = &mut child.owner else {
                            continue;
                        };
                        if owner.tag == tag {
                            match owner.cancel_policy {
                                ChildCancelPolicy::Finish => {}
                                ChildCancelPolicy::CancelAndJoin => owner.closing = true,
                                ChildCancelPolicy::Detach => {
                                    unreachable!("planned child cancellation was preflighted")
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(batch.next_fiber_id, next_fiber_id);
        Ok(batch)
    }

    pub(super) fn commit_line_task_execution_batch(&mut self, batch: NativeLineTaskExecutionBatch) {
        for child in &mut self.child_fibers {
            if batch.closing_existing.contains(&child.id)
                && let FlowFiberOwner::LineTask(owner) = &mut child.owner
            {
                owner.closing = true;
            }
        }
        self.child_fibers.extend(batch.child_fibers);
        self.next_fiber_id = batch.next_fiber_id;
        self.run_child_next = batch.run_child_next;
        self.dialogue_effect_callback_activations = batch.dialogue_effect_callback_activations;
    }

    /// Checks the complete child ABI and handle projection while the owning
    /// registration is still in its activation or lexical defer stack.
    fn inspect_deferred_line_child(
        &self,
        registration: &crate::line_task::RuntimeLineDeferredRegistration,
    ) -> Result<NativePreparedDeferredLineChild, dialogue::DialogueExecutionError> {
        let captures = registration.captures();
        let site_id = self.plan.defer_function_site(registration.site()).ok_or(
            RuntimeEvalError::UnknownDeferredSite {
                site: registration.site(),
            },
        )?;
        let site = self
            .plan
            .validate_function_site_inputs(site_id, captures, &[])
            .map_err(RuntimeEvalError::from)?;
        if !matches!(site.body(), RuntimeFunctionSiteBody::Executable(_)) {
            return Err(crate::line_task::LineRuntimeError::InvalidActivationOperation.into());
        }
        let mut capture_destinations = BTreeMap::new();
        let mut positions = BTreeSet::new();
        for input in site.inputs() {
            let RuntimeFunctionInputSource::Capture { position } = input.source() else {
                return Err(crate::line_task::LineRuntimeError::InvalidActivationOperation.into());
            };
            if !positions.insert(position) {
                return Err(crate::line_task::LineRuntimeError::InvalidActivationOperation.into());
            }
            let value = captures
                .get(position as usize)
                .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
            if !crate::pattern::inspect_runtime_pattern_owned(
                &self.plan,
                input.pattern(),
                value,
                site.type_instantiation.as_deref(),
            )? {
                return Err(RuntimeEvalError::PatternMismatch(format!(
                    "function site {site_id} deferred capture {:?}",
                    input.source()
                ))
                .into());
            }
            for handle in value
                .affine_line_handles()
                .map_err(|_| crate::line_task::LineRuntimeError::InvalidDeferredTransition)?
            {
                let destinations = crate::pattern::runtime_pattern_handle_destinations(
                    input.pattern(),
                    value,
                    handle.token(),
                )
                .map_err(|_| crate::line_task::LineRuntimeError::InvalidDeferredTransition)?;
                if destinations.len() != 1 {
                    return Err(
                        crate::line_task::LineRuntimeError::InvalidDeferredTransition.into(),
                    );
                }
                if capture_destinations
                    .insert(handle.token().clone(), destinations[0])
                    .is_some()
                {
                    return Err(
                        crate::line_task::LineRuntimeError::DuplicateHandleOccurrence.into(),
                    );
                }
            }
        }
        if positions.len() != captures.len() {
            return Err(crate::line_task::LineRuntimeError::InvalidActivationOperation.into());
        }
        let ordinal = self.next_fiber_id;
        let next_fiber_id = ordinal
            .checked_add(1)
            .ok_or(RuntimeEvalError::FiberIdentityOverflow)?;
        let allocated = std::num::NonZeroU64::new(next_fiber_id)
            .ok_or(RuntimeEvalError::FiberIdentityOverflow)?;
        Ok(NativePreparedDeferredLineChild {
            type_instantiation: site.type_instantiation.clone(),
            site_id,
            capture_destinations,
            ordinal,
            allocated,
            next_fiber_id,
            pending_ops: self.prepare_task_root_work(
                NativeCodeCursor::root(
                    &self.plan,
                    crate::plan::code::RuntimeCodeOwner::Function(site_id),
                )
                .expect("an admitted deferred child retains its original executable row"),
                true,
            )?,
        })
    }

    /// Moves the sole checked capture packet into one child. All fallible
    /// lookup, pattern, token, and identity checks ran before the caller
    /// removed that packet from its stack.
    fn commit_prepared_deferred_line_child(
        &self,
        parent: FlowFiberId,
        activation: &DialogueActivationId,
        registration: crate::line_task::RuntimeLineDeferredRegistration,
        prepared: NativePreparedDeferredLineChild,
        defer_parent: defer::NativeDeferParent,
    ) -> NativeLineTaskExecutionBatch {
        let owner = FlowFiberOwner::LineTask(LineTaskFiberOwner {
            tag: LineTaskWorkTag::activation(
                *activation,
                crate::line_task::LineTaskWork::Defer(registration.id()),
            ),
            join_policy: ChildJoinPolicy::Join,
            cancel_policy: ChildCancelPolicy::Finish,
            closing: false,
            defer_parent: Some(defer_parent),
        });
        let next_fiber_id = prepared.next_fiber_id;
        let child = self.build_prepared_defer_child(
            parent,
            crate::runtime_id::RuntimePresentationBankId::Dialogue {
                activation: *activation,
            },
            registration,
            prepared,
            owner,
        );
        NativeLineTaskExecutionBatch {
            child_fibers: VecDeque::from([child]),
            closing_existing: BTreeSet::new(),
            next_fiber_id,
            run_child_next: true,
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
        }
    }

    fn build_prepared_defer_child(
        &self,
        parent: FlowFiberId,
        presentation_bank: crate::runtime_id::RuntimePresentationBankId,
        registration: crate::line_task::RuntimeLineDeferredRegistration,
        prepared: NativePreparedDeferredLineChild,
        owner: FlowFiberOwner,
    ) -> FlowFiber {
        let (_, _, _, captures) = registration.into_parts();
        let site = self
            .plan
            .function_sites()
            .get(prepared.site_id)
            .expect("checked deferred function site remains present");
        let mut env = RuntimeEnv::default();
        env.push_function_scope(
            prepared.site_id,
            site.inputs().len(),
            prepared.type_instantiation.clone(),
            crate::value::RuntimeInputOrder::for_arity(site.inputs().len())
                .expect("admitted deferred inputs fit their coordinate domain"),
        );
        let mut captures = captures.into_iter().map(Some).collect::<Vec<_>>();
        for input in site.inputs() {
            let RuntimeFunctionInputSource::Capture { position } = input.source() else {
                unreachable!("checked deferred input remains a capture")
            };
            let value = captures
                .get_mut(position as usize)
                .and_then(Option::take)
                .expect("checked deferred capture position remains unique");
            let bindings = crate::pattern::match_runtime_pattern_owned(
                &self.plan,
                input.pattern(),
                value,
                prepared.type_instantiation.as_deref(),
            )
            .expect("checked deferred pattern projection remains valid")
            .expect("checked deferred pattern remains matched");
            env.bind_all(bindings);
        }
        let mut child = FlowFiber {
            frame: crate::engine::NativeFlowExecutionFrame {
                program: self.fiber.frame.program.clone(),
                presentation_bank,
                line_cursor: 0,
                pending_ops: prepared.pending_ops,
                control_stack: Vec::new(),
                await_observer: None,
                root_cleanups: Vec::new(),
                env,
                observations: RuntimeObservationState::default(),
                stream_states: BTreeMap::new(),
                invocation_result: None,
                selected_dialogue_result: None,
                pending_child_line_operation: None,
                lexical_exit: None,
                status: FlowFiberStatus::Running,
            },
            id: FlowFiberId(prepared.ordinal),
            parent: Some(parent),
            launch: crate::engine::FlowFiberLaunch::Local,
            persistent_id: RuntimePersistentFiberId::from_allocated(prepared.allocated.get()),
            execution: crate::runtime_id::ExecutionInstanceId::from_allocated(prepared.allocated),
            owner,
        };
        child.frame.enter_function_body(prepared.site_id);
        debug_assert_eq!(
            flow_fiber_line_handle_tokens(&child)
                .expect("checked deferred capture ownership remains unique"),
            prepared
                .capture_destinations
                .into_keys()
                .collect::<BTreeSet<_>>()
        );
        child
    }

    fn step_next_child_fiber(
        &mut self,
        input: &mut RuntimeStepInput,
        events: &[TaskEvent],
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> bool {
        if self.next_child_fiber_index().is_none() {
            return false;
        }
        let image =
            match self.inert_rollback_image() {
                Ok(image) => image,
                Err(error) => {
                    if self.child_fibers.front().is_some_and(|child| {
                        matches!(child.owner, FlowFiberOwner::RootReducer { .. })
                    }) {
                        let FlowFiber {
                            frame,
                            owner: FlowFiberOwner::RootReducer { entry },
                            ..
                        } = self
                            .child_fibers
                            .pop_front()
                            .expect("selected Root child remains owned")
                        else {
                            unreachable!("selected child has its Root reducer owner")
                        };
                        drop(frame);
                        if let Err(root_error) = self.finish_root_reduction(
                            &entry,
                            Err(RootCallableEvaluationError::new(error.clone())),
                            output,
                        ) {
                            output.diagnostics.push(RuntimeDiagnostic::categorized(
                                RuntimeDiagnosticCategory::Internal,
                                root_error,
                            ));
                        }
                    }
                    self.fail_eval(error, output);
                    return true;
                }
            };
        let mut candidate = std::mem::replace(
            self,
            Self::new_with_shared_plan(Arc::clone(&self.plan), self.generation),
        );
        let mut staged_output = RuntimeStepOutput::default();
        match candidate.step_next_child_fiber_candidate(
            input,
            events,
            &mut staged_output,
            pure_backend,
        ) {
            Ok(progressed) => {
                *self = candidate;
                output.merge(staged_output);
                progressed
            }
            Err(error) => {
                drop(candidate);
                *self = Self::from_rollback_image(
                    image,
                    &crate::task::RuntimeProgramOwner::Plan(Arc::clone(&self.plan)),
                )
                .expect("a native Engine rollback image reconstructs its admitted owner");
                self.fail_eval(error, output);
                true
            }
        }
    }

    fn step_next_child_fiber_candidate(
        &mut self,
        input: &mut RuntimeStepInput,
        events: &[TaskEvent],
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> Result<bool, dialogue::DialogueExecutionError> {
        let Some(index) = self.next_child_fiber_index() else {
            return Ok(false);
        };
        // A suspended Dialogue owns its reconciliation in the activation
        // transaction. Ordinary opcodes (including initial handoff) use the
        // flow transaction; applying both would reconcile the same move twice.
        let published_before = (!matches!(
            self.child_fibers[index].frame.status,
            FlowFiberStatus::Dialogue(_)
        ))
        .then(|| self.published_line_handle_owners(None))
        .transpose()?;
        let mut child = self
            .child_fibers
            .remove(index)
            .expect("selected child remains in the scheduling queue");
        let scope_step = self.prepare_line_child_scope_step(&mut child, output)?;
        if matches!(scope_step, defer::NativeChildScopeProgress::Waiting) {
            self.child_fibers.push_back(child);
            return Ok(true);
        }
        let owner = child.owner.clone();
        let mut before_tokens = matches!(&owner, FlowFiberOwner::LineTask(_))
            .then(|| line_child_owned_tokens(&child))
            .transpose()?;
        assert!(self.parked_main.is_none(), "child selection cannot nest");
        self.parked_main = Some(std::mem::replace(&mut self.fiber, child));
        let cancelling = self.fiber.program_cancellation_requested();
        if cancelling
            && !matches!(
                self.fiber.frame.status,
                FlowFiberStatus::Done(_)
                    | FlowFiberStatus::Failed(_)
                    | FlowFiberStatus::Dialogue(_)
            )
        {
            self.fiber.frame.pending_ops.clear();
            self.fiber.frame.await_observer = None;
            self.fiber.frame.status = FlowFiberStatus::Done(FlowExit::Done);
        }
        let mut drop_policy = cancelling.then_some(crate::effect::RuntimeDropPolicy::Cancel);
        let mut line_registry_mutation = None;
        let mut reached_defer = None;
        let mut line_operation_committed = false;
        match scope_step {
            defer::NativeChildScopeProgress::Pop { terminal, failure } => {
                self.complete_deferred_scope_step(terminal, failure, output, pure_backend)?;
                drop_policy.get_or_insert(crate::effect::RuntimeDropPolicy::Default);
            }
            defer::NativeChildScopeProgress::None => {
                if self.step_flow_defer_scope(output, pure_backend)? {
                    drop_policy.get_or_insert(crate::effect::RuntimeDropPolicy::Default);
                } else {
                    line_operation_committed = self.step_active_child_fiber(
                        input,
                        events,
                        output,
                        pure_backend,
                        &mut drop_policy,
                        before_tokens.as_ref().map(|before| {
                            registry::NativeChildRegistryExecution {
                                before,
                                pending: &mut line_registry_mutation,
                                reached_defer: &mut reached_defer,
                            }
                        }),
                    )?;
                }
            }
            defer::NativeChildScopeProgress::Waiting => {
                unreachable!("waiting child retained before swap")
            }
        }
        if reached_defer.is_none() {
            self.finish_active_child_if_exhausted(output, pure_backend);
        }
        let main = self
            .parked_main
            .take()
            .expect("selected child retains its main owner");
        let mut child = std::mem::replace(&mut self.fiber, main);
        let mut live_tokens = matches!(&owner, FlowFiberOwner::LineTask(_))
            .then(|| line_child_owned_tokens(&child))
            .transpose()?;
        let mut drops = child.frame.env.take_assignment_discard_authorization();
        drops.set_boundary(drop_policy)?;
        if let Some(before) = published_before {
            let after = self.published_line_handle_owners(Some(&child))?;
            let published_drops = drops.for_tokens(|token| {
                owner
                    .dialogue_activation()
                    .is_none_or(|activation| token.activation() != activation)
            });
            let receipt = self.dialogue_activations.reconcile_parent_fiber(
                self.published_receiver_execution(),
                &before,
                &after,
                &published_drops,
            )?;
            output
                .requests
                .line_commands
                .extend(receipt.into_commands());
        }
        if let FlowFiberOwner::RootReducer { entry } = &owner {
            let failure = match &child.frame.status {
                FlowFiberStatus::Failed(message) => Some(message.clone()),
                FlowFiberStatus::Done(_) | FlowFiberStatus::ActionWaiting(_)
                    if self
                        .root
                        .as_ref()
                        .is_some_and(|root| root.active().reducer_active()) =>
                {
                    Some("native reducer body completed without returning its result".to_owned())
                }
                FlowFiberStatus::Running | FlowFiberStatus::Done(_) => None,
                _ => Some("native pure reducer attempted to suspend".to_owned()),
            };
            if let Some(message) = failure {
                self.finish_root_reduction(
                    entry,
                    Err(RootCallableEvaluationError::new(message)),
                    output,
                )
                .map_err(|message| dialogue::DialogueExecutionError::ChildFailed { message })?;
            } else if !matches!(child.frame.status, FlowFiberStatus::Done(_)) {
                self.child_fibers.push_front(child);
            }
            if let Some(failure) = self.root.as_ref().and_then(RootRuntime::failure) {
                self.fiber.frame.status = FlowFiberStatus::Failed(failure.to_string());
            }
            return Ok(true);
        }
        if let FlowFiberOwner::LineTask(owner) = &owner
            && !line_operation_committed
        {
            let mut transaction = self
                .dialogue_activations
                .begin_transaction(owner.tag.activation_id())?;
            if let Some(source) = reached_defer {
                if line_registry_mutation.is_some() {
                    return Err(
                        crate::line_task::LineRuntimeError::InvalidActivationOperation.into(),
                    );
                }
                let receipt = self.register_control_defer(
                    &mut child,
                    transaction.line_mut(),
                    &owner.tag,
                    source,
                )?;
                transaction.stage_received_handles(receipt.received);
                let before = before_tokens
                    .as_mut()
                    .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
                for token in receipt.local_tokens {
                    if !before.remove(&token) {
                        return Err(crate::line_task::LineRuntimeError::WrongOwner.into());
                    }
                }
                live_tokens = Some(line_child_owned_tokens(&child)?);
            }
            let change = line_registry_mutation
                .as_ref()
                .map(|write| write.mutation.line_change())
                .transpose()
                .map_err(
                    |error| dialogue::DialogueExecutionError::ActivationEffectFailed {
                        message: error.to_string(),
                    },
                )?
                .flatten();
            self.dialogue_activations.reconcile_child_registry_step(
                &mut transaction,
                self.fiber.execution,
                &owner.tag,
                before_tokens
                    .as_ref()
                    .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?,
                live_tokens
                    .as_ref()
                    .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?,
                &drops,
                change.as_ref(),
            )?;
            if let Some(write) = line_registry_mutation {
                self.commit_dialogue_registry_mutation(&mut transaction, write)
                    .map_err(
                        |error| dialogue::DialogueExecutionError::ActivationEffectFailed {
                            message: error.to_string(),
                        },
                    )?;
            }
            let receipt = self.dialogue_activations.commit_transaction(transaction)?;
            Self::publish_dialogue_line_receipt(receipt.into_line(), output);
        }
        if matches!(
            child.frame.status,
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
        ) && (self.has_joined_work_for(child.id)
            || child.frame.scope_defer_exit_pending()
            || (matches!(&owner, FlowFiberOwner::LineTask(_))
                && (!child.frame.control_stack.is_empty()
                    || !child.frame.root_cleanups.is_empty())))
        {
            self.child_fibers.push_back(child);
            return Ok(true);
        }
        if let FlowFiberOwner::FlowDefer {
            scope,
            registration,
            site,
        } = &owner
        {
            let failure = match &child.frame.status {
                FlowFiberStatus::Failed(message) => Some(message.clone()),
                FlowFiberStatus::Done(_) => None,
                _ => {
                    self.child_fibers.push_back(child);
                    return Ok(true);
                }
            };
            self.complete_flow_defer_child(child.parent, *scope, *registration, *site, failure)?;
            return Ok(true);
        }
        let completion_launch = if matches!(
            child.frame.status,
            FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
        ) {
            match &child.launch {
                FlowFiberLaunch::Local => None,
                FlowFiberLaunch::Program { task, .. } => {
                    Some(self.program_task_launch(*task).cloned().ok_or_else(|| {
                        dialogue::DialogueExecutionError::ChildFailed {
                            message: "retiring program task differs from its executing launch"
                                .into(),
                        }
                    })?)
                }
            }
        } else {
            None
        };
        match child.frame.status {
            FlowFiberStatus::Done(_) => {
                if let Some(launch) = completion_launch {
                    if !child.requests_scope_close()
                        && !matches!(&child.frame.invocation_result,
                        Some((NativeInvocationRoot::Task(result), _)) if *result == launch.handle().correlation)
                    {
                        return Err(dialogue::DialogueExecutionError::ChildFailed {
                            message: "retiring program task has no matching owned body result"
                                .into(),
                        });
                    }
                    let mut retained = child.frame.invocation_result.take();
                    let outcome = if child.requests_scope_close() {
                        crate::task::ProgramTaskOutcome::Cancelled
                    } else {
                        crate::task::ProgramTaskOutcome::Returned(
                            retained
                                .take()
                                .expect("the returning frame owns its result")
                                .1,
                        )
                    };
                    let mut admission = crate::value::RuntimeRetainedValueAdmission::for_program(
                        launch.source().program_owner(),
                        crate::entry::RuntimeSchemaLimits::engine_default(),
                    );
                    match self.need_producers.complete_program_task(
                        &launch,
                        outcome,
                        &mut admission,
                    ) {
                        Ok(Some(report)) => output.requests.program_task_completions.push(report),
                        Ok(None) => (),
                        Err(rejected) => {
                            if let crate::task::ProgramTaskOutcome::Returned(value) =
                                rejected.outcome
                            {
                                retained = Some((
                                    NativeInvocationRoot::Task(launch.handle().correlation),
                                    value,
                                ));
                            }
                            child.frame.invocation_result = retained;
                            self.child_fibers.push_front(child);
                            return Err(dialogue::DialogueExecutionError::ChildFailed {
                                message: rejected.reason.to_string(),
                            });
                        }
                    }
                }
                if let FlowFiberOwner::LineTask(owner) = owner {
                    let live_tokens = live_tokens
                        .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
                    if matches!(owner.tag.work(), crate::line_task::LineTaskWork::Defer(_)) {
                        self.complete_deferred_line_child(
                            &owner,
                            child.parent,
                            &live_tokens,
                            None,
                            output,
                        )?;
                    } else {
                        let returned_bindings = std::mem::take(&mut child.frame.env)
                            .into_slots()
                            .into_boxed_slice();
                        self.complete_line_task_work(
                            &owner.tag,
                            returned_bindings,
                            &live_tokens,
                            child.frame.selected_dialogue_result.take(),
                            false,
                            owner.closing,
                            owner.join_policy == ChildJoinPolicy::Join,
                            output,
                        )?;
                    }
                }
            }
            FlowFiberStatus::Failed(message) => {
                if let Some(launch) = completion_launch {
                    let failure = crate::task::RuntimeTaskFailure {
                        kind: crate::task::RuntimeTaskFailureKind::WorkerFailure,
                        diagnostic: crate::task::BoundedRuntimeDiagnostic::from_borrowed_message(
                            &message,
                        ),
                    };
                    let mut admission = crate::value::RuntimeRetainedValueAdmission::for_program(
                        launch.source().program_owner(),
                        crate::entry::RuntimeSchemaLimits::engine_default(),
                    );
                    match self.need_producers.complete_program_task(
                        &launch,
                        crate::task::ProgramTaskOutcome::Failed(failure),
                        &mut admission,
                    ) {
                        Ok(Some(report)) => output.requests.program_task_completions.push(report),
                        Ok(None) => (),
                        Err(rejected) => {
                            child.frame.status = FlowFiberStatus::Failed(message);
                            self.child_fibers.push_front(child);
                            return Err(dialogue::DialogueExecutionError::ChildFailed {
                                message: rejected.reason.to_string(),
                            });
                        }
                    }
                }
                let failed_activation = match &owner {
                    FlowFiberOwner::DialogueEffectCallback { activation, .. } => {
                        Some(activation.dialogue().clone())
                    }
                    FlowFiberOwner::LineTask(owner)
                        if owner.join_policy == ChildJoinPolicy::Join
                            && !matches!(
                                owner.defer_parent,
                                Some(defer::NativeDeferParent::Control { .. })
                            ) =>
                    {
                        Some(owner.tag.activation_id().clone())
                    }
                    FlowFiberOwner::Executor
                    | FlowFiberOwner::FlowDefer { .. }
                    | FlowFiberOwner::RootReducer { .. }
                    | FlowFiberOwner::LineTask(_) => None,
                };
                if let FlowFiberOwner::LineTask(owner) = owner {
                    let live_tokens = live_tokens
                        .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
                    if matches!(owner.tag.work(), crate::line_task::LineTaskWork::Defer(_)) {
                        self.complete_deferred_line_child(
                            &owner,
                            child.parent,
                            &live_tokens,
                            Some(&message),
                            output,
                        )?;
                    } else {
                        let returned_bindings = std::mem::take(&mut child.frame.env)
                            .into_slots()
                            .into_boxed_slice();
                        self.complete_line_task_work(
                            &owner.tag,
                            returned_bindings,
                            &live_tokens,
                            None,
                            true,
                            false,
                            owner.join_policy == ChildJoinPolicy::Join,
                            output,
                        )?;
                    }
                }
                if let Some(activation) = failed_activation {
                    let transaction = self.dialogue_activations.begin_transaction(&activation)?;
                    self.begin_dialogue_failure(
                        transaction,
                        dialogue::DialogueExecutionError::ChildFailed { message },
                        output,
                    );
                }
            }
            _ => self.child_fibers.push_back(child),
        }
        Ok(true)
    }

    fn complete_deferred_line_child(
        &mut self,
        owner: &LineTaskFiberOwner,
        parent: Option<FlowFiberId>,
        live_tokens: &BTreeSet<crate::runtime_id::RuntimeLineHandleToken>,
        failure: Option<&str>,
        output: &mut RuntimeStepOutput,
    ) -> Result<(), dialogue::DialogueExecutionError> {
        use crate::line_task::{LineRuntimeError, LineTaskWork};
        use defer::NativeDeferParent;
        let tag = &owner.tag;
        let (LineTaskWork::Defer(id), Some(parent), Some(defer_parent)) =
            (tag.work(), parent, owner.defer_parent)
        else {
            return Err(LineRuntimeError::InvalidDeferredTransition.into());
        };
        let mut transaction = self
            .dialogue_activations
            .begin_transaction(tag.activation_id())?;
        let check = |scope: &defer::NativeLexicalDeferScope| {
            scope.exit.is_some() && scope.inflight.as_ref().is_some_and(|row| row.id == id)
        };
        match defer_parent {
            NativeDeferParent::Root => {
                if transaction.frame().parent != parent {
                    return Err(LineRuntimeError::InvalidDeferredTransition.into());
                }
                let (_, site) = transaction
                    .line()
                    .deferred_inflight()
                    .filter(|(inflight, _)| *inflight == id)
                    .ok_or(LineRuntimeError::InvalidDeferredTransition)?;
                transaction.line_mut().complete_deferred_child(
                    tag.activation_id(),
                    id,
                    site,
                    live_tokens,
                )?;
            }
            NativeDeferParent::Activation => {
                let (frame, line) = transaction.parts_mut();
                if frame.parent != parent {
                    return Err(LineRuntimeError::InvalidDeferredTransition.into());
                }
                let scope = frame
                    .scopes
                    .last_mut()
                    .filter(|scope| check(scope))
                    .ok_or(LineRuntimeError::InvalidDeferredTransition)?;
                line.complete_scoped_deferred_child(tag.activation_id(), id, live_tokens)?;
                scope.inflight = None;
            }
            NativeDeferParent::Control { scope } => {
                let parent = self
                    .child_fibers
                    .iter_mut()
                    .find(|fiber| {
                        fiber.id == parent
                            && fiber.owner.dialogue_activation() == Some(tag.activation_id())
                    })
                    .ok_or(LineRuntimeError::InvalidDeferredTransition)?;
                if parent.frame.control_stack.len().checked_sub(1) != Some(scope) {
                    return Err(LineRuntimeError::InvalidDeferredTransition.into());
                }
                let FlowControlStackEntryKind::Scope { defers, .. } =
                    &mut parent.frame.control_stack[scope].kind
                else {
                    return Err(LineRuntimeError::InvalidDeferredTransition.into());
                };
                if !check(defers) {
                    return Err(LineRuntimeError::InvalidDeferredTransition.into());
                }
                transaction.line_mut().complete_scoped_deferred_child(
                    tag.activation_id(),
                    id,
                    live_tokens,
                )?;
                defers.inflight = None;
                if let Some(failure) = failure {
                    defers.failure.get_or_insert_with(|| failure.to_owned());
                }
            }
        }
        let receipt = self.dialogue_activations.commit_transaction(transaction)?;
        Self::publish_dialogue_line_receipt(receipt.into_line(), output);
        Ok(())
    }
    fn complete_line_task_work(
        &mut self,
        tag: &LineTaskWorkTag,
        returned_bindings: Box<[crate::value::RuntimeLocalSlot]>,
        live_tokens: &BTreeSet<crate::runtime_id::RuntimeLineHandleToken>,
        selected_result: Option<RuntimeValue>,
        failed: bool,
        cancelled: bool,
        joined: bool,
        output: &mut RuntimeStepOutput,
    ) -> Result<(), dialogue::DialogueExecutionError> {
        let plan = Arc::clone(&self.plan);
        let content = plan
            .dialogue_content()
            .get(tag.activation_id().content())
            .ok_or(crate::line_task::LineRuntimeError::UnknownContentPlan)?;
        let group_id = content
            .line_task_group()
            .ok_or(crate::line_task::LineRuntimeError::MissingTaskGroup)?;
        let group = plan
            .line_task_groups()
            .get(group_id.index())
            .ok_or(crate::line_task::LineRuntimeError::UnknownTaskGroup)?;
        if !self.session_fibers().any(|fiber| {
            fiber.persistent_id == tag.activation_id().owner_fiber()
                && matches!(&fiber.frame.status,
                    FlowFiberStatus::Dialogue(activation)
                        if activation.activation() == tag.activation_id())
        }) {
            return Err(crate::line_task::LineRuntimeError::StaleCommandOutcome.into());
        }
        let mut transaction = self
            .dialogue_activations
            .begin_transaction(tag.activation_id())?;
        let (captures, mut live) = {
            let frame = transaction.frame();
            let dialogue::DialogueLineTaskState::Live(live) = &frame.line_task else {
                return Err(crate::line_task::LineRuntimeError::InvalidScheduledWorkState.into());
            };
            if frame
                .task_inputs
                .iter()
                .any(|binding| !binding.value.ownership().permits_copy())
            {
                return Err(crate::line_task::LineRuntimeError::AffineGroupCapture.into());
            }
            (frame.task_inputs.clone(), live.clone())
        };
        let mut selected_tokens = BTreeSet::new();
        if let Some(value) = selected_result {
            if failed || !joined || !live.accepts_result_selection(group, tag) {
                return Err(crate::line_task::LineRuntimeError::InvalidActivationOperation.into());
            }
            let frame = transaction.frame();
            let result_target = frame.result_target(&self.plan)?;
            result_target
                .validate_value(
                    &self.plan,
                    &value,
                    frame.execution.env.function_instantiation(),
                )
                .map_err(|_| crate::line_task::LineRuntimeError::ResultPatternOrTypeMismatch)?;
            let ty = result_target.ty();
            for handle in value
                .line_handle_projection()
                .map_err(|_| crate::line_task::LineRuntimeError::InvalidHandlePayload)?
            {
                if !selected_tokens.insert(handle.token().clone()) {
                    return Err(
                        crate::line_task::LineRuntimeError::DuplicateHandleOccurrence.into(),
                    );
                }
            }
            if !selected_tokens.is_subset(live_tokens) {
                return Err(
                    crate::line_task::LineRuntimeError::UnexpectedChildHandleOccurrence.into(),
                );
            }
            transaction.line_mut().select_result(tag, ty, value)?;
        }
        let next = if joined {
            crate::line_task::complete_live_line_task_work(group, &mut live, tag.clone(), failed)?
        } else {
            crate::line_task::LineTaskActivation::default()
        };
        if let Some(token) = tag.scheduled_token().cloned() {
            let terminal = if failed {
                crate::line_task::RuntimeScheduledState::Failed
            } else if cancelled {
                crate::line_task::RuntimeScheduledState::Cancelled
            } else {
                crate::line_task::RuntimeScheduledState::Completed
            };
            let mut returned_tokens = BTreeSet::new();
            let mut surviving_bindings = Vec::new();
            for binding in returned_bindings {
                let handles = binding
                    .storage()
                    .values()
                    .map(|value| {
                        value.affine_line_handles().map_err(|_| {
                            crate::line_task::LineRuntimeError::InvalidScheduledCaptureGraph
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                if handles
                    .iter()
                    .any(|handle| selected_tokens.contains(handle.token()))
                {
                    continue;
                }
                for handle in handles {
                    if !returned_tokens.insert(handle.token().clone()) {
                        return Err(
                            crate::line_task::LineRuntimeError::DuplicateHandleOccurrence.into(),
                        );
                    }
                }
                surviving_bindings.push(binding);
            }
            let remaining_live_tokens = live_tokens
                .difference(&selected_tokens)
                .cloned()
                .collect::<BTreeSet<_>>();
            transaction.line_mut().finish_child_scope(
                tag,
                &remaining_live_tokens,
                &returned_tokens,
                crate::effect::RuntimeDropPolicy::Default,
            )?;
            transaction.line_mut().admit_scheduled_child_bindings(
                &token,
                surviving_bindings.into_boxed_slice(),
                terminal,
            )?;
            transaction
                .line_mut()
                .complete_scheduled_work(&token, failed, cancelled)?;
        }
        if joined {
            transaction.frame_mut().line_task = dialogue::DialogueLineTaskState::Live(live);
        }
        let batch = self.prepare_line_task_commands(&mut transaction, next, &captures, false)?;
        let receipt = self.dialogue_activations.commit_transaction(transaction)?;
        Self::publish_dialogue_line_receipt(receipt.into_line(), output);
        self.commit_line_task_execution_batch(batch);
        Ok(())
    }

    fn step_active_child_fiber(
        &mut self,
        input: &mut RuntimeStepInput,
        events: &[TaskEvent],
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        drop_policy: &mut Option<crate::effect::RuntimeDropPolicy>,
        line_registry: Option<registry::NativeChildRegistryExecution<'_>>,
    ) -> Result<bool, dialogue::DialogueExecutionError> {
        if matches!(self.fiber.frame.status, FlowFiberStatus::Running)
            && (!self.fiber.requests_scope_close()
                || self.fiber.frame.pending_child_line_operation.is_some())
            && self.step_child_line_operation(output, pure_backend)?
        {
            return Ok(true);
        }
        if self.fiber.requests_scope_close() {
            if self.fiber.program_cancellation_requested()
                && matches!(self.fiber.frame.status, FlowFiberStatus::Dialogue(_))
            {
                self.resume_suspended(input, events, output, pure_backend);
            } else {
                self.close_active_child_fiber(output, pure_backend);
            }
            return Ok(false);
        }
        if let Err(error) = self.latch_active_await_observer_publications() {
            self.fail_eval(error, output);
            return Ok(false);
        }
        if self.resume_suspended(input, events, output, pure_backend) {
            return Ok(false);
        }
        if !matches!(self.fiber.frame.status, FlowFiberStatus::Running) {
            return Ok(false);
        }
        if !self.fiber.frame.pending_ops.is_empty() || self.has_active_project_call() {
            let line_registry = line_registry.map(registry::NativeLineRegistryExecution::Child);
            self.step_flow_with_line_registry(output, pure_backend, drop_policy, line_registry);
        }
        Ok(false)
    }

    fn close_active_child_fiber(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        if let Err(error) = self.unwind_control_stack(output, pure_backend) {
            self.fail_eval(error, output);
            return;
        }
        self.fiber.frame.pending_ops.clear();
        self.fiber.frame.await_observer = None;
        self.fiber.frame.status = FlowFiberStatus::Done(FlowExit::Done);
    }

    fn finish_active_child_if_exhausted(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        if !self.fiber.program_cancellation_requested()
            && matches!(self.fiber.frame.status, FlowFiberStatus::Running)
            && self.fiber.frame.pending_ops.is_empty()
            && self.fiber.frame.lexical_exit.is_none()
            && !self.has_active_project_call()
            && !self.has_joined_work()
        {
            if matches!(&self.fiber.launch, FlowFiberLaunch::Program { .. }) {
                self.finish(output, pure_backend);
            } else {
                if !self.fiber.frame.has_scope_defer_work()
                    && let Err(error) = self.unwind_control_stack(output, pure_backend)
                {
                    self.fail_eval(error, output);
                    return;
                }
                self.fiber.frame.status = FlowFiberStatus::Done(FlowExit::Done);
            }
        }
    }

    fn should_return_to_host(
        &self,
        mode: RuntimeStepMode,
        output: &RuntimeStepOutput,
        executed_ops: usize,
    ) -> bool {
        if self.hard_stop_reason(output).is_some() {
            if matches!(mode, RuntimeStepMode::Drain | RuntimeStepMode::Server)
                && output.has_host_requests()
                && (self.fiber_has_internal_work(&self.fiber) || self.has_runnable_child_fibers())
            {
                return false;
            }
            return true;
        }
        match mode {
            RuntimeStepMode::OneOp => executed_ops > 0,
            RuntimeStepMode::Game => output.has_presentation_visible_output(),
            RuntimeStepMode::Drain | RuntimeStepMode::Server => false,
        }
    }

    fn record_observations(&mut self, effects: &[LineEffectRequest]) {
        for effect in effects {
            self.fiber.frame.observations.record_effect(effect);
        }
    }

    fn diagnose_runtime_error(error: impl std::fmt::Display, output: &mut RuntimeStepOutput) {
        output
            .diagnostics
            .push(RuntimeDiagnostic::new(error.to_string()));
    }

    fn step_result(
        &mut self,
        output: RuntimeStepOutput,
        options: RuntimeStepOptions,
        stats: RuntimeStepStats,
    ) -> RuntimeStepResult {
        let stop_reason = self
            .hard_stop_reason(&output)
            .unwrap_or_else(|| Self::running_stop_reason(options, stats.executed_ops, &output));
        RuntimeStepResult {
            output,
            fiber_status: self.effective_fiber_status(),
            stop_reason,
            stats,
        }
    }

    pub(crate) fn effective_fiber_status(&self) -> FlowFiberStatus {
        if self.fiber.frame.scope_defer_exit_pending() {
            return FlowFiberStatus::Running;
        }
        if (self.has_executor_work() || self.root_has_pending_reduction())
            && matches!(
                self.fiber.frame.status,
                FlowFiberStatus::Done(_)
                    | FlowFiberStatus::DurationWaiting(_)
                    | FlowFiberStatus::NeedWaiting(_)
                    | FlowFiberStatus::WaitingMany(_)
                    | FlowFiberStatus::HostCall(_)
                    | FlowFiberStatus::Dialogue(_)
                    | FlowFiberStatus::Choice(_)
            )
        {
            FlowFiberStatus::Running
        } else {
            match &self.fiber.frame.status {
                FlowFiberStatus::Running => FlowFiberStatus::Running,
                FlowFiberStatus::ActionWaiting(state) => {
                    FlowFiberStatus::ActionWaiting(state.clone())
                }
                FlowFiberStatus::DurationWaiting(wait) => FlowFiberStatus::DurationWaiting(*wait),
                FlowFiberStatus::Dialogue(activation) => {
                    FlowFiberStatus::Dialogue(activation.clone())
                }
                FlowFiberStatus::NeedWaiting(state) => {
                    FlowFiberStatus::NeedWaiting(Box::new(AwaitState {
                        source_context: state.source_context.clone(),
                        source: state.source.clone(),
                        handle: state.handle.clone(),
                        observed_through: state.observed_through,
                        queued: VecDeque::new(),
                    }))
                }
                FlowFiberStatus::WaitingMany(WaitingManyStatus::Native(state)) => {
                    FlowFiberStatus::WaitingMany(WaitingManyStatus::Observed(AwaitManyProgress {
                        task: state.base.correlation().task_id,
                        completed: state
                            .results
                            .iter()
                            .filter(|result| result.is_some())
                            .count(),
                        total: state.results.len(),
                    }))
                }
                FlowFiberStatus::WaitingMany(WaitingManyStatus::Observed(progress)) => {
                    FlowFiberStatus::WaitingMany(WaitingManyStatus::Observed(progress.clone()))
                }
                FlowFiberStatus::WaitingMany(WaitingManyStatus::Program(state)) => {
                    FlowFiberStatus::WaitingMany(WaitingManyStatus::Observed(AwaitManyProgress {
                        task: state.base.correlation().task_id,
                        completed: state
                            .results
                            .iter()
                            .filter(|result| result.is_some())
                            .count(),
                        total: state.results.len(),
                    }))
                }
                FlowFiberStatus::HostCall(state) => FlowFiberStatus::HostCall(state.clone()),
                FlowFiberStatus::Choice(state) => {
                    if state.selected().is_some() {
                        FlowFiberStatus::Running
                    } else {
                        FlowFiberStatus::Choice(state.clone())
                    }
                }
                FlowFiberStatus::Done(exit) => FlowFiberStatus::Done(exit.clone()),
                FlowFiberStatus::Failed(message) => FlowFiberStatus::Failed(message.clone()),
            }
        }
    }

    fn hard_stop_reason(&self, output: &RuntimeStepOutput) -> Option<RuntimeStepStopReason> {
        if self.fiber.frame.scope_defer_exit_pending() {
            return if self.main_fiber_can_attempt_runtime_op() || self.has_runnable_child_fibers() {
                None
            } else if output.has_presentation_visible_output() || output.has_host_requests() {
                Some(RuntimeStepStopReason::Output)
            } else {
                Some(RuntimeStepStopReason::Blocked)
            };
        }
        if matches!(self.fiber.frame.status, FlowFiberStatus::DurationWaiting(_))
            && self.has_runnable_child_fibers()
        {
            return None;
        }
        if self.root_has_pending_reduction()
            && !matches!(self.fiber.frame.status, FlowFiberStatus::Failed(_))
        {
            return None;
        }
        if self.has_runnable_child_fibers()
            && !matches!(self.fiber.frame.status, FlowFiberStatus::Failed(_))
        {
            return None;
        }
        if matches!(
            &self.fiber.frame.status,
            FlowFiberStatus::Dialogue(_)
                | FlowFiberStatus::NeedWaiting(_)
                | FlowFiberStatus::WaitingMany(WaitingManyStatus::Program(_))
                | FlowFiberStatus::Choice(_)
        ) && self.fiber_has_internal_work(&self.fiber)
        {
            return None;
        }
        match self.fiber.frame.status {
            FlowFiberStatus::Done(_) if self.has_executor_work() => Some(
                if output.has_presentation_visible_output() || output.has_host_requests() {
                    RuntimeStepStopReason::Output
                } else {
                    RuntimeStepStopReason::Blocked
                },
            ),
            FlowFiberStatus::Done(_) => Some(RuntimeStepStopReason::Done),
            FlowFiberStatus::Failed(_) => Some(RuntimeStepStopReason::Failed),
            FlowFiberStatus::HostCall(_) => Some(if output.has_host_requests() {
                RuntimeStepStopReason::Output
            } else {
                RuntimeStepStopReason::Blocked
            }),
            FlowFiberStatus::Dialogue(_) => Some(
                if output.has_presentation_visible_output() || output.has_host_requests() {
                    RuntimeStepStopReason::Output
                } else {
                    RuntimeStepStopReason::Blocked
                },
            ),
            FlowFiberStatus::WaitingMany(_) | FlowFiberStatus::Choice(_) => {
                Some(if output.has_presentation_visible_output() {
                    RuntimeStepStopReason::Output
                } else {
                    RuntimeStepStopReason::Blocked
                })
            }
            FlowFiberStatus::NeedWaiting(_)
            | FlowFiberStatus::DurationWaiting(_)
            | FlowFiberStatus::ActionWaiting(_) => Some(RuntimeStepStopReason::Blocked),
            FlowFiberStatus::Running if self.fiber_waits_for_join(&self.fiber) => Some(
                if output.has_presentation_visible_output() || output.has_host_requests() {
                    RuntimeStepStopReason::Output
                } else {
                    RuntimeStepStopReason::Blocked
                },
            ),
            FlowFiberStatus::Running if output.has_host_requests() => {
                Some(RuntimeStepStopReason::Output)
            }
            FlowFiberStatus::Running => None,
        }
    }

    fn running_stop_reason(
        options: RuntimeStepOptions,
        executed_ops: usize,
        output: &RuntimeStepOutput,
    ) -> RuntimeStepStopReason {
        if options.mode == RuntimeStepMode::Game && output.has_presentation_visible_output() {
            return RuntimeStepStopReason::Output;
        }
        if options.mode == RuntimeStepMode::OneOp && executed_ops > 0 {
            return RuntimeStepStopReason::OneOp;
        }
        if executed_ops >= options.budget.max_ops {
            return RuntimeStepStopReason::BudgetExhausted;
        }
        RuntimeStepStopReason::OneOp
    }

    fn fiber_has_internal_work(&self, fiber: &FlowFiber) -> bool {
        if self.fiber_waits_for_lexical_defer(fiber) {
            return false;
        }
        if fiber.requests_scope_close() {
            return !self.fiber_waits_for_join(fiber);
        }
        match &fiber.frame.status {
            FlowFiberStatus::Running => !self.fiber_waits_for_join(fiber),
            FlowFiberStatus::Dialogue(activation) => self.dialogue_activations.has_internal_work(
                activation.activation(),
                self.has_joined_dialogue_work(activation.activation()),
            ),
            FlowFiberStatus::NeedWaiting(state) => self.await_has_pending_work(state),
            FlowFiberStatus::ActionWaiting(state) => self.actions.has_message(state.payload()),
            FlowFiberStatus::Choice(state) => {
                state.selected().is_some() && !self.fiber_waits_for_join(fiber)
            }
            FlowFiberStatus::WaitingMany(WaitingManyStatus::Program(state)) => {
                self.program_fanout_has_pending_work(state)
            }
            FlowFiberStatus::Done(_)
            | FlowFiberStatus::Failed(_)
            | FlowFiberStatus::DurationWaiting(_)
            | FlowFiberStatus::WaitingMany(_)
            | FlowFiberStatus::HostCall(_) => false,
        }
    }

    fn has_runnable_child_fibers(&self) -> bool {
        self.child_fibers.iter().any(|child| {
            self.fiber_has_internal_work(child)
                || (matches!(
                    child.frame.status,
                    FlowFiberStatus::Done(_) | FlowFiberStatus::Failed(_)
                ) && self.fiber_can_attempt_runtime_op(child))
        })
    }
}

#[cfg(test)]
mod rollback_tests {
    use super::*;
    use crate::plan::RuntimePlanBuilder;
    use crate::task::{LogicalEpoch, RuntimeNeedState, TaskSequence};
    use arcweft_need::Need;
    use std::num::NonZeroU32;

    #[test]
    fn await_observer_admits_the_whole_selection_before_moving_affine_ready() {
        use crate::plan::{RuntimePlanTypeProjection, RuntimePlanTypeSeed};
        use crate::task::{RuntimeNeedOutcome, RuntimeProgramOwner, TaskOutcomeContract};
        let unit = crate::pattern::RuntimeCheckedType::Unit.semantic_identity_digest();
        let need = crate::pattern::RuntimeSemanticTypeId::from_bytes([0xf3; 32]);
        let outer_need = crate::pattern::RuntimeSemanticTypeId::from_bytes([0xf4; 32]);
        let mut builder = RuntimePlanBuilder::new();
        let admitted = builder
            .admit_type_batch(
                [
                    RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                    RuntimePlanTypeSeed::new(need, RuntimePlanTypeProjection::Need(unit)),
                    RuntimePlanTypeSeed::new(outer_need, RuntimePlanTypeProjection::Need(need)),
                ],
                [],
            )
            .unwrap();
        let item_type = admitted.type_ids()[1];
        let site = crate::tests::await_function(&mut builder, outer_need).id();
        let mut engine = Engine::new(builder.finish().unwrap());
        let operation = NativeCodeCursor::root(
            &engine.plan,
            crate::plan::code::RuntimeCodeOwner::Function(site),
        )
        .unwrap()
        .source_operation(&engine.plan)
        .unwrap();
        let owner = RuntimeProgramOwner::Plan(Arc::clone(&engine.plan));
        let handle = crate::tests::reusable_need_with_outcome(
            "observer.original-outcome",
            TaskOutcomeContract::program(need),
        );
        let correlation = handle.correlation();
        let publication = |sequence, value| RuntimeNeedPublication::State {
            correlation,
            cursor: TaskPublicationCursor {
                logical_epoch: LogicalEpoch(1),
                sequence: TaskSequence(sequence),
            },
            state: Need::Ready(RuntimeNeedOutcome::Value(RuntimePayload(value))),
        };
        let affine = RuntimeValue::NeedHandle(crate::tests::reusable_need_with_outcome(
            "observer.affine-ready",
            TaskOutcomeContract::program(unit),
        ));
        assert!(!affine.ownership().permits_copy());
        engine.need_publications.insert(
            correlation,
            VecDeque::from([publication(1, affine), publication(2, RuntimeValue::Unit)]),
        );
        engine.fiber.frame.await_observer = Some(Box::new(AwaitState {
            source_context: crate::value::RuntimeScopeFunctionContext::Function {
                site,
                instantiation: None,
                input_order: crate::value::RuntimeInputOrder::canonical(1).into(),
            },
            source: AwaitSource::Native(NativeAwaitSource {
                operation,
                item_type,
            }),
            handle,
            observed_through: None,
            queued: VecDeque::new(),
        }));
        let before: Vec<_> = engine.need_publications[&correlation]
            .iter()
            .map(|publication| publication.inert_rollback_image(&owner).unwrap())
            .collect();
        let observer_before = engine
            .fiber
            .frame
            .await_observer
            .as_ref()
            .unwrap()
            .inert_rollback_image(&owner)
            .unwrap();

        assert!(engine.latch_active_await_observer_publications().is_err());
        assert_eq!(
            engine.need_publications[&correlation]
                .iter()
                .map(|publication| publication.inert_rollback_image(&owner).unwrap())
                .collect::<Vec<_>>(),
            before,
        );
        assert_eq!(
            engine
                .fiber
                .frame
                .await_observer
                .as_ref()
                .unwrap()
                .inert_rollback_image(&owner)
                .unwrap(),
            observer_before,
        );

        engine
            .need_publications
            .get_mut(&correlation)
            .unwrap()
            .pop_back();
        engine.latch_active_await_observer_publications().unwrap();
        assert!(engine.need_publications[&correlation].is_empty());
        let observer = engine.fiber.frame.await_observer.as_ref().unwrap();
        assert_eq!(observer.host_observed_through(), Some(before[0].cursor()));
        assert_eq!(observer.queued.len(), 1);
        assert_eq!(
            observer.queued[0].inert_rollback_image(&owner).unwrap(),
            before[0]
        );
    }

    #[test]
    fn need_publications_share_resources_and_only_copy_unrestricted_ready() {
        use crate::entry::{RuntimeSchemaError, RuntimeSchemaLimits};
        use crate::plan::{RuntimePlanTypeProjection, RuntimePlanTypeSeed};
        use crate::task::{RuntimeNeedOutcome, RuntimeProgramOwner, TaskOutcomeContract};
        use crate::value::{AwbcRuntimeValueSnapshotError, RuntimeRetainedValueAdmission};
        let unit = crate::pattern::RuntimeSemanticTypeId::from_bytes([0xf1; 32]);
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [RuntimePlanTypeSeed::new(
                    unit,
                    RuntimePlanTypeProjection::Unit,
                )],
                [],
            )
            .unwrap();
        let owner = RuntimeProgramOwner::Plan(Arc::new(builder.finish().unwrap()));
        let handle = crate::tests::reusable_need_with_outcome(
            "publication.copy",
            TaskOutcomeContract::program(unit),
        );
        let make = |value| RuntimeNeedPublication::State {
            correlation: handle.correlation(),
            cursor: TaskPublicationCursor {
                logical_epoch: LogicalEpoch(1),
                sequence: TaskSequence(1),
            },
            state: Need::Ready(RuntimeNeedOutcome::Value(RuntimePayload(value))),
        };
        let publications = [make(RuntimeValue::Unit), make(RuntimeValue::Unit)];
        let images: Vec<_> = publications
            .iter()
            .map(|publication| publication.inert_rollback_image(&owner).unwrap())
            .collect();
        let mut admission = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits {
                max_nodes: 1,
                ..RuntimeSchemaLimits::engine_default()
            },
        );
        publications[0].admit_retained(&mut admission).unwrap();
        let failure = publications[1].admit_retained(&mut admission).unwrap_err();
        assert_eq!(
            failure,
            AwbcRuntimeValueSnapshotError::Resource(RuntimeSchemaError::BudgetExceeded {
                budget: "nodes"
            })
        );
        assert_eq!(
            publications[0].admit_retained(&mut admission).unwrap_err(),
            failure
        );
        let mut admission = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits {
                max_nodes: 1,
                ..RuntimeSchemaLimits::engine_default()
            },
        );
        images[0].admit_retained(&mut admission).unwrap();
        assert_eq!(
            images[1].admit_retained(&mut admission).unwrap_err(),
            failure
        );
        let mut exact = RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            RuntimeSchemaLimits {
                max_nodes: 2,
                ..RuntimeSchemaLimits::engine_default()
            },
        );
        for publication in &publications {
            publication.admit_retained(&mut exact).unwrap();
        }
        assert_eq!(
            publications
                .iter()
                .map(|publication| publication.snapshot_admitted(&owner).unwrap())
                .collect::<Vec<_>>(),
            images
        );
        assert_eq!(
            publications[0].copy_for_observer(&owner).unwrap().as_ref(),
            Some(&publications[0])
        );
        let affine = make(RuntimeValue::NeedHandle(handle.clone()));
        assert!(affine.copy_for_observer(&owner).unwrap().is_none());
        let image = affine.inert_rollback_image(&owner).unwrap();
        let before = image.clone();
        assert_eq!(
            RuntimeNeedPublication::from_rollback_image(image, &owner).unwrap(),
            affine
        );
        assert_eq!(affine.inert_rollback_image(&owner).unwrap(), before);
    }

    #[test]
    fn native_engine_metadata_obeys_exact_limits_in_both_storage_roles() {
        let mut engine = Engine::new(RuntimePlanBuilder::new().finish().unwrap());
        engine.pure_i64_batch_inputs = vec![7; 64];
        let inert = engine.inert_rollback_image().unwrap();
        let before = inert.clone();
        let owner = crate::task::RuntimeProgramOwner::Plan(engine.program_plan());
        let limits = crate::entry::RuntimeSchemaLimits {
            max_sequence_items: 64,
            ..crate::entry::RuntimeSchemaLimits::engine_default()
        };
        let mut exact =
            crate::value::RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        engine.admit_metadata(&mut exact).unwrap();
        inert.admit_metadata(&mut exact).unwrap();
        let mut short = crate::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            crate::entry::RuntimeSchemaLimits {
                max_sequence_items: 63,
                ..limits
            },
        );
        let error = engine.admit_metadata(&mut short).unwrap_err();
        assert!(matches!(
            error,
            crate::value::AwbcRuntimeValueSnapshotError::Resource(
                crate::entry::RuntimeSchemaError::BudgetExceeded {
                    budget: "sequence_items"
                }
            )
        ));
        assert_eq!(inert.admit_metadata(&mut short).unwrap_err(), error);
        let mut short = crate::value::RuntimeRetainedValueAdmission::for_program(
            owner,
            crate::entry::RuntimeSchemaLimits {
                max_sequence_items: 63,
                ..limits
            },
        );
        assert_eq!(inert.admit_metadata(&mut short).unwrap_err(), error);
        assert_eq!(inert, before);
        assert_eq!(engine.inert_rollback_image().unwrap(), before);
    }

    #[test]
    fn native_engine_metadata_borrows_the_enclosing_work_bank() {
        let engine = Engine::new(RuntimePlanBuilder::new().finish().unwrap());
        let owner = crate::task::RuntimeProgramOwner::Plan(engine.program_plan());
        let limits = crate::entry::RuntimeSchemaLimits {
            max_sequence_items: 512,
            max_validation_work: 512,
            ..crate::entry::RuntimeSchemaLimits::engine_default()
        };
        let mut fresh =
            crate::value::RuntimeRetainedValueAdmission::for_program(owner.clone(), limits);
        engine.admit_metadata(&mut fresh).unwrap();
        let mut shared = crate::value::RuntimeRetainedValueAdmission::for_program(owner, limits);
        shared.validate_metadata(&[(); 511][..]).unwrap();
        let error = engine.admit_metadata(&mut shared).unwrap_err();
        assert!(matches!(
            error,
            crate::value::AwbcRuntimeValueSnapshotError::Resource(
                crate::entry::RuntimeSchemaError::ValidationWork {
                    limit: 512,
                    consumed: 513,
                    ..
                }
            )
        ));
        assert_eq!(engine.admit_metadata(&mut shared).unwrap_err(), error);
    }

    #[test]
    fn native_frames_retain_and_authenticate_the_original_program_before_copy() {
        use crate::task::RuntimeProgramOwner;
        let engine = Engine::new(RuntimePlanBuilder::new().finish().unwrap());
        let owner = RuntimeProgramOwner::Plan(engine.program_plan());
        let foreign =
            RuntimeProgramOwner::Plan(Arc::new(RuntimePlanBuilder::new().finish().unwrap()));
        assert_ne!(
            owner, foreign,
            "equal code is not the same executable lease"
        );
        assert_eq!(engine.fiber.frame.program_owner(), &owner);
        let (mut child, _) = engine.prepare_child_fiber(VecDeque::new(), &[]).unwrap();
        assert_eq!(child.frame.program_owner(), &owner);
        drop(engine);

        let image = child.frame.inert_rollback_image(&owner).unwrap();
        assert_eq!(image.program_owner(), &owner);
        let restored = NativeFlowExecutionFrame::from_rollback_image(image.clone(), &owner)
            .expect("the frame retains its executable after the engine is dropped");
        assert_eq!(restored, child.frame);
        let mismatch = "execution frame belongs to a different original executable";
        assert_eq!(
            NativeFlowExecutionFrame::from_rollback_image(image.clone(), &foreign).unwrap_err(),
            mismatch,
        );
        assert_eq!(
            NativeFlowExecutionFrame::from_image_with_admitted_values(image, &foreign).unwrap_err(),
            mismatch,
        );

        // Invalid values must not obscure a foreign executable or be copied
        // under that executable's structurally equal type table.
        let mut value = RuntimeValue::Unit;
        for _ in 0..=crate::entry::RuntimeSchemaLimits::engine_default().max_depth {
            value = RuntimeValue::Tuple(vec![value]);
        }
        let local = crate::runtime_id::RuntimeLocalDeclarationId::from_accepted_ordinal(
            std::num::NonZeroU32::MIN,
        );
        child.frame.env.set(local, value);
        assert_eq!(
            child.frame.inert_rollback_image(&foreign).unwrap_err(),
            mismatch
        );
        assert_eq!(
            child
                .frame
                .snapshot_with_admitted_values(&foreign)
                .unwrap_err(),
            mismatch,
        );
        assert_ne!(
            child.frame.inert_rollback_image(&owner).unwrap_err(),
            mismatch
        );
        assert!(
            child.frame.env.get(local).is_some(),
            "rejection preserves the live frame"
        );
    }

    #[test]
    fn native_frame_program_rejection_is_sticky_in_the_shared_admission() {
        use crate::task::RuntimeProgramOwner;
        use crate::value::{AwbcRuntimeValueSnapshotError, RuntimeRetainedValueAdmission};
        let frame = NativeFlowExecutionFrame::new(RuntimeProgramOwner::Plan(Arc::new(
            RuntimePlanBuilder::new().finish().unwrap(),
        )));
        let foreign =
            RuntimeProgramOwner::Plan(Arc::new(RuntimePlanBuilder::new().finish().unwrap()));
        let limits = crate::entry::RuntimeSchemaLimits::engine_default();
        let mut admission = RuntimeRetainedValueAdmission::for_program(foreign.clone(), limits);
        let error = frame.admit_owned_values(&mut admission, None).unwrap_err();
        assert_eq!(
            error,
            AwbcRuntimeValueSnapshotError::Message {
                message: "execution frame belongs to a different original executable".into(),
            },
        );
        let matching_frame = NativeFlowExecutionFrame::new(foreign);
        assert_eq!(
            matching_frame
                .admit_owned_values(&mut admission, None)
                .unwrap_err(),
            error
        );
        assert_eq!(admission.status().unwrap_err(), error);

        let mut standalone = RuntimeRetainedValueAdmission::standalone(limits);
        assert_eq!(
            frame.admit_owned_values(&mut standalone, None).unwrap_err(),
            AwbcRuntimeValueSnapshotError::Message {
                message: "execution frame requires its original executable".into(),
            },
        );
    }

    #[test]
    fn native_rollback_requires_the_exact_external_program_lease() {
        let plan = crate::plan::RuntimePlanBuilder::new().finish().unwrap();
        let equal_plan = crate::plan::RuntimePlanBuilder::new().finish().unwrap();
        assert_eq!(plan, equal_plan);
        let engine = Engine::new(plan);
        let owner = crate::task::RuntimeProgramOwner::Plan(engine.program_plan());
        let foreign = crate::task::RuntimeProgramOwner::Plan(Arc::new(equal_plan));
        let image = engine.inert_rollback_image().unwrap();
        assert_eq!(
            Engine::from_rollback_image(image.clone(), &owner).unwrap(),
            engine
        );
        assert_eq!(
            Engine::from_rollback_image(image.clone(), &foreign).unwrap_err(),
            "native rollback belongs to a different original executable",
        );
        let mut foreign_frame = image.clone();
        foreign_frame.fiber.frame.program = foreign.clone();
        assert_eq!(
            Engine::from_rollback_image(foreign_frame, &owner).unwrap_err(),
            "execution frame belongs to a different original executable",
        );
        let mut foreign_frame = Engine::from_rollback_image(image.clone(), &owner).unwrap();
        foreign_frame.fiber.frame.program = foreign.clone();
        assert_eq!(
            foreign_frame.inert_rollback_image().unwrap_err(),
            "execution frame belongs to a different original executable",
        );
        let mut malformed = image;
        malformed.fiber.frame.invocation_result = Some((
            NativeInvocationRoot::Function(
                crate::runtime_id::RuntimeFunctionSiteId::from_accepted_ordinal(
                    std::num::NonZeroU32::MIN,
                ),
            ),
            crate::value::AwbcRuntimeValueSnapshot::from_runtime_value_for_program(
                &RuntimeValue::Unit,
                &owner,
            )
            .unwrap(),
        ));
        assert_ne!(
            Engine::from_rollback_image(malformed.clone(), &owner).unwrap_err(),
            "native rollback belongs to a different original executable",
        );
        assert_eq!(
            Engine::from_rollback_image(malformed, &foreign).unwrap_err(),
            "native rollback belongs to a different original executable",
        );
    }

    fn assert_publication_rollback_correspondence(
        engine: &mut Engine,
        image: &NativeEngineRollbackImage,
        owner: &crate::task::RuntimeProgramOwner,
        ready_correlation: crate::task::TaskCorrelation,
    ) {
        let mut foreign_correlation = ready_correlation;
        foreign_correlation.generation = GenerationId::new(u64::MAX);
        let mut wrong_queue = image.clone();
        let Some(RuntimeNeedPublication::State { correlation, .. }) = wrong_queue
            .need_publications
            .get_mut(&ready_correlation)
            .unwrap()
            .front_mut()
        else {
            panic!("the saved queue retains its Ready publication")
        };
        *correlation = foreign_correlation;
        assert_eq!(
            Engine::from_rollback_image(wrong_queue, owner).unwrap_err(),
            "native queued publications are cross-correlation or unordered",
        );
        let Some(RuntimeNeedPublication::State { correlation, .. }) = engine
            .need_publications
            .get_mut(&ready_correlation)
            .unwrap()
            .front_mut()
        else {
            panic!("the live queue retains its Ready publication")
        };
        *correlation = foreign_correlation;
        assert_eq!(
            engine.inert_rollback_image().unwrap_err(),
            "native queued publications are cross-correlation or unordered",
        );
        let Some(RuntimeNeedPublication::State { correlation, .. }) = engine
            .need_publications
            .get_mut(&ready_correlation)
            .unwrap()
            .front_mut()
        else {
            unreachable!()
        };
        *correlation = ready_correlation;
        let mut missing_frontier = image.clone();
        missing_frontier
            .need_publication_frontiers
            .remove(&ready_correlation);
        assert_eq!(
            Engine::from_rollback_image(missing_frontier, owner).unwrap_err(),
            "native latest publications and frontiers differ",
        );
        assert_eq!(engine.inert_rollback_image().unwrap(), *image);
    }

    #[test]
    fn native_rollback_round_trips_distinct_affine_env_and_ready_owners() {
        use crate::plan::{
            RuntimeLocalDeclarationSeed, RuntimePlanTypeProjection, RuntimePlanTypeSeed,
        };
        let unit = crate::pattern::RuntimeSemanticTypeId::from_bytes([0xe1; 32]);
        let need = crate::pattern::RuntimeSemanticTypeId::from_bytes([0xe2; 32]);
        let mut builder = RuntimePlanBuilder::new();
        let admitted = builder
            .admit_type_batch(
                [
                    RuntimePlanTypeSeed::new(unit, RuntimePlanTypeProjection::Unit),
                    RuntimePlanTypeSeed::new(need, RuntimePlanTypeProjection::Need(unit)),
                ],
                [RuntimeLocalDeclarationSeed::new(manual_local_source("arcweft-core.fixture.engine.native_rollback_round_trips_distinct_affine_env_and_ready_owners.binding_a"), need)],
            )
            .expect("admitted affine local");
        let pattern = builder
            .lower_pattern_seed_for_test(crate::plan::RuntimePatternSeed::new(
                need,
                crate::plan::RuntimePatternSeedKind::Bind {
                    mutable: false,
                    local: admitted.local_ids()[0].clone(),
                },
            ))
            .unwrap();
        let local = pattern.binding_declarations().next().unwrap().local();
        builder
            .declare_test_input_locals(admitted.local_ids())
            .unwrap();
        let plan = builder.finish().expect("typed owner plan");
        let mut engine = Engine::new(plan);
        let local_need = crate::tests::reusable_need_with_outcome(
            "local input",
            crate::task::TaskOutcomeContract::program(unit),
        );
        engine.fiber.frame.env.bind_all_root([RuntimeLocalBinding {
            local,
            value: RuntimeValue::NeedHandle(local_need.clone()),
        }]);
        let mut ready_spec = crate::tests::task_spec(
            crate::task::TaskOutcomeContract::program(need),
            crate::task::HostTaskRequest::custom("fixture", "ready", []),
        );
        ready_spec.policy = TaskPolicy::AlwaysStart;
        ready_spec.generation = engine.generation;
        let ready_correlation = engine
            .need_producers
            .ensure_task(ready_spec)
            .unwrap()
            .handle()
            .correlation;
        let ready_value = RuntimeValue::NeedHandle(crate::tests::reusable_need_with_outcome(
            "ready payload",
            crate::task::TaskOutcomeContract::program(unit),
        ));
        assert!(!ready_value.ownership().permits_copy());
        let published = RuntimeNeedState::new(
            ready_correlation,
            Some(TaskPublicationCursor {
                logical_epoch: LogicalEpoch(1),
                sequence: TaskSequence(1),
            }),
            Need::Ready(crate::task::RuntimeNeedOutcome::Value(RuntimePayload(
                ready_value,
            ))),
        );
        let cursor = published.cursor.unwrap();
        let (correlation, _, state) = published.into_parts();
        assert!(engine.enqueue_need_publication(
            RuntimeNeedPublication::State {
                correlation,
                state,
                cursor,
            },
            &mut RuntimeStepOutput::default(),
        ));

        let owner = crate::task::RuntimeProgramOwner::Plan(engine.program_plan());
        let image = engine.inert_rollback_image().expect("complete inert image");
        assert_publication_rollback_correspondence(&mut engine, &image, &owner, ready_correlation);
        let wire = serde_json::to_vec(&engine.snapshot_for_save().unwrap()).unwrap();
        drop(engine);
        let restored = Engine::from_rollback_image(image, &owner).expect("exact owner restore");
        assert_eq!(
            restored.fiber.frame.env.get(local),
            Some(&RuntimeValue::NeedHandle(local_need))
        );
        let queued = restored.need_publications.get(&ready_correlation).unwrap();
        assert_eq!(queued.len(), 1);
        assert!(matches!(
            &queued[0],
            RuntimeNeedPublication::State {
                state: Need::Ready(crate::task::RuntimeNeedOutcome::Value(value)),
                ..
            } if value.value() == &RuntimeValue::NeedHandle(crate::tests::reusable_need_with_outcome("ready payload",
                crate::task::TaskOutcomeContract::program(unit)))
        ));
        assert_eq!(restored.latest_need_publications.len(), 1);

        let plan = restored.program_plan();
        drop(restored);
        let mut cold = Engine::new_with_generation(plan, GenerationId::new(0));
        cold.restore_save_snapshot(serde_json::from_slice(&wire).unwrap())
            .unwrap();
        assert_eq!(
            serde_json::to_vec(&cold.snapshot_for_save().unwrap()).unwrap(),
            wire
        );

        let mut forged: serde_json::Value = serde_json::from_slice(&wire).unwrap();
        let rows = forged["state"]["need_publication_frontiers"]
            .as_array_mut()
            .unwrap();
        rows.insert(0, rows[0].clone());
        assert!(
            serde_json::from_value::<NativeEngineSaveSnapshot>(forged)
                .unwrap_err()
                .to_string()
                .contains("saved map rows duplicate")
        );
    }

    #[test]
    fn native_observation_rollback_reconstructs_the_exact_plan_callable_owner() {
        let plan = crate::tests::function_application::returning_function_plan(
            crate::plan::RuntimeFunctionSiteBodyKind::Expression,
        );
        let mut engine = Engine::new(plan);
        let owner = crate::task::RuntimeProgramOwner::Plan(engine.program_plan());
        let state = crate::tests::function_application::returning_callable_state(&engine.plan);
        let callable = crate::value::RuntimeCallableValue::try_new(owner.clone(), state, [])
            .expect("the original Plan admits its callable");
        engine
            .fiber
            .frame
            .observations
            .record_effect(&LineEffectRequest::SignalWrite(
                crate::effect::RuntimeAssignment::try_new(
                    "signal.callback".to_owned(),
                    RuntimeValue::Tuple(vec![RuntimeValue::Callable(callable)]),
                )
                .expect("copyable callable is an unrestricted observation"),
            ));
        engine
            .fiber
            .frame
            .observations
            .record_effect(&LineEffectRequest::MetricWrite(
                crate::effect::RuntimeAssignment::try_new(
                    "metric.count".to_owned(),
                    RuntimeValue::u64(u64::MAX),
                )
                .expect("unsigned metric remains typed"),
            ));
        let expected = crate::observation::RuntimeObservationSaveSnapshot::from_live_for_program(
            &engine.fiber.frame.observations,
            &owner,
        )
        .expect("exact-owner observation image");
        let image = engine
            .inert_rollback_image()
            .expect("complete native rollback image");
        drop(engine);
        let restored =
            Engine::from_rollback_image(image, &owner).expect("the original native owner restores");
        let RuntimeValue::Tuple(values) =
            restored.fiber.frame.observations.signals()["signal.callback"].value()
        else {
            panic!("the callable retains its enclosing typed tuple")
        };
        let RuntimeValue::Callable(callable) = &values[0] else {
            panic!("the tuple retains its callable")
        };
        assert!(callable.owner().same_program(&owner));
        assert_eq!(
            crate::observation::RuntimeObservationSaveSnapshot::from_live_for_program(
                &restored.fiber.frame.observations,
                &owner,
            )
            .expect("restored image is admitted by the same owner"),
            expected,
        );

        let foreign_owner = crate::task::RuntimeProgramOwner::Plan(Arc::new(
            crate::tests::function_application::returning_function_plan(
                crate::plan::RuntimeFunctionSiteBodyKind::Expression,
            ),
        ));
        let error = crate::observation::RuntimeObservationSaveSnapshot::from_live_for_program(
            &restored.fiber.frame.observations,
            &foreign_owner,
        )
        .expect_err("an equal-looking Plan cannot capture another native lease");
        assert_eq!(
            error,
            "observation 'signal.callback' cannot be saved: callable rollback image belongs to another program",
        );
    }
}

#[cfg(test)]
fn manual_local_source(declaration: &str) -> crate::plan::RuntimeLocalDeclarationSource {
    // This fixture declares a semantic binding name independent of its value,
    // type, source offset, and builder-issued local ordinal.
    let mut identity = blake3::Hasher::new();
    identity.update(b"arcweft.manual-fixture-binding.v1\0");
    identity.update(declaration.as_bytes());
    crate::plan::RuntimeLocalDeclarationSource::Binding {
        identity: *identity.finalize().as_bytes(),
        declaration: crate::plan::RuntimeLocalBindingDeclaration::new(
            crate::plan::RuntimeLocalBindingKind::PatternBinding,
            false,
            crate::plan::RuntimeLocalBindingStorage::Derived,
        ),
    }
}

#[cfg(test)]
mod dialogue_readiness_tests {
    use super::*;

    fn native_host_child_engine(children: usize) -> Engine {
        use crate::plan::*;
        use crate::task::{NeedProducerFamily, TaskClass};
        let unit = crate::pattern::RuntimeCheckedType::Unit.semantic_identity_digest();
        let mut builder = crate::plan::RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [crate::plan::RuntimePlanTypeSeed::new(
                    unit,
                    crate::plan::RuntimePlanTypeProjection::Unit,
                )],
                [],
            )
            .expect("unit type admission");
        let coordinate = builder.reserve_task_plan().unwrap();
        let function = builder
            .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
                definition: RuntimeFunctionDefinitionIdentity::from_accepted_identity([71; 32]),
                role: RuntimeFunctionSemanticRole::Ordinary,
                function_type: None,
                inputs: Box::new([]),
                result: unit,
                body_kind: RuntimeFunctionSiteBodyKind::Executable,
                effects: RuntimeEffectSet::empty(),
            })
            .unwrap();
        builder
            .define_function_site_seed(
                &function,
                RuntimeFunctionSiteBodySeed::Executable(RuntimeExecutableBodySeed {
                    effects: RuntimeEffectSet::empty(),
                    ops: Box::new([RuntimeFlowOpSeed::HostCall {
                        binding: None,
                        target: RuntimeHostCallTargetSeed {
                            producer: crate::task::HostCallProducerDefinition {
                                contract: crate::task::NeedProducerContractDigest::from_bytes(
                                    [1; 32],
                                ),
                                plan: coordinate.clone(),
                                site: crate::task::NeedProducerSiteDigest::from_bytes([3; 32]),
                            },
                            public_id: "readiness.child".to_owned(),
                            capability: "test".to_owned(),
                            operation: "read".to_owned(),
                            contract: None,
                            args: Vec::new(),
                            result: unit,
                            mode: crate::step::RuntimeHostCallMode::Suspend,
                            deterministic: true,
                        },
                    }]),
                }),
            )
            .unwrap();
        let control = crate::tests::host_task_control(&mut builder, unit);
        builder
            .define_task_plan(
                &coordinate,
                RuntimeTaskPlanSeed::new(
                    function.clone(),
                    NeedProducerFamily::HostAdapterTask,
                    TaskClass::Io,
                    RuntimeTaskRequestTemplateSeed::new(
                        RuntimeTaskRequestSource::Operation(0),
                        Box::new([]),
                        Box::new([]),
                    ),
                    control,
                    RuntimeTaskSemanticBinding::Ordinary,
                ),
            )
            .unwrap();
        let plan = builder.finish().expect("unit plan seals");
        let mut engine = Engine::new(plan);
        for _ in 0..children {
            let position = NativeCodeCursor::root(
                &engine.plan,
                crate::plan::code::RuntimeCodeOwner::Function(function.id()),
            )
            .unwrap();
            let work = engine.prepare_task_root_work(position, true).unwrap();
            let (child, next_fiber_id) = engine
                .prepare_child_fiber(work, &[])
                .expect("the owning constructor issues the child and lexical scope");
            engine.child_fibers.push_back(child);
            engine.next_fiber_id = next_fiber_id;
        }
        engine
    }

    #[test]
    fn native_terminal_root_retains_the_issued_blocked_child_until_resume_and_cleanup() {
        let mut engine = native_host_child_engine(1);
        // Natural unit-plan exhaustion uses the existing finish path. This is
        // the retained-queue boundary, not an explicit Return bypass or a
        // change of the child's joined/detached owner.
        let mut finished = RuntimeStepOutput::default();
        let mut backend = crate::pure::VmRuntimePureCallBackend::default();
        engine.step_line_only(&RuntimeStepInput::default(), &mut finished, &mut backend);
        assert!(matches!(
            engine.fiber.frame.status,
            FlowFiberStatus::Done(_)
        ));
        assert!(
            engine.has_joined_work(),
            "the exact Executor owner remains joined"
        );
        let drain = RuntimeStepOptions {
            mode: RuntimeStepMode::Drain,
            budget: crate::step::RuntimeStepBudget { max_ops: 64 },
            ..RuntimeStepOptions::default()
        };
        let issued = engine.step(RuntimeStepInput::default(), drain);
        let [request] = issued.output.requests.host_calls.as_slice() else {
            panic!("one actual child host-call request");
        };
        assert_eq!(issued.stop_reason, RuntimeStepStopReason::Output);
        assert_eq!(issued.fiber_status, FlowFiberStatus::Running);
        let request_id = request.id.clone();
        let child_id = engine.child_fibers[0].persistent_id;
        assert!(matches!(&engine.child_fibers[0].frame.status,
            FlowFiberStatus::HostCall(state) if state.id == request_id));
        assert!(!engine.has_runnable_child_fibers());

        let blocked = engine.step(RuntimeStepInput::default(), drain);
        assert_eq!(blocked.stop_reason, RuntimeStepStopReason::Blocked);
        assert_eq!(
            blocked.stats.executed_ops, 0,
            "a child without its Host result must not consume an operation"
        );
        assert_eq!(blocked.fiber_status, FlowFiberStatus::Running);
        assert!(blocked.output.requests.host_calls.is_empty());
        assert_eq!(engine.child_fibers[0].persistent_id, child_id);
        assert!(matches!(&engine.child_fibers[0].frame.status,
            FlowFiberStatus::HostCall(state) if state.id == request_id));
        assert!(engine.has_joined_work());
        let completed = engine.step(
            RuntimeStepInput {
                host_call_results: vec![crate::step::RuntimeHostCallResult {
                    id: request_id,
                    outcome: Ok(RuntimePayload(RuntimeValue::Unit)),
                }],
                ..RuntimeStepInput::default()
            },
            drain,
        );
        assert_eq!(completed.stop_reason, RuntimeStepStopReason::Done);
        assert!(matches!(completed.fiber_status, FlowFiberStatus::Done(_)));
        assert!(completed.output.requests.host_calls.is_empty());
        assert!(engine.child_fibers.is_empty());
        assert!(!engine.has_joined_work());
    }

    #[test]
    fn native_host_replies_are_retained_before_the_execution_budget_is_spent() {
        for max_ops in [0, 1] {
            let mut engine = native_host_child_engine(2);
            let mut backend = crate::pure::VmRuntimePureCallBackend::default();
            engine.step_line_only(
                &RuntimeStepInput::default(),
                &mut RuntimeStepOutput::default(),
                &mut backend,
            );
            let drain = RuntimeStepOptions {
                mode: RuntimeStepMode::Drain,
                budget: crate::step::RuntimeStepBudget { max_ops: 64 },
                ..RuntimeStepOptions::default()
            };
            let issued = engine.step(RuntimeStepInput::default(), drain);
            assert_eq!(
                issued.output.requests.host_calls.len(),
                2,
                "{:?}",
                issued.output.diagnostics
            );
            let resumed = engine.step(
                RuntimeStepInput {
                    host_call_results: issued
                        .output
                        .requests
                        .host_calls
                        .iter()
                        .map(|request| crate::step::RuntimeHostCallResult {
                            id: request.id.clone(),
                            outcome: Ok(RuntimePayload(RuntimeValue::Unit)),
                        })
                        .collect(),
                    ..RuntimeStepInput::default()
                },
                RuntimeStepOptions {
                    budget: crate::step::RuntimeStepBudget { max_ops },
                    ..drain
                },
            );
            assert!(resumed.stats.executed_ops <= max_ops);
            assert!(resumed.output.diagnostics.is_empty());
            assert!(
                engine
                    .child_fibers
                    .iter()
                    .all(|child| !matches!(child.frame.status, FlowFiberStatus::HostCall(_)))
            );
            let owner = crate::task::RuntimeProgramOwner::Plan(engine.program_plan());
            let mut restored =
                Engine::from_rollback_image(engine.inert_rollback_image().unwrap(), &owner)
                    .unwrap();
            let completed = restored.step(RuntimeStepInput::default(), drain);
            assert_eq!(completed.stop_reason, RuntimeStepStopReason::Done);
            assert!(completed.output.diagnostics.is_empty());
            assert!(completed.output.requests.host_calls.is_empty());
            assert!(restored.child_fibers.is_empty());
        }
    }
}
