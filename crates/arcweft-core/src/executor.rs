use crate::aot::AotProgram;
use crate::awbc::product_step::{
    AwbcProductExecutorSaveSnapshot, AwbcProductExecutorSnapshot, AwbcProductProgram,
    AwbcProductSaveError, AwbcProductSnapshotRestoreTarget, AwbcProductStepBuildError,
    AwbcProductStepExecutor,
};
use crate::awbc::schema::{AwbcEntryId, AwbcFunctionId, AwbcProgram};
use crate::engine::{
    Engine, EngineStartError, FlowFiber, FlowFiberStatus, NativeEngineSaveError,
    NativeEngineSaveSnapshot,
};
use crate::entry::ActiveEntrySnapshotV1;
use crate::plan::{EntryRuntimeId, RuntimeFlowInvocation, RuntimePlan};
use crate::pure::RuntimeCallBackend;
use crate::root::{
    RootRuntimeError, RootSaveBlockers, RootStateSnapshotV1, RuntimeCommandEnvelope,
};
use crate::step::{RuntimeStepInput, RuntimeStepOptions, RuntimeStepResult};
use crate::task::{
    GenerationId, NeedId, RuntimeRecoverableTaskDispatch, RuntimeTimeoutReload, TaskId,
};
use std::sync::Arc;
use thiserror::Error;

/// Sans I/O execution boundary used by CLI, LSP, tests, and future adapters.
///
/// The trait is intentionally small: the VM remains the semantic source of
/// truth, while hosts can depend on this boundary instead of the concrete
/// engine type.
pub trait RuntimeExecutor {
    fn step(&mut self, input: RuntimeStepInput, options: RuntimeStepOptions) -> RuntimeStepResult;

    fn fiber(&self) -> &FlowFiber;
}

/// Runtime executor backed by the built-in Arcweft VM.
#[derive(Debug, PartialEq)]
pub(crate) struct VmExecutor {
    engine: Engine,
}

/// AOT executor boundary backed by a typed AOT program artifact.
///
/// The current backend runs through the VM-compatible state machine after AOT
/// shape analysis. Generated dispatch can replace that backend without changing
/// host-facing executor selection.
#[derive(Debug, PartialEq)]
pub(crate) struct AotExecutor {
    program: AotProgram,
    vm: VmExecutor,
    fast_path_ops: usize,
}

/// Runtime executor backed by canonical product AWBC.
#[derive(Debug, PartialEq)]
pub(crate) struct AwbcProductExecutor {
    vm: AwbcProductStepExecutor,
}

/// Product-facing execution tier selected through the shared executor facade.
///
/// Each tier selects its actual executable representation. Product AWBC must
/// receive its original executable; a RuntimePlan cannot initialize that tier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArcweftExecutionTier {
    RuntimePlanVm,
    StructuredAot,
    AwbcProduct,
}

