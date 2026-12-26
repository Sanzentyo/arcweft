use crate::effect::LineEffectRequest;
use crate::plan::FlowEvent;
use crate::root::{RootEventInput, RootTransitionOutcome, RuntimeCommandEnvelope};
use crate::runtime_id::{DialogueActivationId, RuntimeDialogueEffectSiteId, RuntimeDialogueMarkId};
use crate::stream::RuntimeStreamEvent;
use crate::task::{
    CancelScopeId, NamedHostArg, RuntimeHostPayloadOwnershipError, RuntimeNeedState,
    RuntimeTaskIngress, TaskDelivery, TaskEvent, TaskSubmission, inspect_host_payload_ownership,
};
use crate::time::{LogicalDuration, TickId};
use crate::value::RuntimePayload;
use arcweft_interaction_model::{
    audio::{AudioCommandEnvelope, AudioEvent},
    input::{InputActionId, InputEpoch, InputEventKind, InputSequence, RoutedInputEvent},
    payload::InteractionPayload,
};
pub use arcweft_manifest_model::HostCallContractDigest;

#[derive(Debug, Default, PartialEq)]
pub struct RuntimeStepInput {
    pub tick: TickId,
    pub dt: LogicalDuration,
    pub input_events: Vec<RoutedInputEvent>,
    /// Dialogue cancellation actions bound to the exact activation that was
    /// visible when the action was routed.
    pub dialogue_input_actions: Vec<RuntimeDialogueInputActionEvent>,
    pub dialogue_content_events: Vec<RuntimeDialogueContentEvent>,
    pub dialogue_advances: Vec<DialogueActivationId>,
    pub need_states: Vec<RuntimeNeedState>,
    pub task_events: Vec<RuntimeTaskIngress>,
    pub audio_events: Vec<AudioEvent>,
    pub host_call_results: Vec<RuntimeHostCallResult>,
    pub line_outcomes: Vec<crate::presentation::RuntimeLineHostOutcome>,
    pub root_events: Vec<RootEventInput>,
    /// Typed events emitted by a later-phase owner for root ingress on the
    /// following step. They never participate in the current root phase.
    pub deferred_root_events: Vec<RootEventInput>,
}

/// Borrowed adapter-facing view of runtime step inputs.
///
/// Adapters should prefer this view when handing input data into lower runtime
/// layers. The view keeps ownership at the adapter step boundary and makes it
/// clear that runtime code must not retain borrowed event slices past the step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RuntimeStepInputRef<'a> {
    tick: TickId,
    dt: LogicalDuration,
    input_events: &'a [RoutedInputEvent],
    dialogue_input_actions: &'a [RuntimeDialogueInputActionEvent],
    dialogue_content_events: &'a [RuntimeDialogueContentEvent],
    dialogue_advances: &'a [DialogueActivationId],
    need_states: &'a [RuntimeNeedState],
    task_events: &'a [RuntimeTaskIngress],
    audio_events: &'a [AudioEvent],
    host_call_results: &'a [RuntimeHostCallResult],
    line_outcomes: &'a [crate::presentation::RuntimeLineHostOutcome],
    root_events: &'a [RootEventInput],
}

/// One source-ordered reveal event emitted by the presentation owner for an
/// exact dialogue activation. Marks and inline effect sites share this carrier
/// so neither can be reconstructed from a label or delivered to a later
/// activation of the same authored line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeDialogueContentEvent {
    activation: DialogueActivationId,
    kind: RuntimeDialogueContentEventKind,
}

/// One semantic input action routed to the dialogue activation observed by
/// the input adapter. The input identity prevents stale actions from being
/// applied to a later activation of the same authored line.
#[derive(
    Clone, Debug, serde::Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Serialize,
)]
pub struct RuntimeDialogueInputActionEvent {
    activation: DialogueActivationId,
    action: InputActionId,
    epoch: InputEpoch,
    sequence: InputSequence,
}

impl RuntimeDialogueInputActionEvent {
    #[must_use]
    pub const fn new(
        activation: DialogueActivationId,
        action: InputActionId,
        epoch: InputEpoch,
        sequence: InputSequence,
    ) -> Self {
        Self {
            activation,
            action,
            epoch,
            sequence,
        }
    }

    #[must_use]
    pub const fn activation(&self) -> &DialogueActivationId {
        &self.activation
    }

