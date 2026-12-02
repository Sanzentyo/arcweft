//! Product AWBC runtime-step parity adapter.
//!
//! This module is the sole adapter from canonical compact AWBC execution into
//! the shared `RuntimeStepResult` boundary. It is Sans I/O: every host action is
//! returned as typed data and no structured bytecode fallback is reachable.

mod action;
mod admission;
mod audio;
mod checkpoint;
pub use admission::AwbcProductProgram;
use checkpoint::{ProductCheckpointTarget, ProductExecutionCheckpoint};
mod control;
mod defer;
mod dialogue;
mod execution;
mod host_call;
mod lifecycle;
mod line;
mod mapping;
mod presentation;
pub mod program;
mod program_fanout;
mod program_task;
mod registry;
mod timeout;
use registry::ProductRegistryOrigin;
mod root;
mod runtime_id;
mod snapshot;
mod step_budget;
use step_budget::ProductStepBudgets;
mod suspension;

use self::dialogue::ProductDialogueStore;
use self::execution::{ProductVmHost, input_choice_selection, run_function, stream_id_for};
use self::mapping::{MappedEffect, content_request, source_diagnostic};
use self::runtime_id::line_id_from_awbc_public_id;
pub use self::snapshot::{
    AwbcProductActiveChoiceSnapshot, AwbcProductActiveDialogueSaveSnapshot,
    AwbcProductChildFiberOwnerSnapshot, AwbcProductChildFiberSaveSnapshot,
    AwbcProductChildFiberSnapshot, AwbcProductDialogueEffectSaveSnapshot,
    AwbcProductExecutorSaveSnapshot, AwbcProductExecutorSnapshot,
    AwbcProductLineTaskCancelSnapshot, AwbcProductLineTaskExitPolicySnapshot,
    AwbcProductLineTaskExitSnapshot, AwbcProductLineTaskFiberPhaseSnapshot,
    AwbcProductLineTaskJoinSnapshot, AwbcProductLineTaskLiveSnapshot,
    AwbcProductLineTaskNodeStateSnapshot, AwbcProductLineTaskPhaseSnapshot,
    AwbcProductLineTaskWorkSnapshot, AwbcProductLineTaskWorkTagSnapshot,
    AwbcProductPendingHostCallSnapshot, AwbcProductSaveError, AwbcProductTaskEventKindSaveSnapshot,
    AwbcProductTaskEventSaveSnapshot,
};
use crate::awbc::fiber::{
    AwbcFiberLexicalScopeId, FiberAwaitManyInFlight, FiberAwaitManyState, FiberAwaitTarget,
    FiberBudget, FiberCursor, FiberDialogueContentEffectBinding, FiberState, FiberStateError,
    FiberStatus, FiberSuspensionReason, FiberTerminalValue, FiberTrap, runtime_value_matches_type,
};
use crate::awbc::schema::{
    AwbcAwaitObserverResume, AwbcBlockId, AwbcChoiceId, AwbcContentUnitId, AwbcEffectPlanId,
    AwbcEntryId, AwbcFunctionId, AwbcHostCallId, AwbcLineTaskGroupId, AwbcLineTaskNode,
    AwbcLineTaskNodeId, AwbcLineTaskTrigger, AwbcProgram, AwbcRegisterId, AwbcResumePointId,
    AwbcStreamPlanId, AwbcTaskPlanId, AwbcTrapCode, AwbcTypeId,
};
use crate::awbc::verify::{AwbcVerifyBudget, AwbcVerifyContext};
use crate::awbc::vm::{
    VmError, VmExecutionContext, VmExit, VmObservation, VmStepOptions,
    step_with_execution_resources, step_with_host_context,
};
use crate::engine::{
    AwaitState, ChoiceState, FlowExit, FlowFiber, FlowFiberId, FlowFiberOwner, FlowFiberStatus,
    HostCallState,
};
use crate::line_task::{
    AcceptedLineTaskContentEvents, ChildCancelPolicy, ChildJoinPolicy, LineRuntimeError,
    LineTaskExitPolicy, LineTaskLiveState, LineTaskNodeView, LineTaskOwnerClose, LineTaskPlanView,
    LineTaskTrigger, LineTaskWork, LineTaskWorkTag, ScopeExit, cancel_live_line_task_group,
    close_live_line_task_group, complete_live_line_task_work, progress_live_line_task_group,
};
use crate::observation::RuntimeObservationState;
use crate::plan::{ChoiceRuntimeOption, FlowEvent};
use crate::pure::{RuntimeCallBackend, VmRuntimePureCallBackend};
use crate::root::RootRuntime;
use crate::runtime_id::{DialogueActivationId, RuntimePersistentFiberId};
use crate::step::{
    RuntimeDiagnostic, RuntimeDiagnosticCategory, RuntimeDialogueInputActionEvent,
    RuntimeHostCallId, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions, RuntimeStepOutput,
    RuntimeStepResult, RuntimeStepStats, RuntimeStepStopReason,
};
use crate::stream::{RuntimeStreamEvent, StreamRuntimeState};
use crate::task::{
    GenerationId, NeedId, NeedProducerRegistry, RuntimeNeedState, RuntimeProgramOwner, TaskEvent,
    TaskEventKind, TaskId, TaskPublicationCursor, TaskSequence, normalize_runtime_need_states,
    resolved_runtime_need_state,
};
use crate::time::LogicalDuration;
use crate::value::{
    RuntimeCallableValue, RuntimeEnv, RuntimeFlowParameterBinding, RuntimePayload, RuntimeValue,
    runtime_sequence_values, runtime_value_label,
};
use arcweft_interaction_model::audio::{AudioCommandEnvelope, AudioDispatchId};
use arcweft_need::Need;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

const PRODUCT_EXECUTION_ID: crate::runtime_id::ExecutionInstanceId =
    crate::runtime_id::ExecutionInstanceId::from_allocated(std::num::NonZeroU64::MIN);
use thiserror::Error;

/// Executes one verified stable pure-program binding through its exact AWBC
/// function frame. Callers retain domain ownership of the program identity and
/// arguments; this boundary performs no string lookup or function fallback.
pub fn evaluate_pure_program_with_backend(
    program: &Arc<AwbcProgram>,
    pure_program: arcweft_id::runtime_program::RuntimePureProgramId,
    args: &[RuntimeValue],
    backend: &mut impl RuntimeCallBackend,
) -> Result<RuntimeValue, crate::awbc::vm::VmError> {
    let admitted = AwbcProductProgram::admit(
        Arc::clone(program),
        AwbcVerifyBudget::default(),
        AwbcVerifyContext {
            require_entrypoint: false,
            ..AwbcVerifyContext::default()
        },
        crate::plan::RuntimeTaskSourceArtifactLimits::default(),
        None,
    )
    .map_err(|error| crate::awbc::vm::VmError::Runtime(error.to_string()))?;
    evaluate_admitted_pure_program_with_format_context(
        &admitted,
        pure_program,
        args,
        &crate::value::RuntimeFormatContext::default(),
        backend,
    )
    .map_err(|error| *error)
}

pub(crate) fn evaluate_admitted_pure_program_with_format_context(
    admitted: &AwbcProductProgram,
    pure_program: arcweft_id::runtime_program::RuntimePureProgramId,
    args: &[RuntimeValue],
    format_context: &crate::value::RuntimeFormatContext,
    backend: &mut impl RuntimeCallBackend,
) -> Result<RuntimeValue, Box<crate::awbc::vm::VmError>> {
    let program = &admitted.program;
    let binding = program.pure_program_binding(pure_program).ok_or_else(|| {
        crate::awbc::vm::VmError::Runtime(format!(
            "missing verified AWBC pure program {pure_program}"
        ))
    })?;
    program
        .functions
        .get(binding.function.index())
        .ok_or_else(|| {
            crate::awbc::vm::VmError::Runtime(format!(
                "pure program {pure_program} references missing function {}",
                binding.function.0
            ))
        })?;
    if args.len() != binding.input_types.len() {
        return Err(Box::new(crate::awbc::vm::VmError::FunctionArgumentCount {
            expected: binding.input_types.len(),
            actual: args.len(),
        }));
    }
    for (position, (value, expected)) in args.iter().zip(&binding.input_types).enumerate() {
        let ty = program
            .runtime_types
            .iter()
            .position(|ty| ty.semantic_identity() == *expected)
            .and_then(|index| u32::try_from(index).ok())
            .map(AwbcTypeId)
            .ok_or_else(|| {
                crate::awbc::vm::VmError::Runtime(format!(
                    "pure program {pure_program} input {position} references missing semantic type {expected:?}"
                ))
            })?;
        if !runtime_value_matches_type(program, value, ty, 0) {
            return Err(Box::new(crate::awbc::vm::VmError::Runtime(format!(
                "pure program {pure_program} input {position} violates its exact runtime type"
            ))));
        }
    }
    let mut executor = AwbcProductStepExecutor::for_borrowed_program_invocation(
        admitted.clone(),
        pure_program,
        args,
        GenerationId::new(0),
        1_000_000,
    )
    .map_err(|error| crate::awbc::vm::VmError::Runtime(error.to_string()))?;
    executor.set_format_context(format_context.clone());
    backend.record_awbc_pure_program_call();
    let output = executor.step_with_pure_backend(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            mode: RuntimeStepMode::Drain,
            budget: crate::step::RuntimeStepBudget { max_ops: 1_000_000 },
            ..RuntimeStepOptions::default()
        },
        backend,
    );
    let (_, result) = executor
        .take_program_result()
        .map_err(|error| crate::awbc::vm::VmError::Runtime(error.to_string()))?
        .ok_or_else(|| {
            crate::awbc::vm::VmError::Runtime(format!(
                "program {pure_program} did not return: {:?}; {:?}",
                output.stop_reason, output.output.diagnostics,
            ))
        })?;
    let result_ty = program
        .runtime_types
        .iter()
        .position(|ty| ty.semantic_identity() == binding.result_type)
        .and_then(|index| u32::try_from(index).ok())
        .map(AwbcTypeId)
        .ok_or_else(|| {
            crate::awbc::vm::VmError::Runtime(format!(
                "pure program {pure_program} result references missing semantic type {:?}",
                binding.result_type
            ))
        })?;
    if !runtime_value_matches_type(program, &result, result_ty, 0) {
        return Err(Box::new(crate::awbc::vm::VmError::Runtime(format!(
            "pure program {pure_program} result violates its exact runtime type"
        ))));
    }
    Ok(result)
}

/// Product AWBC executor construction failures.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum AwbcProductStepBuildError {
    #[error("program {program} input {position} cannot transfer detached custody: {source}")]
    ProgramInputCustody {
        program: arcweft_id::runtime_program::RuntimePureProgramId,
        position: usize,
        #[source]
        source: Box<crate::value::ownership::RuntimeDetachedValueError>,
    },
    #[error("product AWBC program failed verification: {message}")]
    InvalidProgram { message: String },
    #[error("failed to initialize product AWBC fiber state: {message}")]
    FiberState { message: String },
    #[error("failed to initialize product AWBC root state: {message}")]
    RootStartup { message: String },
    #[error("failed to restore product AWBC executor snapshot: {message}")]
    RestoreSnapshot { message: String },
    #[error("failed to restore product AWBC root snapshot: {message}")]
    RootSnapshot { message: String },
    #[error("failed to derive the accepted product AWBC artifact identity: {message}")]
    ArtifactIdentity { message: String },
    #[error(
        "cannot rebind product AWBC generation backwards (current {current}, requested {requested})"
    )]
    GenerationRegression { current: u64, requested: u64 },
}