impl ArcweftExecutionTier {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RuntimePlanVm => "runtime_plan_vm",
            Self::StructuredAot => "structured_aot",
            Self::AwbcProduct => "awbc_product",
        }
    }

    #[must_use]
    pub const fn is_vm_first(self) -> bool {
        matches!(self, Self::RuntimePlanVm | Self::AwbcProduct)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ArcweftRuntimeExecutorSnapshot {
    /// RuntimePlan VM and Structured AOT share the same retained execution state.
    Native(Box<NativeEngineSaveSnapshot>),
    AwbcProduct(AwbcProductExecutorSnapshot),
}

#[derive(Debug, Error)]
#[error("{reason}")]
pub struct ArcweftRuntimeExecutorOwnedRestoreError {
    owner: ArcweftRuntimeExecutor,
    reason: ArcweftRuntimeExecutorSnapshotError,
}

impl ArcweftRuntimeExecutorOwnedRestoreError {
    pub fn into_parts(self) -> (ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshotError) {
        (self.owner, self.reason)
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ArcweftRuntimeExecutorSnapshotError {
    #[error("runtime executor tier `{tier}` cannot use Product AWBC snapshots")]
    UnsupportedTier { tier: &'static str },
    #[error("executor snapshot tier `{snapshot}` cannot be restored into `{actual}`")]
    TierMismatch {
        snapshot: &'static str,
        actual: &'static str,
    },
    #[error("executor save requires quiescence for Need identities {needs:?}")]
    NeedsQuiescence { needs: Vec<NeedId> },
    #[error("Native snapshot error: {message}")]
    Native { message: String },
    #[error("product AWBC snapshot error: {message}")]
    ProductAwbc { message: String },
    #[error("executor root snapshot error: {message}")]
    Root { message: String },
}

impl From<AwbcProductStepBuildError> for ArcweftRuntimeExecutorSnapshotError {
    fn from(error: AwbcProductStepBuildError) -> Self {
        match error {
            AwbcProductStepBuildError::RootSnapshot { message } => Self::Root { message },
            error => Self::ProductAwbc {
                message: error.to_string(),
            },
        }
    }
}

impl From<NativeEngineSaveError> for ArcweftRuntimeExecutorSnapshotError {
    fn from(error: NativeEngineSaveError) -> Self {
        match error {
            NativeEngineSaveError::NeedsQuiescence { needs } => Self::NeedsQuiescence { needs },
            NativeEngineSaveError::Root(error) => Self::Root {
                message: error.to_string(),
            },
            error => Self::Native {
                message: error.to_string(),
            },
        }
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ArcweftRuntimeExecutorBuildError {
    #[error("execution tier `{tier}` requires an AWBC product")]
    TierRequiresAwbc { tier: &'static str },
}

/// Refusal of an external typed Action before mailbox or execution changes.
#[derive(Clone, Debug, Error, PartialEq)]
pub enum RuntimeActionEmissionError {
    #[error(transparent)]
    Value(#[from] Box<crate::value::AwbcRuntimeValueSnapshotError>),
    #[error("Action ingress retained execution is invalid: {diagnostic:?}")]
    Execution {
        diagnostic: crate::step::RuntimeDiagnostic,
    },
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ArcweftRuntimeExecutorGenerationError {
    #[error("runtime generation cannot move backward (current {current}, requested {requested})")]
    Backward { current: u64, requested: u64 },
    #[error("Product AWBC generation rebind failed: {message}")]
    ProductAwbc { message: String },
}

/// Shared runtime executor facade used by application-facing crates.
///
/// The facade owns concrete executor construction so runtime hosts, CLI paths,
/// native players, and development runners do not wire concrete engines
/// directly.
#[derive(Debug, PartialEq)]
pub struct ArcweftRuntimeExecutor {
    inner: ArcweftRuntimeExecutorInner,
}

#[derive(Debug, PartialEq)]
enum ArcweftRuntimeExecutorInner {
    RuntimePlanVm(VmExecutor),
    StructuredAot(AotExecutor),
    AwbcProduct(Box<AwbcProductExecutor>),
    /// Exists only while an owning restore transaction has moved its sole
    /// executor out of the facade. It is never exposed as a runnable tier.
    Vacant,
}

impl VmExecutor {
    pub(crate) fn new(plan: RuntimePlan) -> Self {
        Self::new_with_generation(plan, GenerationId::new(0))
    }

    pub(crate) fn new_with_generation(
        plan: impl Into<Arc<RuntimePlan>>,
        generation: GenerationId,
    ) -> Self {
        Self {
            engine: Engine::new_with_generation(plan, generation),
        }
    }

    pub(crate) fn from_flow_invocation(
        invocation: RuntimeFlowInvocation,
    ) -> Result<Self, EngineStartError> {
        Self::from_flow_invocation_with_generation(invocation, GenerationId::new(0))
    }

    pub(crate) fn from_flow_invocation_with_generation(
        invocation: RuntimeFlowInvocation,
        generation: GenerationId,
    ) -> Result<Self, EngineStartError> {
        Engine::for_flow_invocation_with_generation(invocation, generation)
            .map(|engine| Self { engine })
    }

    pub(crate) const fn engine(&self) -> &Engine {
        &self.engine
    }

    pub(crate) const fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    pub(crate) fn start_entry(&mut self, entry: &EntryRuntimeId) -> Result<(), EngineStartError> {
        self.engine.start_entry(entry)
    }

    pub(crate) fn step_with_pure_backend(
        &mut self,
        input: RuntimeStepInput,
        options: RuntimeStepOptions,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> RuntimeStepResult {
        self.engine
            .step_with_pure_backend(input, options, pure_backend)
    }
}

impl AotExecutor {
    pub(crate) fn new(plan: RuntimePlan) -> Self {
        Self::new_with_generation(plan, GenerationId::new(0))
    }

    pub(crate) fn new_with_generation(
        plan: impl Into<Arc<RuntimePlan>>,
        generation: GenerationId,
    ) -> Self {
        let plan = plan.into();
        let program = AotProgram::from_runtime_plan(&plan);
        let vm = VmExecutor::new_with_generation(plan, generation);
        Self {
            program,
            vm,
            fast_path_ops: 0,
        }
    }

    pub(crate) fn from_flow_invocation(
        invocation: RuntimeFlowInvocation,
    ) -> Result<Self, EngineStartError> {
        Self::from_flow_invocation_with_generation(invocation, GenerationId::new(0))
    }

    pub(crate) fn from_flow_invocation_with_generation(
        invocation: RuntimeFlowInvocation,
        generation: GenerationId,
    ) -> Result<Self, EngineStartError> {
        let program = AotProgram::from_runtime_plan(invocation.plan());
        let vm = VmExecutor::from_flow_invocation_with_generation(invocation, generation)?;
        Ok(Self {
            program,
            vm,
            fast_path_ops: 0,
        })
    }

    pub(crate) const fn fast_path_ops(&self) -> usize {
        self.fast_path_ops
    }

    pub(crate) fn start_entry(&mut self, entry: &EntryRuntimeId) -> Result<(), EngineStartError> {
        self.vm.start_entry(entry)
    }

    pub(crate) fn step_with_pure_backend(
        &mut self,
        input: RuntimeStepInput,
        options: RuntimeStepOptions,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> RuntimeStepResult {
        if self
            .vm
            .engine()
            .can_start_aot_linear_step(&self.program, &input)
        {
            let (result, fast_path_ops) = self
                .vm
                .engine_mut()
                .step_prechecked_aot_linear_with_pure_backend(&self.program, options, pure_backend);
            self.fast_path_ops += fast_path_ops;
            return result;
        }
        self.vm.step_with_pure_backend(input, options, pure_backend)
    }
}

impl AwbcProductExecutor {
    pub(crate) fn snapshot_for_save(
        &self,
    ) -> Result<AwbcProductExecutorSnapshot, AwbcProductSaveError> {
        self.vm.snapshot_for_save()
    }
}

impl ArcweftRuntimeExecutor {
    /// Moves the sole Product executor into a restore transaction, leaving a
    /// non-runnable slot that must be filled before the session is observed.
    pub fn take_product_for_restore(&mut self) -> Option<Self> {
        if !matches!(self.inner, ArcweftRuntimeExecutorInner::AwbcProduct(_)) {
            return None;
        }
        Some(Self {
            inner: std::mem::replace(&mut self.inner, ArcweftRuntimeExecutorInner::Vacant),
        })
    }

    pub fn install_after_restore(&mut self, restored: Self) {
        assert!(matches!(self.inner, ArcweftRuntimeExecutorInner::Vacant));
        self.inner = restored.inner;
    }
    /// Selects the ambient locale for subsequent native or Product AWBC
    /// formatter attempts. In-flight AWBC attempts retain their start locale.
    pub fn set_format_context(&mut self, context: crate::value::RuntimeFormatContext) {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.set_format_context(context);
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.set_format_context(context);
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.set_format_context(context);
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    #[must_use]
    pub fn format_context(&self) -> &crate::value::RuntimeFormatContext {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.format_context()
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.format_context()
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.format_context(),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    pub fn from_runtime_plan(
        plan: impl Into<Arc<RuntimePlan>>,
        tier: ArcweftExecutionTier,
    ) -> Result<Self, ArcweftRuntimeExecutorBuildError> {
        Self::from_runtime_plan_with_generation(plan, tier, GenerationId::new(0))
    }

    pub fn from_runtime_plan_with_generation(
        plan: impl Into<Arc<RuntimePlan>>,
        tier: ArcweftExecutionTier,
        generation: GenerationId,
    ) -> Result<Self, ArcweftRuntimeExecutorBuildError> {
        let plan = plan.into();
        Ok(match tier {
            ArcweftExecutionTier::RuntimePlanVm => {
                Self::from_inner(ArcweftRuntimeExecutorInner::RuntimePlanVm(
                    VmExecutor::new_with_generation(plan, generation),
                ))
            }
            ArcweftExecutionTier::StructuredAot => {
                Self::from_inner(ArcweftRuntimeExecutorInner::StructuredAot(
                    AotExecutor::new_with_generation(plan, generation),
                ))
            }
            ArcweftExecutionTier::AwbcProduct => {
                return Err(ArcweftRuntimeExecutorBuildError::TierRequiresAwbc {
                    tier: tier.as_str(),
                });
            }
        })
    }

    pub fn from_runtime_flow_invocation(
        invocation: RuntimeFlowInvocation,
        tier: ArcweftExecutionTier,
    ) -> Result<Self, EngineStartError> {
        Self::from_runtime_flow_invocation_with_generation(invocation, tier, GenerationId::new(0))
    }

    pub fn from_runtime_flow_invocation_with_generation(
        invocation: RuntimeFlowInvocation,
        tier: ArcweftExecutionTier,
        generation: GenerationId,
    ) -> Result<Self, EngineStartError> {
        match tier {
            ArcweftExecutionTier::RuntimePlanVm => {
                VmExecutor::from_flow_invocation_with_generation(invocation, generation)
                    .map(ArcweftRuntimeExecutorInner::RuntimePlanVm)
                    .map(Self::from_inner)
            }
            ArcweftExecutionTier::StructuredAot => {
                AotExecutor::from_flow_invocation_with_generation(invocation, generation)
                    .map(ArcweftRuntimeExecutorInner::StructuredAot)
                    .map(Self::from_inner)
            }
            ArcweftExecutionTier::AwbcProduct => Err(EngineStartError::InvalidFlowInvocation {
                message: "RuntimePlan Flow invocation cannot initialize a Product AWBC executor"
                    .to_owned(),
            }),
        }
    }

    pub fn from_awbc_product(
        program: AwbcProgram,
        entry: AwbcEntryId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::from_awbc_product_arc(Arc::new(program), entry)
    }

    /// Starts Product AWBC with an exact executable lease shared by its
    /// generation-local consumers.
    pub fn from_awbc_product_arc(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::from_awbc_product_arc_with_generation(program, entry, GenerationId::new(0))
    }

    pub fn from_awbc_product_arc_with_generation(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let vm =
            AwbcProductStepExecutor::for_entry_arc_with_generation(program, entry, 64, generation)?;
        Ok(Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(
            Box::new(AwbcProductExecutor { vm }),
        )))
    }

    /// Starts an entry using the product's original, fully admitted owner.
    pub fn from_admitted_awbc_product(
        program: AwbcProductProgram,
        entry: AwbcEntryId,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let vm = AwbcProductStepExecutor::for_admitted_entry(program, entry, 64, generation)?;
        Ok(Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(
            Box::new(AwbcProductExecutor { vm }),
        )))
    }

    /// Restores an exact Product entry from its inert image and original admitted
    /// executable. No new entry invocation is constructed during restore.
    ///
    /// # Errors
    ///
    /// Rejects an invalid entry, frame, or retained value before making it runnable.
    pub fn restore_admitted_awbc_product_entry(
        program: AwbcProductProgram,
        snapshot: AwbcProductExecutorSnapshot,
        entry: &ActiveEntrySnapshotV1,
        format_context: crate::value::RuntimeFormatContext,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let vm = AwbcProductStepExecutor::restore_admitted_entry_snapshot(
            program,
            snapshot,
            entry,
            format_context,
        )?;
        Ok(Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(
            Box::new(AwbcProductExecutor { vm }),
        )))
    }

    /// Starts Product AWBC with the non-serialized plain-text Content proof
    /// supplied by a validated bundle/catalog join.
    pub fn from_awbc_product_arc_with_plain_text_context_proof(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        proof: crate::value::RuntimeDialoguePlainTextContextTemplateProof,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::from_awbc_product_arc_with_plain_text_context_proof_and_generation(
            program,
            entry,
            proof,
            GenerationId::new(0),
        )
    }

    pub fn from_awbc_product_arc_with_plain_text_context_proof_and_generation(
        program: Arc<AwbcProgram>,
        entry: AwbcEntryId,
        proof: crate::value::RuntimeDialoguePlainTextContextTemplateProof,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let vm =
            AwbcProductStepExecutor::for_entry_arc_with_plain_text_context_proof_and_generation(
                program, entry, 64, generation, proof,
            )?;
        Ok(Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(
            Box::new(AwbcProductExecutor { vm }),
        )))
    }

    /// Consumes an externally sealed Flow input packet and revalidates it under
    /// the selected Product executable. The source plan's admission does not
    /// authorize values or coordinates in the Product program.
    pub fn from_awbc_product_flow_invocation(
        program: Arc<AwbcProgram>,
        invocation: RuntimeFlowInvocation,
        proof: Option<crate::value::RuntimeDialoguePlainTextContextTemplateProof>,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let program = AwbcProductProgram::admit(
            program,
            crate::awbc::verify::AwbcVerifyBudget::default(),
            crate::awbc::verify::AwbcVerifyContext {
                require_entrypoint: false,
                ..Default::default()
            },
            crate::plan::RuntimeTaskSourceArtifactLimits::default(),
            None,
        )?;
        let program = match proof {
            Some(proof) => program.with_plain_text_context_template_proof(proof)?,
            None => program,
        };
        Self::from_admitted_awbc_product_flow_invocation(program, invocation)
    }

    /// Transfers a checked Flow packet under the actual admitted executable.
    pub fn from_admitted_awbc_product_flow_invocation(
        program: AwbcProductProgram,
        invocation: RuntimeFlowInvocation,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let (_source_plan, flow, bindings) = invocation.into_parts();
        let vm = AwbcProductStepExecutor::for_admitted_flow_invocation(
            program,
            &flow,
            bindings,
            64,
            GenerationId::new(0),
        )?;
        Ok(Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(
            Box::new(AwbcProductExecutor { vm }),
        )))
    }

    pub fn from_awbc_product_function(
        program: AwbcProgram,
        entry: AwbcEntryId,
        function: AwbcFunctionId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        Self::from_awbc_product_function_with_generation(
            program,
            entry,
            function,
            GenerationId::new(0),
        )
    }

    pub fn from_awbc_product_function_with_generation(
        program: AwbcProgram,
        entry: AwbcEntryId,
        function: AwbcFunctionId,
        generation: GenerationId,
    ) -> Result<Self, AwbcProductStepBuildError> {
        let vm = AwbcProductStepExecutor::for_function_invocation_with_generation(
            program,
            entry,
            function,
            [],
            64,
            generation,
        )?;
        Ok(Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(
            Box::new(AwbcProductExecutor { vm }),
        )))
    }

    pub fn tier(&self) -> ArcweftExecutionTier {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_) => ArcweftExecutionTier::RuntimePlanVm,
            ArcweftRuntimeExecutorInner::StructuredAot(_) => ArcweftExecutionTier::StructuredAot,
            ArcweftRuntimeExecutorInner::AwbcProduct(_) => ArcweftExecutionTier::AwbcProduct,
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Reports the observable fiber status without advancing runtime work.
    #[must_use]
    pub fn fiber_status(&self) -> FlowFiberStatus {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(vm)
            | ArcweftRuntimeExecutorInner::StructuredAot(AotExecutor { vm, .. }) => {
                vm.engine.effective_fiber_status()
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.effective_status(),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Admits a host-owned catalog call through this execution's sole journal.
    pub fn admit_host_call(
        &mut self,
        start: crate::step::RuntimeHostCallStart,
    ) -> Result<crate::step::RuntimeHostCallRequest, crate::task::NeedProducerAdmissionError> {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.admit_host_call(start)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.admit_host_call(start)
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.admit_host_call(start)
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Stages completed direct replies under their original Product receipts.
    /// Rejection leaves the caller's whole batch in place.
    pub fn queue_product_host_call_results(
        &mut self,
        results: &mut Vec<crate::step::RuntimeHostCallResult>,
    ) -> Result<(), AwbcProductStepBuildError> {
        let ArcweftRuntimeExecutorInner::AwbcProduct(executor) = &mut self.inner else {
            return Err(AwbcProductStepBuildError::RestoreSnapshot {
                message: "direct reply staging requires the Product executor".into(),
            });
        };
        executor.vm.queue_host_call_results(results)
    }

    /// Reports whether the current Product execution still owns a call receipt.
    pub fn product_has_pending_host_calls(&self) -> bool {
        matches!(&self.inner, ArcweftRuntimeExecutorInner::AwbcProduct(executor)
            if executor.vm.has_pending_host_calls())
    }

    /// Reports whether a Product call still needs a response from another owner.
    pub fn product_has_unanswered_host_calls(&self) -> bool {
        matches!(&self.inner, ArcweftRuntimeExecutorInner::AwbcProduct(executor)
            if executor.vm.has_unanswered_host_calls())
    }

    /// Borrows the Product owner's lifetime requirement; other tiers return None.
    #[must_use]
    pub fn product_requires_runtime_generation_pin(&self) -> Option<bool> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                Some(executor.vm.requires_runtime_generation_pin())
            }
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_)
            | ArcweftRuntimeExecutorInner::StructuredAot(_)
            | ArcweftRuntimeExecutorInner::Vacant => None,
        }
    }

    #[must_use]
    pub fn generation(&self) -> GenerationId {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => executor.engine.generation(),
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => executor.vm.engine.generation(),
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.runtime_generation(),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Returns recoverable Host and Program dispatches with their original
    /// accepted identity and execution ownership.
    #[must_use]
    pub fn recoverable_dispatches(&self) -> Vec<RuntimeRecoverableTaskDispatch> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.recoverable_dispatches()
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.recoverable_dispatches()
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.recoverable_dispatches()
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Returns the exact unacknowledged voice commands for a fresh output host.
    /// Call after cold restore, before the host begins delivering outcomes.
    #[must_use]
    pub fn pending_voice_commands(&self) -> Vec<crate::presentation::RuntimeLineHostCommand> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.pending_voice_commands()
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.pending_voice_commands()
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.pending_voice_commands()
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Reads outstanding stage commands from the original line ledger.
    #[must_use]
    pub fn pending_stage_commands(&self) -> Vec<crate::presentation::RuntimeStageCommand> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.pending_stage_commands().cloned().collect()
            }
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.pending_stage_commands()
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.pending_stage_commands()
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Borrows the actor leases retained in the exact line ledgers.
    #[must_use]
    pub fn stage_actor_leases(&self) -> Vec<&crate::line_task::RuntimeHandleLease> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.stage_actor_leases().collect()
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.stage_actor_leases().collect()
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.stage_actor_leases().collect()
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Borrows Stage outcomes already admitted to the executor's line inbox.
    #[must_use]
    pub fn queued_stage_outcomes(&self) -> Vec<&crate::presentation::RuntimeStageCommandOutcome> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.queued_stage_outcomes().collect()
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.queued_stage_outcomes().collect()
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.queued_stage_outcomes().collect()
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Returns the owning generation for a producer task request. Ordinary
    /// AwaitMany requests have no registry launch and use the current pin.
    #[must_use]
    pub fn task_generation(&self, task: &TaskId) -> Option<GenerationId> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.need_producer_generation_for_task(task)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.need_producer_generation_for_task(task)
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.task_generation(task),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Selects the original Source or issuing executable at the Product
    /// dispatch boundary. Callers retain the lease with the outstanding work.
    pub fn product_program_owner_at_task_dispatch(
        &self,
        task: &crate::task::TaskSubmission,
    ) -> Option<crate::task::RuntimeProgramOwner> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.program_owner_at_task_dispatch(task)
            }
            _ => None,
        }
    }

    /// Reports active producer Needs that must finish before a session save.
    #[must_use]
    pub fn quiescence_blocking_needs(&self) -> Vec<NeedId> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.quiescence_blocking_needs()
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.quiescence_blocking_needs()
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.quiescence_blocking_needs()
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Cancels the local deadline producer selected by an accepted Task or
    /// scope selector. Its source continues under its own cancellation owner.
    pub fn cancel_local_need_timeouts(
        &mut self,
        target: &crate::task::RuntimeTaskCancelTarget,
    ) -> crate::task::RuntimeTaskCancelOutcome {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.cancel_need_timeouts(target)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.cancel_need_timeouts(target)
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.cancel_need_timeouts(target)
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Validates a borrowed batch against the original runtime owner before
    /// a Driver advances its projection of the accepted dispatch.
    pub fn inspect_task_ingress(
        &self,
        packets: &[crate::task::RuntimeTaskIngress],
    ) -> Result<(), crate::task::TaskCompletionError> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.inspect_task_ingress(packets)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine.inspect_task_ingress(packets)
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.inspect_task_ingress(packets)
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Requests cancellation on the actual Program fibers selected by the host.
    /// Their terminal reports are emitted after runtime cleanup.
    pub fn request_program_task_cancellations(
        &mut self,
        target: &crate::task::RuntimeTaskCancelTarget,
    ) -> usize {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.request_program_task_cancellations(target)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => executor
                .vm
                .engine
                .request_program_task_cancellations(target),
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.request_program_task_cancellations(target)
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Rebinds the generation used by future Need producer admissions.
    /// Existing launches retain their original generation and identifiers.
    /// Rebinding to the current generation is an idempotent no-op.
    pub fn rebind_generation(
        &mut self,
        generation: GenerationId,
    ) -> Result<(), ArcweftRuntimeExecutorGenerationError> {
        let current = self.generation();
        if generation < current {
            return Err(ArcweftRuntimeExecutorGenerationError::Backward {
                current: current.get(),
                requested: generation.get(),
            });
        }
        if generation == current {
            return Ok(());
        }
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine_mut().rebind_generation(generation);
                Ok(())
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine_mut().rebind_generation(generation);
                Ok(())
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor
                .vm
                .rebind_generation(generation)
                .map_err(|error| ArcweftRuntimeExecutorGenerationError::ProductAwbc {
                    message: error.to_string(),
                }),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    pub fn start_structured_entry(
        &mut self,
        entry: &EntryRuntimeId,
    ) -> Result<(), EngineStartError> {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => executor.start_entry(entry),
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => executor.start_entry(entry),
            ArcweftRuntimeExecutorInner::AwbcProduct(_) => {
                Err(EngineStartError::EntryDoesNotSelectFlow {
                    entry: entry.canonical_label(),
                })
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Returns the canonical program that owns Product AWBC fiber values.
    pub fn product_awbc_program(&self) -> Option<&AwbcProgram> {
        self.admitted_product_awbc_program()
            .map(|program| &**program)
    }

    /// Borrows the admitted executable together with its actual original Source.
    pub fn admitted_product_awbc_program(
        &self,
    ) -> Option<&crate::awbc::product_step::AwbcProductProgram> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                Some(executor.vm.admitted_program())
            }
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_)
            | ArcweftRuntimeExecutorInner::StructuredAot(_)
            | ArcweftRuntimeExecutorInner::Vacant => None,
        }
    }

    /// Preserves the session-wide direct call sequence when installing a fresh
    /// Product foreground. Outstanding results must never match a later call.
    pub fn inherit_product_host_call_sequence(&mut self, previous: &Self) {
        let (
            ArcweftRuntimeExecutorInner::AwbcProduct(next),
            ArcweftRuntimeExecutorInner::AwbcProduct(previous),
        ) = (&mut self.inner, &previous.inner)
        else {
            unreachable!("Product foreground requires Product executors");
        };
        next.vm.inherit_host_call_sequence(&previous.vm);
    }

    /// Selects this executor's complete authority for one retained group.
    /// Product values keep its admitted Source; Native values keep the exact
    /// `RuntimePlan` owner. Neither path creates a second allowance for fields.
    pub fn retained_value_admission(
        &self,
        limits: crate::entry::RuntimeSchemaLimits,
    ) -> crate::value::RuntimeRetainedValueAdmission {
        match self.admitted_product_awbc_program() {
            Some(program) => program.retained_value_admission(limits),
            None => crate::value::RuntimeRetainedValueAdmission::for_program(
                self.program_owner(),
                limits,
            ),
        }
    }

    /// Borrows every live Product value for external catalog validation.
    /// The caller must have selected the Product tier.
    pub fn visit_product_live_runtime_values<E>(
        &self,
        visitor: impl FnMut(&crate::value::RuntimeValue) -> Result<(), E>,
    ) -> Result<(), E> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.visit_live_runtime_values(visitor)
            }
            _ => unreachable!("Product live-value visitor requires Product executor"),
        }
    }

    pub fn product_inert_rollback_image(
        &self,
    ) -> Result<AwbcProductExecutorSnapshot, ArcweftRuntimeExecutorSnapshotError> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor
                .vm
                .inert_rollback_image()
                .map_err(|error| ArcweftRuntimeExecutorSnapshotError::ProductAwbc {
                    message: error.to_string(),
                }),
            _ => unreachable!("Product rollback image requires Product executor"),
        }
    }

    /// Restores an exact selected entry and its retained producer identities.
    pub fn restore_product_rollback_image(
        self,
        image: AwbcProductExecutorSnapshot,
        entry: &ActiveEntrySnapshotV1,
    ) -> Result<Self, ArcweftRuntimeExecutorOwnedRestoreError> {
        self.restore_snapshot_with_policy(
            ArcweftRuntimeExecutorSnapshot::AwbcProduct(image),
            crate::task::NeedProducerRestorePolicy::Rollback,
            AwbcProductSnapshotRestoreTarget::Entry(entry),
        )
    }

    /// Restores an inert image under this executor's current invocation.
    /// Explicit Flow invocations have no selected Entry. The Product admission
    /// still checks the exact program, retained group and invocation target.
    pub fn restore_current_product_rollback_image(
        self,
        image: AwbcProductExecutorSnapshot,
    ) -> Result<Self, ArcweftRuntimeExecutorOwnedRestoreError> {
        self.restore_snapshot_with_policy(
            ArcweftRuntimeExecutorSnapshot::AwbcProduct(image),
            crate::task::NeedProducerRestorePolicy::Rollback,
            AwbcProductSnapshotRestoreTarget::CurrentInvocation,
        )
    }

    /// Retains the exact selected program for an asynchronous host result.
    pub fn program_owner(&self) -> crate::task::RuntimeProgramOwner {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                crate::task::RuntimeProgramOwner::Plan(executor.engine.program_plan())
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                crate::task::RuntimeProgramOwner::Plan(executor.vm.engine.program_plan())
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                crate::task::RuntimeProgramOwner::Awbc(executor.vm.program_arc())
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Moves one original Action record into this session's existing FIFO.
    /// The complete retained execution and candidate are admitted before queue
    /// publication. This neither advances the clock nor executes a Flow.
    pub fn emit_action(
        &mut self,
        payload_type: crate::pattern::RuntimeSemanticTypeId,
        payload: crate::value::RuntimeValue,
    ) -> Result<(), RuntimeActionEmissionError> {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine.emit_external_action(payload_type, payload)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => executor
                .vm
                .engine
                .emit_external_action(payload_type, payload),
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.emit_external_action(payload_type, payload)
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Installs a code-compatible Product AWBC program while preserving the
    /// current executor, fiber, and durable root transaction state.
    pub fn replace_product_awbc_program(
        &mut self,
        program: AwbcProgram,
    ) -> Result<(), AwbcProductStepBuildError> {
        self.replace_product_awbc_program_arc(Arc::new(program))
    }

    /// Rebinds a compatible exact lease while retaining the live fiber state.
    pub fn replace_product_awbc_program_arc(
        &mut self,
        program: Arc<AwbcProgram>,
    ) -> Result<(), AwbcProductStepBuildError> {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.replace_program_preserving_state_arc(program)
            }
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_)
            | ArcweftRuntimeExecutorInner::StructuredAot(_)
            | ArcweftRuntimeExecutorInner::Vacant => {
                Err(AwbcProductStepBuildError::RestoreSnapshot {
                    message: "code-compatible Product AWBC replacement requires Product AWBC tier"
                        .to_owned(),
                })
            }
        }
    }

    /// Rebinds a compatible Product AWBC lease and its bundle-certified
    /// plain-text Content proof while retaining live fiber state.
    pub fn replace_product_awbc_program_arc_with_plain_text_context_proof(
        &mut self,
        program: Arc<AwbcProgram>,
        proof: crate::value::RuntimeDialoguePlainTextContextTemplateProof,
    ) -> Result<(), AwbcProductStepBuildError> {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor
                .vm
                .replace_program_preserving_state_arc_with_plain_text_context_proof(program, proof),
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_)
            | ArcweftRuntimeExecutorInner::StructuredAot(_)
            | ArcweftRuntimeExecutorInner::Vacant => {
                Err(AwbcProductStepBuildError::RestoreSnapshot {
                    message: "code-compatible Product AWBC replacement requires Product AWBC tier"
                        .to_owned(),
                })
            }
        }
    }

    /// Publishes an already admitted code/Source pair only if the current
    /// state is compatible with that exact candidate executable.
    pub fn replace_admitted_product_awbc_program(
        &mut self,
        program: AwbcProductProgram,
    ) -> Result<(), AwbcProductStepBuildError> {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor
                .vm
                .replace_admitted_program_preserving_state(program),
            _ => Err(AwbcProductStepBuildError::RestoreSnapshot {
                message: "code-compatible Product AWBC replacement requires Product AWBC tier"
                    .to_owned(),
            }),
        }
    }

    /// Stages timeout compatibility and any ordinary cancellations for an
    /// admitted Product executable. No live launch is changed here.
    pub fn prepare_product_timeout_reload(
        &self,
        program: &AwbcProductProgram,
    ) -> Result<RuntimeTimeoutReload, AwbcProductStepBuildError> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.prepare_timeout_reload(program)
            }
            _ => Err(AwbcProductStepBuildError::RestoreSnapshot {
                message: "Product timeout replacement requires Product AWBC tier".into(),
            }),
        }
    }

    /// Applies staged cancellations while the original executable is still
    /// installed. The issuance and the independent source retain their owner.
    pub fn commit_product_timeout_reload(&mut self, reload: RuntimeTimeoutReload) {
        if let ArcweftRuntimeExecutorInner::AwbcProduct(executor) = &mut self.inner {
            executor.vm.commit_timeout_reload(reload);
        }
    }

    pub fn fast_path_ops(&self) -> usize {
        match &self.inner {
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => executor.fast_path_ops(),
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_)
            | ArcweftRuntimeExecutorInner::AwbcProduct(_) => 0,
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    pub fn snapshot(
        &self,
    ) -> Result<ArcweftRuntimeExecutorSnapshot, ArcweftRuntimeExecutorSnapshotError> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(vm)
            | ArcweftRuntimeExecutorInner::StructuredAot(AotExecutor { vm, .. }) => Ok(
                ArcweftRuntimeExecutorSnapshot::Native(Box::new(vm.engine.snapshot_for_save()?)),
            ),
            ArcweftRuntimeExecutorInner::AwbcProduct(_) => self
                .snapshot_product_for_save()
                .map(ArcweftRuntimeExecutorSnapshot::AwbcProduct),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Captures a Product snapshot for owners launched directly from AWFB.
    pub fn snapshot_product_for_save(
        &self,
    ) -> Result<AwbcProductExecutorSnapshot, ArcweftRuntimeExecutorSnapshotError> {
        let ArcweftRuntimeExecutorInner::AwbcProduct(executor) = &self.inner else {
            return Err(ArcweftRuntimeExecutorSnapshotError::UnsupportedTier {
                tier: self.tier().as_str(),
            });
        };
        executor.snapshot_for_save().map_err(|error| match error {
            AwbcProductSaveError::NeedsQuiescence { needs } => {
                ArcweftRuntimeExecutorSnapshotError::NeedsQuiescence { needs }
            }
            AwbcProductSaveError::InvalidSnapshot { message } => {
                ArcweftRuntimeExecutorSnapshotError::ProductAwbc { message }
            }
        })
    }

    /// Binds an inert save to the exact admitted Product program and Source leases.
    /// The returned image remains untrusted: the enclosing restore must admit its
    /// complete retained group before constructing any runtime payload or frame.
    pub fn bind_product_save_snapshot(
        &self,
        saved: AwbcProductExecutorSaveSnapshot,
    ) -> Result<AwbcProductExecutorSnapshot, ArcweftRuntimeExecutorSnapshotError> {
        let ArcweftRuntimeExecutorInner::AwbcProduct(executor) = &self.inner else {
            return Err(ArcweftRuntimeExecutorSnapshotError::UnsupportedTier {
                tier: self.tier().as_str(),
            });
        };
        saved
            .into_live_for_program(executor.vm.admitted_program())
            .map_err(ArcweftRuntimeExecutorSnapshotError::from)
    }

    pub fn restore_snapshot(
        self,
        snapshot: ArcweftRuntimeExecutorSnapshot,
    ) -> Result<Self, ArcweftRuntimeExecutorOwnedRestoreError> {
        self.restore_snapshot_with_policy(
            snapshot,
            crate::task::NeedProducerRestorePolicy::Resume,
            AwbcProductSnapshotRestoreTarget::CurrentInvocation,
        )
    }

    /// Replaces the sole owner using an entry contract already selected from
    /// this exact executable. Historical frame generations remain in the image.
    pub fn restore_entry_snapshot(
        self,
        snapshot: ArcweftRuntimeExecutorSnapshot,
        entry: &ActiveEntrySnapshotV1,
    ) -> Result<Self, ArcweftRuntimeExecutorOwnedRestoreError> {
        self.restore_snapshot_with_policy(
            snapshot,
            crate::task::NeedProducerRestorePolicy::Resume,
            AwbcProductSnapshotRestoreTarget::Entry(entry),
        )
    }

    fn restore_snapshot_with_policy(
        mut self,
        snapshot: ArcweftRuntimeExecutorSnapshot,
        policy: crate::task::NeedProducerRestorePolicy,
        target: AwbcProductSnapshotRestoreTarget<'_>,
    ) -> Result<Self, ArcweftRuntimeExecutorOwnedRestoreError> {
        let snapshot = match snapshot {
            ArcweftRuntimeExecutorSnapshot::AwbcProduct(snapshot) => snapshot,
            ArcweftRuntimeExecutorSnapshot::Native(snapshot) => {
                return match self.restore_native_snapshot(*snapshot, target) {
                    Ok(()) => Ok(self),
                    Err(reason) => Err(ArcweftRuntimeExecutorOwnedRestoreError {
                        reason,
                        owner: self,
                    }),
                };
            }
        };
        match self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => match executor
                .vm
                .restore_snapshot_transaction(snapshot, policy, target)
            {
                Ok(vm) => Ok(Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(
                    Box::new(AwbcProductExecutor { vm }),
                ))),
                Err((vm, error)) => Err(ArcweftRuntimeExecutorOwnedRestoreError {
                    owner: Self::from_inner(ArcweftRuntimeExecutorInner::AwbcProduct(Box::new(
                        AwbcProductExecutor { vm },
                    ))),
                    reason: error.into(),
                }),
            },
            inner => {
                let owner = Self::from_inner(inner);
                Err(ArcweftRuntimeExecutorOwnedRestoreError {
                    reason: ArcweftRuntimeExecutorSnapshotError::TierMismatch {
                        snapshot: ArcweftExecutionTier::AwbcProduct.as_str(),
                        actual: owner.tier().as_str(),
                    },
                    owner,
                })
            }
        }
    }

    fn restore_native_snapshot(
        &mut self,
        snapshot: NativeEngineSaveSnapshot,
        target: AwbcProductSnapshotRestoreTarget<'_>,
    ) -> Result<(), ArcweftRuntimeExecutorSnapshotError> {
        let engine = self.native_engine_mut()?;
        if let AwbcProductSnapshotRestoreTarget::Entry(entry) = target
            && engine.selected_entry() != Some(entry)
        {
            return Err(ArcweftRuntimeExecutorSnapshotError::Root {
                message: "restore target differs from the selected Native entry".into(),
            });
        }
        engine.restore_save_snapshot(snapshot).map_err(Into::into)
    }

    /// Restores a Native session after admitting external value and dispatch
    /// custody. The dispatch owner must validate its complete journal before
    /// publishing it. A refused candidate leaves the original executor intact.
    pub fn restore_native_session(
        &mut self,
        snapshot: NativeEngineSaveSnapshot,
        validate_value: impl for<'a> Fn(crate::value::RuntimeBorrowedValue<'a>) -> Result<(), String>
        + Send
        + Sync
        + 'static,
        admit_dispatches: impl FnOnce(&[RuntimeRecoverableTaskDispatch]) -> Result<(), String>,
    ) -> Result<(), ArcweftRuntimeExecutorSnapshotError> {
        let engine = self.native_engine_mut()?;
        let candidate = engine.prepare_save_restore(snapshot, Some(Box::new(validate_value)))?;
        admit_dispatches(&candidate.recoverable_dispatches())
            .map_err(|message| ArcweftRuntimeExecutorSnapshotError::Native { message })?;
        *engine = candidate;
        Ok(())
    }

    fn native_engine_mut(&mut self) -> Result<&mut Engine, ArcweftRuntimeExecutorSnapshotError> {
        let actual = self.tier().as_str();
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(vm)
            | ArcweftRuntimeExecutorInner::StructuredAot(AotExecutor { vm, .. }) => {
                Ok(&mut vm.engine)
            }
            _ => Err(ArcweftRuntimeExecutorSnapshotError::TierMismatch {
                snapshot: "native_plan",
                actual,
            }),
        }
    }

    /// Confirms the exact committed root-command prefix after the driver has
    /// accepted it into its dispatch/result boundary.
    pub fn acknowledge_root_commands(
        &mut self,
        accepted: &[RuntimeCommandEnvelope],
    ) -> Result<(), RootRuntimeError> {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine_mut().acknowledge_root_commands(accepted)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine_mut().acknowledge_root_commands(accepted)
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.acknowledge_root_commands(accepted)
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    /// Borrows the active presentation banks without copying their bodies.
    pub fn presentation_frame(
        &self,
        limits: crate::entry::RuntimeSchemaLimits,
    ) -> Result<
        crate::presentation::RuntimePresentationFrame<'_>,
        crate::presentation::RuntimePresentationFrameError,
    > {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.engine().presentation_frame(limits)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.vm.engine().presentation_frame(limits)
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.presentation_frame(limits)
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    pub fn active_entry_snapshot_identity(
        &self,
    ) -> Result<Option<ActiveEntrySnapshotV1>, RootRuntimeError> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => {
                executor.vm.active_entry_snapshot_identity().map(Some)
            }
            ArcweftRuntimeExecutorInner::RuntimePlanVm(vm)
            | ArcweftRuntimeExecutorInner::StructuredAot(AotExecutor { vm, .. }) => {
                Ok(vm.engine.selected_entry().cloned())
            }
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    #[must_use]
    pub fn product_root_state_snapshot(
        &self,
    ) -> Result<Option<RootStateSnapshotV1>, RootRuntimeError> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.root_state_snapshot(),
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_)
            | ArcweftRuntimeExecutorInner::StructuredAot(_)
            | ArcweftRuntimeExecutorInner::Vacant => Ok(None),
        }
    }

    #[must_use]
    pub fn product_root_save_blockers(&self) -> Option<RootSaveBlockers> {
        match &self.inner {
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.root_save_blockers(),
            ArcweftRuntimeExecutorInner::RuntimePlanVm(_)
            | ArcweftRuntimeExecutorInner::StructuredAot(_)
            | ArcweftRuntimeExecutorInner::Vacant => None,
        }
    }

    pub fn step_with_pure_backend(
        &mut self,
        input: RuntimeStepInput,
        options: RuntimeStepOptions,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> RuntimeStepResult {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => {
                executor.step_with_pure_backend(input, options, pure_backend)
            }
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => {
                executor.step_with_pure_backend(input, options, pure_backend)
            }
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor
                .vm
                .step_with_pure_backend(input, options, pure_backend),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    const fn from_inner(inner: ArcweftRuntimeExecutorInner) -> Self {
        Self { inner }
    }
}

impl RuntimeExecutor for VmExecutor {
    fn step(&mut self, input: RuntimeStepInput, options: RuntimeStepOptions) -> RuntimeStepResult {
        self.engine.step(input, options)
    }

    fn fiber(&self) -> &FlowFiber {
        self.engine.fiber()
    }
}

impl RuntimeExecutor for AotExecutor {
    fn step(&mut self, input: RuntimeStepInput, options: RuntimeStepOptions) -> RuntimeStepResult {
        if self
            .vm
            .engine()
            .can_start_aot_linear_step(&self.program, &input)
        {
            let mut pure_backend = crate::pure::VmRuntimePureCallBackend::default();
            pure_backend.set_format_context(self.vm.engine.format_context().clone());
            let (result, fast_path_ops) = self
                .vm
                .engine_mut()
                .step_prechecked_aot_linear_with_pure_backend(
                    &self.program,
                    options,
                    &mut pure_backend,
                );
            self.fast_path_ops += fast_path_ops;
            return result;
        }
        self.vm.step(input, options)
    }

    fn fiber(&self) -> &FlowFiber {
        self.vm.fiber()
    }
}

impl RuntimeExecutor for ArcweftRuntimeExecutor {
    fn step(&mut self, input: RuntimeStepInput, options: RuntimeStepOptions) -> RuntimeStepResult {
        match &mut self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => executor.step(input, options),
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => executor.step(input, options),
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.step(input, options),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }

    fn fiber(&self) -> &FlowFiber {
        match &self.inner {
            ArcweftRuntimeExecutorInner::RuntimePlanVm(executor) => executor.fiber(),
            ArcweftRuntimeExecutorInner::StructuredAot(executor) => executor.fiber(),
            ArcweftRuntimeExecutorInner::AwbcProduct(executor) => executor.vm.fiber(),
            ArcweftRuntimeExecutorInner::Vacant => unreachable!("restore slot is not runnable"),
        }
    }
}

impl RuntimeExecutor for Engine {
    fn step(&mut self, input: RuntimeStepInput, options: RuntimeStepOptions) -> RuntimeStepResult {
        Engine::step(self, input, options)
    }

    fn fiber(&self) -> &FlowFiber {
        self.fiber()
    }
}