    #[must_use]
    pub const fn action(&self) -> &InputActionId {
        &self.action
    }

    #[must_use]
    pub const fn epoch(&self) -> InputEpoch {
        self.epoch
    }

    #[must_use]
    pub const fn sequence(&self) -> InputSequence {
        self.sequence
    }
}

impl RuntimeDialogueContentEvent {
    #[must_use]
    pub const fn new(
        activation: DialogueActivationId,
        kind: RuntimeDialogueContentEventKind,
    ) -> Self {
        Self { activation, kind }
    }

    #[must_use]
    pub const fn activation(&self) -> &DialogueActivationId {
        &self.activation
    }

    #[must_use]
    pub const fn kind(&self) -> RuntimeDialogueContentEventKind {
        self.kind
    }
}

/// Content-plan coordinate revealed within one dialogue activation.
#[derive(
    Clone, Copy, Debug, serde::Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Serialize,
)]
pub enum RuntimeDialogueContentEventKind {
    Mark(RuntimeDialogueMarkId),
    Effect(RuntimeDialogueEffectSiteId),
}

#[derive(Debug, Default, PartialEq)]
pub struct RuntimeStepOutput {
    /// Publications delivered during this step, in deterministic replay order.
    pub task_deliveries: Vec<TaskDelivery>,
    pub diagnostics: Vec<RuntimeDiagnostic>,
    pub flow_events: Vec<FlowEvent>,
    pub effects: RuntimeEffectBatch,
    pub requests: HostRequestBatch,
    pub root_initializations: Vec<crate::root::RootInitializationOutcome>,
    pub root_transitions: Vec<RootTransitionOutcome>,
    pub root_commands: Vec<RuntimeCommandEnvelope>,
}

/// Runtime-produced events and effect requests, kept as pure data for hosts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeEffectBatch {
    pub line: Vec<LineEffectRequest>,
    pub stream_events: Vec<RuntimeStreamEvent>,
}

/// Host-facing requests emitted by one deterministic runtime step.
#[derive(Debug, Default, PartialEq)]
pub struct HostRequestBatch {
    pub tasks: Vec<TaskSubmission>,
    pub program_task_completions: Vec<crate::task::ProgramTaskCompletion>,
    pub audio: Vec<AudioCommandEnvelope>,
    pub cancel_scopes: Vec<CancelScopeId>,
    pub ensure_content: Vec<RuntimeContentRequest>,
    pub host_calls: Vec<RuntimeHostCallRequest>,
    pub line_commands: Vec<crate::presentation::RuntimeLineHostCommand>,
    /// Events accepted from later-phase owners for deterministic next-step
    /// root ingress. The session driver owns the queue after this step.
    pub root_events_next_step: Vec<RootEventInput>,
}

/// Stable identifier for one host call request/result exchange.
#[derive(
    Clone,
    Debug,
    Default,
    serde::Deserialize,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Serialize,
)]
pub struct RuntimeHostCallId(pub String);

impl RuntimeHostCallId {
    pub(crate) fn for_issued_call(public_id: &str, sequence: u64) -> Self {
        Self(if sequence == 0 {
            public_id.to_owned()
        } else {
            format!("{public_id}.{sequence}")
        })
    }
}

/// Whether a host call may complete in the emitting step or requires a later
/// host result before the fiber can resume.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
pub enum RuntimeHostCallMode {
    #[default]
    Immediate,
    Suspend,
}

/// Typed host request emitted by compact or structured execution.
#[derive(Debug, PartialEq)]
pub struct RuntimeHostCallStart {
    pub id: RuntimeHostCallId,
    pub producer: crate::task::HostCallProducerDefinition,
    pub request: crate::task::HostTaskRequest,
    pub result: crate::pattern::RuntimeSemanticTypeId,
    pub mode: RuntimeHostCallMode,
    pub deterministic: bool,
}

/// One host call admitted by its runtime owner's task journal.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeHostCallRequest {
    pub id: RuntimeHostCallId,
    submission: crate::task::TaskSubmission,
    pub mode: RuntimeHostCallMode,
    pub deterministic: bool,
}

impl RuntimeHostCallStart {
    pub(crate) fn admit(
        self,
        generation: crate::task::GenerationId,
        registry: &mut crate::task::NeedProducerRegistry,
    ) -> Result<RuntimeHostCallRequest, crate::task::NeedProducerAdmissionError> {
        self.admit_with(generation, |spec| registry.ensure_task(spec))
    }