#[derive(Debug, Error)]
pub(super) enum ProductStepError {
    #[error(transparent)]
    CheckpointValue(#[from] crate::value::AwbcRuntimeValueSnapshotError),
    #[error(transparent)]
    DialogueRegistry(#[from] crate::line_task::RuntimeDialogueRegistrySnapshotError),
    #[error(transparent)]
    Root(Box<crate::root::RootRuntimeError>),
    #[error(transparent)]
    Vm(#[from] crate::awbc::vm::VmError),
    #[error("{0}")]
    Input(String),
    #[error("{0}")]
    Type(String),
    #[error("{0}")]
    Host(String),
    #[error("{0}")]
    Internal(String),
    #[error(transparent)]
    CheckpointSnapshot(#[from] AwbcProductSaveError),
    #[error(transparent)]
    CheckpointRestore(#[from] AwbcProductStepBuildError),
    #[error("AWBC activation trapped: {0:?}")]
    ActivationTrap(FiberTrap),
    #[error(transparent)]
    Line(#[from] crate::line_task::LineRuntimeError),
    #[error(transparent)]
    LineTaskCompletion(#[from] crate::line_task::LineTaskCompletionError),
    #[error("product AWBC dialogue content identity overflowed")]
    DialogueContentIdentityOverflow,
    #[error("product AWBC dialogue occurrence identity overflowed")]
    DialogueOccurrenceOverflow,
    #[error("product AWBC child generation identity overflowed")]
    ChildGenerationOverflow,
    #[error("product AWBC dialogue line cursor overflowed")]
    DialogueLineCursorOverflow,
    #[error(
        "product AWBC line-task child completed for content {actual:?}, active dialogue is {expected:?}"
    )]
    StaleLineTaskChildContent {
        expected: AwbcContentUnitId,
        actual: AwbcContentUnitId,
    },
    #[error(transparent)]
    RuntimeIdentity(#[from] crate::runtime_id::RuntimeIdExhausted),
    #[error(transparent)]
    Fiber(#[from] crate::awbc::fiber::FiberStateError),
    #[error(transparent)]
    ProgramTask(#[from] program_task::ProgramTaskError),
}

impl From<crate::root::RootRuntimeError> for ProductStepError {
    fn from(error: crate::root::RootRuntimeError) -> Self {
        Self::Root(Box::new(error))
    }
}

impl From<crate::presentation::RuntimeCommandQueueError> for ProductStepError {
    fn from(error: crate::presentation::RuntimeCommandQueueError) -> Self {
        Self::Line(crate::line_task::LineRuntimeError::from(error))
    }
}

impl ProductStepError {
    fn retained_limit_trap(&self) -> Option<FiberTrap> {
        match self {
            Self::Vm(VmError::RetainedInstructionResource(error))
            | Self::CheckpointValue(crate::value::AwbcRuntimeValueSnapshotError::Resource(error)) => {
                FiberTrap::retained_limit(error)
            }
            _ => None,
        }
    }

    /// A refused custody transition must retain its continuation for retry.
    fn is_execution_refusal(&self) -> bool {
        if let Self::Vm(error) = self {
            return error.is_execution_refusal();
        }
        matches!(
            self,
            Self::Fiber(crate::awbc::fiber::FiberStateError::Snapshot(
                crate::value::AwbcRuntimeValueSnapshotError::Presentation(_)
            )) | Self::CheckpointValue(crate::value::AwbcRuntimeValueSnapshotError::Presentation(
                _
            ))
        )
    }

    const fn category(&self) -> RuntimeDiagnosticCategory {
        match self {
            Self::Input(_) => RuntimeDiagnosticCategory::Input,
            Self::Type(_) => RuntimeDiagnosticCategory::Type,
            Self::Host(_) => RuntimeDiagnosticCategory::Host,
            Self::Internal(_)
            | Self::CheckpointSnapshot(_)
            | Self::CheckpointRestore(_)
            | Self::CheckpointValue(_)
            | Self::DialogueRegistry(_)
            | Self::Root(_)
            | Self::ActivationTrap(_)
            | Self::Line(_)
            | Self::LineTaskCompletion(_)
            | Self::DialogueContentIdentityOverflow
            | Self::DialogueOccurrenceOverflow
            | Self::ChildGenerationOverflow
            | Self::DialogueLineCursorOverflow
            | Self::StaleLineTaskChildContent { .. }
            | Self::RuntimeIdentity(_)
            | Self::Fiber(_)
            | Self::ProgramTask(_)
            | Self::Vm(_) => RuntimeDiagnosticCategory::Internal,
        }
    }

    const fn trap_code(&self) -> AwbcTrapCode {
        match self {
            Self::Type(_) => AwbcTrapCode::TypeMismatch,
            Self::Host(_) => AwbcTrapCode::HostAbiMismatch,
            Self::Input(_)
            | Self::CheckpointSnapshot(_)
            | Self::CheckpointRestore(_)
            | Self::CheckpointValue(_)
            | Self::DialogueRegistry(_)
            | Self::Root(_)
            | Self::Internal(_)
            | Self::Line(_)
            | Self::LineTaskCompletion(_)
            | Self::DialogueContentIdentityOverflow
            | Self::DialogueOccurrenceOverflow
            | Self::ChildGenerationOverflow
            | Self::DialogueLineCursorOverflow
            | Self::StaleLineTaskChildContent { .. }
            | Self::RuntimeIdentity(_)
            | Self::Fiber(_)
            | Self::ProgramTask(_)
            | Self::Vm(_) => AwbcTrapCode::InternalInvariant,
            Self::ActivationTrap(trap) => trap.code,
        }
    }
}

fn partition_drop_observation(
    observations: Vec<VmObservation>,
) -> Result<
    (
        crate::line_task::RuntimeHandleDropAuthorization,
        Vec<VmObservation>,
    ),
    crate::line_task::LineRuntimeError,
> {
    let mut authorization = crate::line_task::RuntimeHandleDropAuthorization::default();
    let mut remaining = Vec::with_capacity(observations.len());
    for observation in observations {
        match observation {
            VmObservation::Drop { policy } => {
                authorization.set_boundary(Some(policy))?;
            }
            VmObservation::DiscardedLineHandles(tokens) => {
                authorization.authorize_tokens(tokens)?
            }
            observation => remaining.push(observation),
        }
    }
    Ok((authorization, remaining))
}

/// One owning dialogue frame; only inert storage roles can be read or copied.
///
/// ```compile_fail
/// use arcweft_core::{awbc::product_step::AwbcProductActiveDialogue, value::RuntimeValue};
/// type Live = AwbcProductActiveDialogue<RuntimeValue, RuntimeValue, (), (), ()>;
/// fn copy_owner(value: &Live) -> Live { Clone::clone(value) }
/// ```
///
/// ```compile_fail
/// use arcweft_core::{awbc::product_step::AwbcProductActiveDialogue, value::RuntimeValue};
/// type Live = AwbcProductActiveDialogue<RuntimeValue, RuntimeValue, (), (), ()>;
/// let _: Live = serde_json::from_str("{}").unwrap();
/// ```
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: crate::value::InertRuntimeValueStorage, O: crate::value::InertRuntimeValueStorage, E: serde::Serialize, P: serde::Serialize, H: serde::Serialize, G: serde::Serialize",
        deserialize = "V: crate::value::InertRuntimeValueStorage, O: crate::value::InertRuntimeValueStorage, E: serde::Deserialize<'de>, P: serde::Deserialize<'de>, H: serde::Deserialize<'de>, G: serde::Deserialize<'de>"
    )
)]
pub struct AwbcProductActiveDialogue<
    V,
    O,
    E,
    P,
    H,
    G = crate::presentation::RuntimePresentationScopeSnapshot,
> {
    pub activation: crate::runtime_id::DialogueActivationId,
    pub content: AwbcContentUnitId,
    pub target: O,
    pub target_type: crate::awbc::schema::AwbcTypeId,
    pub line: crate::plan::RuntimeLineId,
    pub result: crate::awbc::schema::AwbcDialogueResultTarget,
    /// Copyable line-task inputs projected from actual root registers at reveal.
    pub task_inputs: Box<[V]>,
    pub values: Box<[crate::plan::RuntimeDialogueValueBinding<V>]>,
    /// Pending callbacks are removed at their first accepted effect event.
    /// The callback value has exactly one live owner until child activation.
    #[serde(rename = "effects")]
    pub effect_callbacks: E,
    pub voice: crate::presentation::RuntimeDialogueVoiceState,
    pub phase: P,
    pub(super) presentation_root: Option<G>,
    pub elapsed_nanos: u64,
    pub pending_content_events: Vec<crate::step::RuntimeDialogueContentEventKind>,
    pub pending_input_actions: Vec<RuntimeDialogueInputActionEvent>,
    pub pending_advance: bool,
    pub pending_line_outcomes: Vec<crate::presentation::RuntimeLineHostOutcome>,
    pub pending_activation_host_call: Option<H>,
}

type ActiveDialogue = AwbcProductActiveDialogue<
    RuntimeValue,
    crate::value::RuntimeOpaqueValue,
    BTreeMap<crate::runtime_id::RuntimeDialogueEffectSiteId, RuntimeCallableValue>,
    ProductDialoguePhase,
    PendingHostCall,
    crate::presentation::RuntimePresentationScopeBinding,
>;
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum AwbcProductDialoguePhase<F, L, P> {
    /// In-process move boundary while the sole activation fiber is executing.
    /// This marker carries no runtime value and must never be saved or published.
    #[serde(skip)]
    Transitioning,
    Activating {
        fiber: F,
        pending: Option<P>,
    },
    Reducing {
        line_task: L,
    },
    Publishing {
        line_task: L,
    },
    Closing(AwbcProductDialogueClosing<F, L, P>),
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwbcProductDialogueClosing<F, L, P> {
    pub reason: AwbcProductDialogueAbandonment,
    pub state: AwbcProductDialogueClosingState<F, L, P>,
}

/// The actual terminal path of a dialogue whose result will be abandoned.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AwbcProductDialogueAbandonment {
    Failed(FiberTrap),
    Cancelled,
}

impl AwbcProductDialogueAbandonment {
    const fn scope_exit(&self) -> ScopeExit {
        self.line_close().scope_exit()
    }

    const fn line_close(&self) -> LineTaskOwnerClose {
        match self {
            Self::Failed(_) => LineTaskOwnerClose::Failed,
            Self::Cancelled => LineTaskOwnerClose::ProgramCancelled,
        }
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum AwbcProductDialogueClosingState<F, L, P> {
    Activation { fiber: F, pending: Option<P> },
    LineTask { line_task: L },
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: crate::value::InertRuntimeValueStorage",
        deserialize = "V: crate::value::InertRuntimeValueStorage"
    )
)]
pub enum AwbcProductPendingLineOperation<V> {
    AcquireActor {
        cursor: FiberCursor,
        destination: Option<crate::awbc::schema::AwbcRegisterId>,
        command: crate::presentation::RuntimeLineCommandId,
        value: V,
        token: crate::runtime_id::RuntimeLineHandleToken,
    },
    ActorLook {
        cursor: FiberCursor,
        destination: Option<crate::awbc::schema::AwbcRegisterId>,
        command: crate::presentation::RuntimeLineCommandId,
        value: V,
        token: crate::runtime_id::RuntimeLineHandleToken,
    },
    StartVoice {
        cursor: FiberCursor,
        destination: Option<crate::awbc::schema::AwbcRegisterId>,
        command: crate::presentation::RuntimeLineCommandId,
        site: crate::awbc::schema::AwbcLineHandleSiteId,
    },
}

impl<V> AwbcProductPendingLineOperation<V> {
    fn command(&self) -> &crate::presentation::RuntimeLineCommandId {
        match self {
            Self::AcquireActor { command, .. }
            | Self::ActorLook { command, .. }
            | Self::StartVoice { command, .. } => command,
        }
    }
}

type ProductDialoguePhase =
    AwbcProductDialoguePhase<FiberState, LineTaskLiveState, ProductPendingLineOperation>;
type ProductDialogueClosing =
    AwbcProductDialogueClosing<FiberState, LineTaskLiveState, ProductPendingLineOperation>;
type ProductDialogueClosingState =
    AwbcProductDialogueClosingState<FiberState, LineTaskLiveState, ProductPendingLineOperation>;
type ProductPendingLineOperation = AwbcProductPendingLineOperation<RuntimeValue>;
impl ActiveDialogue {
    fn line_task(&self) -> Option<&LineTaskLiveState> {
        match &self.phase {
            ProductDialoguePhase::Reducing { line_task, .. }
            | ProductDialoguePhase::Publishing { line_task, .. }
            | ProductDialoguePhase::Closing(ProductDialogueClosing {
                state: ProductDialogueClosingState::LineTask { line_task, .. },
                ..
            }) => Some(line_task),
            ProductDialoguePhase::Closing(ProductDialogueClosing {
                state: ProductDialogueClosingState::Activation { .. },
                ..
            })
            | ProductDialoguePhase::Activating { .. }
            | ProductDialoguePhase::Transitioning => None,
        }
    }

    fn line_task_mut(&mut self) -> Option<&mut LineTaskLiveState> {
        match &mut self.phase {
            ProductDialoguePhase::Reducing { line_task, .. }
            | ProductDialoguePhase::Publishing { line_task, .. }
            | ProductDialoguePhase::Closing(ProductDialogueClosing {
                state: ProductDialogueClosingState::LineTask { line_task, .. },
                ..
            }) => Some(line_task),
            ProductDialoguePhase::Closing(ProductDialogueClosing {
                state: ProductDialogueClosingState::Activation { .. },
                ..
            })
            | ProductDialoguePhase::Activating { .. }
            | ProductDialoguePhase::Transitioning => None,
        }
    }

    fn is_ingress_ready(&self) -> bool {
        matches!(
            &self.phase,
            ProductDialoguePhase::Reducing { line_task, .. }
                if !line_task.is_closing() && !line_task.is_closed()
        )
    }

    fn can_accept_advance(&self) -> bool {
        self.is_ingress_ready() && !self.pending_advance
    }

    fn pending_line_outcome_position(
        &self,
        command: &crate::presentation::RuntimeLineCommandId,
    ) -> Option<usize> {
        self.pending_line_outcomes
            .iter()
            .position(|outcome| outcome.command() == command)
    }
}

impl AwbcProductStepExecutor {
    fn dialogue_group(&self, content: AwbcContentUnitId) -> Option<AwbcLineTaskGroupId> {
        self.program
            .content_units
            .get(content.index())
            .and_then(|content| content.line_task_group)
    }

    fn runtime_dialogue_content_id(
        content: AwbcContentUnitId,
    ) -> Result<crate::runtime_id::RuntimeDialogueContentPlanId, ProductStepError> {
        let ordinal = content
            .0
            .checked_add(1)
            .and_then(std::num::NonZeroU32::new)
            .ok_or(ProductStepError::DialogueContentIdentityOverflow)?;
        Ok(crate::runtime_id::RuntimeDialogueContentPlanId::from_accepted_ordinal(ordinal))
    }

    fn prepare_dialogue_activation(
        &self,
        owner: crate::runtime_id::RuntimePersistentFiberId,
        content: AwbcContentUnitId,
    ) -> Result<
        (
            crate::runtime_id::DialogueActivationId,
            (
                crate::runtime_id::RuntimePersistentFiberId,
                crate::runtime_id::RuntimeDialogueContentPlanId,
            ),
            u64,
        ),
        ProductStepError,
    > {
        let content = Self::runtime_dialogue_content_id(content)?;
        let key = (owner, content);
        if !self.dialogue_occurrences.contains_key(&key)
            && self.dialogue_occurrences.len()
                >= crate::entry::RuntimeSchemaLimits::engine_default().max_sequence_items as usize
        {
            return Err(ProductStepError::Line(
                crate::line_task::LineRuntimeError::DialogueNamespaceCapacity,
            ));
        }
        let occurrence = self.dialogue_occurrences.get(&key).copied().unwrap_or(0);
        let next = occurrence
            .checked_add(1)
            .ok_or(ProductStepError::DialogueOccurrenceOverflow)?;
        Ok((
            crate::runtime_id::DialogueActivationId::new(
                self.program.artifact_fingerprint(),
                owner,
                content,
                occurrence,
            ),
            key,
            next,
        ))
    }
}

/// Ownership of a compact child fiber. A child may never outlive an active
/// dialogue scope merely because it was stored in a shared queue.
#[derive(Clone, Debug, PartialEq)]
enum ProductChildFiberOwner {
    Independent,
    FlowDeferred {
        owner: AwbcFiberLexicalScopeId,
        registration: crate::runtime_id::RuntimeDeferRegistrationId,
        site: crate::runtime_id::RuntimeDeferSiteId,
    },
    Program {
        launch: crate::task::ProgramTaskLaunch,
        parent: crate::runtime_id::RuntimeFiberInstanceId,
        cancellation: crate::task::ProgramTaskCancellation,
    },
    LineTask {
        content: AwbcContentUnitId,
        tag: LineTaskWorkTag,
        policy: LineTaskExitPolicy,
        phase: ProductLineTaskFiberPhase,
    },
    Deferred {
        content: AwbcContentUnitId,
        activation: crate::runtime_id::DialogueActivationId,
        registration: crate::runtime_id::RuntimeDeferRegistrationId,
        site: crate::runtime_id::RuntimeDeferSiteId,
    },
    ScopedDeferred {
        content: AwbcContentUnitId,
        activation: crate::runtime_id::DialogueActivationId,
        owner: AwbcFiberLexicalScopeId,
        registration: crate::runtime_id::RuntimeDeferRegistrationId,
        site: crate::runtime_id::RuntimeDeferSiteId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ProductDeferredChildKind {
    LineRoot {
        activation: crate::runtime_id::DialogueActivationId,
        registration: crate::runtime_id::RuntimeDeferRegistrationId,
        site: crate::runtime_id::RuntimeDeferSiteId,
    },
    Scoped {
        activation: crate::runtime_id::DialogueActivationId,
        owner: AwbcFiberLexicalScopeId,
        registration: crate::runtime_id::RuntimeDeferRegistrationId,
        site: crate::runtime_id::RuntimeDeferSiteId,
    },
}

enum PreparedChildScopedDeferStep {
    Register(line::PreparedChildScopedDeferRegistration),
    Unwind(line::PreparedScopedDeferUnwind),
}

enum ProductScopedDeferParent {
    Activation,
    Child,
}

struct PreparedProductScopedDeferCompletion {
    parent: ProductScopedDeferParent,
    owner: AwbcFiberLexicalScopeId,
    failure: Option<FiberTrap>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProductLineTaskFiberPhase {
    Active,
    Closing,
}

#[derive(Debug, PartialEq)]
struct ProductChildFiber {
    owner: ProductChildFiberOwner,
    fiber: FiberState,
    runtime_generation: GenerationId,
    pending_host_call: Option<PendingHostCall>,
    pending_line_operation: Option<ProductPendingLineOperation>,
}

/// Outcome of one attempted Product runtime operation. A committed VM
/// instruction is charged even if it opens an external wait; a blocked poll
/// with no work is not charged. Readiness remains derived from the sole frame.
struct ProductStepProgress {
    progressed: bool,
    executed_ops: usize,
}

impl From<bool> for ProductStepProgress {
    fn from(progressed: bool) -> Self {
        Self {
            progressed,
            executed_ops: usize::from(progressed),
        }
    }
}

impl ProductChildFiberOwner {
    fn dialogue_receiver(
        &self,
        instance: crate::runtime_id::RuntimeFiberInstanceId,
    ) -> dialogue::ProductDialogueReceiver {
        match self.presentation_role() {
            crate::presentation::resources::PresentationExecutionRole::Dialogue(parent) => {
                dialogue::ProductDialogueReceiver::LineChild { instance, parent }
            }
            _ => dialogue::ProductDialogueReceiver::Fiber(instance),
        }
    }

    fn line_activation(&self) -> Option<DialogueActivationId> {
        match self {
            Self::LineTask { tag, .. } => Some(*tag.activation_id()),
            Self::Deferred { activation, .. } | Self::ScopedDeferred { activation, .. } => {
                Some(*activation)
            }
            Self::Independent | Self::Program { .. } | Self::FlowDeferred { .. } => None,
        }
    }

    fn joins_dialogue(&self, activation: &DialogueActivationId) -> bool {
        match self {
            Self::LineTask { tag, policy, .. } => {
                tag.activation_id() == activation && policy.join == ChildJoinPolicy::Join
            }
            Self::Deferred {
                activation: owner, ..
            }
            | Self::ScopedDeferred {
                activation: owner, ..
            } => owner == activation,
            Self::Independent | Self::Program { .. } | Self::FlowDeferred { .. } => false,
        }
    }
}

impl ProductChildFiber {
    fn program_cancellation_requested(&self) -> bool {
        matches!(&self.owner, ProductChildFiberOwner::Program { cancellation, .. }
            if cancellation.requested())
            && matches!(
                self.fiber.status,
                FiberStatus::Running | FiberStatus::Suspended
            )
    }

    fn has_internal_work(&self) -> bool {
        match self.fiber.status {
            FiberStatus::Running => true,
            FiberStatus::Suspended => {
                matches!(
                    self.owner,
                    ProductChildFiberOwner::Deferred { .. }
                        | ProductChildFiberOwner::ScopedDeferred { .. }
                        | ProductChildFiberOwner::Program { .. }
                        | ProductChildFiberOwner::FlowDeferred { .. }
                ) && matches!(
                    self.fiber
                        .suspension
                        .as_ref()
                        .map(|suspension| &suspension.reason),
                    Some(FiberSuspensionReason::BudgetYield)
                )
            }
            FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Trapped => matches!(
                self.owner,
                ProductChildFiberOwner::Deferred { .. }
                    | ProductChildFiberOwner::ScopedDeferred { .. }
                    | ProductChildFiberOwner::Program { .. }
                    | ProductChildFiberOwner::FlowDeferred { .. }
            ),
        }
    }
}

/// Fallible realization of one reducer command batch. Child fibers and their
/// identity cursors are prepared off to the side; the dialogue registry and
/// this executor substate are committed only after every command has been
/// validated and materialized.
struct ProductLineTaskExecutionBatch {
    child_fibers: VecDeque<ProductChildFiber>,
    existing_child_actions:
        BTreeMap<crate::runtime_id::RuntimeFiberInstanceId, line::ProductExistingChildAction>,
    line_task_activations: Vec<crate::line_task::LineTaskActivation>,
    line_task_baseline: Option<Option<LineTaskLiveState>>,
    line_task_reserved_runs: Vec<line::ReservedLineRunIdentity>,
    dialogue_effect_callback_activations:
        BTreeSet<crate::runtime_id::RuntimeDialogueEffectCallbackActivationId>,
    next_generation: u64,
    next_fiber_instance: crate::runtime_id::RuntimeIdCursor,
    observations: Vec<VmObservation>,
    pure_stats: Option<crate::step::RuntimePureCallStats>,
}

impl ProductLineTaskExecutionBatch {
    fn has_joined_dialogue_work(
        &self,
        activation: &crate::runtime_id::DialogueActivationId,
        existing_children: &VecDeque<ProductChildFiber>,
        prepared: &line::PreparedLineTaskCommands,
    ) -> bool {
        if prepared.has_joined_run(activation) {
            return true;
        }
        self.child_fibers
            .iter()
            .chain(existing_children)
            .any(|child| {
                if matches!(
                    prepared.child_action(child.fiber.instance),
                    Some(
                        line::ProductExistingChildAction::CancelAndJoin
                            | line::ProductExistingChildAction::Detach
                    )
                ) {
                    return false;
                }
                child.owner.joins_dialogue(activation)
            })
    }
}

/// AWBC's payload-free view of one content-owned line task graph. The common
/// reducer sees only dense local node identities; AWBC function payloads are
/// resolved separately at the executor boundary.
struct AwbcLineTaskPlanView<'a> {
    program: &'a AwbcProgram,
    group: &'a crate::awbc::schema::AwbcLineTaskGroup,
    children: Vec<Box<[crate::runtime_id::RuntimeLineTaskNodeId]>>,
}

impl<'a> AwbcLineTaskPlanView<'a> {
    fn new(
        program: &'a AwbcProgram,
        group: &'a crate::awbc::schema::AwbcLineTaskGroup,
    ) -> Option<Self> {
        let end = group.nodes.checked_end()?;
        let local = |node: AwbcLineTaskNodeId| {
            node.0.checked_sub(group.nodes.start).and_then(|index| {
                crate::runtime_id::RuntimeLineTaskNodeId::from_zero_based(index as usize)
            })
        };
        let children = (group.nodes.start..end)
            .map(|index| {
                let node = program.line_task_nodes.get(index as usize)?;
                let children = match node {
                    AwbcLineTaskNode::Sequence(children)
                    | AwbcLineTaskNode::Start(children)
                    | AwbcLineTaskNode::Parallel { children, .. } => children
                        .iter()
                        .copied()
                        .map(local)
                        .collect::<Option<Vec<_>>>()?
                        .into_boxed_slice(),
                    AwbcLineTaskNode::Child { scope, .. } => {
                        vec![local(*scope)?].into_boxed_slice()
                    }
                    AwbcLineTaskNode::Action(_) => Box::default(),
                };
                Some(children)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            program,
            group,
            children,
        })
    }

    fn global_node(
        &self,
        node: crate::runtime_id::RuntimeLineTaskNodeId,
    ) -> Option<AwbcLineTaskNodeId> {
        let offset = u32::try_from(node.index()).ok()?;
        let index = self.group.nodes.start.checked_add(offset)?;
        (index < self.group.nodes.checked_end()?).then_some(AwbcLineTaskNodeId(index))
    }

    fn global_node_to_local(
        &self,
        node: AwbcLineTaskNodeId,
    ) -> Option<crate::runtime_id::RuntimeLineTaskNodeId> {
        node.0
            .checked_sub(self.group.nodes.start)
            .and_then(|index| {
                crate::runtime_id::RuntimeLineTaskNodeId::from_zero_based(index as usize)
            })
    }

    fn function_for(&self, tag: &LineTaskWorkTag) -> Option<AwbcFunctionId> {
        match tag.work() {
            LineTaskWork::Node(node) => match self
                .program
                .line_task_nodes
                .get(self.global_node(node)?.index())?
            {
                AwbcLineTaskNode::Action(function) => Some(*function),
                _ => None,
            },
            LineTaskWork::Cancellation(action) => self
                .group
                .cancel_handlers
                .iter()
                .find(|handler| handler.trigger == action)
                .map(|handler| handler.function),
            LineTaskWork::Cleanup(ScopeExit::Completed) => self.group.cleanup_completed,
            LineTaskWork::Cleanup(ScopeExit::Cancelled) => self.group.cleanup_cancelled,
            LineTaskWork::Cleanup(ScopeExit::Failed) => self.group.cleanup_failed,
            LineTaskWork::Defer(_) => None,
        }
    }

    fn has_mark_result_selector(&self) -> bool {
        let Some(end) = self.group.nodes.checked_end() else {
            return false;
        };
        (self.group.nodes.start..end).any(|index| {
            let Some(AwbcLineTaskNode::Child {
                trigger: AwbcLineTaskTrigger::Mark(_),
                scope,
                ..
            }) = self.program.line_task_nodes.get(index as usize)
            else {
                return false;
            };
            self.subtree_has_result_selector(*scope)
        })
    }

    fn subtree_has_result_selector(&self, root: AwbcLineTaskNodeId) -> bool {
        let mut pending = vec![root];
        let mut visited = BTreeSet::new();
        while let Some(node_id) = pending.pop() {
            if !visited.insert(node_id) {
                continue;
            }
            let Some(node) = self.program.line_task_nodes.get(node_id.index()) else {
                continue;
            };
            match node {
                AwbcLineTaskNode::Sequence(children)
                | AwbcLineTaskNode::Start(children)
                | AwbcLineTaskNode::Parallel { children, .. } => {
                    pending.extend(children.iter().copied());
                }
                AwbcLineTaskNode::Child { scope, .. } => pending.push(*scope),
                AwbcLineTaskNode::Action(function) => {
                    let Some(function) = self.program.functions.get(function.index()) else {
                        continue;
                    };
                    let Some(end) = function.blocks.checked_end() else {
                        continue;
                    };
                    if (function.blocks.start..end).any(|block| {
                        self.program
                            .blocks
                            .get(block as usize)
                            .is_some_and(|block| {
                                matches!(
                                    block.terminator,
                                    crate::awbc::schema::AwbcTerminator::SelectDialogueResult { .. }
                                )
                            })
                    }) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

impl LineTaskPlanView for AwbcLineTaskPlanView<'_> {
    fn node_count(&self) -> usize {
        self.children.len()
    }

    fn root_node(&self) -> crate::runtime_id::RuntimeLineTaskNodeId {
        self.global_node_to_local(self.group.root)
            .expect("verified AWBC line task root belongs to its group")
    }

    fn node_view(
        &self,
        id: crate::runtime_id::RuntimeLineTaskNodeId,
    ) -> Option<LineTaskNodeView<'_>> {
        let global = self.global_node(id)?;
        let children = self.children.get(id.index())?;
        match self.program.line_task_nodes.get(global.index())? {
            AwbcLineTaskNode::Sequence(_) => Some(LineTaskNodeView::Sequence(children)),
            AwbcLineTaskNode::Start(_) => Some(LineTaskNodeView::Start(children)),
            AwbcLineTaskNode::Parallel { .. } => Some(LineTaskNodeView::Parallel(children)),
            AwbcLineTaskNode::Child {
                trigger,
                join,
                cancel,
                ..
            } => Some(LineTaskNodeView::Child {
                trigger: match trigger {
                    AwbcLineTaskTrigger::Immediate => LineTaskTrigger::Immediate,
                    AwbcLineTaskTrigger::Mark(mark) => LineTaskTrigger::Mark(*mark),
                    AwbcLineTaskTrigger::Scheduled(site) => LineTaskTrigger::Scheduled(
                        crate::runtime_id::RuntimeLineHandleSiteId::from_zero_based(site.0),
                    ),
                },
                policy: LineTaskExitPolicy {
                    join: match join {
                        crate::awbc::schema::AwbcChildJoinPolicy::Join => ChildJoinPolicy::Join,
                        crate::awbc::schema::AwbcChildJoinPolicy::Detached => {
                            ChildJoinPolicy::Detached
                        }
                    },
                    cancel: match cancel {
                        crate::awbc::schema::AwbcChildCancelPolicy::CancelAndJoin => {
                            ChildCancelPolicy::CancelAndJoin
                        }
                        crate::awbc::schema::AwbcChildCancelPolicy::Finish => {
                            ChildCancelPolicy::Finish
                        }
                        crate::awbc::schema::AwbcChildCancelPolicy::Detach => {
                            ChildCancelPolicy::Detach
                        }
                    },
                },
                scope: *children.first()?,
            }),
            AwbcLineTaskNode::Action(_) => Some(LineTaskNodeView::Action),
        }
    }

    fn has_action(&self, node: crate::runtime_id::RuntimeLineTaskNodeId) -> bool {
        self.global_node(node)
            .and_then(|node| self.program.line_task_nodes.get(node.index()))
            .is_some_and(|node| matches!(node, AwbcLineTaskNode::Action(_)))
    }

    fn cancellation_action(
        &self,
        actions: &[arcweft_interaction_model::input::InputActionId],
    ) -> Option<arcweft_interaction_model::input::InputActionId> {
        actions.iter().find_map(|action| {
            self.group
                .cancel_handlers
                .iter()
                .any(|handler| &handler.trigger == action)
                .then(|| action.clone())
        })
    }

    fn has_cancellation_work(
        &self,
        action: &arcweft_interaction_model::input::InputActionId,
    ) -> bool {
        self.group
            .cancel_handlers
            .iter()
            .any(|handler| &handler.trigger == action)
    }

    fn has_cleanup(&self, exit: ScopeExit) -> bool {
        match exit {
            ScopeExit::Completed => self.group.cleanup_completed.is_some(),
            ScopeExit::Cancelled => self.group.cleanup_cancelled.is_some(),
            ScopeExit::Failed => self.group.cleanup_failed.is_some(),
        }
    }

    fn scheduled_child(
        &self,
        site: crate::runtime_id::RuntimeLineHandleSiteId,
    ) -> Option<crate::runtime_id::RuntimeLineTaskNodeId> {
        self.group
            .handle_sites
            .get(site.index())?
            .scheduled_child
            .and_then(|child| self.global_node_to_local(child))
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ActiveChoice {
    choice: AwbcChoiceId,
    public_id: Option<String>,
    options: Vec<ChoiceRuntimeOption>,
    option_indices: Vec<usize>,
}

type PendingHostCall = AwbcProductPendingHostCallSnapshot;

/// Mutable executor state touched while a deferred child consumes external
/// events. The data-only cursors are copied, while consumed events stay owned
/// by this journal until the child step commits.
pub(super) struct DeferredChildResumeJournal {
    staged_trap: Option<FiberTrap>,
    need_publications_before: BTreeMap<
        (
            crate::runtime_id::RuntimePersistentFiberId,
            crate::task::TaskCorrelation,
        ),
        crate::task::RuntimeNeedPublicationCursor,
    >,
    remaining_new_task_requests_before: usize,
    next_host_call_sequence_before: u64,
    pending_host_call_before: Option<PendingHostCall>,
    consumed_task_events: Vec<DeferredTaskEvent>,
    deferred_observations: Vec<VmObservation>,
    owner_value_transferred: bool,
    drop_policy: Option<crate::effect::RuntimeDropPolicy>,
    drop_policy_conflict: bool,
    staged_need_ready: Option<DeferredNeedReadyStage>,
    staged_host_call: Option<PreparedHostResultTake>,
    issued_host_call: Option<crate::task::TaskAdmissionUndo>,
}

struct DeferredTaskEvent {
    queue_index: usize,
    event: TaskEvent,
    transferred_ready: Option<(AwbcTaskPlanId, usize)>,
}

pub(super) enum DeferredNeedReadySource {
    Local(crate::task::NeedProducerReadyTakeProof),
    External {
        index: usize,
        cursor: TaskPublicationCursor,
    },
}

pub(super) struct DeferredNeedReadyStage {
    pub(super) correlation: crate::task::TaskCorrelation,
    pub(super) source: DeferredNeedReadySource,
    pub(super) resume: crate::awbc::fiber::PreparedFiberResume,
    pub(super) binding: Option<crate::awbc::vm::PreparedPatternBinding>,
}

pub(super) struct PreparedHostResultTake {
    pub(super) result_id: RuntimeHostCallId,
    pub(super) result_index: usize,
    pub(super) target: PreparedHostResultTarget,
}

pub(super) enum PreparedHostResultTarget {
    Deferred {
        child: crate::runtime_id::RuntimeFiberInstanceId,
        call: AwbcHostCallId,
        outcome: PreparedHostResultOutcome,
    },
    Activation {
        activation: DialogueActivationId,
        call: AwbcHostCallId,
        outcome: PreparedHostResultOutcome,
    },
}

pub(super) enum PreparedHostResultOutcome {
    Ready {
        destination: Option<AwbcRegisterId>,
        resume: crate::awbc::fiber::PreparedFiberResume,
    },
    Failed {
        kind: crate::step::RuntimeHostCallErrorKind,
        message: String,
    },
}

impl PreparedHostResultOutcome {
    fn failure_trap(&self) -> Option<FiberTrap> {
        let Self::Failed { kind, message } = self else {
            return None;
        };
        Some(FiberTrap {
            code: match kind {
                crate::step::RuntimeHostCallErrorKind::UnsupportedCapability => {
                    AwbcTrapCode::CapabilityDenied
                }
                crate::step::RuntimeHostCallErrorKind::Rejected
                | crate::step::RuntimeHostCallErrorKind::Failed => AwbcTrapCode::HostAbiMismatch,
            },
            message: Some(message.clone()),
            source_map: None,
        })
    }
}

impl DeferredChildResumeJournal {
    pub(super) fn stage_trap(&mut self, code: AwbcTrapCode, message: String) {
        if self.staged_trap.is_none() {
            self.staged_trap = Some(FiberTrap {
                code,
                message: Some(message),
                source_map: None,
            });
        }
    }

    pub(super) fn has_staged_trap(&self) -> bool {
        self.staged_trap.is_some()
    }

    fn capture(executor: &AwbcProductStepExecutor) -> Self {
        Self {
            staged_trap: None,
            need_publications_before: executor.need_publications.clone(),
            remaining_new_task_requests_before: executor.remaining_new_task_requests,
            next_host_call_sequence_before: executor.next_host_call_sequence,
            pending_host_call_before: executor.pending_host_call,
            consumed_task_events: Vec::new(),
            deferred_observations: Vec::new(),
            owner_value_transferred: false,
            drop_policy: None,
            drop_policy_conflict: false,
            staged_need_ready: None,
            staged_host_call: None,
            issued_host_call: None,
        }
    }

    fn rollback(self, executor: &mut AwbcProductStepExecutor) {
        if let Some(undo) = self.issued_host_call {
            executor.need_producers.rollback_provisional_task(undo);
        }
        executor.need_publications = self.need_publications_before;
        executor.remaining_new_task_requests = self.remaining_new_task_requests_before;
        executor.next_host_call_sequence = self.next_host_call_sequence_before;
        executor.pending_host_call = self.pending_host_call_before;
        for entry in self.consumed_task_events {
            // A transferred Ready payload has either been returned to this
            // journal before rollback, or remains in the live candidate
            // fiber when an invariant failure prevents checkpoint restore.
            // Its metadata-only placeholder must never be re-enqueued.
            if entry.transferred_ready.is_none() {
                executor.queued_task_events.insert(
                    entry.queue_index.min(executor.queued_task_events.len()),
                    entry.event,
                );
            }
        }
    }

    fn record_host_call_issue(&mut self, undo: crate::task::TaskAdmissionUndo) {
        assert!(self.issued_host_call.replace(undo).is_none());
    }

    pub(super) fn stage_need_ready(
        &mut self,
        stage: DeferredNeedReadyStage,
    ) -> Result<(), ProductStepError> {
        if self.staged_need_ready.is_some() || self.staged_host_call.is_some() {
            return Err(ProductStepError::Internal(
                "deferred child already has a staged Need Ready transfer".to_owned(),
            ));
        }
        self.staged_need_ready = Some(stage);
        Ok(())
    }

    fn has_staged_need_ready(&self) -> bool {
        self.staged_need_ready.is_some()
    }

    fn take_staged_need_ready(&mut self) -> Option<DeferredNeedReadyStage> {
        self.staged_need_ready.take()
    }

    pub(super) fn stage_host_call(
        &mut self,
        stage: PreparedHostResultTake,
    ) -> Result<(), ProductStepError> {
        if self.staged_host_call.is_some() || self.staged_need_ready.is_some() {
            return Err(ProductStepError::Internal(
                "deferred child already has a staged host or Need result".to_owned(),
            ));
        }
        if let PreparedHostResultTarget::Deferred { outcome, .. } = &stage.target
            && let Some(trap) = outcome.failure_trap()
        {
            self.staged_trap.get_or_insert(trap);
        }
        self.staged_host_call = Some(stage);
        Ok(())
    }

    fn has_staged_host_call(&self) -> bool {
        self.staged_host_call.is_some()
    }

    fn take_staged_host_call(&mut self) -> Option<PreparedHostResultTake> {
        self.staged_host_call.take()
    }

    fn commit_staged_need_ready(
        &mut self,
        need_producers: &mut NeedProducerRegistry,
        need_states: &mut Vec<RuntimeNeedState>,
        program: &AwbcProgram,
        fiber: &mut FiberState,
    ) {
        let Some(stage) = self.take_staged_need_ready() else {
            return;
        };
        let payload = match stage.source {
            DeferredNeedReadySource::Local(proof) => {
                need_producers.take_ready_for_need_prepared(proof)
            }
            DeferredNeedReadySource::External { index, cursor } => {
                let state = need_states.remove(index);
                let (correlation, actual_cursor, publication) = state.into_parts();
                assert_eq!(
                    correlation, stage.correlation,
                    "prepared Need correlation remains unchanged"
                );
                assert_eq!(
                    actual_cursor,
                    Some(cursor),
                    "prepared Need cursor remains unchanged"
                );
                let Need::Ready(crate::task::RuntimeNeedOutcome::Value(payload)) = publication
                else {
                    unreachable!("staged external Need Ready remains in its owned input slot")
                };
                payload
            }
        };
        if let Some(binding) = stage.binding {
            crate::awbc::vm::bind_pattern_owned_prepared(
                program,
                fiber,
                binding,
                payload.into_value(),
            );
        } else {
            drop(payload);
        }
        fiber.resume_at_prepared(stage.resume);
        self.record_owner_value_transfer();
    }

    fn commit_staged_host_call(
        &mut self,
        host_results: &mut Vec<crate::step::RuntimeHostCallResult>,
        child: &mut ProductChildFiber,
    ) {
        let Some(stage) = self.take_staged_host_call() else {
            return;
        };
        let PreparedHostResultTarget::Deferred {
            child: expected_child,
            call: expected_call,
            outcome,
        } = stage.target
        else {
            unreachable!("dialogue activation HostResult is not stored in a child journal")
        };
        assert_eq!(
            child.fiber.instance, expected_child,
            "staged HostCall result must commit to its preflighted child"
        );
        assert_eq!(
            child.pending_host_call.as_ref().map(|pending| pending.call),
            Some(expected_call),
            "staged HostCall result must match the child's pending call"
        );
        assert_eq!(
            host_results[stage.result_index].id, stage.result_id,
            "staged HostCall result row must remain at its preflighted index"
        );
        let result = host_results.remove(stage.result_index);
        match outcome {
            PreparedHostResultOutcome::Ready {
                destination,
                resume,
            } => {
                let value = result
                    .outcome
                    .expect("staged successful HostCall remains successful")
                    .into_value();
                if let Some(destination) = destination {
                    child
                        .fiber
                        .active_frame_mut()
                        .expect("preflighted HostCall frame remains active")
                        .set_register(destination, value)
                        .expect("preflighted HostCall destination remains vacant and typed");
                } else {
                    drop(value);
                }
                child.fiber.resume_at_prepared(resume);
            }
            PreparedHostResultOutcome::Failed { .. } => {
                assert!(
                    matches!(child.fiber.terminal, Some(FiberTerminalValue::Trapped(_))),
                    "the real child owner admitted Host failure custody before consuming its result"
                );
            }
        }
        child.pending_host_call = None;
        self.record_owner_value_transfer();
    }

    pub(super) fn record_consumed_task_event(&mut self, index: usize, event: TaskEvent) {
        self.consumed_task_events.push(DeferredTaskEvent {
            queue_index: index,
            event,
            transferred_ready: None,
        });
    }

    pub(super) fn task_event(&self, record: usize) -> Option<&TaskEvent> {
        self.consumed_task_events
            .get(record)
            .map(|entry| &entry.event)
    }

    pub(super) fn take_ready_value(
        &mut self,
        record: usize,
        plan: AwbcTaskPlanId,
        item_index: usize,
    ) -> Result<RuntimeValue, ProductStepError> {
        let entry = self.consumed_task_events.get_mut(record).ok_or_else(|| {
            ProductStepError::Internal("deferred task event is absent".to_owned())
        })?;
        if entry.transferred_ready.is_some() {
            return Err(ProductStepError::Internal(
                "deferred task Ready payload was already transferred".to_owned(),
            ));
        }
        let kind = std::mem::replace(&mut entry.event.kind, TaskEventKind::Cancelled);
        match kind {
            TaskEventKind::Ready(value) => {
                entry.transferred_ready = Some((plan, item_index));
                self.record_owner_value_transfer();
                Ok(value.into_value())
            }
            other => {
                entry.event.kind = other;
                Err(ProductStepError::Internal(
                    "deferred task event is not a Ready payload".to_owned(),
                ))
            }
        }
    }

    pub(super) fn restore_ready_values(
        &mut self,
        fiber: &mut FiberState,
    ) -> Result<(), ProductStepError> {
        let transfers = self
            .consumed_task_events
            .iter()
            .enumerate()
            .filter_map(|(event_index, entry)| {
                entry
                    .transferred_ready
                    .map(|(plan, item_index)| (event_index, plan, item_index))
            })
            .collect::<Vec<_>>();
        if transfers.is_empty() {
            return Ok(());
        }
        let mut result_indices = BTreeSet::new();
        let state = match fiber
            .suspension
            .as_ref()
            .map(|suspension| &suspension.reason)
        {
            Some(FiberSuspensionReason::AwaitMany(state)) => state,
            _ => {
                return Err(ProductStepError::Internal(
                    "deferred AwaitMany payload moved without an AwaitMany suspension".to_owned(),
                ));
            }
        };
        for (_, plan, item_index) in &transfers {
            if state.plan != *plan
                || !result_indices.insert(*item_index)
                || state.results.get(*item_index).is_none_or(Option::is_none)
            {
                return Err(ProductStepError::Internal(
                    "deferred AwaitMany payload cannot be reclaimed from its result slot"
                        .to_owned(),
                ));
            }
        }
        let Some(suspension) = fiber.suspension.as_mut() else {
            unreachable!("AwaitMany suspension was checked above")
        };
        let FiberSuspensionReason::AwaitMany(state) = &mut suspension.reason else {
            unreachable!("AwaitMany suspension was checked above")
        };
        for (event_index, _, item_index) in transfers {
            let value = state.results[item_index]
                .take()
                .expect("result slot was checked before moving any Ready owner");
            let entry = &mut self.consumed_task_events[event_index];
            entry.event.kind = TaskEventKind::Ready(RuntimePayload::from(value));
            entry.transferred_ready = None;
        }
        Ok(())
    }

    pub(super) fn record_owner_value_transfer(&mut self) {
        self.owner_value_transferred = true;
    }

    pub(super) fn record_drop_policy(&mut self, policy: crate::effect::RuntimeDropPolicy) {
        if self.drop_policy.is_some_and(|current| current != policy) {
            self.drop_policy_conflict = true;
        } else {
            self.drop_policy = Some(policy);
        }
        self.owner_value_transferred = true;
    }

    pub(super) fn record_default_drop_policy(&mut self) {
        self.record_drop_policy(crate::effect::RuntimeDropPolicy::Default);
    }

    fn merge_drop_authorization(
        &self,
        mut existing: crate::line_task::RuntimeHandleDropAuthorization,
    ) -> Result<crate::line_task::RuntimeHandleDropAuthorization, ProductStepError> {
        if self.drop_policy_conflict {
            return Err(ProductStepError::Internal(
                "one deferred child step produced conflicting affine drop policies".to_owned(),
            ));
        }
        existing.set_boundary(self.drop_policy)?;
        Ok(existing)
    }

    fn has_owner_value_transfer(&self) -> bool {
        self.owner_value_transferred
    }

    pub(super) fn record_deferred_observations(
        &mut self,
        observations: impl IntoIterator<Item = VmObservation>,
    ) {
        self.deferred_observations.extend(observations);
    }

    fn commit(
        self,
        executor: &mut AwbcProductStepExecutor,
        mut staged_output: RuntimeStepOutput,
        output: &mut RuntimeStepOutput,
    ) {
        executor.consume_observations(self.deferred_observations, &mut staged_output);
        append_step_output(output, staged_output);
    }
}

fn requires_runtime_generation_pin(
    root_accepts_events: bool,
    foreground_terminal: bool,
    mut child_terminals: impl Iterator<Item = bool>,
) -> bool {
    root_accepts_events || !foreground_terminal || child_terminals.any(|terminal| !terminal)
}

fn append_step_output(output: &mut RuntimeStepOutput, mut staged: RuntimeStepOutput) {
    output.diagnostics.append(&mut staged.diagnostics);
    output.flow_events.append(&mut staged.flow_events);
    output.effects.line.append(&mut staged.effects.line);
    output
        .effects
        .stream_events
        .append(&mut staged.effects.stream_events);
    output.requests.tasks.append(&mut staged.requests.tasks);
    output
        .requests
        .program_task_completions
        .append(&mut staged.requests.program_task_completions);
    output.requests.audio.append(&mut staged.requests.audio);
    output
        .requests
        .cancel_scopes
        .append(&mut staged.requests.cancel_scopes);
    output
        .requests
        .ensure_content
        .append(&mut staged.requests.ensure_content);
    output
        .requests
        .host_calls
        .append(&mut staged.requests.host_calls);
    output
        .requests
        .line_commands
        .append(&mut staged.requests.line_commands);
    output
        .requests
        .root_events_next_step
        .append(&mut staged.requests.root_events_next_step);
    output
        .root_initializations
        .append(&mut staged.root_initializations);
    output.root_transitions.append(&mut staged.root_transitions);
    output.root_commands.append(&mut staged.root_commands);
}

pub(super) fn take_runtime_need_state(
    states: &mut Vec<RuntimeNeedState>,
    correlation: &crate::task::TaskCorrelation,
    cursor: TaskPublicationCursor,
) -> Option<(usize, RuntimeNeedState)> {
    let index = states
        .iter()
        .position(|state| &state.correlation == correlation && state.cursor == Some(cursor))?;
    Some((index, states.remove(index)))
}

/// Caller-selected invocation authority for one complete Product restore.
pub(crate) enum AwbcProductSnapshotRestoreTarget<'a> {
    CurrentInvocation,
    Entry(&'a crate::entry::ActiveEntrySnapshotV1),
}

/// Product-only presentation state derived from the compact fiber.
/// Evaluated await-many state remains in AWBC coordinates and never becomes a
/// synthetic plan-qualified expression.
#[derive(Debug, PartialEq)]
enum AwbcProductExecutorStatus {
    Shared(Box<FlowFiberStatus>),
    WaitingMany(FiberAwaitManyState),
}

/// Stateful canonical AWBC executor exposed through `RuntimeStepResult`.
#[derive(Debug, PartialEq)]
pub struct AwbcProductStepExecutor {
    pub(super) program: AwbcProductProgram,
    format_context: crate::value::RuntimeFormatContext,
    fiber: FiberState,
    /// Generation used by future producer admissions. Existing fibers and
    /// launches retain their own creation generation across compatible swaps.
    runtime_generation: GenerationId,
    facade_fiber: FlowFiber,
    entry_bound: bool,
    dialogues: ProductDialogueStore,
    active_choice: Option<ActiveChoice>,
    pending_host_call: Option<PendingHostCall>,
    started_tasks: BTreeSet<TaskId>,
    task_publications: BTreeMap<TaskId, TaskPublicationCursor>,
    need_publications: BTreeMap<
        (
            crate::runtime_id::RuntimePersistentFiberId,
            crate::task::TaskCorrelation,
        ),
        crate::task::RuntimeNeedPublicationCursor,
    >,
    need_producers: NeedProducerRegistry,
    actions: crate::action::RuntimeActionMailbox,
    presentation: Option<
        crate::presentation::resources::PresentationBanks<
            crate::presentation::resources::PresentationBody<RuntimePayload>,
        >,
    >,
    remaining_new_task_requests: usize,
    queued_task_events: VecDeque<TaskEvent>,
    queued_host_call_replies: Vec<host_call::ProductHostCallReply<RuntimePayload>>,
    emitted_content: BTreeSet<AwbcContentUnitId>,
    stream_sequences: BTreeMap<AwbcStreamPlanId, u64>,
    child_fibers: VecDeque<ProductChildFiber>,
    dialogue_effect_callback_activations:
        BTreeSet<crate::runtime_id::RuntimeDialogueEffectCallbackActivationId>,
    dialogue_occurrences: BTreeMap<
        (
            crate::runtime_id::RuntimePersistentFiberId,
            crate::runtime_id::RuntimeDialogueContentPlanId,
        ),
        u64,
    >,
    next_generation: u64,
    next_fiber_instance: crate::runtime_id::RuntimeIdCursor,
    next_host_call_sequence: u64,
    flow_defer_frontier: crate::scope::RuntimeDeferRegistrationFrontier,
    next_audio_sequence: u64,
    compact_pure_stats: crate::step::RuntimePureCallStats,
    root: Option<RootRuntime>,
}

impl AwbcProductStepExecutor {
    /// Selects the ambient locale for formatter attempts started by later steps.
    pub fn set_format_context(&mut self, context: crate::value::RuntimeFormatContext) {
        self.format_context = context;
    }

    #[must_use]
    pub const fn format_context(&self) -> &crate::value::RuntimeFormatContext {
        &self.format_context
    }

    #[must_use]
    pub const fn runtime_generation(&self) -> GenerationId {
        self.runtime_generation
    }

    /// Retains execution authority for runnable fibers and future Root ingress.
    #[must_use]
    pub fn requires_runtime_generation_pin(&self) -> bool {
        requires_runtime_generation_pin(
            self.root.as_ref().is_some_and(|root| !root.is_terminal()),
            self.fiber.status.is_terminal(),
            self.child_fibers
                .iter()
                .map(|child| child.fiber.status.is_terminal()),
        )
    }

    /// Rebinds only the generation used for future Need producer starts.
    /// Existing fibers, saved await state, and admitted launches keep their
    /// original identities. Repeating the current pin is an idempotent no-op.
    pub fn rebind_generation(
        &mut self,
        generation: GenerationId,
    ) -> Result<(), AwbcProductStepBuildError> {
        if generation < self.runtime_generation {
            return Err(AwbcProductStepBuildError::GenerationRegression {
                current: self.runtime_generation.get(),
                requested: generation.get(),
            });
        }
        self.runtime_generation = generation;
        Ok(())
    }

    /// Returns the authoritative generation for a locally produced Need task.
    /// The task identifier is only a lookup key; generation comes from the
    /// accepted producer registry record, never from parsing its spelling.
    #[must_use]
    pub fn need_producer_generation_for_task(&self, task: &TaskId) -> Option<GenerationId> {
        self.need_producers.generation_for_task(task)
    }

    #[must_use]
    pub fn task_generation(&self, task: &TaskId) -> Option<GenerationId> {
        self.need_producer_generation_for_task(task)
    }

    pub(crate) fn program_owner_at_task_dispatch(
        &self,
        task: &crate::task::TaskSubmission,
    ) -> Option<RuntimeProgramOwner> {
        self.need_producers
            .program_owner_at_dispatch(task, || RuntimeProgramOwner::Awbc(self.program_arc()))
    }

    pub(super) fn awbc_type_id_for_semantic_identity(
        &self,
        identity: crate::pattern::RuntimeSemanticTypeId,
    ) -> Option<AwbcTypeId> {
        let mut matches = self
            .program
            .runtime_types
            .iter()
            .enumerate()
            .filter(|(_, runtime_type)| runtime_type.semantic_identity() == identity);
        let index = matches.next()?.0;
        if matches.next().is_some() {
            return None;
        }
        u32::try_from(index).ok().map(AwbcTypeId)
    }

    /// Returns active Restartable Need producer requests, including restored
    /// rows which still need their exact TaskSpec re-issued once.
    #[must_use]
    pub fn recoverable_dispatches(&self) -> Vec<crate::task::RuntimeRecoverableTaskDispatch> {
        self.need_producers.recoverable_dispatches()
    }

    pub(crate) fn pending_voice_commands(
        &self,
    ) -> Vec<crate::presentation::RuntimeLineHostCommand> {
        self.dialogues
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

    pub(crate) fn pending_stage_commands(
        &self,
    ) -> impl Iterator<Item = &crate::presentation::RuntimeStageCommand> {
        self.dialogues
            .pending_host_commands()
            .filter_map(|command| match command {
                crate::presentation::RuntimeLineHostCommand::Stage(stage) => Some(stage),
                crate::presentation::RuntimeLineHostCommand::Voice(_) => None,
            })
    }

    pub(crate) fn stage_actor_leases(
        &self,
    ) -> impl Iterator<Item = &crate::line_task::RuntimeHandleLease> {
        self.dialogues.stage_actor_leases()
    }

    pub(crate) fn queued_stage_outcomes(
        &self,
    ) -> impl Iterator<Item = &crate::presentation::RuntimeStageCommandOutcome> {
        self.dialogues
            .active_frames()
            .flat_map(|frame| &frame.pending_line_outcomes)
            .filter_map(crate::presentation::RuntimeLineHostOutcome::as_stage)
    }

    pub(crate) fn admit_host_call(
        &mut self,
        start: crate::step::RuntimeHostCallStart,
    ) -> Result<crate::step::RuntimeHostCallRequest, crate::task::NeedProducerAdmissionError> {
        crate::step::RuntimeHostCallRequest::admit_start(
            start,
            self.runtime_generation,
            &mut self.need_producers,
        )
    }

    /// Needs whose active producer contract requires the host task to finish
    /// before this Product state can cross a save boundary.
    #[must_use]
    pub fn quiescence_blocking_needs(&self) -> Vec<NeedId> {
        self.need_producers
            .launches()
            .filter(|launch| {
                launch.restart() == Some(crate::task::HostRestartPolicy::MustBeQuiescent)
                    && !launch.task_terminal()
                    && !launch.state().is_terminal()
                    && launch.task_fault().is_none()
            })
            .map(|launch| launch.need().clone())
            .collect()
    }

    /// Captures a complete save-safe Product snapshot. A live
    /// MustBeQuiescent producer is reported as a typed deferral; Sans-I/O
    /// Product code never waits for a host task.
    pub fn snapshot_for_save(&self) -> Result<AwbcProductExecutorSnapshot, AwbcProductSaveError> {
        if let Some(root) = &self.root {
            let blockers = root.save_blockers();
            if blockers.reducer_active
                || blockers.pending_events != 0
                || blockers.pending_commands != 0
            {
                return Err(AwbcProductSaveError::InvalidSnapshot {
                    message: format!("Root save requires quiescence: {blockers:?}"),
                });
            }
        }
        let needs = self.quiescence_blocking_needs();
        if !needs.is_empty() {
            return Err(AwbcProductSaveError::NeedsQuiescence { needs });
        }
        let snapshot = self.snapshot()?;
        self.validate_snapshot(&snapshot).map_err(|error| {
            AwbcProductSaveError::InvalidSnapshot {
                message: error.to_string(),
            }
        })?;
        Ok(snapshot)
    }

    /// Rebinds a verified code-compatible program without rerunning entry
    /// startup or replacing durable root/fiber state.
    pub fn replace_program_preserving_state(
        &mut self,
        program: AwbcProgram,
    ) -> Result<(), AwbcProductStepBuildError> {
        self.replace_program_preserving_state_arc(Arc::new(program))
    }

    /// Rebinds the exact generation lease shared with upper-layer consumers.
    pub fn replace_program_preserving_state_arc(
        &mut self,
        program: Arc<AwbcProgram>,
    ) -> Result<(), AwbcProductStepBuildError> {
        self.replace_program_preserving_state_arc_with_context_proof(program, None)
    }

    /// Rebinds to a new verified AWBC program and its bundle-certified
    /// plain-text context template proof.
    pub fn replace_program_preserving_state_arc_with_plain_text_context_proof(
        &mut self,
        program: Arc<AwbcProgram>,
        proof: crate::value::RuntimeDialoguePlainTextContextTemplateProof,
    ) -> Result<(), AwbcProductStepBuildError> {
        self.replace_program_preserving_state_arc_with_context_proof(program, Some(proof))
    }

    fn replace_program_preserving_state_arc_with_context_proof(
        &mut self,
        program: Arc<AwbcProgram>,
        proof: Option<crate::value::RuntimeDialoguePlainTextContextTemplateProof>,
    ) -> Result<(), AwbcProductStepBuildError> {
        let program = AwbcProductProgram::admit(
            program,
            AwbcVerifyBudget::default(),
            AwbcVerifyContext::default(),
            crate::plan::RuntimeTaskSourceArtifactLimits::default(),
            None,
        )?;
        let program = match proof {
            Some(proof) => program.with_plain_text_context_template_proof(proof)?,
            None => program,
        };
        self.replace_admitted_program_preserving_state(program)
    }

    /// Replaces code and its original Source as one admitted owner. A failed
    /// state check restores that same pair before returning to the caller.
    pub fn replace_admitted_program_preserving_state(
        &mut self,
        program: AwbcProductProgram,
    ) -> Result<(), AwbcProductStepBuildError> {
        if self
            .prepare_timeout_reload(&program)?
            .keeps_original_program()
        {
            return Err(AwbcProductStepBuildError::RestoreSnapshot {
                message: "retained timeout issuances require their original executable generation"
                    .into(),
            });
        }
        let snapshot =
            self.snapshot()
                .map_err(|error| AwbcProductStepBuildError::RestoreSnapshot {
                    message: error.to_string(),
                })?;
        let previous_program = std::mem::replace(&mut self.program, program);
        if let Err(error) = self.validate_snapshot(&snapshot) {
            self.program = previous_program;
            return Err(error);
        }
        // Observation values may be affine. Drop their previous live owner
        // before binding the admitted inert image to the replacement Source.
        drop(std::mem::take(&mut self.facade_fiber.frame.observations));
        let owner = crate::task::RuntimeProgramOwner::Awbc(self.program_arc());
        let observations = match snapshot
            .observations
            .clone()
            .into_admitted_live_for_program(&owner)
        {
            Ok(observations) => observations,
            Err(message) => {
                self.program = previous_program;
                let owner = crate::task::RuntimeProgramOwner::Awbc(self.program_arc());
                self.facade_fiber.frame.observations = snapshot
                    .observations
                    .into_admitted_live_for_program(&owner)
                    .expect("the original admitted observation image remains restorable");
                return Err(AwbcProductStepBuildError::RestoreSnapshot { message });
            }
        };
        self.facade_fiber.frame.observations = observations;
        self.rebuild_facade_stream_states_from_compact();
        self.sync_facade();
        Ok(())
    }

    pub fn for_entry(
        program: AwbcProgram,
        entry: AwbcEntryId,
        budget_quantum: u64,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_entry_arc(Arc::new(program), entry, budget_quantum)
    }

    /// Starts against the same immutable program lease used by its generation.
    pub fn for_entry_arc(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        budget_quantum: u64,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_entry_arc_with_generation(program, entry, budget_quantum, GenerationId::new(0))
    }

    /// Starts an AWBC executor pinned to the owning runtime generation.
    pub fn for_entry_arc_with_generation(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        budget_quantum: u64,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_entry_arc_with_context_proof(program, entry, budget_quantum, generation, None)
    }

    /// Starts against a bundle-certified context-template proof. Standalone
    /// AWBC callers use [`Self::for_entry_arc`], which leaves String context
    /// conversion unavailable.
    pub fn for_entry_arc_with_plain_text_context_proof(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        budget_quantum: u64,
        proof: crate::value::RuntimeDialoguePlainTextContextTemplateProof,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_entry_arc_with_context_proof(
            program,
            entry,
            budget_quantum,
            GenerationId::new(0),
            Some(proof),
        )
    }

    pub fn for_entry_arc_with_plain_text_context_proof_and_generation(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        budget_quantum: u64,
        generation: GenerationId,
        proof: crate::value::RuntimeDialoguePlainTextContextTemplateProof,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_entry_arc_with_context_proof(
            program,
            entry,
            budget_quantum,
            generation,
            Some(proof),
        )
    }

    fn for_entry_arc_with_context_proof(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        budget_quantum: u64,
        generation: GenerationId,
        proof: Option<crate::value::RuntimeDialoguePlainTextContextTemplateProof>,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_root_arc_with_context_proof(
            program,
            crate::awbc::fiber::AwbcFiberRoot::Entry(entry),
            budget_quantum,
            generation,
            proof,
        )
    }

    /// Starts an entry with the executable and Source already admitted by its
    /// owning product, including any required upper-layer View authority.
    pub fn for_admitted_entry(
        program: AwbcProductProgram,
        entry: AwbcEntryId,
        budget_quantum: u64,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_admitted_root(
            program,
            crate::awbc::fiber::AwbcFiberRoot::Entry(entry),
            budget_quantum,
            generation,
        )
    }

    fn for_root_arc_with_context_proof(
        program: Arc<AwbcProgram>,
        origin: crate::awbc::fiber::AwbcFiberRoot,
        budget_quantum: u64,
        generation: GenerationId,
        proof: Option<crate::value::RuntimeDialoguePlainTextContextTemplateProof>,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let admitted = AwbcProductProgram::admit(
            program,
            AwbcVerifyBudget::default(),
            AwbcVerifyContext {
                require_entrypoint: origin.entry().is_some(),
                ..AwbcVerifyContext::default()
            },
            crate::plan::RuntimeTaskSourceArtifactLimits::default(),
            None,
        )?;
        let admitted = match proof {
            Some(proof) => admitted.with_plain_text_context_template_proof(proof)?,
            None => admitted,
        };
        Self::for_admitted_root(admitted, origin, budget_quantum, generation)
    }

    fn for_admitted_root(
        program: AwbcProductProgram,
        origin: crate::awbc::fiber::AwbcFiberRoot,
        budget_quantum: u64,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let root_startup = match origin.entry() {
            Some(entry) => root::prepare_startup(&program, entry)?,
            None => None,
        };
        let mut fiber = if origin == crate::awbc::fiber::AwbcFiberRoot::Empty {
            if !program.entries.is_empty() {
                return Err(AwbcProductStepBuildError::FiberState {
                    message: "empty fiber origin cannot own a program with entries".to_owned(),
                });
            }
            FiberState {
                presentation_bank: crate::runtime_id::RuntimePresentationBankId::Root,
                instance: crate::runtime_id::RuntimeFiberInstanceId::from_allocated(
                    std::num::NonZeroU64::MIN,
                ),
                next_frame_instance: crate::runtime_id::RuntimeIdCursor::initial(),
                generation: generation.get(),
                root: crate::awbc::fiber::AwbcFiberRoot::Empty,
                cursor: FiberCursor {
                    function: AwbcFunctionId::default(),
                    block: AwbcBlockId::default(),
                    instruction_offset: 0,
                },
                frames: Vec::new(),
                status: FiberStatus::Returned,
                suspension: None,
                terminal: Some(FiberTerminalValue::Returned(None)),
                pending_flow_transfer: None,
                return_summary: None,
                budget: FiberBudget {
                    remaining: budget_quantum,
                    quantum: budget_quantum,
                },
                line_cursor: 0,
                streams: Vec::new(),
            }
        } else {
            let fiber = match origin {
                crate::awbc::fiber::AwbcFiberRoot::Entry(entry)
                | crate::awbc::fiber::AwbcFiberRoot::RootInitializer(entry) => {
                    if root_startup.is_some() {
                        FiberState::for_root_initializer(
                            &program,
                            entry,
                            generation.get(),
                            budget_quantum.max(1),
                        )
                    } else {
                        FiberState::for_entry(
                            &program,
                            entry,
                            generation.get(),
                            budget_quantum.max(1),
                        )
                    }
                }
                crate::awbc::fiber::AwbcFiberRoot::Program(id) => program
                    .pure_program_binding(id)
                    .ok_or(crate::awbc::fiber::FiberStateError::UnknownProgram(id))
                    .and_then(|binding| {
                        FiberState::for_function(
                            &program,
                            origin,
                            binding.function,
                            generation.get(),
                            budget_quantum.max(1),
                        )
                    }),
                crate::awbc::fiber::AwbcFiberRoot::Function(function) => FiberState::for_function(
                    &program,
                    origin,
                    function,
                    generation.get(),
                    budget_quantum.max(1),
                ),
                crate::awbc::fiber::AwbcFiberRoot::Empty => {
                    unreachable!("empty origin is handled above")
                }
                crate::awbc::fiber::AwbcFiberRoot::Task(_) => {
                    return Err(AwbcProductStepBuildError::FiberState {
                        message: "Program task root requires its accepted launch".into(),
                    });
                }
                crate::awbc::fiber::AwbcFiberRoot::RootReducer(_) => {
                    return Err(AwbcProductStepBuildError::FiberState {
                        message: "Root reducer requires its owning executor".into(),
                    });
                }
            };
            fiber.map_err(|error| AwbcProductStepBuildError::FiberState {
                message: error.to_string(),
            })?
        };
        if origin.entry().is_some() && root_startup.is_none() && !fiber.frames.is_empty() {
            fiber
                .bind_flow_parameter_coordinates(&program, Vec::new())
                .map_err(|error| AwbcProductStepBuildError::FiberState {
                    message: error.to_string(),
                })?;
        }
        let mut executor = Self::for_fiber(program, fiber, generation);
        executor.entry_bound = true;
        executor.root = root_startup;
        Ok(executor)
    }

    /// Starts an explicit Flow from this exact executable's semantic inventory.
    /// The complete moved input packet is checked by the owning Product frame
    /// before any instruction runs. No entry or route authority is fabricated.
    pub(crate) fn for_admitted_flow_invocation(
        program: AwbcProductProgram,
        flow: &crate::plan::FlowRuntimeId,
        bindings: impl IntoIterator<Item = RuntimeFlowParameterBinding>,
        budget_quantum: u64,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let function = program.flow_function(flow).ok_or_else(|| {
            AwbcProductStepBuildError::InvalidProgram {
                message: format!("Product AWBC has no Flow `{}`", flow.canonical_label()),
            }
        })?;
        let mut executor = Self::for_admitted_root(
            program,
            crate::awbc::fiber::AwbcFiberRoot::Function(function),
            budget_quantum,
            generation,
        )?;
        executor
            .fiber
            .bind_flow_parameter_coordinates(&executor.program, bindings.into_iter().collect())
            .map_err(|error| AwbcProductStepBuildError::FiberState {
                message: error.to_string(),
            })?;
        Ok(executor)
    }

    pub fn for_function(
        program: AwbcProgram,
        entry: AwbcEntryId,
        function: AwbcFunctionId,
        budget_quantum: u64,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_function_invocation(program, entry, function, [], budget_quantum)
    }

    /// Creates a route-selected product executor and consumes the complete
    /// checked Flow parameter invocation before the first instruction.
    pub fn for_function_invocation(
        program: AwbcProgram,
        entry: AwbcEntryId,
        function: AwbcFunctionId,
        bindings: impl IntoIterator<Item = RuntimeFlowParameterBinding>,
        budget_quantum: u64,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::for_function_invocation_with_generation(
            program,
            entry,
            function,
            bindings,
            budget_quantum,
            GenerationId::new(0),
        )
    }

    pub fn for_function_invocation_with_generation(
        program: AwbcProgram,
        entry: AwbcEntryId,
        function: AwbcFunctionId,
        bindings: impl IntoIterator<Item = RuntimeFlowParameterBinding>,
        budget_quantum: u64,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let program = AwbcProductProgram::admit(
            Arc::new(program),
            AwbcVerifyBudget::default(),
            AwbcVerifyContext::default(),
            crate::plan::RuntimeTaskSourceArtifactLimits::default(),
            None,
        )?;
        Self::for_admitted_function_invocation(
            program,
            entry,
            function,
            bindings,
            budget_quantum,
            generation,
        )
    }

    /// Starts a selected function without decoding or rebinding its Source.
    pub fn for_admitted_function_invocation(
        program: AwbcProductProgram,
        entry: AwbcEntryId,
        function: AwbcFunctionId,
        bindings: impl IntoIterator<Item = RuntimeFlowParameterBinding>,
        budget_quantum: u64,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let mut fiber = FiberState::for_entry_target_function(
            &program,
            entry,
            function,
            generation.get(),
            budget_quantum.max(1),
        )
        .map_err(|error| AwbcProductStepBuildError::FiberState {
            message: error.to_string(),
        })?;
        let bindings = bindings.into_iter().collect::<Vec<_>>();
        fiber
            .bind_flow_parameter_coordinates(&program, bindings)
            .map_err(|error| AwbcProductStepBuildError::FiberState {
                message: error.to_string(),
            })?;
        let mut executor = Self::for_fiber(program, fiber, generation);
        executor.entry_bound = true;
        Ok(executor)
    }

    fn for_fiber(
        program: AwbcProductProgram,
        fiber: FiberState,
        runtime_generation: GenerationId,
    ) -> Self {
        let mut next_fiber_instance = crate::runtime_id::RuntimeIdCursor::initial();
        let main_fiber_instance = next_fiber_instance
            .take_next(crate::runtime_id::RuntimeIdNamespace::FiberInstance)
            .expect("initial Product fiber identity is available");
        debug_assert_eq!(fiber.instance.get(), main_fiber_instance);
        let mut facade_fiber = FlowFiber {
            frame: crate::engine::NativeFlowExecutionFrame {
                program: crate::task::RuntimeProgramOwner::Awbc(program.program_arc()),
                presentation_bank: crate::runtime_id::RuntimePresentationBankId::Root,
                line_cursor: 0,
                pending_ops: VecDeque::new(),
                control_stack: Vec::new(),
                await_observer: None,
                invocation_result: None,
                selected_dialogue_result: None,
                pending_child_line_operation: None,
                lexical_exit: None,
                root_cleanups: Vec::new(),
                env: RuntimeEnv::default(),
                observations: RuntimeObservationState::default(),
                stream_states: BTreeMap::new(),
                status: if matches!(fiber.status, FiberStatus::Returned | FiberStatus::Cancelled) {
                    FlowFiberStatus::Done(FlowExit::Done)
                } else {
                    FlowFiberStatus::Running
                },
            },
            id: FlowFiberId::from_executor_ordinal(0),
            parent: None,
            launch: crate::engine::FlowFiberLaunch::Local,
            persistent_id: crate::runtime_id::RuntimePersistentFiberId::from_allocated(1),
            execution: PRODUCT_EXECUTION_ID,
            owner: FlowFiberOwner::Executor,
        };
        for (index, _) in program.stream_plans.iter().enumerate() {
            let Some(index) = u32::try_from(index).ok() else {
                continue;
            };
            let id = stream_id_for(&program, AwbcStreamPlanId(index));
            facade_fiber
                .frame
                .stream_states
                .insert(id.clone(), StreamRuntimeState::new(id));
        }
        Self {
            program,
            format_context: crate::value::RuntimeFormatContext::default(),
            fiber,
            runtime_generation,
            facade_fiber,
            entry_bound: false,
            dialogues: ProductDialogueStore::default(),
            active_choice: None,
            pending_host_call: None,
            started_tasks: BTreeSet::new(),
            task_publications: BTreeMap::new(),
            need_publications: BTreeMap::new(),
            need_producers: NeedProducerRegistry::default(),
            actions: crate::action::RuntimeActionMailbox::default(),
            presentation: None,
            remaining_new_task_requests: usize::MAX,
            queued_task_events: VecDeque::new(),
            queued_host_call_replies: Vec::new(),
            emitted_content: BTreeSet::new(),
            stream_sequences: BTreeMap::new(),
            child_fibers: VecDeque::new(),
            dialogue_effect_callback_activations: BTreeSet::new(),
            dialogue_occurrences: BTreeMap::new(),
            next_generation: 1,
            next_fiber_instance,
            flow_defer_frontier: crate::scope::RuntimeDeferRegistrationFrontier::initial(),
            next_host_call_sequence: 0,
            next_audio_sequence: 0,
            compact_pure_stats: crate::step::RuntimePureCallStats::default(),
            root: None,
        }
    }

    pub fn program(&self) -> &AwbcProgram {
        &self.program
    }

    /// Borrows the same original resource records used by execution and restore.
    pub fn presentation_frame(
        &self,
        limits: crate::entry::RuntimeSchemaLimits,
    ) -> Result<
        crate::presentation::RuntimePresentationFrame<'_>,
        crate::presentation::RuntimePresentationFrameError,
    > {
        crate::presentation::RuntimePresentationFrame::try_new(self.presentation.as_ref(), limits)
    }

    /// Retains the selected executable type authority across host completion.
    pub fn program_arc(&self) -> Arc<AwbcProgram> {
        self.program.program_arc()
    }

    /// Borrows the complete executable and original Source authority.
    pub const fn admitted_program(&self) -> &AwbcProductProgram {
        &self.program
    }

    pub const fn fiber(&self) -> &FlowFiber {
        &self.facade_fiber
    }

    pub const fn compact_fiber(&self) -> &FiberState {
        &self.fiber
    }

    fn prepare_dialogue_effect_callback(
        &self,
        activation: crate::runtime_id::DialogueActivationId,
        callback: RuntimeCallableValue,
        prepared: crate::awbc::fiber::PreparedCallableCallbackActivation,
        instance: crate::runtime_id::RuntimeFiberInstanceId,
    ) -> ProductChildFiber {
        let fiber = FiberState::for_callable_callback_prepared(
            &self.program,
            callback,
            prepared,
            crate::awbc::fiber::FiberCreationContext::new(
                instance,
                self.runtime_generation.get(),
                self.fiber.budget.quantum.max(1),
                crate::runtime_id::RuntimePresentationBankId::Dialogue { activation },
            ),
        );
        ProductChildFiber {
            owner: ProductChildFiberOwner::Independent,
            fiber,
            runtime_generation: self.runtime_generation,
            pending_host_call: None,
            pending_line_operation: None,
        }
    }

    fn stage_dialogue_effect_callbacks(
        &self,
        batch: &mut ProductLineTaskExecutionBatch,
        transaction: &mut dialogue::ProductDialogueTransaction,
        sites: &[crate::runtime_id::RuntimeDialogueEffectSiteId],
    ) -> Result<(), ProductStepError> {
        let activation = transaction.activation().clone();
        let mut seen = BTreeSet::new();
        let mut next_fiber_instance = batch.next_fiber_instance;
        let mut prepared = Vec::with_capacity(sites.len());
        for site in sites {
            let key = crate::runtime_id::RuntimeDialogueEffectCallbackActivationId::new(
                activation.clone(),
                *site,
            );
            if !seen.insert(*site) || batch.dialogue_effect_callback_activations.contains(&key) {
                return Err(ProductStepError::Input(format!(
                    "dialogue effect callback activation was already reserved: {key:?}"
                )));
            }
            let callback = transaction
                .frame()
                .effect_callbacks
                .get(site)
                .ok_or_else(|| {
                    ProductStepError::Input(format!(
                        "dialogue effect site {site} has no stored callback"
                    ))
                })?;
            let proof =
                crate::awbc::fiber::validate_runtime_callable_activation(&self.program, callback)?;
            let instance = next_fiber_instance
                .take_next(crate::runtime_id::RuntimeIdNamespace::FiberInstance)
                .map(crate::runtime_id::RuntimeFiberInstanceId::from_allocated)?;
            prepared.push((*site, key, proof, instance));
        }
        for (site, key, proof, instance) in prepared {
            if !batch.dialogue_effect_callback_activations.insert(key) {
                unreachable!("callback activation was preflighted")
            }
            let callback = transaction
                .frame_mut()
                .effect_callbacks
                .remove(&site)
                .expect("callback was preflighted in the owning dialogue frame");
            let child =
                self.prepare_dialogue_effect_callback(activation, callback, proof, instance);
            batch.child_fibers.push_back(child);
        }
        batch.next_fiber_instance = next_fiber_instance;
        Ok(())
    }

    fn latch_dialogue_step_input(
        &mut self,
        input: &mut RuntimeStepInput,
    ) -> Result<Vec<crate::line_task::LineRuntimeError>, ProductStepError> {
        let foreground = self
            .dialogue_dispatch()?
            .and_then(dialogue::ProductDialogueDispatch::foreground);
        let diagnostics =
            self.dialogues
                .latch_step_input(&self.program, foreground, input.as_view())?;
        input.dialogue_content_events.clear();
        input.dialogue_advances.clear();
        input.dialogue_input_actions.clear();
        input.line_outcomes.clear();
        self.fiber.advance_duration_wait(&self.program, input.dt)?;
        for child in &mut self.child_fibers {
            child.fiber.advance_duration_wait(&self.program, input.dt)?;
        }
        Ok(diagnostics)
    }

    pub fn step(
        &mut self,
        input: RuntimeStepInput,
        options: RuntimeStepOptions,
    ) -> RuntimeStepResult {
        let mut backend = VmRuntimePureCallBackend::default();
        backend.set_format_context(self.format_context.clone());
        self.step_with_pure_backend(input, options, &mut backend)
    }

    pub fn step_with_pure_backend(
        &mut self,
        mut input: RuntimeStepInput,
        options: RuntimeStepOptions,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> RuntimeStepResult {
        self.remaining_new_task_requests = options.max_new_task_requests;
        let pure_before = pure_backend.stats();
        let local_pure_before = self.compact_pure_stats;
        let mut output = RuntimeStepOutput::default();
        let executed_ops = 0_usize;
        let pending_ops_before = self.pending_ops_len();
        let root_events_in = input.root_events.len();
        let deferred_root_events = std::mem::take(&mut input.deferred_root_events);
        output
            .requests
            .root_events_next_step
            .extend(deferred_root_events);

        let ingress_diagnostics = match self.latch_dialogue_step_input(&mut input) {
            Ok(diagnostics) => diagnostics,
            Err(error) => {
                self.fail_with_error(error, &mut output);
                self.sync_facade();
                let stop_reason = self.stop_reason(options, executed_ops, &output);
                let diagnostics = output.diagnostics.len();
                return self.finish_result(
                    output,
                    stop_reason,
                    RuntimeStepStats {
                        pending_ops_before,
                        pending_ops_after: self.pending_ops_len(),
                        child_fibers: self.child_fibers.len(),
                        pure: pure_backend
                            .stats()
                            .saturating_delta(pure_before)
                            .saturating_add(
                                self.compact_pure_stats.saturating_delta(local_pure_before),
                            ),
                        root_events_in,
                        diagnostics,
                        ..RuntimeStepStats::default()
                    },
                );
            }
        };
        for diagnostic in ingress_diagnostics {
            self.record_error(ProductStepError::Line(diagnostic), &mut output);
        }
        let mut budgets = ProductStepBudgets::for_step(&self.dialogues);

        if !self.run_root_phase(
            std::mem::take(&mut input.root_events),
            &mut output,
            pure_backend,
        ) {
            self.sync_facade();
            let root_transitions = output.root_transitions.len();
            let root_commands = output.root_commands.len();
            let diagnostics = output.diagnostics.len();
            let stop_reason = self.stop_reason(options, executed_ops, &output);
            return self.finish_result(
                output,
                stop_reason,
                RuntimeStepStats {
                    pending_ops_before,
                    pending_ops_after: self.pending_ops_len(),
                    child_fibers: self.child_fibers.len(),
                    pure: pure_backend
                        .stats()
                        .saturating_delta(pure_before)
                        .saturating_add(
                            self.compact_pure_stats.saturating_delta(local_pure_before),
                        ),
                    root_events_in,
                    root_transitions,
                    root_commands,
                    diagnostics,
                    ..RuntimeStepStats::default()
                },
            );
        }
        let mut need_states = normalize_runtime_need_states(std::mem::take(&mut input.need_states));
        let mut need_index = 0;
        while need_index < need_states.len() {
            match need_states[need_index].inspect_host_ready_ownership() {
                Ok(()) => need_index += 1,
                Err(error) => {
                    need_states.remove(need_index);
                    self.fail_with_trap(
                        AwbcTrapCode::HostAbiMismatch,
                        error.to_string(),
                        None,
                        &mut output,
                    );
                }
            }
        }
        let retained_host_replies =
            self.take_queued_host_call_results(&mut input.host_call_results);
        let mut host_result_index = 0;
        let mut seen_host_result_ids = BTreeSet::new();
        while host_result_index < input.host_call_results.len() {
            if !seen_host_result_ids.insert(input.host_call_results[host_result_index].id.clone()) {
                input.host_call_results.remove(host_result_index);
                self.fail_with_trap(
                    AwbcTrapCode::HostAbiMismatch,
                    "step input contains duplicate host-call result identities".to_owned(),
                    None,
                    &mut output,
                );
                continue;
            }
            match input.host_call_results[host_result_index].inspect_host_payload_ownership() {
                Ok(()) => host_result_index += 1,
                Err(error) => {
                    input.host_call_results.remove(host_result_index);
                    self.fail_with_trap(
                        AwbcTrapCode::HostAbiMismatch,
                        error.to_string(),
                        None,
                        &mut output,
                    );
                }
            }
        }
        let task_events = match self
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
        let need_states_in = need_states.len();
        let task_events_in = task_events.len();
        Self::append_task_event_diagnostics(&mut output, &task_events);
        self.latch_task_events(task_events, &mut output);
        let local_work = self.need_producers.has_waiting_timeouts()
            && (!input.host_call_results.is_empty() || self.has_internal_work());
        let timeout_step = match self.need_producers.begin_timeout_step(input.dt, local_work) {
            Ok(step) => Some(step).filter(|step| step.has_deferred_waits()),
            Err(error) => {
                self.fail_with_error(ProductStepError::Internal(error.to_string()), &mut output);
                None
            }
        };
        match self
            .need_producers
            .reensure_pending_tasks(&mut output.requests.tasks)
        {
            Ok(replays) => output.requests.program_task_completions.extend(replays),
            Err(error) => {
                self.fail_with_error(ProductStepError::Internal(error.to_string()), &mut output)
            }
        }
        self.step_stream_plans(&mut output, pure_backend);

        budgets.main = if matches!(
            self.fiber
                .suspension
                .as_ref()
                .map(|suspension| &suspension.reason),
            Some(FiberSuspensionReason::BudgetYield)
        ) {
            if let Err(error) = self.fiber.resume_budget_yield(&self.program) {
                self.fail_with_error(ProductStepError::Internal(error.to_string()), &mut output);
            } else {
                self.fiber.replenish_budget();
            }
            false
        } else {
            self.fiber.status == FiberStatus::Running
        };

        let mut executed_ops = self.run_main_work(
            &mut input,
            &mut need_states,
            &mut output,
            options,
            pure_backend,
            &mut budgets,
        );
        if let Some(timeout_step) = timeout_step {
            if let Err(error) = self.need_producers.finish_timeout_step(timeout_step) {
                self.fail_with_error(ProductStepError::Internal(error.to_string()), &mut output);
            }
            let remaining = options.budget.max_ops.saturating_sub(executed_ops);
            if remaining > 0 && !self.should_return_to_host(options.mode, &output, executed_ops) {
                executed_ops += self.run_main_work(
                    &mut input,
                    &mut need_states,
                    &mut output,
                    RuntimeStepOptions {
                        budget: crate::step::RuntimeStepBudget { max_ops: remaining },
                        ..options
                    },
                    pure_backend,
                    &mut budgets,
                );
            }
        }

        self.retain_unconsumed_host_call_results(retained_host_replies, input.host_call_results);
        for effect in &output.effects.line {
            self.facade_fiber.frame.observations.record_effect(effect);
        }
        self.sync_facade();
        let stop_reason = self.stop_reason(options, executed_ops, &output);
        let stats = RuntimeStepStats {
            executed_ops,
            pending_ops_before,
            pending_ops_after: self.pending_ops_len(),
            child_fibers: self.child_fibers.len(),
            pure: pure_backend
                .stats()
                .saturating_delta(pure_before)
                .saturating_add(self.compact_pure_stats.saturating_delta(local_pure_before)),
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
        self.finish_result(output, stop_reason, stats)
    }

    fn append_task_event_diagnostics(output: &mut RuntimeStepOutput, events: &[TaskEvent]) {
        output.diagnostics.extend(events.iter().map(|event| {
            RuntimeDiagnostic::new(format!(
                "task {} sequence {} delivered",
                event.correlation.task_id, event.cursor.sequence.0
            ))
        }));
    }

    fn run_main_work(
        &mut self,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
        output: &mut RuntimeStepOutput,
        options: RuntimeStepOptions,
        pure_backend: &mut impl RuntimeCallBackend,
        budgets: &mut ProductStepBudgets,
    ) -> usize {
        let mut executed_ops = 0_usize;
        while executed_ops < options.budget.max_ops {
            if !self.prepare_root_reducer(output) || !self.has_attemptable_work() {
                break;
            }
            if self.child_fibers.front().is_some_and(|child| {
                matches!(
                    child.fiber.root,
                    crate::awbc::fiber::AwbcFiberRoot::RootReducer(_)
                )
            }) {
                if !self.step_next_child(output, pure_backend, input, need_states) {
                    break;
                }
                executed_ops = executed_ops.saturating_add(1);
                if self.should_return_to_host(options.mode, output, executed_ops) {
                    break;
                }
                continue;
            }
            let has_dialogue = match self.dialogue_dispatch() {
                Ok(dispatch) => dispatch.is_some(),
                Err(error) => {
                    self.fail_with_error(error.into(), output);
                    break;
                }
            };
            if has_dialogue
                || (self.fiber.status == FiberStatus::Suspended
                    && !self.fiber.has_pending_deferred_cleanup())
            {
                let progress =
                    self.resume_main_suspension(input, need_states, output, pure_backend, budgets);
                executed_ops = executed_ops.saturating_add(progress.executed_ops);
                if !progress.progressed && executed_ops < options.budget.max_ops {
                    if !self.step_next_child(output, pure_backend, input, need_states) {
                        break;
                    }
                    executed_ops = executed_ops.saturating_add(1);
                }
                if self.should_return_to_host(options.mode, output, executed_ops) {
                    break;
                }
                continue;
            }
            if self.fiber.has_pending_deferred_cleanup() {
                if !self.step_next_child(output, pure_backend, input, need_states) {
                    break;
                }
                executed_ops = executed_ops.saturating_add(1);
                if self.should_return_to_host(options.mode, output, executed_ops) {
                    break;
                }
                continue;
            }
            let line_effects_before = output.effects.line.len();
            if self.fiber.status == FiberStatus::Running || self.fiber.has_exit_work() {
                executed_ops = executed_ops.saturating_add(self.step_main_vm(
                    need_states,
                    output,
                    pure_backend,
                    std::mem::take(&mut budgets.main),
                ));
            } else if !self.step_next_child(output, pure_backend, input, need_states) {
                break;
            } else {
                executed_ops = executed_ops.saturating_add(1);
            }
            self.apply_control_effects(output, line_effects_before);
            if self.should_return_to_host(options.mode, output, executed_ops) {
                break;
            }
        }
        executed_ops
    }

    fn finish_result(
        &self,
        output: RuntimeStepOutput,
        stop_reason: RuntimeStepStopReason,
        stats: RuntimeStepStats,
    ) -> RuntimeStepResult {
        RuntimeStepResult {
            output,
            fiber_status: self.effective_status(),
            stop_reason,
            stats,
        }
    }

    fn pending_ops_len(&self) -> usize {
        usize::from(self.fiber.status == FiberStatus::Running)
            .saturating_add(self.child_fibers.len())
    }

    fn vm_execution_context(&self) -> VmExecutionContext {
        VmExecutionContext::for_program(self.program.artifact_fingerprint(), self.program.clone())
            .with_format_context(self.format_context.clone())
    }

    /// Internal continuation is a projection of the admitted frame and child
    /// owners, rather than of the parent's outward Suspended status alone.
    fn has_internal_work(&self) -> bool {
        let dialogue_work = match self.dialogue_dispatch() {
            Ok(Some(dialogue::ProductDialogueDispatch::Start(_))) => true,
            Ok(Some(dialogue::ProductDialogueDispatch::Resume { activation, .. })) => {
                self.dialogues.has_internal_work_for(
                    &activation,
                    self.child_fibers
                        .iter()
                        .any(|child| child.owner.joins_dialogue(&activation)),
                )
            }
            _ => false,
        };
        self.root_has_pending_reduction()
            || (!self.fiber.has_pending_deferred_cleanup()
                && (self.fiber.status == FiberStatus::Running
                    || (self.fiber.status.is_terminal() && self.fiber.has_exit_work())
                    || self.local_need_has_unobserved_publication(&self.fiber)
                    || self.fiber.suspension.as_ref().is_some_and(|suspension| matches!(
                        suspension.reason, FiberSuspensionReason::ActionReceive { payload } if self.actions.has_message(payload)))))
            || dialogue_work
            || self
                .child_fibers
                .iter()
                .any(|child| self.child_has_internal_work(child))
    }

    fn dialogue_activation_budget_exhausted(&self) -> bool {
        self.foreground_dialogue()
            .is_some_and(|activation| self.dialogues.activation_budget_exhausted(&activation))
    }

    fn has_attemptable_work(&self) -> bool {
        match self.fiber.status {
            FiberStatus::Running | FiberStatus::Suspended => true,
            FiberStatus::Returned | FiberStatus::Cancelled => {
                self.fiber.has_exit_work() || !self.child_fibers.is_empty()
            }
            FiberStatus::Trapped => {
                self.fiber.has_exit_work()
                    || self
                        .child_fibers
                        .iter()
                        .any(|child| child.fiber.status == FiberStatus::Running)
            }
        }
    }

    fn step_main_vm(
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
                self.fail_with_error(error.into(), output);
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
            VmStepOptions {
                max_instructions: 1,
            },
            crate::awbc::vm::VmExecutionResources {
                context: Some(&context),
                presentation: Some(&mut self.presentation),
                actions: Some(&mut self.actions),
                registry: None,
                reached_flow_presentation: None,
                line_presentation: None,
                presentation_custody: checkpoint.presentation_custody(),
                instruction: Some(checkpoint.instruction()),
            },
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
                if let Some(prepared) = prepared_defer {
                    if let Some(spawn) = Self::commit_flow_defer_step(
                        &mut self.fiber,
                        prepared,
                        &mut self.flow_defer_frontier,
                    ) {
                        spawn.commit(self, &mut defer_batch);
                    }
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

    fn step_stream_plans(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        let transforms = self
            .program
            .stream_plans
            .iter()
            .map(|stream| stream.transform)
            .collect::<Vec<_>>();
        for transform in transforms {
            self.step_stream_transform(transform, output, pure_backend);
        }
    }

    fn step_stream_transform(
        &mut self,
        transform: AwbcFunctionId,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        let mut fiber = match FiberState::for_function(
            &self.program,
            crate::awbc::fiber::AwbcFiberRoot::Function(transform),
            transform,
            0,
            64,
        ) {
            Ok(fiber) => fiber,
            Err(error) => {
                self.record_error(ProductStepError::Internal(error.to_string()), output);
                return;
            }
        };
        loop {
            let step = {
                let context = self.vm_execution_context();
                let mut host = ProductVmHost {
                    backend: pure_backend,
                    fallback_stats: &mut self.compact_pure_stats,
                    context: &context,
                };
                step_with_host_context(
                    &self.program,
                    &mut fiber,
                    VmStepOptions {
                        max_instructions: 64,
                    },
                    &context,
                    &mut host,
                )
            };
            match step {
                Ok(vm_output) => {
                    self.consume_observations(vm_output.observations, output);
                    match vm_output.exit {
                        VmExit::Running => {}
                        VmExit::TaskReturned => {
                            self.record_error(
                                ProductStepError::Internal(
                                    "stream transform returned through a Program task owner"
                                        .to_owned(),
                                ),
                                output,
                            );
                            return;
                        }
                        VmExit::Returned(_)
                        | VmExit::DialogueResultSelected(_)
                        | VmExit::Cancelled => return,
                        VmExit::Trapped(trap) => {
                            self.record_trap(&trap, output);
                            return;
                        }
                        VmExit::Suspended(reason) => {
                            self.record_error(
                                ProductStepError::Internal(format!(
                                    "stream transform suspended at {reason:?}"
                                )),
                                output,
                            );
                            return;
                        }
                        VmExit::BudgetYield(_) => {
                            self.record_error(
                                ProductStepError::Internal(
                                    "stream transform exhausted compact budget".to_owned(),
                                ),
                                output,
                            );
                            return;
                        }
                    }
                }
                Err(error) => {
                    self.record_error(ProductStepError::Internal(error.to_string()), output);
                    return;
                }
            }
        }
    }

    fn record_return(value: Option<&RuntimeValue>, output: &mut RuntimeStepOutput) {
        match value {
            Some(value) => output.flow_events.push(FlowEvent::Return {
                value: runtime_value_label(value),
            }),
            None => output.flow_events.push(FlowEvent::Done),
        }
    }

    fn commit_deferred_trap(
        &mut self,
        child: &mut ProductChildFiber,
        journal: &mut DeferredChildResumeJournal,
    ) -> Result<Option<VmExit>, crate::awbc::vm::VmError> {
        let Some(trap) = journal.staged_trap.take() else {
            return Ok(None);
        };
        let step = self
            .program
            .trap_fiber(&mut child.fiber, &mut self.presentation, trap)?;
        journal.record_default_drop_policy();
        // The completion owner reports the terminal metadata. The journal
        // retains only its cleanup work, as for the original non-VM failures.
        journal.record_deferred_observations(
            step.observations
                .into_iter()
                .filter(|observation| !matches!(observation, VmObservation::Trap(_))),
        );
        Ok(Some(step.exit))
    }

    fn rollback_selected_child_step(
        &mut self,
        mut child: ProductChildFiber,
        mut checkpoint: ProductExecutionCheckpoint,
        pending_host_call_before: Option<PendingHostCall>,
        mut journal: DeferredChildResumeJournal,
        _need_states: &mut Vec<RuntimeNeedState>,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        if let Err(error) = journal.restore_ready_values(&mut child.fiber) {
            // Keep the live candidate (and any result owner still held in its
            // AwaitMany frame) in the executor if an internal cursor mismatch
            // prevents reconstructing its inbound event. The metadata-only
            // journal entry is intentionally not re-enqueued.
            journal.rollback(self);
            child.pending_host_call = pending_host_call_before;
            self.child_fibers.push_front(child);
            self.fail_with_error(error, output);
            return false;
        }
        journal.rollback(self);
        child.pending_host_call = pending_host_call_before;
        let line_presentation = checkpoint.take_line_presentation();
        let flow_presentation = checkpoint.flow_presentation.take();
        let restore = checkpoint
            .restore(
                &mut child.fiber,
                &mut self.presentation,
                &mut self.actions,
                &self.program,
            )
            .and_then(|()| {
                if let Some((activation, binding)) = line_presentation {
                    self.dialogues
                        .restore_presentation_root(&activation, binding)?;
                }
                if let Some(flow) = flow_presentation {
                    flow.restore(self)?;
                }
                Ok(())
            });
        self.child_fibers.push_front(child);
        if let Err(error) = restore {
            self.fail_with_error(error.into(), output);
            false
        } else {
            true
        }
    }

    fn step_next_child(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
    ) -> bool {
        // Poll each retained owner at most once before yielding. A blocked
        // front rotates through the existing transaction without hiding later
        // runnable work or charging a nonexistent operation. Children appended
        // by a progressing step are scheduled by the next caller-owned turn.
        let candidates = self.child_fibers.len();
        let already_trapped = self.fiber.status == FiberStatus::Trapped;
        let diagnostics_before = output.diagnostics.len();
        for _ in 0..candidates {
            if self.step_front_child(output, pure_backend, input, need_states) {
                return true;
            }
            if output.diagnostics.len() > diagnostics_before
                || (!already_trapped && self.fiber.status == FiberStatus::Trapped)
            {
                return false;
            }
        }
        false
    }

    fn step_front_child(
        &mut self,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
    ) -> bool {
        if let Some(child) = self.child_fibers.front_mut()
            && matches!(
                child.fiber.root,
                crate::awbc::fiber::AwbcFiberRoot::RootReducer(_)
            )
            && matches!(
                child
                    .fiber
                    .suspension
                    .as_ref()
                    .map(|suspension| &suspension.reason),
                Some(FiberSuspensionReason::BudgetYield)
            )
        {
            if let Err(error) = child.fiber.resume_budget_yield(&self.program) {
                self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
                return true;
            }
        }
        let Some(front) = self.child_fibers.front() else {
            return false;
        };
        if front.pending_line_operation.is_some() {
            let child = self
                .child_fibers
                .pop_front()
                .expect("observed pending child");
            return self.step_pending_child_line_operation(child, output);
        }
        if front.fiber.has_pending_deferred_cleanup() {
            let child = self
                .child_fibers
                .pop_front()
                .expect("observed child remains queued");
            self.child_fibers.push_back(child);
            return false;
        }
        let cancel_program_child = front.program_cancellation_requested();
        if cancel_program_child && self.has_program_children(front.fiber.instance) {
            let child = self
                .child_fibers
                .pop_front()
                .expect("observed child remains queued");
            self.child_fibers.push_back(child);
            return false;
        }
        if cancel_program_child && let Some(activation) = front.fiber.dialogue_receiver() {
            let progressed = self.cancel_program_dialogue(activation, output);
            if !progressed {
                let child = self
                    .child_fibers
                    .pop_front()
                    .expect("Program receiver remains queued");
                self.child_fibers.push_back(child);
            }
            return progressed;
        }
        let cancel_child = cancel_program_child
            || (front.fiber.status == FiberStatus::Running
                && matches!(
                    &front.owner,
                    ProductChildFiberOwner::LineTask {
                        policy: LineTaskExitPolicy {
                            cancel: ChildCancelPolicy::CancelAndJoin,
                            ..
                        },
                        phase: ProductLineTaskFiberPhase::Closing,
                        ..
                    }
                ));
        if matches!(
            front.fiber.status,
            FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Trapped
        ) {
            if self.has_program_children(front.fiber.instance) {
                let child = self
                    .child_fibers
                    .pop_front()
                    .expect("observed child remains queued");
                self.child_fibers.push_back(child);
                return false;
            }
            if matches!(front.owner, ProductChildFiberOwner::Program { .. })
                && !front.fiber.has_exit_work()
            {
                let child = self
                    .child_fibers
                    .pop_front()
                    .expect("observed Program child remains queued");
                self.retire_program_child(child, output);
                return true;
            }
        }
        let deferred_owner = matches!(
            &front.owner,
            ProductChildFiberOwner::Deferred { .. }
                | ProductChildFiberOwner::ScopedDeferred { .. }
                | ProductChildFiberOwner::Program { .. }
                | ProductChildFiberOwner::FlowDeferred { .. }
        );
        let line_terminal =
            front.owner.line_activation().is_some() && front.fiber.status.is_terminal();
        if front.fiber.status != FiberStatus::Running
            && !line_terminal
            && !(deferred_owner
                && matches!(
                    front.fiber.status,
                    FiberStatus::Suspended
                        | FiberStatus::Returned
                        | FiberStatus::Cancelled
                        | FiberStatus::Trapped
                ))
        {
            if let Some(child) = self.child_fibers.pop_front() {
                self.child_fibers.push_back(child);
            }
            return false;
        }
        let mut checkpoint = match self.execution_checkpoint(ProductCheckpointTarget::Child(0)) {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                if let crate::awbc::fiber::AwbcFiberRoot::RootReducer(entry) = front.fiber.root {
                    self.child_fibers.pop_front();
                    if let Err(root_error) = self.finish_root_reducer(
                        entry,
                        Err(crate::root::RootCallableEvaluationError::new(
                            error.to_string(),
                        )),
                        output,
                    ) {
                        self.fail_with_error(ProductStepError::Internal(root_error), output);
                    }
                }
                self.fail_with_error(error.into(), output);
                return true;
            }
        };
        let registry_activation = front.owner.line_activation();
        let registry_origin = ProductRegistryOrigin::for_child(&front.owner);
        let mut registry_admission = if registry_origin.is_some()
            && (front.fiber.status == FiberStatus::Suspended
                || crate::awbc::vm::registry_instruction(&self.program, &front.fiber).is_some())
        {
            match self.retained_execution_admission(ProductCheckpointTarget::Child(0)) {
                Ok(admission) => Some(admission),
                Err(error) => {
                    self.fail_with_error(error, output);
                    return true;
                }
            }
        } else {
            None
        };
        let mut pending_registry_mutation = None;
        let pending_host_call_before = front.pending_host_call;
        let mut resume_journal = DeferredChildResumeJournal::capture(self);
        let mut staged_resume_output = RuntimeStepOutput::default();
        let before_flow_owners = if registry_activation.is_none()
            || !matches!(
                front.fiber.suspension.as_ref(),
                Some(crate::awbc::fiber::FiberSuspension {
                    reason: crate::awbc::fiber::FiberSuspensionReason::Dialogue { .. },
                    ..
                })
            ) {
            match self.published_flow_handle_owners(None) {
                Ok(owners) => Some(owners),
                Err(error) => {
                    self.fail_with_error(error, output);
                    return true;
                }
            }
        } else {
            None
        };
        let Some(mut child) = self.child_fibers.pop_front() else {
            return false;
        };
        let owner = child.owner.clone();
        let before_handles: Option<BTreeSet<crate::runtime_id::RuntimeLineHandleToken>> =
            match &owner {
                ProductChildFiberOwner::LineTask { .. }
                | ProductChildFiberOwner::Deferred { .. }
                | ProductChildFiberOwner::ScopedDeferred { .. } => {
                    match line::product_fiber_handle_tokens(
                        self.facade_fiber.execution,
                        &child.fiber,
                    ) {
                        Ok(handles) => Some(
                            handles
                                .into_iter()
                                .filter(|token| Some(*token.activation()) == registry_activation)
                                .collect(),
                        ),
                        Err(error) => {
                            if !self.rollback_selected_child_step(
                                child,
                                checkpoint,
                                pending_host_call_before,
                                resume_journal,
                                need_states,
                                output,
                            ) {
                                return true;
                            }
                            return match &owner {
                                ProductChildFiberOwner::LineTask { tag, .. } => {
                                    self.begin_product_line_task_child_failure(&tag, error, output)
                                }
                                ProductChildFiberOwner::Deferred { .. } => {
                                    self.fail_with_error(error.into(), output);
                                    true
                                }
                                ProductChildFiberOwner::ScopedDeferred { .. } => {
                                    self.fail_with_error(error.into(), output);
                                    true
                                }
                                ProductChildFiberOwner::Independent
                                | ProductChildFiberOwner::Program { .. }
                                | ProductChildFiberOwner::FlowDeferred { .. } => unreachable!(),
                            };
                        }
                    }
                }
                ProductChildFiberOwner::Independent
                | ProductChildFiberOwner::Program { .. }
                | ProductChildFiberOwner::FlowDeferred { .. } => None,
            };
        let mut skip_vm_instruction = false;
        if !cancel_child && child.fiber.status == FiberStatus::Suspended {
            let request_count = output.requests.host_calls.len()
                + output.requests.tasks.len()
                + output.requests.ensure_content.len();
            let resumed = self.resume_deferred_child_suspension(
                &mut child,
                need_states,
                &mut input.host_call_results,
                &mut staged_resume_output,
                &mut resume_journal,
                pure_backend,
            );
            if let Err(error) = &resumed {
                resume_journal.stage_trap(error.trap_code(), error.to_string());
            }
            match resumed {
                _ if resume_journal.has_staged_trap() => {}
                Ok(true)
                    if matches!(
                        child.fiber.status,
                        FiberStatus::Running | FiberStatus::Suspended
                    ) && (resume_journal.has_owner_value_transfer()
                        || resume_journal.has_staged_need_ready()
                        || resume_journal.has_staged_host_call()) =>
                {
                    // Finish this resume as a zero-instruction child step so
                    // line/registry preflight can commit before the next VM
                    // instruction or a staged Need Ready payload transfer.
                    skip_vm_instruction = true;
                }
                Ok(true)
                    if matches!(
                        child.fiber.status,
                        FiberStatus::Cancelled | FiberStatus::Trapped | FiberStatus::Returned
                    ) => {}
                Ok(_) => {
                    self.child_fibers.push_back(child);
                    resume_journal.commit(self, staged_resume_output, output);
                    return output.requests.host_calls.len()
                        + output.requests.tasks.len()
                        + output.requests.ensure_content.len()
                        > request_count;
                }
                Err(_) => unreachable!("deferred resume errors stage a terminal request"),
            }
        }
        if let Err(error) = self.commit_deferred_trap(&mut child, &mut resume_journal) {
            if self.rollback_selected_child_step(
                child,
                checkpoint,
                pending_host_call_before,
                resume_journal,
                need_states,
                output,
            ) {
                self.record_error(ProductStepError::Vm(error), output);
            }
            return false;
        }
        child.fiber.replenish_budget();
        let mut candidate_stats = self.compact_pure_stats;
        let context = self.vm_execution_context();
        let mut host = ProductVmHost {
            backend: pure_backend,
            fallback_stats: &mut candidate_stats,
            context: &context,
        };
        let terminal_unwind = if child.fiber.has_exit_work() {
            match child.fiber.status {
                FiberStatus::Returned => Some(ScopeExit::Completed),
                FiberStatus::Cancelled => Some(ScopeExit::Cancelled),
                FiberStatus::Trapped => Some(ScopeExit::Failed),
                _ => None,
            }
        } else {
            None
        };
        let terminal_exit = (terminal_unwind.is_none()
            && matches!(
                child.fiber.status,
                FiberStatus::Returned | FiberStatus::Cancelled | FiberStatus::Trapped
            ))
        .then(|| crate::awbc::vm::terminal_exit(&mut child.fiber));
        let vm_result = if cancel_child {
            let cancelled = self
                .program
                .cancel_fiber(&mut child.fiber, &mut self.presentation);
            if cancelled.is_ok() {
                child.pending_host_call = None;
                resume_journal.record_drop_policy(crate::effect::RuntimeDropPolicy::Cancel);
            }
            cancelled
        } else if skip_vm_instruction {
            Ok(crate::awbc::vm::VmStepOutput {
                executed: 0,
                exit: VmExit::Running,
                observations: Vec::new(),
            })
        } else {
            terminal_exit.map_or_else(
                || {
                    let mut validate_source;
                    let (registry_access, reached_flow_presentation, line_presentation) =
                        if crate::awbc::vm::uses_presentation_scope(&self.program, &child.fiber) {
                            let parent = ProductRegistryOrigin::presentation_flow(
                                registry_origin,
                                &self.program,
                                &child.fiber,
                                &self.dialogues,
                                &mut self.fiber,
                                &mut self.child_fibers,
                            )?;
                            if let Some(parent) = &parent
                                && crate::awbc::vm::promotes_to_parent_flow(&self.program, &child.fiber)
                            {
                                checkpoint.flow_presentation = Some(
                                    checkpoint::ProductFlowPresentationCheckpoint::capture(parent)?,
                                );
                            }
                            let line = if let Some(activation) = registry_activation
                                && let Some(frame) = self.dialogues.active_frame_for(&activation)
                            {
                                if crate::awbc::vm::presentation_promotion_scope(&self.program, &child.fiber)
                                    == Some(arcweft_interaction_model::presentation::PresentationPromotionScope::Line)
                                {
                                    checkpoint.capture_line_presentation(frame);
                                }
                                Some(self.dialogues.active_presentation_root(&activation)?)
                            } else {
                                None
                            };
                            (None, parent, line)
                        } else if let (Some(origin), Some(admission), Some(scope)) = (
                            registry_origin,
                            registry_admission.as_mut(),
                            crate::awbc::vm::registry_instruction(&self.program, &child.fiber),
                        ) {
                            let dialogues = &self.dialogues;
                            validate_source =
                        |handle: &crate::value::ownership::RuntimeAffineLineHandle| {
                            let activation =
                                registry_activation.ok_or(LineRuntimeError::WrongActivation)?;
                            if handle.token().activation() != &activation
                                || before_handles
                                    .as_ref()
                                    .is_none_or(|handles| !handles.contains(handle.token()))
                            {
                                return Err(LineRuntimeError::WrongOwner);
                            }
                            let tag = match &owner {
                                ProductChildFiberOwner::LineTask { tag, .. } => tag.clone(),
                                ProductChildFiberOwner::Deferred { registration, .. }
                                | ProductChildFiberOwner::ScopedDeferred { registration, .. } => {
                                    LineTaskWorkTag::activation(
                                        activation,
                                        LineTaskWork::Defer(*registration),
                                    )
                                }
                                _ => return Err(LineRuntimeError::WrongOwner),
                            };
                            let line = dialogues
                                .active_line_for(&activation)
                                .ok_or(LineRuntimeError::WrongActivation)?;
                            dialogues.validate_registry_handle(
                                &activation,
                                line.ledger(),
                                handle,
                                &crate::line_task::RuntimeHandleOwnerSlot::ChildScope(tag),
                            )
                        };
                            let missing =
                            crate::effect::RuntimeEffectMaterializeError::RegistryContextRequired;
                            let line = registry_activation
                                .map(|activation| {
                                    dialogues.active_line_for(&activation).ok_or(missing)
                                })
                                .transpose()?;
                            let (owner, rows) = origin.reached_registry(
                                &self.program,
                                &scope,
                                line,
                                dialogues,
                                &self.fiber,
                                self.child_fibers.iter(),
                            )?;
                            (Some(crate::awbc::vm::VmRegistryAccess {
                                owner,
                                rows,
                                admission,
                                validate_source: &mut validate_source,
                                pending: &mut pending_registry_mutation,
                            }), None, None)
                        } else {
                            (None, None, None)
                        };
                    let step = step_with_execution_resources(
                        &self.program,
                        &mut child.fiber,
                        VmStepOptions {
                            max_instructions: 1,
                        },
                        crate::awbc::vm::VmExecutionResources {
                            context: Some(&context),
                            presentation: Some(&mut self.presentation),
                            actions: Some(&mut self.actions),
                            registry: registry_access,
                            reached_flow_presentation,
                            line_presentation,
                            presentation_custody: checkpoint.presentation_custody(),
                            instruction: Some(checkpoint.instruction()),
                        },
                        &mut host,
                    )?;
                    if pending_registry_mutation.is_some()
                        && !step.completed_single_effect_instruction()
                    {
                        return Err(crate::awbc::fiber::FiberStateError::InvalidFrame.into());
                    }
                    Ok(step)
                },
                |exit| {
                    Ok(crate::awbc::vm::VmStepOutput {
                        executed: 0,
                        exit,
                        observations: Vec::new(),
                    })
                },
            )
        };
        let mut vm_output = match vm_result {
            Ok(vm_output) => vm_output,
            Err(error) => {
                let error = ProductStepError::Vm(error);
                if cancel_child
                    || pending_registry_mutation.is_some()
                    || error.is_execution_refusal()
                {
                    if self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        self.record_error(error, output);
                    }
                    return false;
                }
                let message = error.to_string();
                match &owner {
                    ProductChildFiberOwner::LineTask { tag, .. } => {
                        if !self.rollback_selected_child_step(
                            child,
                            checkpoint,
                            pending_host_call_before,
                            resume_journal,
                            need_states,
                            output,
                        ) {
                            return true;
                        }
                        return self.begin_product_line_task_child_failure(
                            &tag,
                            ProductStepError::Internal(message),
                            output,
                        );
                    }
                    ProductChildFiberOwner::Program { .. }
                    | ProductChildFiberOwner::Deferred { .. }
                    | ProductChildFiberOwner::ScopedDeferred { .. }
                    | ProductChildFiberOwner::FlowDeferred { .. } => {
                        let compact = error.retained_limit_trap();
                        child
                            .fiber
                            .mark_trapped(compact.clone().unwrap_or(FiberTrap {
                                code: AwbcTrapCode::InternalInvariant,
                                message: Some(message),
                                source_map: None,
                            }));
                        crate::awbc::vm::VmStepOutput {
                            executed: 0,
                            exit: VmExit::Trapped(compact.unwrap_or_else(|| FiberTrap {
                                code: AwbcTrapCode::InternalInvariant,
                                message: Some("deferred child VM step failed".to_owned()),
                                source_map: None,
                            })),
                            observations: Vec::new(),
                        }
                    }
                    ProductChildFiberOwner::Independent => {
                        if matches!(
                            child.fiber.root,
                            crate::awbc::fiber::AwbcFiberRoot::RootReducer(_)
                        ) {
                            child.fiber.mark_trapped(FiberTrap {
                                code: AwbcTrapCode::InternalInvariant,
                                message: Some(message.clone()),
                                source_map: None,
                            });
                            crate::awbc::vm::VmStepOutput {
                                executed: 0,
                                exit: VmExit::Trapped(FiberTrap {
                                    code: AwbcTrapCode::InternalInvariant,
                                    message: Some(message),
                                    source_map: None,
                                }),
                                observations: Vec::new(),
                            }
                        } else {
                            if !self.rollback_selected_child_step(
                                child,
                                checkpoint,
                                pending_host_call_before,
                                resume_journal,
                                need_states,
                                output,
                            ) {
                                return true;
                            }
                            self.fail_with_error(ProductStepError::Internal(message), output);
                            return true;
                        }
                    }
                }
            }
        };
        if let Some(index) = vm_output
            .observations
            .iter()
            .position(|observation| matches!(observation, VmObservation::ScopedDeferFailure(_)))
        {
            let VmObservation::ScopedDeferFailure(trap) = vm_output.observations.remove(index)
            else {
                unreachable!("selected scoped defer failure observation");
            };
            match self
                .program
                .trap_fiber(&mut child.fiber, &mut self.presentation, trap)
            {
                Ok(failed) => {
                    vm_output.exit = failed.exit;
                    vm_output.observations.extend(failed.observations);
                }
                Err(error) => {
                    if self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        self.record_error(ProductStepError::Vm(error), output);
                    }
                    return false;
                }
            }
        }
        if registry_activation.is_some() {
            // The owner reports the trap after its terminal scope has unwound.
            vm_output
                .observations
                .retain(|observation| !matches!(observation, VmObservation::Trap(_)));
        }
        if !skip_vm_instruction && deferred_owner && child.fiber.status == FiberStatus::Suspended {
            if let Err(error) = self.initialize_deferred_child_suspension(
                &mut child,
                &mut staged_resume_output,
                pure_backend,
                &mut resume_journal,
            ) {
                resume_journal.stage_trap(error.trap_code(), error.to_string());
            }
            match self.commit_deferred_trap(&mut child, &mut resume_journal) {
                Ok(Some(exit)) => vm_output.exit = exit,
                Ok(None) => {}
                Err(error) => {
                    if self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        self.record_error(ProductStepError::Vm(error), output);
                    }
                    return false;
                }
            }
        }
        if let crate::awbc::fiber::AwbcFiberRoot::RootReducer(entry) = child.fiber.root {
            let returned = match &mut vm_output.exit {
                VmExit::Returned(value) => Some(value.take().ok_or_else(|| {
                    crate::root::RootCallableEvaluationError::new("Root reducer returned no value")
                })),
                VmExit::Trapped(trap) => Some(Err(crate::root::RootCallableEvaluationError::new(
                    trap.message
                        .clone()
                        .unwrap_or_else(|| "Root reducer trapped".into()),
                ))),
                VmExit::Running | VmExit::BudgetYield(_) => None,
                _ if matches!(
                    child
                        .fiber
                        .suspension
                        .as_ref()
                        .map(|suspension| &suspension.reason),
                    Some(FiberSuspensionReason::BudgetYield)
                ) =>
                {
                    None
                }
                _ => Some(Err(crate::root::RootCallableEvaluationError::new(
                    "pure Root reducer attempted to suspend",
                ))),
            };
            self.compact_pure_stats = candidate_stats;
            if let Some(returned) = returned {
                if let Err(error) = self.finish_root_reducer(entry, returned, output) {
                    self.fail_with_error(ProductStepError::Internal(error), output);
                }
            } else {
                self.child_fibers.push_front(child);
            }
            return true;
        }
        let program_returned = matches!(&vm_output.exit, VmExit::TaskReturned);
        if let VmExit::DialogueResultSelected(value) = vm_output.exit {
            // VmExit is the first-delivery owner. The child remains the sole
            // live carrier until result-selection admission moves it to the
            // dialogue line transaction below.
            child.fiber.terminal = Some(FiberTerminalValue::DialogueResultSelected(value));
        }
        let (drop_policy, mut observations) =
            match partition_drop_observation(vm_output.observations) {
                Ok(parts) => parts,
                Err(error) => match &owner {
                    ProductChildFiberOwner::LineTask { tag, .. } => {
                        if !self.rollback_selected_child_step(
                            child,
                            checkpoint,
                            pending_host_call_before,
                            resume_journal,
                            need_states,
                            output,
                        ) {
                            return true;
                        }
                        return self.begin_product_line_task_child_failure(
                            &tag,
                            error.into(),
                            output,
                        );
                    }
                    ProductChildFiberOwner::Program { .. }
                    | ProductChildFiberOwner::Deferred { .. }
                    | ProductChildFiberOwner::ScopedDeferred { .. }
                    | ProductChildFiberOwner::FlowDeferred { .. } => {
                        child.fiber.mark_trapped(FiberTrap {
                            code: AwbcTrapCode::InternalInvariant,
                            message: Some(error.to_string()),
                            source_map: None,
                        });
                        (Default::default(), Vec::new())
                    }
                    ProductChildFiberOwner::Independent => {
                        if !self.rollback_selected_child_step(
                            child,
                            checkpoint,
                            pending_host_call_before,
                            resume_journal,
                            need_states,
                            output,
                        ) {
                            return true;
                        }
                        self.fail_with_error(error.into(), output);
                        return true;
                    }
                },
            };
        let mut drop_policy = match resume_journal.merge_drop_authorization(drop_policy) {
            Ok(policy) => policy,
            Err(error) => {
                if !self.rollback_selected_child_step(
                    child,
                    checkpoint,
                    pending_host_call_before,
                    resume_journal,
                    need_states,
                    output,
                ) {
                    return true;
                }
                self.fail_with_error(error, output);
                return true;
            }
        };
        if matches!(&owner, ProductChildFiberOwner::FlowDeferred { .. })
            && let Some((registry_owner, write)) = &pending_registry_mutation
            && let Err(error) = self.reserve_reached_registry_mutation(
                registry_origin.expect("ordinary defer retains its actual parent"),
                *registry_owner,
                None,
                write,
            )
        {
            if self.rollback_selected_child_step(
                child,
                checkpoint,
                pending_host_call_before,
                resume_journal,
                need_states,
                output,
            ) {
                self.record_error(error, output);
            }
            return true;
        }
        if let Some(before_flow_owners) = before_flow_owners.as_ref()
            && !observations.iter().any(|observation| {
                matches!(
                    observation,
                    VmObservation::ScopedDeferRegistration { .. }
                        | VmObservation::ScopedDeferUnwind { .. }
                ) && owner.line_activation().is_some()
            })
        {
            let mut batch = line::empty_activation_batch(self);
            let prepared = match if owner.line_activation().is_none() {
                self.prepare_flow_defer_step(
                    &child.fiber,
                    ProductCheckpointTarget::Detached(&child),
                    &mut observations,
                    &batch,
                )
            } else {
                Ok(None)
            } {
                Ok(prepared) => prepared,
                Err(error) => {
                    if self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        self.record_error(error, output);
                    }
                    return true;
                }
            };
            let custody = (|| {
                let mut after = self.published_flow_handle_owners(Some(&child.fiber))?;
                if let Some(prepared) = &prepared {
                    prepared.project_custody(
                        self.facade_fiber.execution,
                        &child.fiber,
                        &mut after,
                        &mut drop_policy,
                    )?;
                }
                self.dialogues
                    .inspect_parent_fiber_reconciliation(
                        self.facade_fiber.execution,
                        before_flow_owners,
                        &after,
                        &drop_policy.for_tokens(|token| {
                            owner
                                .line_activation()
                                .is_none_or(|activation| token.activation() != &activation)
                        }),
                    )
                    .map_err(ProductStepError::from)
            })();
            let custody = match custody {
                Ok(custody) => custody,
                Err(error) => {
                    if self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        self.record_error(error, output);
                    }
                    return true;
                }
            };
            if let Some(prepared) = prepared {
                if let Some(spawn) = Self::commit_flow_defer_step(
                    &mut child.fiber,
                    prepared,
                    &mut self.flow_defer_frontier,
                ) {
                    spawn.commit(self, &mut batch);
                }
            }
            staged_resume_output.requests.line_commands.extend(
                self.dialogues
                    .commit_parent_fiber_reconciliation(custody)
                    .into_commands(),
            );
            self.commit_line_task_commands(batch, output);
        }
        if matches!(&owner, ProductChildFiberOwner::FlowDeferred { .. }) {
            if let Some((registry_owner, write)) = pending_registry_mutation {
                self.commit_reached_registry_mutation(
                    registry_origin.expect("ordinary defer retains its actual parent"),
                    registry_owner,
                    None,
                    write,
                );
            }
            resume_journal.commit_staged_need_ready(
                &mut self.need_producers,
                need_states,
                &self.program,
                &mut child.fiber,
            );
            resume_journal.commit_staged_host_call(&mut input.host_call_results, &mut child);
            resume_journal.commit(self, staged_resume_output, output);
            self.compact_pure_stats = candidate_stats;
            if child.fiber.status.is_terminal() && !child.fiber.has_exit_work() {
                if let Err(error) = self.finish_flow_defer_child(child) {
                    self.fail_with_error(error, output);
                }
            } else {
                self.child_fibers.push_back(child);
            }
            self.consume_observations(observations, output);
            return true;
        }
        if matches!(&owner, ProductChildFiberOwner::Program { .. }) {
            // Program children use the prepared Ready/Host-result transfer
            // without a dialogue transaction. Commit the payload and resume
            // before retaining the fiber; a cursor alone leaves Await stale.
            resume_journal.commit_staged_need_ready(
                &mut self.need_producers,
                need_states,
                &self.program,
                &mut child.fiber,
            );
            resume_journal.commit_staged_host_call(&mut input.host_call_results, &mut child);
            if program_returned {
                let value = child
                    .fiber
                    .return_summary
                    .clone()
                    .unwrap_or_else(|| crate::value::runtime_value_label(&RuntimeValue::Unit));
                output.flow_events.push(FlowEvent::Return { value });
            }
            resume_journal.commit(self, staged_resume_output, output);
            self.compact_pure_stats = candidate_stats;
            if child.fiber.status.is_terminal() && !child.fiber.has_exit_work() {
                self.retire_program_child(child, output);
            } else {
                self.child_fibers.push_back(child);
            }
            self.consume_observations(observations, output);
            return true;
        }
        if matches!(&owner, ProductChildFiberOwner::Independent) {
            if matches!(
                child.fiber.status,
                FiberStatus::Running | FiberStatus::Suspended
            ) {
                self.child_fibers.push_back(child);
            }
            resume_journal.commit(self, staged_resume_output, output);
            self.compact_pure_stats = candidate_stats;
            self.consume_observations(observations, output);
            return true;
        }
        let (content, tag, policy, phase, deferred) = match owner {
            ProductChildFiberOwner::LineTask {
                content,
                tag,
                policy,
                phase,
            } => (content, tag, policy, phase, None),
            ProductChildFiberOwner::Deferred {
                content,
                activation,
                registration,
                site,
            } => (
                content,
                LineTaskWorkTag::activation(activation.clone(), LineTaskWork::Defer(registration)),
                LineTaskExitPolicy::default(),
                ProductLineTaskFiberPhase::Active,
                Some(ProductDeferredChildKind::LineRoot {
                    activation,
                    registration,
                    site,
                }),
            ),
            ProductChildFiberOwner::ScopedDeferred {
                content,
                activation,
                owner,
                registration,
                site,
            } => (
                content,
                LineTaskWorkTag::activation(activation.clone(), LineTaskWork::Defer(registration)),
                LineTaskExitPolicy::default(),
                ProductLineTaskFiberPhase::Active,
                Some(ProductDeferredChildKind::Scoped {
                    activation,
                    owner,
                    registration,
                    site,
                }),
            ),
            ProductChildFiberOwner::Independent
            | ProductChildFiberOwner::Program { .. }
            | ProductChildFiberOwner::FlowDeferred { .. } => {
                self.fail_with_error(
                    crate::line_task::LineRuntimeError::InvalidActivationOperation.into(),
                    output,
                );
                return true;
            }
        };
        if child.fiber.status == FiberStatus::Suspended && deferred.is_none() {
            if !self.rollback_selected_child_step(
                child,
                checkpoint,
                pending_host_call_before,
                resume_journal,
                need_states,
                output,
            ) {
                return true;
            }
            return self.begin_product_line_task_child_failure(
                &tag,
                ProductStepError::Internal(
                    "AWBC line-task action suspended without an owned resume protocol".to_owned(),
                ),
                output,
            );
        }
        let mut transaction = match self.dialogues.begin_transaction(tag.activation_id()) {
            Ok(transaction) => transaction,
            Err(error) => {
                if !self.rollback_selected_child_step(
                    child,
                    checkpoint,
                    pending_host_call_before,
                    resume_journal,
                    need_states,
                    output,
                ) {
                    return true;
                }
                self.fail_with_error(error.into(), output);
                return true;
            }
        };
        let after_handles =
            match line::product_fiber_handle_tokens(self.facade_fiber.execution, &child.fiber) {
                Ok(handles) => handles
                    .into_iter()
                    .filter(|token| token.activation() == tag.activation_id())
                    .collect(),
                Err(error) => {
                    if !self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        let _ = self.dialogues.restore_transaction(transaction);
                        return true;
                    }
                    return self.begin_product_dialogue_failure(transaction, error, output);
                }
            };
        let Some(before_handles) = before_handles.as_ref() else {
            if !self.rollback_selected_child_step(
                child,
                checkpoint,
                pending_host_call_before,
                resume_journal,
                need_states,
                output,
            ) {
                let _ = self.dialogues.restore_transaction(transaction);
                return true;
            }
            return self.begin_product_dialogue_failure(
                transaction,
                LineRuntimeError::InvalidActivationOperation.into(),
                output,
            );
        };
        let mut scoped_unwind_batch = None;
        let line_operation = observations
            .iter()
            .position(|observation| matches!(observation, VmObservation::LineOperation { .. }));
        let admitted_step = (|| {
            if let Some(index) = line_operation {
                if child.fiber.status != FiberStatus::Running
                    || pending_registry_mutation.is_some()
                    || drop_policy.displaced_tokens().next().is_some()
                    || observations.iter().enumerate().any(|(other, observation)| {
                        other != index && !matches!(observation, VmObservation::Instruction { .. })
                    })
                {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                line::inspect_child_line_operation_operands(
                    &observations[index],
                    before_handles,
                    &after_handles,
                )?;
                return Ok(None);
            }
            if let Some(index) = observations.iter().position(|observation| {
                matches!(
                    observation,
                    VmObservation::ScopedDeferRegistration { .. }
                        | VmObservation::ScopedDeferUnwind { .. }
                )
            }) {
                if observations.iter().enumerate().any(|(other, observation)| {
                    other != index && !matches!(observation, VmObservation::Instruction { .. })
                }) {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                let observation = &observations[index];
                if (child.fiber.status != FiberStatus::Running && terminal_unwind.is_none())
                    || pending_registry_mutation.is_some()
                {
                    return Err(LineRuntimeError::InvalidActivationOperation.into());
                }
                let mut staged = match observation {
                    VmObservation::ScopedDeferRegistration { .. } => {
                        PreparedChildScopedDeferStep::Register(
                            self.inspect_child_scoped_defer_registration(
                                transaction.line(),
                                &tag,
                                &child.fiber,
                                observation,
                                before_handles,
                                &after_handles,
                                &drop_policy,
                            )?,
                        )
                    }
                    VmObservation::ScopedDeferUnwind { cursor, scope } => {
                        if before_handles != &after_handles
                            || drop_policy.displaced_tokens().next().is_some()
                        {
                            return Err(LineRuntimeError::InvalidDeferredTransition.into());
                        }
                        let batch = line::empty_activation_batch(self);
                        let unwind = self.inspect_scoped_defer_unwind(
                            tag.activation_id(),
                            content,
                            transaction.line_mut(),
                            &child.fiber,
                            *cursor,
                            *scope,
                            terminal_unwind.unwrap_or(ScopeExit::Completed),
                            &batch,
                        )?;
                        scoped_unwind_batch = Some(batch);
                        PreparedChildScopedDeferStep::Unwind(unwind)
                    }
                    _ => return Err(LineRuntimeError::InvalidActivationOperation.into()),
                };
                let received = match &mut staged {
                    PreparedChildScopedDeferStep::Register(prepared) => prepared.take_received(),
                    PreparedChildScopedDeferStep::Unwind(prepared) => prepared.take_received(),
                };
                transaction.stage_received_handles(received);
                return Ok(Some((index, staged)));
            }
            let line = transaction.line_mut();
            if let Some((owner, write)) = &pending_registry_mutation {
                self.reserve_reached_registry_mutation(
                    ProductRegistryOrigin::Dialogue(*tag.activation_id()),
                    *owner,
                    Some(line),
                    write,
                )?;
            }
            let change = pending_registry_mutation
                .as_ref()
                .map(|(_, write)| write.line_change())
                .transpose()
                .map_err(crate::awbc::fiber::FiberStateError::Snapshot)?
                .flatten();
            self.dialogues.reconcile_child_registry_step(
                &mut transaction,
                self.facade_fiber.execution,
                &tag,
                before_handles,
                &after_handles,
                &drop_policy,
                change.as_ref(),
            )?;
            Ok::<_, ProductStepError>(None)
        })();
        let scoped_step = match admitted_step {
            Ok(scoped) => scoped,
            Err(error) => {
                if let Some(index) = line_operation {
                    line::restore_owned_vm_observation(
                        &self.program,
                        &mut child.fiber,
                        observations.remove(index),
                    );
                }
                if !self.rollback_selected_child_step(
                    child,
                    checkpoint,
                    pending_host_call_before,
                    resume_journal,
                    need_states,
                    output,
                ) {
                    let _ = self.dialogues.restore_transaction(transaction);
                    return true;
                }
                return self.begin_product_dialogue_failure(transaction, error, output);
            }
        };

        if child.fiber.status == FiberStatus::Running
            || (child.fiber.status == FiberStatus::Suspended && deferred.is_some())
            || (child.fiber.status.is_terminal() && child.fiber.has_exit_work())
        {
            let proof = match self.dialogues.inspect_commit(&transaction) {
                Ok(proof) => proof,
                Err(error) => {
                    if let Some(index) = line_operation {
                        line::restore_owned_vm_observation(
                            &self.program,
                            &mut child.fiber,
                            observations.remove(index),
                        );
                    }
                    if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                        self.fail_with_error(restore_error.into(), output);
                        return true;
                    }
                    if !self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        return true;
                    }
                    self.fail_with_error(error.into(), output);
                    return true;
                }
            };
            if let Some(index) = line_operation
                && let Err(error) = self.execute_child_line_operation(
                    &mut transaction,
                    &mut child,
                    &tag,
                    observations.remove(index),
                )
            {
                if !self.rollback_selected_child_step(
                    child,
                    checkpoint,
                    pending_host_call_before,
                    resume_journal,
                    need_states,
                    output,
                ) {
                    let _ = self.dialogues.restore_transaction(transaction);
                    return true;
                }
                return self.begin_product_dialogue_failure(transaction, error, output);
            }
            resume_journal.commit_staged_need_ready(
                &mut self.need_producers,
                need_states,
                &self.program,
                &mut child.fiber,
            );
            resume_journal.commit_staged_host_call(&mut input.host_call_results, &mut child);
            if let Some((owner, write)) = pending_registry_mutation {
                self.commit_reached_registry_mutation(
                    ProductRegistryOrigin::Dialogue(*tag.activation_id()),
                    owner,
                    Some(transaction.line_mut()),
                    write,
                );
            }
            if let Some((index, scoped_step)) = scoped_step {
                let observation = observations.remove(index);
                match scoped_step {
                    PreparedChildScopedDeferStep::Register(registration) => {
                        registration.commit(transaction.line_mut(), &mut child.fiber, observation);
                    }
                    PreparedChildScopedDeferStep::Unwind(unwind) => {
                        let batch = scoped_unwind_batch
                            .as_mut()
                            .expect("preflight retained the child scoped defer batch");
                        self.commit_scoped_defer_unwind(
                            transaction.line_mut(),
                            &mut child.fiber,
                            batch,
                            unwind,
                        );
                    }
                }
            }
            let receipt = self.dialogues.commit_prepared(transaction, proof);
            self.child_fibers.push_back(child);
            resume_journal.commit(self, staged_resume_output, output);
            self.compact_pure_stats = candidate_stats;
            if let Some(batch) = scoped_unwind_batch {
                self.commit_line_task_commands(batch, output);
            }
            let commands = receipt.into_line().into_commands();
            output.requests.line_commands.extend(commands);
            self.consume_observations(observations, output);
            return true;
        }
        let failed = child.fiber.status == FiberStatus::Trapped;
        let cancelled = child.fiber.status == FiberStatus::Cancelled
            || phase == ProductLineTaskFiberPhase::Closing;
        let mut batch = ProductLineTaskExecutionBatch {
            child_fibers: VecDeque::new(),
            existing_child_actions: BTreeMap::new(),
            line_task_activations: Vec::new(),
            line_task_baseline: None,
            line_task_reserved_runs: Vec::new(),
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
            next_generation: self.next_generation,
            next_fiber_instance: self.next_fiber_instance,
            observations,
            pure_stats: Some(candidate_stats),
        };
        if let Some(deferred_kind) = deferred.clone() {
            let mut scoped_completion = None;
            let failure = match child.fiber.terminal.as_ref() {
                Some(FiberTerminalValue::Trapped(trap)) => Some(trap.clone()),
                Some(FiberTerminalValue::Cancelled) => Some(FiberTrap {
                    code: AwbcTrapCode::InternalInvariant,
                    message: Some("defer child was cancelled".to_owned()),
                    source_map: None,
                }),
                Some(FiberTerminalValue::Returned(_) | FiberTerminalValue::ReturnedTransferred) => {
                    None
                }
                Some(
                    FiberTerminalValue::DialogueResultSelected(_)
                    | FiberTerminalValue::DialogueResultTransferred,
                ) => Some(FiberTrap {
                    code: AwbcTrapCode::InternalInvariant,
                    message: Some("defer child selected a dialogue result".to_owned()),
                    source_map: None,
                }),
                None => Some(FiberTrap {
                    code: AwbcTrapCode::InternalInvariant,
                    message: Some("line-root defer child terminated without a value".to_owned()),
                    source_map: None,
                }),
            };
            match deferred_kind {
                ProductDeferredChildKind::LineRoot {
                    activation: deferred_activation,
                    registration,
                    site,
                } => {
                    if let Err(error) = transaction.line_mut().complete_deferred_child(
                        &deferred_activation,
                        registration,
                        site,
                        &after_handles,
                    ) {
                        if !self.rollback_selected_child_step(
                            child,
                            checkpoint,
                            pending_host_call_before,
                            resume_journal,
                            need_states,
                            output,
                        ) {
                            return true;
                        }
                        return self.begin_product_dialogue_failure(
                            transaction,
                            error.into(),
                            output,
                        );
                    }
                    if let Some(trap) = failure {
                        let reported = trap.clone();
                        let (transaction, batch) = match self.prepare_product_dialogue_abandonment(
                            transaction,
                            AwbcProductDialogueAbandonment::Failed(trap),
                            batch,
                        ) {
                            Ok(prepared) => prepared,
                            Err((transaction, batch, error)) => {
                                self.child_fibers.push_front(child);
                                self.fail_transaction_preflight_preserving_batch(
                                    transaction,
                                    batch,
                                    error,
                                    output,
                                );
                                return true;
                            }
                        };
                        resume_journal
                            .commit_staged_host_call(&mut input.host_call_results, &mut child);
                        resume_journal.commit(self, staged_resume_output, output);
                        self.record_trap(&reported, output);
                        return self.commit_product_dialogue_abandoned_close(
                            transaction,
                            batch,
                            output,
                        );
                    }
                }
                ProductDeferredChildKind::Scoped {
                    activation: deferred_activation,
                    owner,
                    registration,
                    site,
                } => {
                    let inflight = crate::awbc::fiber::FiberDeferredInFlight { registration, site };
                    let parent = transaction
                        .frame()
                        .activation_fiber()
                        .and_then(|fiber| owner.active_scope(fiber))
                        .map(|scope| (ProductScopedDeferParent::Activation, scope))
                        .or_else(|| {
                            self.child_fibers
                                .iter()
                                .find(|child| {
                                    child.fiber.instance == owner.fiber
                                        && child.owner.line_activation()
                                            == Some(deferred_activation)
                                })
                                .and_then(|child| owner.active_scope(&child.fiber))
                                .map(|scope| (ProductScopedDeferParent::Child, scope))
                        });
                    let Some((parent, _)) = parent.filter(|(_, scope)| {
                        scope.defer_exit.is_some() && scope.defer_inflight == Some(inflight)
                    }) else {
                        if !self.rollback_selected_child_step(
                            child,
                            checkpoint,
                            pending_host_call_before,
                            resume_journal,
                            need_states,
                            output,
                        ) {
                            return true;
                        }
                        return self.begin_product_dialogue_failure(
                            transaction,
                            LineRuntimeError::InvalidDeferredTransition.into(),
                            output,
                        );
                    };
                    scoped_completion = Some(PreparedProductScopedDeferCompletion {
                        parent,
                        owner,
                        failure,
                    });
                }
            }
            let prepared = match self.preflight_line_task_commands_with_scoped_defer(
                &mut transaction,
                &batch,
                line::ProductLineTaskCommit::Commands,
                scoped_completion.as_ref().map(|_| line::ScopedDeferFinish {
                    tag: &tag,
                    live: &after_handles,
                }),
            ) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.rollback_line_task_preview(&mut transaction, &mut batch);
                    if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                        self.fail_with_error(restore_error.into(), output);
                        self.child_fibers.append(&mut batch.child_fibers);
                        return true;
                    }
                    if !self.rollback_selected_child_step(
                        child,
                        checkpoint,
                        pending_host_call_before,
                        resume_journal,
                        need_states,
                        output,
                    ) {
                        self.child_fibers.append(&mut batch.child_fibers);
                        return true;
                    }
                    self.child_fibers.append(&mut batch.child_fibers);
                    self.fail_with_error(error, output);
                    return true;
                }
            };
            let proof = match self.dialogues.inspect_commit(&transaction) {
                Ok(proof) => proof,
                Err(error) => {
                    self.rollback_line_task_preview(&mut transaction, &mut batch);
                    if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                        self.fail_with_error(restore_error.into(), output);
                        self.child_fibers.append(&mut batch.child_fibers);
                    } else {
                        if self.rollback_selected_child_step(
                            child,
                            checkpoint,
                            pending_host_call_before,
                            resume_journal,
                            need_states,
                            output,
                        ) {
                            self.child_fibers.append(&mut batch.child_fibers);
                            self.fail_with_error(error.into(), output);
                        } else {
                            self.child_fibers.append(&mut batch.child_fibers);
                        }
                    }
                    return true;
                }
            };
            resume_journal.commit_staged_host_call(&mut input.host_call_results, &mut child);
            if let Some(completion) = scoped_completion {
                let fiber = match completion.parent {
                    ProductScopedDeferParent::Activation => {
                        transaction.frame_mut().activation_fiber_mut()
                    }
                    ProductScopedDeferParent::Child => self
                        .child_fibers
                        .iter_mut()
                        .find(|child| child.fiber.instance == completion.owner.fiber)
                        .map(|child| &mut child.fiber),
                }
                .expect("preflight retained the owning fiber");
                let scope = completion
                    .owner
                    .active_scope_mut(fiber)
                    .expect("preflight retained the exact lexical scope");
                scope.defer_inflight = None;
                if scope.defer_failure.is_none() {
                    scope.defer_failure = completion.failure;
                }
            }
            self.realize_line_task_commands(&mut transaction, &mut batch, prepared);
            let receipt = self.dialogues.commit_prepared(transaction, proof);
            resume_journal.commit(self, staged_resume_output, output);
            self.commit_line_task_commands(batch, output);
            output
                .requests
                .line_commands
                .extend(receipt.into_line().into_commands());
            return true;
        }
        let mut batch = match self.prepare_owned_line_task_completion(
            &mut transaction,
            content,
            tag,
            &mut child.fiber,
            failed,
            cancelled,
            policy.join == ChildJoinPolicy::Join,
            batch,
        ) {
            Ok(batch) => batch,
            Err(error) => {
                self.child_fibers.push_front(child);
                resume_journal.commit(self, staged_resume_output, output);
                return self.begin_product_dialogue_failure(transaction, error, output);
            }
        };
        if let Some(FiberTerminalValue::Trapped(trap)) = child.fiber.terminal.as_ref() {
            let trap = trap.clone();
            resume_journal.commit(self, staged_resume_output, output);
            self.record_trap(&trap, output);
            let (transaction, batch) = match self.prepare_product_dialogue_abandonment(
                transaction,
                AwbcProductDialogueAbandonment::Failed(trap),
                batch,
            ) {
                Ok(prepared) => prepared,
                Err((transaction, batch, error)) => {
                    self.child_fibers.push_front(child);
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        error,
                        output,
                    );
                    return true;
                }
            };
            return self.commit_product_dialogue_abandoned_close(transaction, batch, output);
        }
        let prepared = match self.preflight_line_task_commands(
            &mut transaction,
            &batch,
            line::ProductLineTaskCommit::Commands,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.rollback_line_task_preview(&mut transaction, &mut batch);
                if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                    self.child_fibers.push_front(child);
                    resume_journal.commit(self, staged_resume_output, output);
                    self.fail_with_error(restore_error.into(), output);
                    self.child_fibers.append(&mut batch.child_fibers);
                    return true;
                }
                self.child_fibers.push_front(child);
                resume_journal.commit(self, staged_resume_output, output);
                self.child_fibers.append(&mut batch.child_fibers);
                self.fail_with_error(error, output);
                return true;
            }
        };
        let proof = match self.dialogues.inspect_commit(&transaction) {
            Ok(proof) => proof,
            Err(error) => {
                self.rollback_line_task_preview(&mut transaction, &mut batch);
                if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                    self.child_fibers.push_front(child);
                    resume_journal.commit(self, staged_resume_output, output);
                    self.fail_with_error(restore_error.into(), output);
                    self.child_fibers.append(&mut batch.child_fibers);
                } else {
                    self.child_fibers.push_front(child);
                    resume_journal.commit(self, staged_resume_output, output);
                    self.child_fibers.append(&mut batch.child_fibers);
                    self.fail_with_error(error.into(), output);
                }
                return true;
            }
        };
        self.realize_line_task_commands(&mut transaction, &mut batch, prepared);
        let receipt = self.dialogues.commit_prepared(transaction, proof);
        resume_journal.commit(self, staged_resume_output, output);
        self.commit_line_task_commands(batch, output);
        let commands = receipt.into_line().into_commands();
        output.requests.line_commands.extend(commands);
        true
    }

    fn initialize_suspension(
        &mut self,
        need_states: &mut Vec<RuntimeNeedState>,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        if matches!(
            self.fiber.suspension.as_ref().map(|s| &s.reason),
            Some(FiberSuspensionReason::ProgramFanout(_))
        ) {
            self.fail_with_error(
                ProductStepError::Input(
                    "Product Entry cannot own an internal Program Fanout controller".into(),
                ),
                output,
            );
            return;
        }
        if matches!(
            self.fiber
                .suspension
                .as_ref()
                .map(|suspension| &suspension.reason),
            Some(FiberSuspensionReason::Dialogue { .. })
        ) {
            if let Err(error) = self.start_dialogue(pure_backend) {
                self.fail_with_error(error, output);
            }
            return;
        }
        enum Dispatch {
            Choice(AwbcChoiceId),
            AwaitNeed(
                crate::task::TaskCorrelation,
                AwbcTypeId,
                Option<crate::awbc::schema::AwbcPatternId>,
                Option<crate::awbc::schema::AwbcAwaitObserverResume>,
            ),
            AwaitMany,
            HostCall(AwbcHostCallId),
            Other,
        }
        let Some((declared_resume, dispatch)) = self.fiber.suspension.as_ref().map(|suspension| {
            let dispatch = match &suspension.reason {
                FiberSuspensionReason::Dialogue { .. }
                | FiberSuspensionReason::DialogueActive { .. } => Dispatch::Other,
                FiberSuspensionReason::Choice { choice, .. } => Dispatch::Choice(*choice),
                FiberSuspensionReason::Await {
                    target:
                        FiberAwaitTarget::Need {
                            need, item_type, ..
                        },
                    binding,
                    observer,
                } => Dispatch::AwaitNeed(need.correlation(), *item_type, *binding, *observer),
                FiberSuspensionReason::AwaitMany(_) => Dispatch::AwaitMany,
                FiberSuspensionReason::ProgramFanout(_) => {
                    unreachable!("unowned main Program controller was rejected before dispatch")
                }
                FiberSuspensionReason::HostCall { call, .. } => Dispatch::HostCall(*call),
                FiberSuspensionReason::ActionReceive { .. }
                | FiberSuspensionReason::DurationWait(_)
                | FiberSuspensionReason::BudgetYield => Dispatch::Other,
            };
            (suspension.declared_resume(), dispatch)
        }) else {
            return;
        };
        match dispatch {
            Dispatch::Other => {}
            Dispatch::Choice(choice) => {
                self.present_choice(choice, output, pure_backend);
            }
            Dispatch::AwaitNeed(id, item_type, binding, observer) => {
                let task = self
                    .need_producers
                    .launch_for_correlation(&id)
                    .map(|launch| launch.task().clone());
                output.flow_events.push(FlowEvent::AwaitStarted {
                    need: id.need,
                    task,
                });
                if let Some(resume) = declared_resume {
                    self.resume_need(
                        &id,
                        item_type,
                        binding,
                        observer,
                        resume,
                        need_states,
                        output,
                    );
                }
            }
            Dispatch::AwaitMany => self.fill_await_many(output, pure_backend),
            Dispatch::HostCall(call) => {
                if let Err(error) = self.issue_main_host_call(call, output) {
                    self.fail_with_error(error, output);
                }
            }
        }
    }

    fn resume_main_suspension(
        &mut self,
        input: &mut RuntimeStepInput,
        need_states: &mut Vec<RuntimeNeedState>,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        budgets: &mut ProductStepBudgets,
    ) -> ProductStepProgress {
        if matches!(
            self.fiber.suspension.as_ref().map(|s| &s.reason),
            Some(FiberSuspensionReason::ProgramFanout(_))
        ) {
            self.fail_with_error(
                ProductStepError::Input(
                    "Product Entry cannot own an internal Program Fanout controller".into(),
                ),
                output,
            );
            return false.into();
        }
        enum Dispatch {
            Choice(AwbcChoiceId, AwbcRegisterId),
            AwaitNeed(
                crate::task::TaskCorrelation,
                AwbcTypeId,
                Option<crate::awbc::schema::AwbcPatternId>,
                Option<crate::awbc::schema::AwbcAwaitObserverResume>,
            ),
            AwaitMany,
            HostCall(AwbcHostCallId, Option<AwbcRegisterId>),
            Other,
            BudgetYield,
        }
        loop {
            match self.dialogue_dispatch() {
                Ok(Some(dialogue::ProductDialogueDispatch::Start(receiver))) => {
                    if let Err(error) = self.start_dialogue_for(receiver, pure_backend) {
                        self.fail_dialogue_handoff(receiver, error, output);
                        return false.into();
                    }
                }
                Ok(Some(dialogue::ProductDialogueDispatch::Resume { activation, resume })) => {
                    return self.resume_dialogue(
                        activation,
                        resume,
                        &mut input.host_call_results,
                        output,
                        pure_backend,
                        budgets,
                    );
                }
                Ok(None) => break,
                Err(error) => {
                    self.fail_with_error(error.into(), output);
                    return false.into();
                }
            }
        }
        let Some(suspension) = self.fiber.suspension.as_ref() else {
            return false.into();
        };
        if let FiberSuspensionReason::ActionReceive { payload } = suspension.reason {
            if !self.actions.has_message(payload) {
                return false.into();
            }
            return match self.fiber.resume_action_receive(&self.program) {
                Ok(()) => {
                    self.fiber.replenish_budget();
                    true.into()
                }
                Err(error) => {
                    self.fail_with_error(error.into(), output);
                    false.into()
                }
            };
        }
        let declared_resume = suspension.declared_resume();
        let dispatch = match &suspension.reason {
            FiberSuspensionReason::Choice {
                choice,
                destination,
            } => Dispatch::Choice(*choice, *destination),
            FiberSuspensionReason::Await {
                target:
                    FiberAwaitTarget::Need {
                        need, item_type, ..
                    },
                binding,
                observer,
            } => Dispatch::AwaitNeed(need.correlation(), *item_type, *binding, *observer),
            FiberSuspensionReason::AwaitMany(_) => Dispatch::AwaitMany,
            FiberSuspensionReason::ProgramFanout(_) => {
                unreachable!("unowned main Program controller was rejected before dispatch")
            }
            FiberSuspensionReason::HostCall {
                call, destination, ..
            } => Dispatch::HostCall(*call, *destination),
            FiberSuspensionReason::DurationWait(_)
            | FiberSuspensionReason::ActionReceive { .. }
            | FiberSuspensionReason::Dialogue { .. }
            | FiberSuspensionReason::DialogueActive { .. } => Dispatch::Other,
            FiberSuspensionReason::BudgetYield => Dispatch::BudgetYield,
        };
        let Some(resume) = declared_resume else {
            if matches!(dispatch, Dispatch::BudgetYield | Dispatch::Other) {
                return false.into();
            }
            self.fail_with_error(
                ProductStepError::Internal(
                    "non-budget suspension is missing a declared resume point".to_owned(),
                ),
                output,
            );
            return false.into();
        };
        (match dispatch {
            Dispatch::Other | Dispatch::BudgetYield => false,
            Dispatch::Choice(choice, destination) => {
                self.resume_choice(choice, destination, resume, input, output, pure_backend)
            }
            Dispatch::AwaitNeed(id, item_type, binding, observer) => self.resume_need(
                &id,
                item_type,
                binding,
                observer,
                resume,
                need_states,
                output,
            ),
            Dispatch::AwaitMany => {
                let before_handles = match line::product_fiber_handle_owners(
                    self.facade_fiber.execution,
                    &self.fiber,
                ) {
                    Ok(owners) => owners,
                    Err(error) => {
                        self.fail_with_error(error.into(), output);
                        return false.into();
                    }
                };
                let state = {
                    let Some(suspension) = self.fiber.suspension.as_mut() else {
                        return false.into();
                    };
                    match std::mem::replace(
                        &mut suspension.reason,
                        FiberSuspensionReason::BudgetYield,
                    ) {
                        FiberSuspensionReason::AwaitMany(state) => state,
                        reason => {
                            suspension.reason = reason;
                            return false.into();
                        }
                    }
                };
                self.resume_await_many(state, resume, before_handles, output, pure_backend)
            }
            Dispatch::HostCall(call, destination) => self.resume_host_call(
                call,
                destination,
                resume,
                &mut input.host_call_results,
                output,
            ),
        })
        .into()
    }

    fn materialize_dialogue_effect_callbacks(
        &self,
        content: AwbcContentUnitId,
        effects: Box<[FiberDialogueContentEffectBinding]>,
    ) -> Result<
        BTreeMap<crate::runtime_id::RuntimeDialogueEffectSiteId, RuntimeCallableValue>,
        ProductStepError,
    > {
        let content_unit = self
            .program
            .content_units
            .get(content.index())
            .ok_or_else(|| ProductStepError::Input("dialogue content unit is absent".to_owned()))?;
        let template = self
            .program
            .content_templates
            .iter()
            .find(|template| template.id == content_unit.template)
            .ok_or_else(|| {
                ProductStepError::Input("dialogue content template is absent".to_owned())
            })?;
        if effects.len() != template.effects.len() {
            return Err(ProductStepError::Input(
                "dialogue effect callback rows disagree with the content template".to_owned(),
            ));
        }
        let callbacks = effects
            .into_vec()
            .into_iter()
            .enumerate()
            .map(|(index, binding)| {
                let expected_site =
                    crate::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(index)
                        .ok_or_else(|| {
                            ProductStepError::Input(
                                "dialogue effect site exceeds the runtime identity domain"
                                    .to_owned(),
                            )
                        })?;
                let declared = template.effects.get(index).ok_or_else(|| {
                    ProductStepError::Input("dialogue effect slot is absent".to_owned())
                })?;
                if binding.site != expected_site || binding.site != declared.site {
                    return Err(ProductStepError::Input(
                        "dialogue effect callback site is not canonical".to_owned(),
                    ));
                }
                let state = self
                    .program
                    .callable_states
                    .get(binding.state.index())
                    .ok_or(ProductStepError::Internal(
                        "dialogue effect callback state is absent".to_owned(),
                    ))?;
                if state.parameters.len() != 0
                    || !matches!(
                        state.attached,
                        crate::plan::RuntimeCallableAttachedContract::None
                    )
                    || state.retained.len() != declared.capture_types.len()
                    || binding.captures.len() != declared.capture_types.len()
                    || state
                        .retained
                        .iter()
                        .zip(&declared.capture_types)
                        .enumerate()
                        .any(|(position, (retained, expected))| {
                            retained.ty != *expected
                                || retained.role
                                    != (crate::plan::RuntimeCallableRetainedRole::Capture {
                                        position: u32::try_from(position).unwrap_or(u32::MAX),
                                    })
                        })
                {
                    return Err(ProductStepError::Input(
                        "dialogue effect callback ABI disagrees with its manifest".to_owned(),
                    ));
                }
                if binding
                    .captures
                    .iter()
                    .zip(&declared.capture_types)
                    .any(|(value, expected)| {
                        !runtime_value_matches_type(&self.program, value, *expected, 0)
                    })
                {
                    return Err(ProductStepError::Type(
                        "dialogue effect capture value has the wrong runtime type".to_owned(),
                    ));
                }
                let callback = RuntimeCallableValue::try_new(
                    crate::task::RuntimeProgramOwner::Awbc(self.program_arc()),
                    binding.state,
                    binding.captures.into_vec(),
                )
                .map_err(|error| ProductStepError::Internal(error.to_string()))?;
                crate::awbc::fiber::validate_runtime_callable_activation(&self.program, &callback)
                    .map_err(|error| ProductStepError::Internal(error.to_string()))?;
                Ok((binding.site, callback))
            })
            .collect::<Result<Vec<_>, ProductStepError>>()?;
        Ok(callbacks.into_iter().collect())
    }

    fn start_dialogue(
        &mut self,
        backend: &mut impl RuntimeCallBackend,
    ) -> Result<DialogueActivationId, ProductStepError> {
        self.start_dialogue_for(
            dialogue::ProductDialogueReceiver::Fiber(self.fiber.instance),
            backend,
        )
    }

    fn start_dialogue_for(
        &mut self,
        receiver: dialogue::ProductDialogueReceiver,
        backend: &mut impl RuntimeCallBackend,
    ) -> Result<DialogueActivationId, ProductStepError> {
        let invalid = crate::awbc::fiber::FiberStateError::InvalidFrame;
        let fiber = self
            .dialogue_receiver_fiber(receiver)
            .ok_or(invalid.clone())?;
        if !matches!(
            fiber
                .suspension
                .as_ref()
                .map(|suspension| &suspension.reason),
            Some(FiberSuspensionReason::Dialogue { .. })
        ) {
            return Err(invalid.into());
        }
        let next_line_cursor = fiber
            .line_cursor
            .checked_add(1)
            .ok_or(ProductStepError::DialogueLineCursorOverflow)?;
        let owner = RuntimePersistentFiberId::from_allocated(fiber.instance.get().get());
        let quantum = fiber.budget.quantum.max(1);
        if receiver.parent_activation().is_some() {
            self.dialogues.preflight_nested_start()?;
            self.dialogues.preflight_receiver_edit(receiver)?;
        }
        let checkpoint = checkpoint::ProductSessionCheckpoint::capture(self)?;
        let before = self.published_flow_handle_owners(None)?;
        let started = (|| {
            let mut parent = receiver
                .parent_activation()
                .map(|id| self.dialogues.begin_transaction(&id))
                .transpose()?;
            let suspension = match receiver {
                dialogue::ProductDialogueReceiver::Fiber(_)
                | dialogue::ProductDialogueReceiver::LineChild { .. } => receiver
                    .flow_fiber_mut(&mut self.fiber, &mut self.child_fibers)
                    .ok_or(invalid.clone())?
                    .suspension
                    .take(),
                dialogue::ProductDialogueReceiver::Activation(_) => parent
                    .as_mut()
                    .expect("activation receiver retains its parent transaction")
                    .frame_mut()
                    .receiving_fiber_mut()
                    .ok_or(invalid.clone())?
                    .suspension
                    .take(),
            }
            .expect("the original pending packet was admitted before withdrawal");
            let activation = self.present_dialogue(
                owner,
                quantum,
                parent.as_ref(),
                receiver,
                suspension.reason,
                backend,
            )?;
            let fiber = match receiver {
                dialogue::ProductDialogueReceiver::Fiber(_)
                | dialogue::ProductDialogueReceiver::LineChild { .. } => receiver
                    .flow_fiber_mut(&mut self.fiber, &mut self.child_fibers)
                    .expect("admitted ordinary dialogue receiver"),
                dialogue::ProductDialogueReceiver::Activation(_) => parent
                    .as_mut()
                    .expect("activation receiver retains its parent transaction")
                    .frame_mut()
                    .receiving_fiber_mut()
                    .expect("admitted dialogue receiver"),
            };
            fiber.line_cursor = next_line_cursor;
            fiber.suspension = Some(crate::awbc::fiber::FiberSuspension {
                resume: suspension.resume,
                reason: FiberSuspensionReason::DialogueActive { activation },
            });
            if let Some(parent) = parent {
                self.dialogues.commit_receiver(parent);
            }
            let after = self.published_flow_handle_owners(None)?;
            self.dialogues.reconcile_parent_fiber(
                self.facade_fiber.execution,
                &before,
                &after,
                &Default::default(),
            )?;
            Ok(activation)
        })();
        if started.is_err() {
            checkpoint.restore(self)?;
        }
        started
    }

    fn fail_dialogue_handoff(
        &mut self,
        receiver: dialogue::ProductDialogueReceiver,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) {
        match receiver {
            dialogue::ProductDialogueReceiver::Fiber(instance)
                if instance == self.fiber.instance =>
            {
                self.fail_with_error(error, output)
            }
            dialogue::ProductDialogueReceiver::Fiber(_)
            | dialogue::ProductDialogueReceiver::LineChild { .. }
                if error.is_execution_refusal() =>
            {
                self.record_error(error, output);
            }
            dialogue::ProductDialogueReceiver::Fiber(_)
            | dialogue::ProductDialogueReceiver::LineChild { .. } => {
                self.fail_flow_dialogue_receiver(receiver, error, output);
            }
            dialogue::ProductDialogueReceiver::Activation(_) if error.is_execution_refusal() => {
                self.record_error(error, output);
            }
            dialogue::ProductDialogueReceiver::Activation(id) => {
                match self.dialogues.begin_transaction(&id) {
                    Ok(parent) => {
                        self.begin_product_dialogue_failure(parent, error, output);
                    }
                    Err(error) => self.record_error(error.into(), output),
                }
            }
        }
    }

    fn present_dialogue(
        &mut self,
        owner: RuntimePersistentFiberId,
        quantum: u64,
        parent: Option<&dialogue::ProductDialogueTransaction>,
        receiver: dialogue::ProductDialogueReceiver,
        packet: FiberSuspensionReason,
        backend: &mut impl RuntimeCallBackend,
    ) -> Result<DialogueActivationId, ProductStepError> {
        let FiberSuspensionReason::Dialogue {
            target,
            target_type,
            content,
            values,
            effects,
            line_task_captures,
            result,
        } = packet
        else {
            unreachable!("the admitted suspension owns one pending Dialogue packet")
        };
        let captures = line_task_captures;
        let effect_callbacks = match self.materialize_dialogue_effect_callbacks(content, effects) {
            Ok(callbacks) => callbacks,
            Err(error) => return Err(error),
        };
        let line = self.content_public_id(content);
        let line_id = match line_id_from_awbc_public_id(&line) {
            Ok(line_id) => line_id,
            Err(error) => return Err(error),
        };
        let content_unit = self
            .program
            .content_units
            .get(content.index())
            .ok_or_else(|| {
                ProductStepError::Internal("dialogue content unit is absent".to_owned())
            })?;
        let application = crate::plan::RuntimeDialogueContentApplicationKey::new(
            line_id.clone(),
            content_unit.template,
        );
        let voice = backend
            .resolve_dialogue_voice(
                &crate::task::RuntimeProgramOwner::Awbc(self.program_arc()),
                &application,
                &target,
            )
            .map_err(|error| ProductStepError::Host(error.to_string()))?
            .map_or(
                crate::presentation::RuntimeDialogueVoiceState::Absent,
                crate::presentation::RuntimeDialogueVoiceState::Lazy,
            );
        let (activation, occurrence_key, next_occurrence) =
            match self.prepare_dialogue_activation(owner, content) {
                Ok(prepared) => prepared,
                Err(error) => return Err(error),
            };
        let Some(group_id) = self.dialogue_group(content) else {
            return Err(crate::line_task::LineRuntimeError::MissingTaskGroup.into());
        };
        let Some(group) = self.program.line_task_groups.get(group_id.index()) else {
            return Err(crate::line_task::LineRuntimeError::UnknownTaskGroup.into());
        };
        if group.result_type != result.ty {
            return Err(crate::line_task::LineRuntimeError::DialogueResultTypeMismatch.into());
        }
        let Some(next_generation) = self.next_generation.checked_add(1) else {
            return Err(ProductStepError::ChildGenerationOverflow);
        };
        let mut next_fiber_instance = self.next_fiber_instance;
        let activation_fiber_instance = match next_fiber_instance
            .take_next(crate::runtime_id::RuntimeIdNamespace::FiberInstance)
        {
            Ok(instance) => crate::runtime_id::RuntimeFiberInstanceId::from_allocated(instance),
            Err(error) => return Err(error.into()),
        };
        let inputs = crate::awbc::fiber::validate_function_argument_values(
            &self.program,
            group.activation,
            &captures,
        )?;
        let activation_fiber = inputs
            .prepare_fiber(
                &self.program,
                crate::awbc::fiber::AwbcFiberRoot::Function(group.activation),
                crate::awbc::fiber::FiberCreationContext::new(
                    activation_fiber_instance,
                    self.next_generation,
                    quantum,
                    crate::runtime_id::RuntimePresentationBankId::Dialogue { activation },
                ),
            )
            .commit(captures.into_vec());
        let active = ActiveDialogue {
            presentation_root: None,
            activation,
            content,
            target,
            target_type,
            line: line_id,
            task_inputs: Box::default(),
            values,
            effect_callbacks,
            voice,
            result,
            phase: ProductDialoguePhase::Activating {
                fiber: activation_fiber,
                pending: None,
            },
            elapsed_nanos: 0,
            pending_content_events: Vec::new(),
            pending_input_actions: Vec::new(),
            pending_advance: false,
            pending_line_outcomes: Vec::new(),
            pending_activation_host_call: None,
        };
        match parent {
            Some(parent) => self.dialogues.begin_nested(parent, receiver, active)?,
            None => self.dialogues.begin(active)?,
        }
        self.dialogue_occurrences
            .insert(occurrence_key, next_occurrence);
        self.next_generation = next_generation;
        self.next_fiber_instance = next_fiber_instance;
        Ok(activation)
    }

    // Keep publication's temporary state off the stack while the VM advances the activation.
    fn finish_dialogue_activation(
        &mut self,
        mut transaction: dialogue::ProductDialogueTransaction,
        content: AwbcContentUnitId,
        progress: line::ProductActivationProgress,
        host_call_results: &mut Vec<crate::step::RuntimeHostCallResult>,
        output: &mut RuntimeStepOutput,
    ) -> ProductStepProgress {
        if let Some(trap) = progress.trap {
            let error = ProductStepError::ActivationTrap(trap);
            return match progress.execution {
                Some(batch) => self.begin_product_dialogue_failure_with_batch(
                    transaction,
                    error,
                    batch,
                    output,
                ),
                None => self.begin_product_dialogue_failure(transaction, error, output),
            }
            .into();
        }
        let candidate_pure_stats = progress.pure_stats;
        let host_result_take = progress.host_result_take;
        let command_batch_result = match progress.execution {
            Some(batch) => Ok(batch),
            None => self.prepare_line_task_commands(&mut transaction, progress.reducer),
        };
        let command_batch = match command_batch_result {
            Ok(batch) => batch,
            Err(error) => {
                return self
                    .begin_product_dialogue_failure(transaction, error, output)
                    .into();
            }
        };
        let mut command_batch = command_batch;
        let prepared = match self.preflight_line_task_commands(
            &mut transaction,
            &command_batch,
            line::ProductLineTaskCommit::Commands,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                return self
                    .begin_product_dialogue_failure_with_batch(
                        transaction,
                        error,
                        command_batch,
                        output,
                    )
                    .into();
            }
        };
        let proof = match self.dialogues.inspect_commit(&transaction) {
            Ok(proof) => proof,
            Err(error) => {
                self.rollback_line_task_preview(&mut transaction, &mut command_batch);
                if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                    self.child_fibers.append(&mut command_batch.child_fibers);
                    self.fail_with_error(restore_error.into(), output);
                } else {
                    self.child_fibers.append(&mut command_batch.child_fibers);
                    self.fail_with_error(error.into(), output);
                }
                return true.into();
            }
        };
        let host_request = match progress
            .host_call
            .map(|call| self.commit_activation_host_call(&mut transaction, call))
            .transpose()
        {
            Ok(request) => request,
            Err(error) => {
                return self
                    .begin_product_dialogue_failure_with_batch(
                        transaction,
                        error,
                        command_batch,
                        output,
                    )
                    .into();
            }
        };
        if let Some(ticket) = host_result_take {
            self.commit_activation_host_result(&mut transaction, host_call_results, ticket);
        }
        self.realize_line_task_commands(&mut transaction, &mut command_batch, prepared);
        let receipt = self.dialogues.commit_prepared(transaction, proof);
        if let Some(stats) = candidate_pure_stats {
            self.compact_pure_stats = stats;
        }
        self.commit_line_task_commands(command_batch, output);
        output.requests.host_calls.extend(host_request);
        let commands = receipt.into_line().into_commands();
        output.requests.line_commands.extend(commands);
        if let Some(event) = progress.presented {
            self.emitted_content.insert(content);
            output.flow_events.push(event);
        }
        ProductStepProgress {
            progressed: progress.progressed,
            executed_ops: progress.executed_ops,
        }
    }