    pub(crate) fn admit_with(
        self,
        generation: crate::task::GenerationId,
        admit: impl FnOnce(
            crate::task::TaskSpec,
        ) -> Result<crate::task::TaskSubmission, crate::task::TaskEnsureError>,
    ) -> Result<RuntimeHostCallRequest, crate::task::NeedProducerAdmissionError> {
        let spec = self
            .producer
            .instantiate(&self.id, generation, self.result, self.request)?;
        Ok(RuntimeHostCallRequest::from_submission(
            self.id,
            admit(spec)?,
            self.mode,
            self.deterministic,
        ))
    }
}

impl RuntimeHostCallRequest {
    pub(crate) fn from_submission(
        id: RuntimeHostCallId,
        submission: crate::task::TaskSubmission,
        mode: RuntimeHostCallMode,
        deterministic: bool,
    ) -> Self {
        Self {
            id,
            submission,
            mode,
            deterministic,
        }
    }
    pub const fn submission(&self) -> &crate::task::TaskSubmission {
        &self.submission
    }
    pub fn into_submission(self) -> crate::task::TaskSubmission {
        self.submission
    }
    fn host_request(&self) -> &crate::task::HostTaskRequest {
        let crate::task::TaskRequest::Host(request) = &self.submission.spec().request else {
            unreachable!("host call admission retains a host execution request");
        };
        request
    }
    pub fn public_id(&self) -> String {
        self.host_request().host_call_id()
    }
    pub fn result(&self) -> crate::pattern::RuntimeSemanticTypeId {
        let crate::task::TaskOutcomeContract::Program { payload } = &self.submission.spec().outcome
        else {
            unreachable!("runtime host call admission retains its program result type")
        };
        *payload
    }
    pub fn capability(&self) -> &str {
        let crate::task::HostTaskRequest::Custom { capability, .. } = self.host_request() else {
            unreachable!("admitted custom host call")
        };
        &capability.0
    }
    pub fn operation(&self) -> &str {
        let crate::task::HostTaskRequest::Custom { operation, .. } = self.host_request() else {
            unreachable!("admitted custom host call")
        };
        operation
    }
    pub fn contract(&self) -> Option<HostCallContractDigest> {
        let crate::task::HostTaskRequest::Custom {
            manifest_contract, ..
        } = self.host_request()
        else {
            unreachable!("admitted custom host call")
        };
        *manifest_contract
    }
    pub fn args(&self) -> &[RuntimePayload] {
        let crate::task::HostTaskRequest::Custom { args, .. } = self.host_request() else {
            unreachable!("admitted custom host call")
        };
        args
    }
    pub fn named_args(&self) -> &[NamedHostArg<RuntimePayload>] {
        let crate::task::HostTaskRequest::Custom { named_args, .. } = self.host_request() else {
            unreachable!("admitted custom host call")
        };
        named_args
    }
}

/// Host-supplied outcome for a previously emitted host call request.
///
/// A successful transport outcome carries the complete declared result value.
/// For a `Result<T, E>` signature, the payload contains the language Result
/// variant, including its payload; transport `Ok` alone does not wrap `T`.
/// Transport `Err` represents an infrastructure/control failure.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeHostCallResult {
    pub id: RuntimeHostCallId,
    pub outcome: Result<RuntimePayload, RuntimeHostCallError>,
}

impl RuntimeHostCallResult {
    pub fn inspect_host_payload_ownership(&self) -> Result<(), RuntimeHostPayloadOwnershipError> {
        match &self.outcome {
            Ok(value) => inspect_host_payload_ownership(value),
            Err(_) => Ok(()),
        }
    }
}

/// Typed host-call failure preserved at the deterministic step boundary.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeHostCallError {
    pub kind: RuntimeHostCallErrorKind,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum RuntimeHostCallErrorKind {
    UnsupportedCapability,
    Rejected,
    Failed,
}

/// Content/resource residency request emitted by a Sans-I/O runtime step.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeContentRequest {
    pub content: String,
    pub resources: Vec<RuntimeContentResourceRequest>,
}

/// One resource referenced by a content residency request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeContentResourceRequest {
    pub public_id: String,
    pub kind: String,
    pub digest: [u8; 32],
    pub decoded_len: u64,
    pub residency: RuntimeContentResidency,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeContentResidency {
    Startup,
    OnDemand,
    Streaming,
}

/// Result envelope returned by the runtime step boundary.
#[derive(Debug, PartialEq)]
pub struct RuntimeStepResult {
    pub output: RuntimeStepOutput,
    pub fiber_status: crate::engine::FlowFiberStatus,
    pub stop_reason: RuntimeStepStopReason,
    pub stats: RuntimeStepStats,
}

pub mod profiling;

/// Deterministic counters for one runtime step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeStepStats {
    pub executed_ops: usize,
    pub pending_ops_before: usize,
    pub pending_ops_after: usize,
    pub child_fibers: usize,
    pub pure: RuntimePureCallStats,
    pub task_events_in: usize,
    pub need_states_in: usize,
    pub root_events_in: usize,
    pub root_transitions: usize,
    pub root_commands: usize,
    pub root_events_deferred: usize,
    pub stream_events_emitted: usize,
    pub line_effects: usize,
    pub audio_commands: usize,
    pub diagnostics: usize,
}

/// Step-local work and baselines. Output counts come from the final envelope
/// on every exit, including admission failures and root-phase failures.
pub(crate) struct RuntimeStepProgress {
    pub(crate) executed_ops: usize,
    pub(crate) task_events_in: usize,
    pub(crate) need_states_in: usize,
    pending_ops_before: usize,
    root_events_in: usize,
    pure_before: RuntimePureCallStats,
    compact_before: RuntimePureCallStats,
}

impl RuntimeStepProgress {
    pub(crate) fn begin(
        pending_ops_before: usize,
        root_events_in: usize,
        pure_before: RuntimePureCallStats,
    ) -> Self {
        Self {
            executed_ops: 0,
            task_events_in: 0,
            need_states_in: 0,
            pending_ops_before,
            root_events_in,
            pure_before,
            compact_before: RuntimePureCallStats::default(),
        }
    }

    pub(crate) fn with_compact_calls(mut self, before: RuntimePureCallStats) -> Self {
        self.compact_before = before;
        self
    }

    pub(crate) fn finish(
        self,
        output: &RuntimeStepOutput,
        pending_ops_after: usize,
        child_fibers: usize,
        pure: RuntimePureCallStats,
        compact: RuntimePureCallStats,
    ) -> RuntimeStepStats {
        RuntimeStepStats {
            executed_ops: self.executed_ops,
            pending_ops_before: self.pending_ops_before,
            pending_ops_after,
            child_fibers,
            pure: pure
                .saturating_delta(self.pure_before)
                .saturating_add(compact.saturating_delta(self.compact_before)),
            task_events_in: self.task_events_in,
            need_states_in: self.need_states_in,
            root_events_in: self.root_events_in,
            root_transitions: output.root_transitions.len(),
            root_commands: output.root_commands.len(),
            root_events_deferred: output.requests.root_events_next_step.len(),
            stream_events_emitted: output.effects.stream_events.len(),
            line_effects: output.effects.line.len(),
            audio_commands: output.requests.audio.len(),
            diagnostics: output.diagnostics.len(),
        }
    }
}

/// Deterministic counters for runtime pure helper acceleration.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, PartialEq, serde::Serialize)]
pub struct RuntimePureCallStats {
    /// Accepted top-level compact-AWBC pure-program invocations.
    ///
    /// This is non-semantic runtime telemetry. It is not persisted into
    /// replay, cache, or program identity state.
    pub awbc_pure_program_calls: usize,
    pub pure_calls: usize,
    pub math_calls: usize,
    pub math_accelerated_calls: usize,
    pub batch_calls: usize,
    pub batch_items: usize,
    pub flat_batch_calls: usize,
    pub flat_batch_items: usize,
    pub flat_batch_bytes_borrowed: usize,
    pub flatten_materializations: usize,
    pub flatten_bytes_copied: usize,
    pub jit_calls: usize,
    pub aot_calls: usize,
    pub vm_calls: usize,
    pub arg_stack_packs: usize,
    pub arg_vec_allocations: usize,
    pub arg_bytes_copied: usize,
    pub arg_bytes_borrowed: usize,
    pub result_bytes_copied: usize,
    pub parallel_policy_checks: usize,
    pub parallel_work_units: usize,
    pub parallel_batches: usize,
    pub parallel_skipped_backend: usize,
    pub parallel_skipped_small: usize,
    pub thread_pool_jobs: usize,
    #[serde(with = "u128_string")]
    pub thread_pool_build_elapsed_ns: u128,
    pub fallbacks: usize,
}