    fn resume_dialogue(
        &mut self,
        activation: DialogueActivationId,
        resume: AwbcResumePointId,
        host_call_results: &mut Vec<crate::step::RuntimeHostCallResult>,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
        budgets: &mut ProductStepBudgets,
    ) -> ProductStepProgress {
        let Some(active) = self.dialogues.active_frame_for(&activation) else {
            self.fail_with_error(
                crate::awbc::fiber::FiberStateError::InvalidDialogueReceiver { activation }.into(),
                output,
            );
            return false.into();
        };
        let content = active.content;
        let publication_checkpoint = if matches!(
            active.phase,
            ProductDialoguePhase::Reducing { .. } | ProductDialoguePhase::Publishing { .. }
        ) {
            match checkpoint::ProductSessionCheckpoint::capture(self) {
                Ok(checkpoint) => Some(checkpoint),
                Err(error) => {
                    self.record_error(error, output);
                    return false.into();
                }
            }
        } else {
            None
        };
        let Ok(mut transaction) = self.dialogues.begin_transaction(&activation) else {
            return false.into();
        };
        let activation = transaction.activation().clone();
        if matches!(transaction.frame().phase, ProductDialoguePhase::Closing(_)) {
            return self
                .resume_product_dialogue_abandoned_close(transaction, output)
                .into();
        }
        if let Some(child) = self.child_fibers.iter().find(|child| {
            child.program_cancellation_requested()
                && child.fiber.dialogue_receiver() == Some(activation)
        }) {
            if self.has_program_children(child.fiber.instance) {
                self.dialogues
                    .restore_transaction(transaction)
                    .expect("unchanged dialogue transaction has its original owner");
                return false.into();
            }
            return self
                .begin_product_dialogue_cancellation(transaction, output)
                .into();
        }
        if matches!(
            transaction.frame().phase,
            ProductDialoguePhase::Activating { .. }
        ) {
            let progress = match self.step_dialogue_activation_with_host_results(
                &mut transaction,
                host_call_results,
                pure_backend,
                budgets,
            ) {
                Ok(progress) => progress,
                Err(error) if error.is_execution_refusal() => {
                    if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                        self.fail_with_error(restore_error.into(), output);
                    } else {
                        self.record_error(error, output);
                    }
                    return false.into();
                }
                Err(error) => {
                    return self
                        .begin_product_dialogue_failure(transaction, error, output)
                        .into();
                }
            };
            return self.finish_dialogue_activation(
                transaction,
                content,
                progress,
                host_call_results,
                output,
            );
        }
        let outcomes = self.take_activation_line_outcomes(transaction.frame_mut());
        let (frame, line) = transaction.parts_mut();
        match line.accept_runtime_outcomes_with_voice(&mut frame.voice, &outcomes) {
            Ok(diagnostics) if diagnostics.is_empty() => {}
            Ok(mut diagnostics) => {
                let error = diagnostics.remove(0);
                return self
                    .begin_product_dialogue_failure(transaction, error.into(), output)
                    .into();
            }
            Err(error) => {
                return self
                    .begin_product_dialogue_failure(transaction, error.into(), output)
                    .into();
            }
        }
        line::settle_scoped_defer_releases(&mut transaction, &mut self.child_fibers);
        let elapsed = LogicalDuration::from_nanos(transaction.frame().elapsed_nanos);
        let (content, content_events, input_actions, advance) = {
            let active = transaction.frame_mut();
            (
                active.content,
                std::mem::take(&mut active.pending_content_events),
                std::mem::take(&mut active.pending_input_actions),
                std::mem::take(&mut active.pending_advance),
            )
        };
        let Some(content_unit) = self.program.content_units.get(content.index()).cloned() else {
            return self
                .begin_product_dialogue_failure(
                    transaction,
                    ProductStepError::Internal(
                        "active dialogue references an absent AWBC content unit".to_owned(),
                    ),
                    output,
                )
                .into();
        };
        let (frame, line) = transaction.parts_mut();
        let accepted_content = match frame.line_task_mut() {
            Some(line_task) => {
                if let Err(error) = line.advance_schedules(elapsed, line_task) {
                    return self
                        .begin_product_dialogue_failure(transaction, error.into(), output)
                        .into();
                }
                line_task.accept_content_event_kinds(&content_events, |event| match event {
                    crate::step::RuntimeDialogueContentEventKind::Mark(mark) => content_unit
                        .marks
                        .get(mark.index())
                        .is_some_and(|row| row.id == mark),
                    crate::step::RuntimeDialogueContentEventKind::Effect(effect) => {
                        effect.get().get() <= content_unit.effect_site_count
                    }
                })
            }
            None if content_events.is_empty() => Ok(AcceptedLineTaskContentEvents::default()),
            None => Err(
                crate::line_task::LineRuntimeError::ContentEventOutsideLiveLineTask {
                    event: content_events[0],
                },
            ),
        };
        let accepted_content = match accepted_content {
            Ok(events) => events,
            Err(error) => {
                return self
                    .begin_product_dialogue_failure(
                        transaction,
                        ProductStepError::Input(error.to_string()),
                        output,
                    )
                    .into();
            }
        };
        let callback_sites = content_events
            .iter()
            .filter_map(|event| match event {
                crate::step::RuntimeDialogueContentEventKind::Mark(_) => None,
                crate::step::RuntimeDialogueContentEventKind::Effect(site) => Some(*site),
            })
            .collect::<Vec<_>>();
        let accepted_input_actions = match transaction.frame_mut().line_task_mut() {
            Some(line_task) => match line_task.accept_input_action_events(&input_actions) {
                Ok(actions) => actions,
                Err(error) => {
                    return self
                        .begin_product_dialogue_failure(transaction, error.into(), output)
                        .into();
                }
            },
            None => Vec::new(),
        };
        let ready = accepted_content
            .ready()
            .with_input_actions(&accepted_input_actions);
        let mut reducer_activation =
            match self.progress_line_task(transaction.frame_mut(), &accepted_content) {
                Ok(activation) => activation,
                Err(error) => {
                    return self
                        .begin_product_dialogue_failure(transaction, error, output)
                        .into();
                }
            };
        let (cancel_trigger, cancel_activation) =
            match self.cancel_line_task(transaction.frame_mut(), ready) {
                Ok(result) => result,
                Err(error) => {
                    return self
                        .begin_product_dialogue_failure(transaction, error, output)
                        .into();
                }
            };
        reducer_activation.append(cancel_activation);
        if advance {
            let finish_activation = match self.finish_line_task(transaction.frame_mut()) {
                Ok(activation) => activation,
                Err(error) => {
                    return self
                        .begin_product_dialogue_failure(transaction, error, output)
                        .into();
                }
            };
            reducer_activation.append(finish_activation);
        }
        let mut command_batch =
            match self.prepare_line_task_commands(&mut transaction, reducer_activation) {
                Ok(batch) => batch,
                Err(error) => {
                    return self
                        .begin_product_dialogue_failure(transaction, error, output)
                        .into();
                }
            };
        if let Err(error) = self.stage_dialogue_effect_callbacks(
            &mut command_batch,
            &mut transaction,
            &callback_sites,
        ) {
            return self
                .begin_product_dialogue_failure_with_batch(
                    transaction,
                    error,
                    command_batch,
                    output,
                )
                .into();
        }
        if transaction
            .frame()
            .line_task()
            .is_some_and(LineTaskLiveState::is_closed)
        {
            let exit = self
                .closed_line_task_exit(transaction.frame())
                .ok_or_else(|| {
                    ProductStepError::Internal(
                        "closed line-task frame has no fixed scope exit".to_owned(),
                    )
                });
            let exit = match exit {
                Ok(exit) => exit,
                Err(error) => {
                    return self
                        .begin_product_dialogue_failure_with_batch(
                            transaction,
                            error,
                            command_batch,
                            output,
                        )
                        .into();
                }
            };
            if let Err(error) =
                self.prepare_next_deferred_child(&mut transaction, exit, &mut command_batch)
            {
                return self
                    .begin_product_dialogue_failure_with_batch(
                        transaction,
                        error,
                        command_batch,
                        output,
                    )
                    .into();
            }
            if transaction.line().deferred_inflight().is_some() {
                let Some((registration, site)) = transaction.line().deferred_inflight() else {
                    unreachable!("checked in-flight deferred registration")
                };
                let child_is_present = command_batch
                    .child_fibers
                    .iter()
                    .chain(&self.child_fibers)
                    .any(|child| {
                        matches!(
                            &child.owner,
                            ProductChildFiberOwner::Deferred {
                                activation: child_activation,
                                registration: child_registration,
                                site: child_site,
                                ..
                            } if child_activation == &activation
                                && *child_registration == registration
                                && *child_site == site
                        )
                    });
                if !child_is_present {
                    return self
                        .begin_product_dialogue_failure_with_batch(
                            transaction,
                            ProductStepError::Internal(
                                "inflight line-root defer has no executor child".to_owned(),
                            ),
                            command_batch,
                            output,
                        )
                        .into();
                }
            }
            if transaction.line().deferred_inflight().is_some()
                || !transaction.line().deferred_registrations().is_empty()
            {
                let progressed = transaction.line().deferred_inflight().is_none();
                let prepared = match self.preflight_line_task_commands(
                    &mut transaction,
                    &command_batch,
                    line::ProductLineTaskCommit::Commands,
                ) {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        return self
                            .begin_product_dialogue_failure_with_batch(
                                transaction,
                                error,
                                command_batch,
                                output,
                            )
                            .into();
                    }
                };
                let proof = match self.dialogues.inspect_commit(&transaction) {
                    Ok(proof) => proof,
                    Err(error) => {
                        self.rollback_line_task_preview(&mut transaction, &mut command_batch);
                        if let Err(restore_error) = self.dialogues.restore_transaction(transaction)
                        {
                            self.child_fibers.append(&mut command_batch.child_fibers);
                            self.fail_with_error(restore_error.into(), output);
                        } else {
                            self.child_fibers.append(&mut command_batch.child_fibers);
                            self.fail_with_error(error.into(), output);
                        }
                        return true.into();
                    }
                };
                self.realize_line_task_commands(&mut transaction, &mut command_batch, prepared);
                let receipt = self.dialogues.commit_prepared(transaction, proof);
                self.commit_line_task_commands(command_batch, output);
                output
                    .requests
                    .line_commands
                    .extend(receipt.into_line().into_commands());
                return progressed.into();
            }
            let (publication, received_handles) =
                match self.prepare_dialogue_publication(&mut transaction, resume) {
                    Ok(publication) => publication,
                    Err(error) => {
                        return self
                            .begin_product_dialogue_failure_with_batch(
                                transaction,
                                error,
                                command_batch,
                                output,
                            )
                            .into();
                    }
                };
            return (match publication {
                line::ProductPublicationProgress::Pending => {
                    let prepared =
                        match self.preflight_line_task_commands(
                            &mut transaction,
                            &command_batch,
                            line::ProductLineTaskCommit::Commands,
                        ) {
                            Ok(prepared) => prepared,
                            Err(error) if error.is_execution_refusal() => {
                                drop(transaction);
                                drop(command_batch);
                                if let Err(restore_error) = publication_checkpoint
        .expect("reducer publication retained its complete original session")
        .restore(self)
    { self.record_error(restore_error, output); }
    else { self.record_error(error, output); }
                                return false.into();
                            }
                            Err(error) => {
                                return self
                                    .begin_product_dialogue_failure_with_batch(
                                        transaction,
                                        error,
                                        command_batch,
                                        output,
                                    )
                                    .into();
                            }
                        };
                    transaction.stage_received_handles(received_handles);
                    let proof = match self.dialogues.inspect_commit(&transaction) {
                        Ok(proof) => proof,
                        Err(error) => {
                            self.rollback_line_task_preview(&mut transaction, &mut command_batch);
                            if let Err(restore_error) =
                                self.dialogues.restore_transaction(transaction)
                            {
                                self.child_fibers.append(&mut command_batch.child_fibers);
                                self.fail_with_error(restore_error.into(), output);
                            } else {
                                self.child_fibers.append(&mut command_batch.child_fibers);
                                self.fail_with_error(error.into(), output);
                            }
                            return false.into();
                        }
                    };
                    self.realize_line_task_commands(&mut transaction, &mut command_batch, prepared);
                    let receipt = self.dialogues.commit_prepared(transaction, proof);
                    let commands = receipt.into_line().into_commands();
                    self.commit_line_task_commands(command_batch, output);
                    output.requests.line_commands.extend(commands);
                    if let Some(trigger) = cancel_trigger {
                        output.flow_events.push(FlowEvent::LineCancelled {
                            trigger: trigger.as_str().to_owned(),
                        });
                    }
                    false
                }
                line::ProductPublicationProgress::Ready(publication) => {
                    let prepared =
                        match self.preflight_line_task_commands(
                            &mut transaction,
                            &command_batch,
                            line::ProductLineTaskCommit::Publication(publication),
                        ) {
                            Ok(prepared) => prepared,
                            Err(error) if error.is_execution_refusal() => {
                                drop(transaction);
                                drop(command_batch);
                                if let Err(restore_error) = publication_checkpoint
        .expect("reducer publication retained its complete original session")
        .restore(self)
    { self.record_error(restore_error, output); }
    else { self.record_error(error, output); }
                                return false.into();
                            }
                            Err(error) => {
                                return self
                                    .begin_product_dialogue_failure_with_batch(
                                        transaction,
                                        error,
                                        command_batch,
                                        output,
                                    )
                                    .into();
                            }
                        };
                    transaction.stage_received_handles(received_handles);
                    let proof = match self.dialogues.inspect_published(&transaction) {
                        Ok(proof) => proof,
                        Err(error) => {
                            self.rollback_line_task_preview(&mut transaction, &mut command_batch);
                            if let Err(restore_error) =
                                self.dialogues.restore_transaction(transaction)
                            {
                                self.child_fibers.append(&mut command_batch.child_fibers);
                                self.fail_with_error(restore_error.into(), output);
                            } else {
                                self.child_fibers.append(&mut command_batch.child_fibers);
                                self.fail_with_error(error.into(), output);
                            }
                            return false.into();
                        }
                    };
                    self.realize_line_task_commands(&mut transaction, &mut command_batch, prepared);
                    let receipt = self.dialogues.commit_published_prepared(transaction, proof);
                    let commands = receipt.into_line().into_commands();
                    self.commit_line_task_commands(command_batch, output);
                    output.requests.line_commands.extend(commands);
                    if let Some(trigger) = cancel_trigger {
                        output.flow_events.push(FlowEvent::LineCancelled {
                            trigger: trigger.as_str().to_owned(),
                        });
                    }
                    true
                }
            })
            .into();
        }
        let prepared = match self.preflight_line_task_commands(
            &mut transaction,
            &command_batch,
            line::ProductLineTaskCommit::Commands,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                return self
                    .begin_product_dialogue_failure_with_batch(
                        transaction,
                        error,
                        command_batch,
                        output,
                    )
                    .into();
            }
        };
        let proof = match self.dialogues.inspect_commit(&transaction) {
            Ok(proof) => proof,
            Err(error) => {
                self.rollback_line_task_preview(&mut transaction, &mut command_batch);
                if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
                    self.child_fibers.append(&mut command_batch.child_fibers);
                    self.fail_with_error(restore_error.into(), output);
                } else {
                    self.child_fibers.append(&mut command_batch.child_fibers);
                    self.fail_with_error(error.into(), output);
                }
                return false.into();
            }
        };
        self.realize_line_task_commands(&mut transaction, &mut command_batch, prepared);
        let receipt = self.dialogues.commit_prepared(transaction, proof);
        self.commit_line_task_commands(command_batch, output);
        let commands = receipt.into_line().into_commands();
        output.requests.line_commands.extend(commands);
        if let Some(trigger) = cancel_trigger {
            output.flow_events.push(FlowEvent::LineCancelled {
                trigger: trigger.as_str().to_owned(),
            });
        }
        false.into()
    }

    fn begin_product_dialogue_failure(
        &mut self,
        transaction: dialogue::ProductDialogueTransaction,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let batch = ProductLineTaskExecutionBatch {
            child_fibers: VecDeque::new(),
            existing_child_actions: BTreeMap::new(),
            line_task_activations: Vec::new(),
            line_task_baseline: None,
            line_task_reserved_runs: Vec::new(),
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
            next_generation: self.next_generation,
            next_fiber_instance: self.next_fiber_instance,
            observations: Vec::new(),
            pure_stats: None,
        };
        self.begin_product_dialogue_failure_with_batch(transaction, error, batch, output)
    }

    fn begin_product_dialogue_failure_with_batch(
        &mut self,
        mut transaction: dialogue::ProductDialogueTransaction,
        error: ProductStepError,
        mut batch: ProductLineTaskExecutionBatch,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        self.rollback_line_task_preview(&mut transaction, &mut batch);
        let message = error.to_string();
        let trap = FiberTrap {
            code: error.trap_code(),
            message: Some(message),
            source_map: None,
        };
        self.record_error(error, output);
        let (transaction, batch) = match self.prepare_product_dialogue_abandonment(
            transaction,
            AwbcProductDialogueAbandonment::Failed(trap),
            batch,
        ) {
            Ok(prepared) => prepared,
            Err((transaction, batch, cleanup)) => {
                self.fail_transaction_preflight_preserving_batch(
                    transaction,
                    batch,
                    cleanup,
                    output,
                );
                return true;
            }
        };
        self.commit_product_dialogue_abandoned_close(transaction, batch, output)
    }

    fn begin_product_line_task_child_failure(
        &mut self,
        tag: &LineTaskWorkTag,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let transaction = match self.dialogues.begin_transaction(tag.activation_id()) {
            Ok(transaction) => transaction,
            Err(registry) => {
                self.fail_with_error(registry.into(), output);
                return true;
            }
        };
        self.begin_product_dialogue_failure(transaction, error, output)
    }

    fn cancel_program_dialogue(
        &mut self,
        activation: crate::runtime_id::DialogueActivationId,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let transaction = match self.dialogues.begin_transaction(&activation) {
            Ok(transaction) => transaction,
            Err(error) => {
                self.fail_with_error(error.into(), output);
                return true;
            }
        };
        if matches!(&transaction.frame().phase, ProductDialoguePhase::Closing(_)) {
            self.resume_product_dialogue_abandoned_close(transaction, output)
        } else {
            self.begin_product_dialogue_cancellation(transaction, output)
        }
    }

    fn begin_product_dialogue_cancellation(
        &mut self,
        transaction: dialogue::ProductDialogueTransaction,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let batch = line::empty_activation_batch(self);
        match self.prepare_product_dialogue_abandonment(
            transaction,
            AwbcProductDialogueAbandonment::Cancelled,
            batch,
        ) {
            Ok((transaction, batch)) => {
                self.commit_product_dialogue_abandoned_close(transaction, batch, output);
                true
            }
            Err((transaction, batch, cleanup)) => {
                self.fail_transaction_preflight_preserving_batch(
                    transaction,
                    batch,
                    cleanup,
                    output,
                );
                true
            }
        }
    }

    fn prepare_product_dialogue_abandonment(
        &self,
        transaction: dialogue::ProductDialogueTransaction,
        reason: AwbcProductDialogueAbandonment,
        mut batch: ProductLineTaskExecutionBatch,
    ) -> Result<
        (
            dialogue::ProductDialogueTransaction,
            ProductLineTaskExecutionBatch,
        ),
        (
            dialogue::ProductDialogueTransaction,
            ProductLineTaskExecutionBatch,
            ProductStepError,
        ),
    > {
        if matches!(transaction.frame().phase, ProductDialoguePhase::Closing(_)) {
            return Ok((transaction, batch));
        }
        let reducing_view = if matches!(
            transaction.frame().phase,
            ProductDialoguePhase::Reducing { .. }
        ) {
            match self.line_task_view(transaction.frame().content) {
                Some(view) => Some(view),
                None => {
                    return Err((
                        transaction,
                        batch,
                        LineRuntimeError::UnknownTaskGroup.into(),
                    ));
                }
            }
        } else {
            None
        };
        let mut reducer = crate::line_task::LineTaskActivation::default();
        let mut transaction = transaction.map_frame(|mut frame| {
            let prior = frame.phase;
            let closing_state = match prior {
                ProductDialoguePhase::Activating { fiber, pending } => {
                    ProductDialogueClosingState::Activation { fiber, pending }
                }
                ProductDialoguePhase::Reducing { mut line_task } => {
                    let view = reducing_view.expect("reducing task view was preflighted");
                    reducer =
                        close_live_line_task_group(&view, &mut line_task, reason.line_close());
                    ProductDialogueClosingState::LineTask { line_task }
                }
                ProductDialoguePhase::Publishing { line_task } => {
                    ProductDialogueClosingState::LineTask { line_task }
                }
                ProductDialoguePhase::Closing(_) => unreachable!("closing phase was handled"),
                ProductDialoguePhase::Transitioning => {
                    unreachable!("transitioning phase cannot enter failure close")
                }
            };
            frame.phase = ProductDialoguePhase::Closing(ProductDialogueClosing {
                reason,
                state: closing_state,
            });
            frame.pending_content_events.clear();
            frame.pending_input_actions.clear();
            frame.pending_advance = false;
            frame
        });
        if let Err(error) = self.dialogues.prepare_result_abandonment(&mut transaction) {
            return Err((transaction, batch, error.into()));
        }
        if let Err(error) =
            self.prepare_line_task_commands_from(&mut transaction, reducer, &mut batch)
        {
            return Err((transaction, batch, error));
        }
        Ok((transaction, batch))
    }

    fn resume_product_dialogue_abandoned_close(
        &mut self,
        mut transaction: dialogue::ProductDialogueTransaction,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let activation = transaction.activation().clone();
        let ProductDialoguePhase::Closing(closing) = &transaction.frame().phase else {
            unreachable!("only closing dialogues enter abandonment")
        };
        let exit = closing.reason.scope_exit();
        let cleanup_context = if exit == ScopeExit::Cancelled {
            "dialogue cleanup after cancellation failed"
        } else {
            "dialogue cleanup after primary failure also failed"
        };
        let outcomes = self.take_activation_line_outcomes(transaction.frame_mut());
        if !outcomes.is_empty() {
            let pending = matches!(
                transaction.frame().phase,
                ProductDialoguePhase::Closing(ProductDialogueClosing {
                    state: ProductDialogueClosingState::Activation {
                        pending: Some(_),
                        ..
                    },
                    ..
                })
            );
            let reduced = if pending {
                self.resume_pending_line_operation(&mut transaction, &outcomes)
                    .map(|_| ())
            } else {
                let (frame, line) = transaction.parts_mut();
                line.accept_runtime_outcomes_with_voice(&mut frame.voice, &outcomes)
                    .map(|diagnostics| {
                        for diagnostic in diagnostics {
                            output.diagnostics.push(RuntimeDiagnostic::new(format!(
                                "{cleanup_context}: {diagnostic}"
                            )));
                        }
                    })
                    .map_err(ProductStepError::from)
            };
            if let Err(cleanup) = reduced {
                output.diagnostics.push(RuntimeDiagnostic::new(format!(
                    "{cleanup_context}: {cleanup}"
                )));
            }
        }
        line::settle_scoped_defer_releases(&mut transaction, &mut self.child_fibers);
        let mut batch = ProductLineTaskExecutionBatch {
            child_fibers: VecDeque::new(),
            existing_child_actions: BTreeMap::new(),
            line_task_activations: Vec::new(),
            line_task_baseline: None,
            line_task_reserved_runs: Vec::new(),
            dialogue_effect_callback_activations: self.dialogue_effect_callback_activations.clone(),
            next_generation: self.next_generation,
            next_fiber_instance: self.next_fiber_instance,
            observations: Vec::new(),
            pure_stats: None,
        };
        let (scope_progress, scope_failure) =
            match self.unwind_abandoned_activation_scope(&mut transaction, &mut batch, exit) {
                Ok(result) => result,
                Err(cleanup) => {
                    output.diagnostics.push(RuntimeDiagnostic::new(format!(
                        "{cleanup_context}: {cleanup}"
                    )));
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        cleanup,
                        output,
                    );
                    return true;
                }
            };
        if let Some(trap) = scope_failure {
            output.diagnostics.push(RuntimeDiagnostic::new(format!(
                "{cleanup_context}: {trap:?}"
            )));
        }
        if scope_progress {
            let prepared = match self.preflight_line_task_commands(
                &mut transaction,
                &batch,
                line::ProductLineTaskCommit::Commands,
            ) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        error,
                        output,
                    );
                    return true;
                }
            };
            let proof = match self.dialogues.inspect_commit(&transaction) {
                Ok(proof) => proof,
                Err(error) => {
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        error.into(),
                        output,
                    );
                    return true;
                }
            };
            self.realize_line_task_commands(&mut transaction, &mut batch, prepared);
            let receipt = self.dialogues.commit_prepared(transaction, proof);
            self.commit_line_task_commands(batch, output);
            output
                .requests
                .line_commands
                .extend(receipt.into_line().into_commands());
            return true;
        }
        let reducer_closed = match &transaction.frame().phase {
            ProductDialoguePhase::Closing(ProductDialogueClosing {
                state: ProductDialogueClosingState::Activation { .. },
                ..
            }) => true,
            ProductDialoguePhase::Closing(ProductDialogueClosing {
                state: ProductDialogueClosingState::LineTask { line_task, .. },
                ..
            }) => line_task.is_closed(),
            ProductDialoguePhase::Activating { .. }
            | ProductDialoguePhase::Reducing { .. }
            | ProductDialoguePhase::Publishing { .. }
            | ProductDialoguePhase::Transitioning => false,
        };
        if reducer_closed {
            let exit = transaction.line().deferred_exit().unwrap_or(exit);
            let mut batch = batch;
            let progressed =
                match self.prepare_next_deferred_child(&mut transaction, exit, &mut batch) {
                    Ok(progressed) => progressed,
                    Err(cleanup) => {
                        output.diagnostics.push(RuntimeDiagnostic::new(format!(
                            "{cleanup_context}: {cleanup}"
                        )));
                        self.fail_with_error(cleanup, output);
                        return true;
                    }
                };
            if transaction.line().deferred_inflight().is_some()
                || !transaction.line().deferred_registrations().is_empty()
            {
                let waiting_for_child = transaction.line().deferred_inflight().is_some();
                let completed =
                    self.commit_product_dialogue_abandoned_close(transaction, batch, output);
                return completed || (!waiting_for_child && progressed);
            }
            match self
                .dialogues
                .retire_line_registry(&mut transaction, self.facade_fiber.execution)
            {
                Ok(Some(received)) => transaction.stage_received_handles(Some(received)),
                Ok(None) => {}
                Err(cleanup) => {
                    self.fail_with_error(cleanup.into(), output);
                    return true;
                }
            }
            let (frame, line) = transaction.parts_mut();
            if let Err(cleanup) = line.prepare_handle_unwind(&activation, false, &mut frame.voice) {
                output.diagnostics.push(RuntimeDiagnostic::new(format!(
                    "{cleanup_context}: {cleanup}"
                )));
            }
            return self.commit_product_dialogue_abandoned_close(transaction, batch, output);
        }
        let batch = batch;
        self.commit_product_dialogue_abandoned_close(transaction, batch, output)
    }

    fn commit_product_dialogue_abandoned_close(
        &mut self,
        mut transaction: dialogue::ProductDialogueTransaction,
        mut batch: ProductLineTaskExecutionBatch,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let prepared = match self.preflight_line_task_commands(
            &mut transaction,
            &batch,
            line::ProductLineTaskCommit::Abandonment,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fail_transaction_preflight_preserving_batch(transaction, batch, error, output);
                return true;
            }
        };
        let activation = transaction.activation().clone();
        if prepared.terminal_abandonment {
            let ProductDialoguePhase::Closing(closing) = &transaction.frame().phase else {
                self.fail_with_error(LineRuntimeError::InvalidResultTransition.into(), output);
                return true;
            };
            let reason = closing.reason.clone();
            let receiver = if self.fiber.instance.get().get() == activation.owner_fiber().get() {
                Ok(dialogue::ProductDialogueReceiver::Fiber(
                    self.fiber.instance,
                ))
            } else {
                self.dialogue_receiver(activation)
            };
            let receiver = match receiver
                .map_err(ProductStepError::from)
                .and_then(|receiver| {
                    self.dialogues.preflight_receiver_edit(receiver)?;
                    if matches!(&reason, AwbcProductDialogueAbandonment::Cancelled) {
                        if !matches!(receiver, dialogue::ProductDialogueReceiver::Fiber(instance)
                            if self.child_fibers.iter().any(|child| child.fiber.instance == instance
                                && child.fiber.dialogue_receiver() == Some(activation)
                                && child.program_cancellation_requested()))
                        {
                            return Err(LineRuntimeError::InvalidResultTransition.into());
                        }
                        return Ok(receiver);
                    }
                    if matches!(receiver, dialogue::ProductDialogueReceiver::Fiber(instance)
                        if instance != self.fiber.instance)
                    {
                        let fiber = self
                            .dialogue_receiver_fiber(receiver)
                            .ok_or(FiberStateError::InvalidFrame)?;
                        self.program.preflight_fiber_unwinds(
                            self.presentation.as_ref(),
                            std::iter::once(fiber),
                        )?;
                    }
                    Ok(receiver)
                }) {
                Ok(receiver) => receiver,
                Err(error) => {
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        error,
                        output,
                    );
                    return true;
                }
            };
            let proof = match self.dialogues.inspect_abandoned(&transaction) {
                Ok(proof) => proof,
                Err(error) => {
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        error.into(),
                        output,
                    );
                    return true;
                }
            };
            if let Err(error) = transaction.line_mut().release_frame() {
                self.fail_transaction_preflight_preserving_batch(
                    transaction,
                    batch,
                    error.into(),
                    output,
                );
                return true;
            }
            self.realize_line_task_commands(&mut transaction, &mut batch, prepared);
            let receipt = self.dialogues.commit_abandoned_prepared(transaction, proof);
            self.commit_line_task_commands(batch, output);
            let commands = receipt.into_line().into_commands();
            output.requests.line_commands.extend(commands);
            let AwbcProductDialogueAbandonment::Failed(failure) = reason else {
                let fiber = receiver
                    .flow_fiber_mut(&mut self.fiber, &mut self.child_fibers)
                    .expect("admitted Program receiver");
                fiber.suspension = None;
                fiber.status = FiberStatus::Running;
                output
                    .flow_events
                    .push(FlowEvent::DialogueAbandoned { activation });
                return true;
            };
            match receiver {
                dialogue::ProductDialogueReceiver::Fiber(instance)
                    if instance == self.fiber.instance =>
                {
                    self.terminate_with_trap(failure, output)
                }
                dialogue::ProductDialogueReceiver::Fiber(_)
                | dialogue::ProductDialogueReceiver::LineChild { .. } => {
                    let fiber = receiver
                        .flow_fiber_mut(&mut self.fiber, &mut self.child_fibers)
                        .expect("admitted ordinary dialogue receiver");
                    assert_eq!(fiber.dialogue_receiver(), Some(activation));
                    fiber.suspension = None;
                    fiber.status = FiberStatus::Running;
                    self.fail_flow_dialogue_receiver(
                        receiver,
                        ProductStepError::ActivationTrap(failure),
                        output,
                    );
                }
                dialogue::ProductDialogueReceiver::Activation(id) => {
                    let mut parent = self
                        .dialogues
                        .begin_transaction(&id)
                        .expect("preflighted dialogue receiver");
                    let fiber = parent
                        .frame_mut()
                        .receiving_fiber_mut()
                        .expect("preflighted dialogue receiver");
                    assert_eq!(fiber.dialogue_receiver(), Some(activation));
                    fiber.suspension = None;
                    fiber.status = FiberStatus::Running;
                    self.begin_product_dialogue_failure(
                        parent,
                        ProductStepError::ActivationTrap(failure),
                        output,
                    );
                }
            }
            true
        } else {
            let proof = match self.dialogues.inspect_commit(&transaction) {
                Ok(proof) => proof,
                Err(error) => {
                    self.fail_transaction_preflight_preserving_batch(
                        transaction,
                        batch,
                        error.into(),
                        output,
                    );
                    return true;
                }
            };
            self.realize_line_task_commands(&mut transaction, &mut batch, prepared);
            let receipt = self.dialogues.commit_prepared(transaction, proof);
            self.commit_line_task_commands(batch, output);
            let commands = receipt.into_line().into_commands();
            output.requests.line_commands.extend(commands);
            false
        }
    }

    fn fail_transaction_preflight_preserving_batch(
        &mut self,
        mut transaction: dialogue::ProductDialogueTransaction,
        mut batch: ProductLineTaskExecutionBatch,
        error: ProductStepError,
        output: &mut RuntimeStepOutput,
    ) {
        self.rollback_line_task_preview(&mut transaction, &mut batch);
        if let Err(restore_error) = self.dialogues.restore_transaction(transaction) {
            self.child_fibers.append(&mut batch.child_fibers);
            self.fail_with_error(restore_error.into(), output);
        } else {
            self.child_fibers.append(&mut batch.child_fibers);
            self.fail_with_error(error, output);
        }
    }

    fn line_task_view(&self, content: AwbcContentUnitId) -> Option<AwbcLineTaskPlanView<'_>> {
        let group = self
            .dialogue_group(content)
            .and_then(|group| self.program.line_task_groups.get(group.index()))?;
        AwbcLineTaskPlanView::new(&self.program, group)
    }

    fn progress_line_task(
        &self,
        active: &mut ActiveDialogue,
        content_events: &AcceptedLineTaskContentEvents,
    ) -> Result<crate::line_task::LineTaskActivation, ProductStepError> {
        let elapsed_nanos = active.elapsed_nanos;
        let activation = {
            let view = self
                .line_task_view(active.content)
                .ok_or(crate::line_task::LineRuntimeError::UnknownTaskGroup)?;
            let state = active
                .line_task_mut()
                .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
            progress_live_line_task_group(
                &view,
                LogicalDuration::from_nanos(elapsed_nanos),
                content_events.ready(),
                state,
            )?
        };
        Ok(activation)
    }

    fn cancel_line_task(
        &self,
        active: &mut ActiveDialogue,
        events: crate::line_task::LineTaskReadyEvents<'_>,
    ) -> Result<
        (
            Option<arcweft_interaction_model::input::InputActionId>,
            crate::line_task::LineTaskActivation,
        ),
        ProductStepError,
    > {
        let (selected, commands) = {
            let view = self
                .line_task_view(active.content)
                .ok_or(crate::line_task::LineRuntimeError::UnknownTaskGroup)?;
            let state = active
                .line_task_mut()
                .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
            match cancel_live_line_task_group(&view, events, state) {
                Some((action, activation)) => (Some(action), activation),
                None => (None, crate::line_task::LineTaskActivation::default()),
            }
        };
        Ok((selected, commands))
    }

    fn finish_line_task(
        &self,
        active: &mut ActiveDialogue,
    ) -> Result<crate::line_task::LineTaskActivation, ProductStepError> {
        let activation = {
            let view = self
                .line_task_view(active.content)
                .ok_or(crate::line_task::LineRuntimeError::UnknownTaskGroup)?;
            let state = active
                .line_task_mut()
                .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
            close_live_line_task_group(&view, state, LineTaskOwnerClose::Completed)
        };
        Ok(activation)
    }

    fn closed_line_task_exit(&self, active: &ActiveDialogue) -> Option<ScopeExit> {
        active.line_task()?.closed_exit()
    }

    fn prepare_owned_line_task_completion(
        &self,
        transaction: &mut dialogue::ProductDialogueTransaction,
        content: AwbcContentUnitId,
        tag: LineTaskWorkTag,
        child: &mut FiberState,
        failed: bool,
        cancelled: bool,
        joined: bool,
        mut batch: ProductLineTaskExecutionBatch,
    ) -> Result<ProductLineTaskExecutionBatch, ProductStepError> {
        if transaction.frame().content != content {
            return Err(ProductStepError::StaleLineTaskChildContent {
                expected: transaction.frame().content,
                actual: content,
            });
        }
        let (selected_tokens, selected_live) = if let Some(
            FiberTerminalValue::DialogueResultSelected(value),
        ) = child.terminal.as_ref()
        {
            if !joined {
                return Err(LineRuntimeError::InvalidActivationOperation.into());
            }
            let group_id = self
                .dialogue_group(content)
                .ok_or(LineRuntimeError::MissingTaskGroup)?;
            let group = self
                .program
                .line_task_groups
                .get(group_id.index())
                .ok_or(LineRuntimeError::UnknownTaskGroup)?;
            if transaction.frame().result.ty != group.result_type
                || !runtime_value_matches_type(&self.program, value, group.result_type, 0)
            {
                return Err(LineRuntimeError::ResultPatternOrTypeMismatch.into());
            }
            let selected_tokens = line::unique_line_handles(value)?
                .into_iter()
                .map(|handle| handle.token().clone())
                .collect::<BTreeSet<_>>();
            let selected_live =
                line::product_fiber_handle_tokens(self.facade_fiber.execution, child)?;
            if selected_tokens
                .iter()
                .any(|token| !selected_live.contains(token))
            {
                return Err(LineRuntimeError::WrongOwner.into());
            }
            let view = self
                .line_task_view(content)
                .ok_or(LineRuntimeError::UnknownTaskGroup)?;
            let reducer = transaction
                .frame_mut()
                .line_task_mut()
                .ok_or(LineRuntimeError::InvalidActivationOperation)?;
            if !reducer.accepts_result_selection(&view, &tag) {
                return Err(LineRuntimeError::InvalidActivationOperation.into());
            }
            let prepared = transaction.line_mut().validate_result_selection(
                &tag,
                &group.result_type,
                value,
            )?;
            let retired = self
                .dialogues
                .inspect_received_result_retirement(transaction)?;
            let Some(FiberTerminalValue::DialogueResultSelected(value)) = child.terminal.take()
            else {
                unreachable!("borrowed result selection was preflighted")
            };
            transaction
                .line_mut()
                .select_result_prepared(prepared, value);
            transaction.stage_received_result_retirement(retired);
            (selected_tokens, Some(selected_live))
        } else {
            (BTreeSet::new(), None)
        };
        if let Some(token) = tag.scheduled_token().cloned() {
            let live = if let Some(live) = selected_live.as_ref() {
                live.clone()
            } else {
                line::product_fiber_handle_tokens(self.facade_fiber.execution, child)?
            };
            let locals = transaction.line().scheduled_child_locals(&token)?;
            let values = child.take_function_argument_storage(&self.program)?;
            if values.len() != locals.len() {
                return Err(
                    crate::line_task::LineRuntimeError::InvalidScheduledCaptureGraph.into(),
                );
            }
            let mut returned_bindings = Vec::new();
            let mut returned = BTreeSet::new();
            for (local, value) in locals.into_vec().into_iter().zip(values) {
                let handles = value
                    .values()
                    .map(line::unique_line_handles)
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                if handles
                    .iter()
                    .any(|handle| selected_tokens.contains(handle.token()))
                {
                    // A selected affine result has moved to DialogueResult.
                    // Do not return another binding that still names the same
                    // token; any other handles in this discarded aggregate
                    // remain in `live` and are released by finish_child_scope.
                    continue;
                }
                returned.extend(handles.into_iter().map(|handle| handle.token().clone()));
                returned_bindings.push(crate::value::RuntimeLocalSlot::new(local, value));
            }
            let returned_bindings = returned_bindings.into_boxed_slice();
            let live = live
                .difference(&selected_tokens)
                .cloned()
                .collect::<BTreeSet<_>>();
            let terminal = if failed {
                crate::line_task::RuntimeScheduledState::Failed
            } else if cancelled {
                crate::line_task::RuntimeScheduledState::Cancelled
            } else {
                crate::line_task::RuntimeScheduledState::Completed
            };
            transaction.line_mut().finish_child_scope(
                &tag,
                &live,
                &returned,
                crate::effect::RuntimeDropPolicy::Default,
            )?;
            transaction.line_mut().admit_scheduled_child_bindings(
                &token,
                returned_bindings,
                terminal,
            )?;
            transaction
                .line_mut()
                .complete_scheduled_work(&token, failed, cancelled)?;
        }
        if !joined {
            return Ok(batch);
        }
        let completion = {
            let view = self
                .line_task_view(content)
                .ok_or(crate::line_task::LineRuntimeError::UnknownTaskGroup)?;
            let state = transaction
                .frame_mut()
                .line_task_mut()
                .ok_or(crate::line_task::LineRuntimeError::InvalidActivationOperation)?;
            complete_live_line_task_work(&view, state, tag, failed)
        }?;
        self.prepare_line_task_commands_from(transaction, completion, &mut batch)?;
        Ok(batch)
    }

    fn present_choice(
        &mut self,
        choice: AwbcChoiceId,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        if self
            .active_choice
            .as_ref()
            .is_some_and(|active| active.choice == choice)
        {
            return;
        }
        let Some(record) = self.program.choices.get(choice.index()).cloned() else {
            self.fail_with_error(
                ProductStepError::Internal(format!("missing AWBC choice {}", choice.0)),
                output,
            );
            return;
        };
        let start = record.options.start as usize;
        let end = start.saturating_add(record.options.len as usize);
        let candidates =
            self.program.choice_options[start..end.min(self.program.choice_options.len())].to_vec();
        let mut options = Vec::new();
        let mut option_indices = Vec::new();
        for (relative_index, option) in candidates.into_iter().enumerate() {
            if let Some(condition) = option.condition {
                match run_function(
                    &self.program,
                    &self.format_context,
                    condition,
                    Vec::new(),
                    pure_backend,
                    &mut self.compact_pure_stats,
                ) {
                    Ok(RuntimeValue::Bool(true)) => {}
                    Ok(RuntimeValue::Bool(false)) => continue,
                    Ok(value) => {
                        self.record_error(
                            ProductStepError::Type(format!(
                                "choice condition returned {}, expected bool",
                                runtime_value_label(&value)
                            )),
                            output,
                        );
                        continue;
                    }
                    Err(error) => {
                        self.record_error(ProductStepError::Internal(error.to_string()), output);
                        continue;
                    }
                }
            }
            options.push(self.choice_runtime_option(&option));
            option_indices.push(start + relative_index);
        }
        let public_id = record
            .public_id
            .and_then(|id| self.program.strings.get(id.index()).cloned());
        output.flow_events.push(FlowEvent::ChoicePresented {
            id: public_id.clone(),
            options: options.clone(),
        });
        self.active_choice = Some(ActiveChoice {
            choice,
            public_id,
            options,
            option_indices,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn resume_choice(
        &mut self,
        choice: AwbcChoiceId,
        destination: crate::awbc::schema::AwbcRegisterId,
        resume: AwbcResumePointId,
        input: &RuntimeStepInput,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> bool {
        if self.active_choice.is_none() {
            self.present_choice(choice, output, pure_backend);
        }
        let Some((requested_choice, selection)) = input_choice_selection(input) else {
            return false;
        };
        let Some(active) = self.active_choice.clone() else {
            return false;
        };
        if requested_choice.is_some() && requested_choice != active.public_id.as_deref() {
            output.diagnostics.push(RuntimeDiagnostic::categorized(
                RuntimeDiagnosticCategory::Input,
                format!(
                    "stale choice selection for `{}` while waiting on `{}`",
                    requested_choice.unwrap_or_default(),
                    active.public_id.as_deref().unwrap_or("-")
                ),
            ));
            return false;
        }
        let Some(position) = active.options.iter().position(|option| {
            option.id.as_deref() == Some(selection) || option.label == selection
        }) else {
            output.diagnostics.push(RuntimeDiagnostic::categorized(
                RuntimeDiagnosticCategory::Input,
                format!(
                    "invalid option `{selection}` for choice `{}`",
                    active.public_id.as_deref().unwrap_or("-")
                ),
            ));
            return false;
        };
        let selected = active.options[position]
            .id
            .clone()
            .unwrap_or_else(|| active.options[position].label.clone());
        let option = self.program.choice_options[active.option_indices[position]].clone();
        let source = self.fiber.cursor;
        let option_index = u32::try_from(active.option_indices[position])
            .expect("verified choice table index fits u32");
        if let Ok(frame) = self.fiber.active_frame_mut()
            && let Err(error) =
                frame.set_register(destination, RuntimeValue::String(selected.clone()))
        {
            self.record_error(ProductStepError::Internal(error.to_string()), output);
            return false;
        }
        output.flow_events.push(FlowEvent::ChoiceSelected {
            id: active.public_id,
            option: selected,
        });
        for effect in option.effects {
            self.emit_effect(effect, &[], output);
        }
        if let Some(effect) = option.out_effect {
            self.emit_effect(effect, &[], output);
        }
        self.active_choice = None;
        if !self.resume_at(resume, output) {
            return false;
        }
        if let Some(target) = option.target {
            let prepared = match self
                .fiber
                .prepare_root_replacement(&self.program, target, &[])
            {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
                    return false;
                }
            };
            self.fiber.stage_flow_transfer(
                prepared,
                Vec::new(),
                crate::awbc::fiber::FiberFlowTransferOrigin::Choice {
                    source,
                    option: option_index,
                },
            );
        }
        true
    }
}

#[cfg(test)]
mod tests;