mod u128_string {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &u128, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u128, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value.parse::<u128>().map_err(serde::de::Error::custom)
    }
}

impl RuntimePureCallStats {
    /// Adds two independently-accounted runtime call deltas without overflow.
    #[must_use]
    pub fn saturating_add(self, other: Self) -> Self {
        Self {
            awbc_pure_program_calls: self
                .awbc_pure_program_calls
                .saturating_add(other.awbc_pure_program_calls),
            pure_calls: self.pure_calls.saturating_add(other.pure_calls),
            math_calls: self.math_calls.saturating_add(other.math_calls),
            math_accelerated_calls: self
                .math_accelerated_calls
                .saturating_add(other.math_accelerated_calls),
            batch_calls: self.batch_calls.saturating_add(other.batch_calls),
            batch_items: self.batch_items.saturating_add(other.batch_items),
            flat_batch_calls: self.flat_batch_calls.saturating_add(other.flat_batch_calls),
            flat_batch_items: self.flat_batch_items.saturating_add(other.flat_batch_items),
            flat_batch_bytes_borrowed: self
                .flat_batch_bytes_borrowed
                .saturating_add(other.flat_batch_bytes_borrowed),
            flatten_materializations: self
                .flatten_materializations
                .saturating_add(other.flatten_materializations),
            flatten_bytes_copied: self
                .flatten_bytes_copied
                .saturating_add(other.flatten_bytes_copied),
            jit_calls: self.jit_calls.saturating_add(other.jit_calls),
            aot_calls: self.aot_calls.saturating_add(other.aot_calls),
            vm_calls: self.vm_calls.saturating_add(other.vm_calls),
            arg_stack_packs: self.arg_stack_packs.saturating_add(other.arg_stack_packs),
            arg_vec_allocations: self
                .arg_vec_allocations
                .saturating_add(other.arg_vec_allocations),
            arg_bytes_copied: self.arg_bytes_copied.saturating_add(other.arg_bytes_copied),
            arg_bytes_borrowed: self
                .arg_bytes_borrowed
                .saturating_add(other.arg_bytes_borrowed),
            result_bytes_copied: self
                .result_bytes_copied
                .saturating_add(other.result_bytes_copied),
            parallel_policy_checks: self
                .parallel_policy_checks
                .saturating_add(other.parallel_policy_checks),
            parallel_work_units: self
                .parallel_work_units
                .saturating_add(other.parallel_work_units),
            parallel_batches: self.parallel_batches.saturating_add(other.parallel_batches),
            parallel_skipped_backend: self
                .parallel_skipped_backend
                .saturating_add(other.parallel_skipped_backend),
            parallel_skipped_small: self
                .parallel_skipped_small
                .saturating_add(other.parallel_skipped_small),
            thread_pool_jobs: self.thread_pool_jobs.saturating_add(other.thread_pool_jobs),
            thread_pool_build_elapsed_ns: self
                .thread_pool_build_elapsed_ns
                .saturating_add(other.thread_pool_build_elapsed_ns),
            fallbacks: self.fallbacks.saturating_add(other.fallbacks),
        }
    }

    #[must_use]
    pub fn saturating_delta(self, before: Self) -> Self {
        Self {
            awbc_pure_program_calls: self
                .awbc_pure_program_calls
                .saturating_sub(before.awbc_pure_program_calls),
            pure_calls: self.pure_calls.saturating_sub(before.pure_calls),
            math_calls: self.math_calls.saturating_sub(before.math_calls),
            math_accelerated_calls: self
                .math_accelerated_calls
                .saturating_sub(before.math_accelerated_calls),
            batch_calls: self.batch_calls.saturating_sub(before.batch_calls),
            batch_items: self.batch_items.saturating_sub(before.batch_items),
            flat_batch_calls: self
                .flat_batch_calls
                .saturating_sub(before.flat_batch_calls),
            flat_batch_items: self
                .flat_batch_items
                .saturating_sub(before.flat_batch_items),
            flat_batch_bytes_borrowed: self
                .flat_batch_bytes_borrowed
                .saturating_sub(before.flat_batch_bytes_borrowed),
            flatten_materializations: self
                .flatten_materializations
                .saturating_sub(before.flatten_materializations),
            flatten_bytes_copied: self
                .flatten_bytes_copied
                .saturating_sub(before.flatten_bytes_copied),
            jit_calls: self.jit_calls.saturating_sub(before.jit_calls),
            aot_calls: self.aot_calls.saturating_sub(before.aot_calls),
            vm_calls: self.vm_calls.saturating_sub(before.vm_calls),
            arg_stack_packs: self.arg_stack_packs.saturating_sub(before.arg_stack_packs),
            arg_vec_allocations: self
                .arg_vec_allocations
                .saturating_sub(before.arg_vec_allocations),
            arg_bytes_copied: self
                .arg_bytes_copied
                .saturating_sub(before.arg_bytes_copied),
            arg_bytes_borrowed: self
                .arg_bytes_borrowed
                .saturating_sub(before.arg_bytes_borrowed),
            result_bytes_copied: self
                .result_bytes_copied
                .saturating_sub(before.result_bytes_copied),
            parallel_policy_checks: self
                .parallel_policy_checks
                .saturating_sub(before.parallel_policy_checks),
            parallel_work_units: self
                .parallel_work_units
                .saturating_sub(before.parallel_work_units),
            parallel_batches: self
                .parallel_batches
                .saturating_sub(before.parallel_batches),
            parallel_skipped_backend: self
                .parallel_skipped_backend
                .saturating_sub(before.parallel_skipped_backend),
            parallel_skipped_small: self
                .parallel_skipped_small
                .saturating_sub(before.parallel_skipped_small),
            thread_pool_jobs: self
                .thread_pool_jobs
                .saturating_sub(before.thread_pool_jobs),
            thread_pool_build_elapsed_ns: self
                .thread_pool_build_elapsed_ns
                .saturating_sub(before.thread_pool_build_elapsed_ns),
            fallbacks: self.fallbacks.saturating_sub(before.fallbacks),
        }
    }
}

/// Runtime stepping policy selected by hosts and CLI tooling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RuntimeStepOptions {
    pub mode: RuntimeStepMode,
    pub budget: RuntimeStepBudget,
    /// Maximum new host task requests this step may emit. Hosts reserve
    /// sequence capacity before execution so a saturated task journal cannot
    /// wrap or partially publish a batch.
    pub max_new_task_requests: usize,
}

/// Deterministic work budget for one `Engine::step` call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RuntimeStepBudget {
    pub max_ops: usize,
}

/// Runtime drain strategy. Adapter loops remain outside `arcweft-core`.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub enum RuntimeStepMode {
    #[default]
    OneOp,
    Drain,
    Game,
    Server,
}

/// Reason the runtime stopped returning control to the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum RuntimeStepStopReason {
    OneOp,
    Blocked,
    Output,
    BudgetExhausted,
    Done,
    Failed,
}

/// Mutable adapter-facing writer for runtime step outputs.
///
/// The writer gives adapter/runtime integration code a scoped output sink
/// without transferring ownership of the whole `RuntimeStepOutput` value.
pub struct RuntimeStepOutputSink<'a> {
    output: &'a mut RuntimeStepOutput,
}

mod diagnostic;
pub use diagnostic::{
    RuntimeDiagnostic, RuntimeDiagnosticCategory, RuntimeDiagnosticReason, RuntimeDiagnosticSource,
    RuntimeTrapCode,
};

impl RuntimeStepInput {
    /// A choice input must address the occurrence that was actually offered.
    /// Human-readable labels are resolved by tools before reaching this boundary.
    pub(crate) fn choice_position(
        &self,
        choice: &crate::engine::ChoiceState,
    ) -> Result<Option<usize>, RuntimeDiagnostic> {
        let invalid =
            |message| RuntimeDiagnostic::categorized(RuntimeDiagnosticCategory::Input, message);
        let Some(event) = self.input_events.iter().find(|event| {
            matches!(
                input_event_trigger_name(event),
                Some(arcweft_interaction_model::choice::ChoiceSelection::EVENT_NAME)
            )
        }) else {
            return Ok(None);
        };
        let Some(InteractionPayload::Choice(selection)) = &event.payload else {
            return Err(invalid(
                "choice input requires an instance and option ID".to_owned(),
            ));
        };
        selection
            .position(choice.options())
            .map(Some)
            .map_err(|error| {
                invalid(format!(
                    "{error} for option `{}` on choice `{}`",
                    selection.option.as_str(),
                    choice.id().unwrap_or_default()
                ))
            })
    }

    pub fn as_view(&self) -> RuntimeStepInputRef<'_> {
        RuntimeStepInputRef {
            tick: self.tick,
            dt: self.dt,
            input_events: self.input_events.as_slice(),
            dialogue_input_actions: self.dialogue_input_actions.as_slice(),
            dialogue_content_events: self.dialogue_content_events.as_slice(),
            dialogue_advances: self.dialogue_advances.as_slice(),
            need_states: self.need_states.as_slice(),
            task_events: self.task_events.as_slice(),
            audio_events: self.audio_events.as_slice(),
            host_call_results: self.host_call_results.as_slice(),
            line_outcomes: self.line_outcomes.as_slice(),
            root_events: self.root_events.as_slice(),
        }
    }
}

pub(crate) fn input_event_trigger_name(event: &RoutedInputEvent) -> Option<&str> {
    match &event.event {
        InputEventKind::Custom { name } => Some(name.as_str()),
        InputEventKind::Text { .. } => Some("text"),
        InputEventKind::FocusGained => Some("focus_gained"),
        InputEventKind::FocusLost => Some("focus_lost"),
        InputEventKind::PointerMove { .. }
        | InputEventKind::PointerDown { .. }
        | InputEventKind::PointerUp { .. }
        | InputEventKind::Scroll { .. }
        | InputEventKind::KeyDown { .. }
        | InputEventKind::KeyUp { .. } => None,
    }
}

impl<'a> RuntimeStepInputRef<'a> {
    pub const fn tick(&self) -> TickId {
        self.tick
    }

    pub const fn dt(&self) -> LogicalDuration {
        self.dt
    }

    pub const fn input_events(&self) -> &'a [RoutedInputEvent] {
        self.input_events
    }

    #[must_use]
    pub const fn dialogue_input_actions(&self) -> &'a [RuntimeDialogueInputActionEvent] {
        self.dialogue_input_actions
    }

    pub const fn dialogue_content_events(&self) -> &'a [RuntimeDialogueContentEvent] {
        self.dialogue_content_events
    }

    pub const fn dialogue_advances(&self) -> &'a [DialogueActivationId] {
        self.dialogue_advances
    }

    pub const fn need_states(&self) -> &'a [RuntimeNeedState] {
        self.need_states
    }

    pub const fn task_events(&self) -> &'a [RuntimeTaskIngress] {
        self.task_events
    }

    pub const fn audio_events(&self) -> &'a [AudioEvent] {
        self.audio_events
    }

    pub const fn host_call_results(&self) -> &'a [RuntimeHostCallResult] {
        self.host_call_results
    }

    pub const fn line_outcomes(&self) -> &'a [crate::presentation::RuntimeLineHostOutcome] {
        self.line_outcomes
    }

    pub const fn root_events(&self) -> &'a [RootEventInput] {
        self.root_events
    }
}

/// An input rejection leaves the existing work retryable. A failed root
/// cannot accept another step, even when the next event batch is empty.
pub(crate) enum RootStepRefusal {
    Rejected,
    Failed(String),
}

impl RuntimeStepOutput {
    pub(crate) fn admit_root_events(
        &mut self,
        root: Option<&mut crate::root::RootRuntime>,
        events: Vec<RootEventInput>,
        program: crate::program_types::RuntimeProgramTypes<'_>,
    ) -> Result<(), RootStepRefusal> {
        use crate::root::RootRuntimeError;
        let Some(root) = root else {
            if events.is_empty() {
                return Ok(());
            }
            self.diagnostics.push(RuntimeDiagnostic::categorized(
                RuntimeDiagnosticCategory::Input,
                "non-stateful runtime entry cannot accept root events",
            ));
            return Err(RootStepRefusal::Rejected);
        };
        let result = if root.active().pending_command_count() != 0 {
            Err(RootRuntimeError::PendingCommandsAwaitingDispatch)
        } else {
            root.ingress(events, program)
        };
        let Err(error) = result else {
            return Ok(());
        };
        let message = error.to_string();
        let (category, refusal) = match error {
            RootRuntimeError::InvalidEvent(_)
            | RootRuntimeError::EventQueueLimit { .. }
            | RootRuntimeError::TransitionSequenceExhausted
            | RootRuntimeError::PendingCommandsAwaitingDispatch => {
                (RuntimeDiagnosticCategory::Input, RootStepRefusal::Rejected)
            }
            _ => (
                RuntimeDiagnosticCategory::Internal,
                RootStepRefusal::Failed(message.clone()),
            ),
        };
        self.diagnostics
            .push(RuntimeDiagnostic::categorized(category, message));
        Err(refusal)
    }
}

impl RuntimeStepOutput {
    pub(crate) fn record_task_deliveries(&mut self, events: &[TaskEvent]) {
        self.task_deliveries
            .extend(events.iter().map(TaskDelivery::from));
    }

    /// Work that requires a host adapter before its pending operation can resume.
    pub(crate) fn has_host_requests(&self) -> bool {
        !self.requests.tasks.is_empty()
            || !self.requests.program_task_completions.is_empty()
            || !self.requests.audio.is_empty()
            || !self.requests.cancel_scopes.is_empty()
            || !self.requests.ensure_content.is_empty()
            || !self.requests.host_calls.is_empty()
            || !self.requests.line_commands.is_empty()
    }

    /// The shared Game-mode boundary. Observations do not publish presentation.
    pub(crate) fn has_presentation_visible_output(&self) -> bool {
        self.flow_events.iter().any(|event| {
            matches!(
                event,
                FlowEvent::DialogueLine { .. }
                    | FlowEvent::DialogueAbandoned { .. }
                    | FlowEvent::LineCancelled { .. }
                    | FlowEvent::ChoicePresented { .. }
                    | FlowEvent::ChoiceSelected { .. }
                    | FlowEvent::AwaitStarted { .. }
                    | FlowEvent::AwaitProgress { .. }
            )
        }) || self.effects.line.iter().any(|effect| {
            !matches!(
                effect,
                LineEffectRequest::Log(_)
                    | LineEffectRequest::SignalWrite(_)
                    | LineEffectRequest::MetricWrite(_)
                    | LineEffectRequest::EmitEvent(_)
            )
        })
    }

    pub fn writer(&mut self) -> RuntimeStepOutputSink<'_> {
        RuntimeStepOutputSink::new(self)
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.task_deliveries.extend(other.task_deliveries);
        self.diagnostics.extend(other.diagnostics);
        self.flow_events.extend(other.flow_events);
        self.effects.line.extend(other.effects.line);
        self.effects
            .stream_events
            .extend(other.effects.stream_events);
        self.requests.tasks.extend(other.requests.tasks);
        self.requests
            .program_task_completions
            .extend(other.requests.program_task_completions);
        self.requests.audio.extend(other.requests.audio);
        self.requests
            .cancel_scopes
            .extend(other.requests.cancel_scopes);
        self.requests
            .ensure_content
            .extend(other.requests.ensure_content);
        self.requests.host_calls.extend(other.requests.host_calls);
        self.requests
            .line_commands
            .extend(other.requests.line_commands);
        self.root_initializations.extend(other.root_initializations);
        self.root_transitions.extend(other.root_transitions);
        self.root_commands.extend(other.root_commands);
    }
}

impl Default for RuntimeStepBudget {
    fn default() -> Self {
        Self { max_ops: 1 }
    }
}

impl Default for RuntimeStepOptions {
    fn default() -> Self {
        Self {
            mode: RuntimeStepMode::default(),
            budget: RuntimeStepBudget::default(),
            max_new_task_requests: usize::MAX,
        }
    }
}

impl<'a> RuntimeStepOutputSink<'a> {
    pub const fn new(output: &'a mut RuntimeStepOutput) -> Self {
        Self { output }
    }

    pub fn output(&self) -> &RuntimeStepOutput {
        self.output
    }

    pub fn output_mut(&mut self) -> &mut RuntimeStepOutput {
        self.output
    }

    pub fn push_diagnostic(&mut self, message: impl Into<String>) {
        self.output
            .diagnostics
            .push(RuntimeDiagnostic::new(message));
    }

    pub fn merge(&mut self, other: RuntimeStepOutput) {
        self.output.merge(other);
    }
}
