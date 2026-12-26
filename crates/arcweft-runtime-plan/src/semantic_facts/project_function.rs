//! Checked project-function continuation and closed-instance runtime facts.
//!
//! Project callables retain checked source context until a frozen solution
//! closes every generic parameter and selects the latent body instance.
//! Prefix applications keep the body latent. Runtime execution never
//! selects an instantiation from a callee value or from the first observed
//! call.

use arcweft_lang_hir::identity::HirValueTypeOwner;
use std::collections::BTreeSet;
use std::sync::Arc;

use arcweft_core::entry::RuntimeCallableId;
use arcweft_id::{EffectId, runtime_program::RuntimeProjectContinuationLineageId};
use arcweft_lang_hir::{
    identity::{CaptureId, ExprId, ItemId, LocalId, PatternId, ScopeId, StmtId, TypeId},
    item::HirParameterKind,
};
use arcweft_lang_sema::callable::{
    CallableGroupIndex, CallableInstantiationDigest, CallableParameterCoordinate,
    CheckedCallApplicationDigest, CheckedClosureId,
};
use arcweft_lang_sema::final_analysis::{
    CheckedExecutableRuntimeExpressionFactFamily, CheckedExecutableRuntimeFactPartition,
    CheckedExecutableRuntimePatternFactFamily, CheckedExecutableRuntimeStatementFactFamily,
    CheckedLocalUseAuthority,
};
use arcweft_lang_sema::nominal::ResolvedTypeNodePurpose;
use thiserror::Error;

use super::{
    RuntimeAssertionAdmission, RuntimeAssignmentFact, RuntimeAwaitFact, RuntimeCheckedCapture,
    RuntimeChoiceFact, RuntimeContentFragmentFact, RuntimeDeferFact, RuntimeDialogueApplication,
    RuntimeEvaluatedEffectFact, RuntimeImplicitCallableFact, RuntimeIteratorFact,
    RuntimeNormalizedType, RuntimePipeFact, RuntimeProjectCallable, RuntimeRecordExpressionFact,
    RuntimeRecordPatternFact, RuntimeResolvedCall, RuntimeResolvedSelect, RuntimeResolvedValue,
    RuntimeResolvedVariant, RuntimeScopedExecutableSemanticFactView, RuntimeSequenceKind,
    RuntimeTraitMethodInstanceKey, RuntimeTriggerAdmission, RuntimeTryFact, RuntimeTypeShape,
};
use arcweft_core::value::RuntimeValue;

mod source;
pub use source::RuntimeProjectFunctionSource;

/// Runtime binding of one declared function parameter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeProjectParameterKind {
    Fixed,
    Receiver,
    RestPositional,
}

impl From<HirParameterKind> for RuntimeProjectParameterKind {
    fn from(kind: HirParameterKind) -> Self {
        match kind {
            HirParameterKind::Fixed => Self::Fixed,
            HirParameterKind::ExtensionReceiver => Self::Receiver,
            HirParameterKind::RestPositional => Self::RestPositional,
        }
    }
}

impl From<RuntimeProjectParameterKind> for arcweft_core::plan::RuntimeCallableParameterKind {
    fn from(kind: RuntimeProjectParameterKind) -> Self {
        match kind {
            RuntimeProjectParameterKind::Fixed | RuntimeProjectParameterKind::Receiver => {
                Self::Fixed
            }
            RuntimeProjectParameterKind::RestPositional => Self::Rest,
        }
    }
}

/// Stable identity of one fully closed ordinary project-function group.
///
/// The callable identity and semantic instantiation digest are owner-issued;
/// the group is the exact checked application group that performs the
/// invocation. No call-site expression ID participates in this identity.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RuntimeProjectFunctionInstanceKey {
    callable: RuntimeCallableId,
    instantiation: CallableInstantiationDigest,
    group: CallableGroupIndex,
}

impl RuntimeProjectFunctionInstanceKey {
    pub const fn new(
        callable: RuntimeCallableId,
        instantiation: CallableInstantiationDigest,
        group: CallableGroupIndex,
    ) -> Self {
        Self {
            callable,
            instantiation,
            group,
        }
    }

    pub const fn callable(&self) -> &RuntimeCallableId {
        &self.callable
    }

    pub const fn instantiation(&self) -> CallableInstantiationDigest {
        self.instantiation
    }

    pub const fn group(&self) -> CallableGroupIndex {
        self.group
    }
}

/// Checked non-call runtime role that reaches one closed ordinary Function
/// instance.
///
/// The role is structural rather than a display label. Together with the
/// exact Entry item owner it lets semantic-fact admission validate the HIR
/// member family while the instance key retains the sole callable identity
/// and closed substitution.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeProjectFunctionRootRole {
    EntryInitializer,
    EntryReducer,
    EntryController,
}

/// One checked non-call ingress into the ordinary project-function instance
/// catalog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectFunctionRootFact {
    entry: ItemId,
    role: RuntimeProjectFunctionRootRole,
    instance: RuntimeProjectFunctionInstanceKey,
}

impl RuntimeProjectFunctionRootFact {
    pub const fn new(
        entry: ItemId,
        role: RuntimeProjectFunctionRootRole,
        instance: RuntimeProjectFunctionInstanceKey,
    ) -> Self {
        Self {
            entry,
            role,
            instance,
        }
    }

    pub const fn entry(&self) -> ItemId {
        self.entry
    }

    pub const fn role(&self) -> RuntimeProjectFunctionRootRole {
        self.role
    }

    pub const fn instance(&self) -> &RuntimeProjectFunctionInstanceKey {
        &self.instance
    }
}

/// Exact normalized ABI carried by one project-function continuation value.
///
/// The stable lineage proves semantic origin; the explicit prefix row lets
/// runtime construction, application, and snapshot restoration validate the
/// opaque stored values without reopening HIR or adopting operand types.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectContinuationAbi {
    lineage: RuntimeProjectContinuationLineageId,
    position: CallableParameterCoordinate,
    function_type: RuntimeNormalizedType,
    prefix_types: Box<[RuntimeNormalizedType]>,
}

impl RuntimeProjectContinuationAbi {
    pub fn try_new(
        lineage: RuntimeProjectContinuationLineageId,
        position: CallableParameterCoordinate,
        function_type: RuntimeNormalizedType,
        prefix_types: Box<[RuntimeNormalizedType]>,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        if !matches!(function_type.shape(), RuntimeTypeShape::Function { .. })
            || (position.group().get() == 0 && position.parameter().get() == 0)
            || prefix_types.len() < position.parameter().get()
        {
            return Err(RuntimeProjectFunctionFactError::InvalidFunctionType);
        }
        Ok(Self {
            lineage,
            position,
            function_type,
            prefix_types,
        })
    }

    pub const fn lineage(&self) -> RuntimeProjectContinuationLineageId {
        self.lineage
    }

    pub const fn position(&self) -> CallableParameterCoordinate {
        self.position
    }

    pub const fn function_type(&self) -> &RuntimeNormalizedType {
        &self.function_type
    }

    pub const fn prefix_types(&self) -> &[RuntimeNormalizedType] {
        &self.prefix_types
    }
}

/// One logical current-group binding and its complete physical
/// materialization recipe. `operand_indices` address the sole source-ordered
/// `RuntimeResolvedCall::operands` row, never ABI positions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectFunctionParameterMaterialization {
    group: CallableGroupIndex,
    parameter: u32,
    kind: RuntimeProjectParameterKind,
    abi_ty: RuntimeNormalizedType,
    binding_ty: RuntimeNormalizedType,
    operand_indices: Box<[u32]>,
}

impl RuntimeProjectFunctionParameterMaterialization {
    pub fn try_new(
        group: CallableGroupIndex,
        parameter: u32,
        kind: RuntimeProjectParameterKind,
        abi_ty: RuntimeNormalizedType,
        binding_ty: RuntimeNormalizedType,
        operand_indices: Box<[u32]>,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        let valid_source = match kind {
            RuntimeProjectParameterKind::Fixed | RuntimeProjectParameterKind::Receiver => {
                operand_indices.len() == 1
            }
            RuntimeProjectParameterKind::RestPositional => {
                operand_indices.windows(2).all(|pair| pair[0] < pair[1])
            }
        };
        if !valid_source {
            return Err(RuntimeProjectFunctionFactError::InvalidParameterMaterialization);
        }
        if !parameter_binding_type_matches(kind, &abi_ty, &binding_ty) {
            return Err(RuntimeProjectFunctionFactError::InvalidParameterMaterialization);
        }
        Ok(Self {
            group,
            parameter,
            kind,
            abi_ty,
            binding_ty,
            operand_indices,
        })
    }

    pub const fn group(&self) -> CallableGroupIndex {
        self.group
    }

    pub const fn parameter(&self) -> u32 {
        self.parameter
    }

    pub const fn kind(&self) -> RuntimeProjectParameterKind {
        self.kind
    }

    pub const fn abi_ty(&self) -> &RuntimeNormalizedType {
        &self.abi_ty
    }

    pub const fn binding_ty(&self) -> &RuntimeNormalizedType {
        &self.binding_ty
    }

    pub const fn operand_indices(&self) -> &[u32] {
        &self.operand_indices
    }
}

/// Exact checked input consumed by one project-function call site.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeProjectFunctionCallInput {
    /// The call names the project declaration directly and has no previously
    /// evaluated prefix.
    Direct,
    /// The initial state is read from a checked value source before operands.
    Value { callee: ExprId },
    /// The call consumes one previously produced continuation. `callee` is a
    /// generation-local HIR join only; `lineage` is the stable semantic
    /// identity checked by the runtime value boundary.
    Continuation {
        callee: ExprId,
        abi: RuntimeProjectContinuationAbi,
        source: super::RuntimeProjectCallableSourceKey,
    },
}

impl RuntimeProjectFunctionCallInput {
    pub const fn callee(&self) -> Option<ExprId> {
        match self {
            Self::Direct => None,
            Self::Value { callee } | Self::Continuation { callee, .. } => Some(*callee),
        }
    }

    pub const fn lineage(&self) -> Option<RuntimeProjectContinuationLineageId> {
        match self {
            Self::Direct | Self::Value { .. } => None,
            Self::Continuation { abi, .. } => Some(abi.lineage()),
        }
    }

    pub const fn function_type(&self) -> Option<&RuntimeNormalizedType> {
        match self {
            Self::Direct | Self::Value { .. } => None,
            Self::Continuation { abi, .. } => Some(abi.function_type()),
        }
    }

    pub const fn continuation_abi(&self) -> Option<&RuntimeProjectContinuationAbi> {
        match self {
            Self::Direct | Self::Value { .. } => None,
            Self::Continuation { abi, .. } => Some(abi),
        }
    }
}

/// Checked result owned by one project-function call site.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeProjectFunctionCallOutcome {
    /// The current group appends its operands once and yields another typed
    /// continuation. It does not allocate or invoke a function site.
    Continue {
        abi: RuntimeProjectContinuationAbi,
        target: super::RuntimeProjectCallableValueTarget,
    },
    /// The selected instance supplies the original arrow. A positional
    /// application retains its operands and produces the remaining arrow.
    Partial {
        instance: RuntimeProjectFunctionInstanceKey,
        result: RuntimeNormalizedType,
    },
    /// The current group closes the call and invokes this exact compiler-
    /// produced function instance.
    Invoke {
        instance: RuntimeProjectFunctionInstanceKey,
    },
}

impl RuntimeProjectFunctionCallOutcome {
    pub const fn callable_instance(&self) -> Option<&RuntimeProjectFunctionInstanceKey> {
        match self {
            Self::Continue { target, .. } => target.instance(),
            Self::Invoke { instance } | Self::Partial { instance, .. } => Some(instance),
        }
    }
    pub const fn lineage(&self) -> Option<RuntimeProjectContinuationLineageId> {
        match self {
            Self::Continue { abi, .. } => Some(abi.lineage()),
            Self::Invoke { .. } | Self::Partial { .. } => None,
        }
    }

    pub const fn next_group(&self) -> Option<CallableGroupIndex> {
        match self {
            Self::Continue { abi, .. } => Some(abi.position().group()),
            Self::Invoke { .. } | Self::Partial { .. } => None,
        }
    }

    pub const fn function_type(&self) -> Option<&RuntimeNormalizedType> {
        match self {
            Self::Continue { abi, .. } => Some(abi.function_type()),
            Self::Partial { result, .. } => Some(result),
            Self::Invoke { .. } => None,
        }
    }

    pub const fn instance(&self) -> Option<&RuntimeProjectFunctionInstanceKey> {
        match self {
            Self::Continue { .. } | Self::Partial { .. } => None,
            Self::Invoke { instance } => Some(instance),
        }
    }

    pub const fn continuation_abi(&self) -> Option<&RuntimeProjectContinuationAbi> {
        match self {
            Self::Continue { abi, .. } => Some(abi),
            Self::Invoke { .. } | Self::Partial { .. } => None,
        }
    }
}

/// Where the selected application's single specialization is evaluated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeProjectFunctionSpecializationPlacement {
    CalleeExpression,
    CallInput,
}

/// The original callable source and exact state selected for the input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectFunctionCallSpecialization {
    value: super::RuntimeCallableValueSpecialization,
    source: arcweft_lang_sema::callable::CheckedProjectFunctionCallableSourceDigest,
    placement: RuntimeProjectFunctionSpecializationPlacement,
}
impl RuntimeProjectFunctionCallSpecialization {
    pub const fn new(
        value: super::RuntimeCallableValueSpecialization,
        source: arcweft_lang_sema::callable::CheckedProjectFunctionCallableSourceDigest,
        placement: RuntimeProjectFunctionSpecializationPlacement,
    ) -> Self {
        Self {
            value,
            source,
            placement,
        }
    }
    pub const fn placement(&self) -> RuntimeProjectFunctionSpecializationPlacement {
        self.placement
    }
    pub const fn source(&self) -> &RuntimeNormalizedType {
        self.value.source()
    }
    pub const fn key(&self) -> &super::RuntimeCallableSpecializationKey {
        self.value.key()
    }
    pub const fn source_digest(
        &self,
    ) -> arcweft_lang_sema::callable::CheckedProjectFunctionCallableSourceDigest {
        self.source
    }
}

/// One call-fact-owned project-function continuation/invocation contract.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectFunctionCallPlan {
    callable: RuntimeProjectCallable,
    position: CallableParameterCoordinate,
    application_type: RuntimeNormalizedType,
    input_specialization: Option<RuntimeProjectFunctionCallSpecialization>,
    current_group_materialization: Box<[RuntimeProjectFunctionParameterMaterialization]>,
    input: RuntimeProjectFunctionCallInput,
    outcome: RuntimeProjectFunctionCallOutcome,
}

impl RuntimeProjectFunctionCallPlan {
    /// A same-group continuation of an evaluated callee uses the ordinary
    /// partial-arrow transition. Direct declaration prefixes own their
    /// checked retaining application state.
    pub const fn applies_value_prefix(&self) -> bool {
        matches!(
            self.input,
            RuntimeProjectFunctionCallInput::Continuation { .. }
        ) && matches!(&self.outcome, RuntimeProjectFunctionCallOutcome::Continue { abi, .. }
                if abi.position().group().get() == self.position.group().get())
    }

    pub fn try_new(
        callable: RuntimeProjectCallable,
        application_type: RuntimeNormalizedType,
        input_specialization: Option<RuntimeProjectFunctionCallSpecialization>,
        completed_group: CallableGroupIndex,
        current_group_materialization: Box<[RuntimeProjectFunctionParameterMaterialization]>,
        input: RuntimeProjectFunctionCallInput,
        outcome: RuntimeProjectFunctionCallOutcome,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        let position = input.continuation_abi().map_or_else(
            || CallableParameterCoordinate::group_start(completed_group),
            RuntimeProjectContinuationAbi::position,
        );
        if !callable.declaration().owner().owns_runtime_function_body() {
            return Err(RuntimeProjectFunctionFactError::NotOrdinaryFunction);
        }
        if input
            .function_type()
            .is_some_and(|ty| !matches!(ty.shape(), RuntimeTypeShape::Function { .. }))
            || outcome
                .function_type()
                .is_some_and(|ty| !matches!(ty.shape(), RuntimeTypeShape::Function { .. }))
        {
            return Err(RuntimeProjectFunctionFactError::InvalidFunctionType);
        }
        if !application_type.scope().is_root()
            || !matches!(application_type.shape(), RuntimeTypeShape::Function { .. })
            || input_specialization.as_ref().is_some_and(|row| {
                row.key().target() != application_type.identity() || input.callee().is_none()
            })
        {
            return Err(RuntimeProjectFunctionFactError::InvalidFunctionType);
        }
        let input_prefix_types = input
            .continuation_abi()
            .map_or(&[][..], RuntimeProjectContinuationAbi::prefix_types);
        let output_prefix_len = input_prefix_types
            .len()
            .checked_add(current_group_materialization.len())
            .ok_or(RuntimeProjectFunctionFactError::InvalidContinuationAbi)?;
        let mut physical_operands = BTreeSet::new();
        for (expected_parameter, parameter) in current_group_materialization.iter().enumerate() {
            if parameter.group() != completed_group
                || position
                    .parameter()
                    .get()
                    .checked_add(expected_parameter)
                    .and_then(|index| u32::try_from(index).ok())
                    != Some(parameter.parameter())
                || parameter
                    .operand_indices()
                    .iter()
                    .any(|index| !physical_operands.insert(*index))
            {
                return Err(RuntimeProjectFunctionFactError::InvalidParameterMaterialization);
            }
        }
        if position.group() != completed_group
            || (!matches!(input, RuntimeProjectFunctionCallInput::Continuation { .. })
                && completed_group.get() != 0)
        {
            return Err(RuntimeProjectFunctionFactError::InvalidContinuationAbi);
        }
        match &outcome {
            RuntimeProjectFunctionCallOutcome::Continue { abi, target }
                if !((abi.position().group() == completed_group
                    && position
                        .parameter()
                        .get()
                        .checked_add(current_group_materialization.len())
                        == Some(abi.position().parameter().get())
                    && abi.position().parameter() > position.parameter())
                    || (completed_group.get().checked_add(1)
                        == Some(abi.position().group().get())
                        && abi.position().parameter().get() == 0))
                    || target.callable() != callable.runtime()
                    || match target {
                        super::RuntimeProjectCallableValueTarget::Closed { instance, position } => {
                            *position != abi.position()
                                || instance.group().get() < position.group().get()
                        }
                        super::RuntimeProjectCallableValueTarget::Source(source) => {
                            source.position() != abi.position()
                                || source.function_type() != abi.function_type().identity()
                        }
                    }
                    || abi.prefix_types().len() != output_prefix_len
                    || !abi.prefix_types().starts_with(input_prefix_types)
                    || abi.prefix_types()[input_prefix_types.len()..]
                        .iter()
                        .zip(current_group_materialization.iter())
                        .any(|(actual, materialization)| {
                            actual != materialization.binding_ty()
                        }) =>
            {
                return Err(RuntimeProjectFunctionFactError::InvalidContinuationAbi);
            }
            RuntimeProjectFunctionCallOutcome::Invoke { instance }
                if instance.callable() != callable.runtime()
                    || (instance.group() != completed_group
                        && !(matches!(&input, RuntimeProjectFunctionCallInput::Direct)
                            && completed_group.get().checked_add(1)
                                == Some(instance.group().get())
                            && matches!(application_type.shape(), RuntimeTypeShape::Function {result,..}
                            if matches!(result.shape(), RuntimeTypeShape::Function {parameters,..} if parameters.len() == 1)))) =>
            {
                return Err(RuntimeProjectFunctionFactError::InstanceKeyMismatch);
            }
            RuntimeProjectFunctionCallOutcome::Partial { instance, result } => {
                let RuntimeTypeShape::Function {
                    contract,
                    parameters,
                    result: body_result,
                } = application_type.shape()
                else {
                    return Err(RuntimeProjectFunctionFactError::InvalidFunctionType);
                };
                let retained = current_group_materialization.len();
                if instance.callable() != callable.runtime()
                    || instance.group().get() < completed_group.get()
                    || callable.attached_content_abi().is_some()
                    || input_specialization.is_some()
                    || !contract.binder().is_empty()
                    || retained == 0
                    || retained >= parameters.len()
                    || current_group_materialization
                        .iter()
                        .any(|row| row.kind() != RuntimeProjectParameterKind::Fixed)
                    || !matches!(result.shape(), RuntimeTypeShape::Function {
                        contract: remaining_contract,
                        parameters: remaining,
                        result: remaining_result,
                    } if remaining_contract == contract
                        && remaining.as_ref() == &parameters[retained..]
                        && remaining_result == body_result)
                {
                    return Err(RuntimeProjectFunctionFactError::InvalidContinuationAbi);
                }
            }
            RuntimeProjectFunctionCallOutcome::Continue { .. }
            | RuntimeProjectFunctionCallOutcome::Invoke { .. } => {}
        }
        Ok(Self {
            callable,
            position,
            application_type,
            input_specialization,
            current_group_materialization,
            input,
            outcome,
        })
    }

    pub const fn callable(&self) -> &RuntimeProjectCallable {
        &self.callable
    }
    pub const fn application_type(&self) -> &RuntimeNormalizedType {
        &self.application_type
    }

    pub const fn position(&self) -> CallableParameterCoordinate {
        self.position
    }
    pub const fn input_specialization(&self) -> Option<&RuntimeProjectFunctionCallSpecialization> {
        self.input_specialization.as_ref()
    }

    pub const fn input(&self) -> &RuntimeProjectFunctionCallInput {
        &self.input
    }

    /// The declared arrow applied after the written group by a data-last
    /// receiver. The closed instance still owns the original body and groups.
    pub(crate) fn receiver_application(
        &self,
    ) -> Option<(&RuntimeNormalizedType, &RuntimeNormalizedType)> {
        let instance = self.outcome.instance()?;
        if instance.group() == self.position.group() {
            return None;
        }
        let RuntimeTypeShape::Function { result: arrow, .. } = self.application_type.shape() else {
            unreachable!("validated application type");
        };
        let RuntimeTypeShape::Function { parameters, .. } = arrow.shape() else {
            unreachable!("validated receiver arrow");
        };
        Some((arrow, &parameters[0]))
    }

    pub const fn current_group_materialization(
        &self,
    ) -> &[RuntimeProjectFunctionParameterMaterialization] {
        &self.current_group_materialization
    }

    pub const fn outcome(&self) -> &RuntimeProjectFunctionCallOutcome {
        &self.outcome
    }
}

/// Runtime emission selected from the final checked ordinary-function role.
/// Both variants reserve an ordinary `RuntimeFunctionSite`; this enum selects
/// its structured body family and never reintroduces `RuntimePureHelper`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeProjectFunctionExecution {
    ExpressionFunctionSite,
    ExecutableFunctionSite,
}

/// Exact source-ordered ABI row for one ordinary parameter in the invoked
/// prefix/current group chain.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeProjectFunctionParameterSource {
    /// Value already evaluated by a previous group and retained in the
    /// `ProjectContinuation` prefix product.
    ContinuationPrefix { position: u32 },
    /// Logical binding value evaluated by the terminal application being
    /// invoked. This is not a physical call-operand position: a rest
    /// parameter may consume many physical operands and still owns one row.
    CurrentGroup { position: u32 },
}

/// Pattern and local IDs are generation-bound installation joins; the
/// normalized type is the frozen instantiated ABI type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectFunctionParameterAbi {
    definition: arcweft_lang_sema::final_analysis::CheckedExecutionParameter,
    source: RuntimeProjectFunctionParameterSource,
    source_type: Option<TypeId>,
    kind: RuntimeProjectParameterKind,
    abi_ty: RuntimeNormalizedType,
    binding_ty: RuntimeNormalizedType,
}

impl RuntimeProjectFunctionParameterAbi {
    pub fn try_new(
        definition: arcweft_lang_sema::final_analysis::CheckedExecutionParameter,
        source: RuntimeProjectFunctionParameterSource,
        source_type: Option<TypeId>,
        kind: RuntimeProjectParameterKind,
        abi_ty: RuntimeNormalizedType,
        binding_ty: RuntimeNormalizedType,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        if !matches!(
            definition.origin(),
            arcweft_lang_sema::final_analysis::CheckedExecutionParameterOrigin::Declaration(_)
        ) || definition.pattern().is_none()
        {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi);
        }
        Ok(Self {
            definition,
            source,
            source_type,
            kind,
            abi_ty,
            binding_ty,
        })
    }

    pub fn group(&self) -> CallableGroupIndex {
        let arcweft_lang_sema::final_analysis::CheckedExecutionParameterOrigin::Declaration(
            position,
        ) = self.definition.origin()
        else {
            unreachable!("validated declaration parameter")
        };
        position.group()
    }

    pub fn parameter(&self) -> u32 {
        let arcweft_lang_sema::final_analysis::CheckedExecutionParameterOrigin::Declaration(
            position,
        ) = self.definition.origin()
        else {
            unreachable!("validated declaration parameter")
        };
        u32::try_from(position.parameter().get())
            .expect("checked parameter identity bounds its coordinate")
    }

    pub const fn source(&self) -> RuntimeProjectFunctionParameterSource {
        self.source
    }

    pub fn pattern(&self) -> PatternId {
        self.definition
            .pattern()
            .expect("validated declaration pattern")
    }

    pub const fn source_type(&self) -> Option<TypeId> {
        self.source_type
    }

    pub const fn kind(&self) -> RuntimeProjectParameterKind {
        self.kind
    }

    pub const fn bindings(&self) -> &[LocalId] {
        self.definition.bindings()
    }

    pub const fn definition(
        &self,
    ) -> &arcweft_lang_sema::final_analysis::CheckedExecutionParameter {
        &self.definition
    }

    pub const fn identity(
        &self,
    ) -> arcweft_lang_sema::final_analysis::CheckedExecutionParameterIdentity {
        self.definition.identity()
    }

    pub const fn passing(&self) -> arcweft_core::plan::RuntimeFunctionParameterPassing {
        self.definition.passing()
    }

    pub const fn abi_ty(&self) -> &RuntimeNormalizedType {
        &self.abi_ty
    }

    pub const fn binding_ty(&self) -> &RuntimeNormalizedType {
        &self.binding_ty
    }
}

/// Exact logical parameter source captured by the declaration-owned attached
/// default function. The source is resolved from the pending ProjectCall
/// logical product, never from the caller environment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeProjectAttachedDefaultCapture {
    parameter: RuntimeProjectFunctionParameterAbi,
    pattern_digest: arcweft_lang_sema::final_analysis::CheckedPatternSemanticDigest,
    used_locals: Box<[LocalId]>,
}

impl RuntimeProjectAttachedDefaultCapture {
    pub fn try_new(
        parameter: RuntimeProjectFunctionParameterAbi,
        pattern_digest: arcweft_lang_sema::final_analysis::CheckedPatternSemanticDigest,
        used_locals: Box<[LocalId]>,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        let used = used_locals.iter().copied().collect::<BTreeSet<_>>();
        if used.is_empty()
            || used.len() != used_locals.len()
            || used
                .iter()
                .any(|local| !parameter.bindings().contains(local))
        {
            return Err(RuntimeProjectFunctionFactError::InvalidAttachedDefaultFunction);
        }
        Ok(Self {
            parameter,
            pattern_digest,
            used_locals,
        })
    }

    pub fn group(&self) -> CallableGroupIndex {
        self.parameter.group()
    }

    pub fn parameter(&self) -> u32 {
        self.parameter.parameter()
    }

    pub const fn source(&self) -> RuntimeProjectFunctionParameterSource {
        self.parameter.source()
    }

    pub fn pattern(&self) -> PatternId {
        self.parameter.pattern()
    }

    pub const fn formal(&self) -> &RuntimeProjectFunctionParameterAbi {
        &self.parameter
    }

    pub const fn pattern_digest(
        &self,
    ) -> arcweft_lang_sema::final_analysis::CheckedPatternSemanticDigest {
        self.pattern_digest
    }

    pub const fn bindings(&self) -> &[LocalId] {
        self.parameter.bindings()
    }

    pub const fn used_locals(&self) -> &[LocalId] {
        &self.used_locals
    }

    pub const fn binding_ty(&self) -> &RuntimeNormalizedType {
        self.parameter.binding_ty()
    }
}

/// Closed executable default function owned atomically by one terminal
/// project-function instance. Its capture sources address that ProjectCall's
/// logical prefix/current values.
#[derive(Clone, Debug)]
pub struct RuntimeProjectAttachedDefaultFunctionFact {
    definition: std::sync::Arc<arcweft_lang_sema::final_analysis::CheckedExecutionInputAbi>,
    coordinate: arcweft_lang_sema::semantic_coordinate::StableCheckedValueCoordinate,
    digest: arcweft_lang_sema::callable::CheckedDeclarationDefaultExpressionDigest,
    result: RuntimeNormalizedType,
    execution: RuntimeProjectFunctionExecution,
    effects: Box<[EffectId]>,
    captures: Box<[RuntimeProjectAttachedDefaultCapture]>,
}

impl RuntimeProjectAttachedDefaultFunctionFact {
    pub fn try_new(
        definition: std::sync::Arc<arcweft_lang_sema::final_analysis::CheckedExecutionInputAbi>,
        coordinate: arcweft_lang_sema::semantic_coordinate::StableCheckedValueCoordinate,
        digest: arcweft_lang_sema::callable::CheckedDeclarationDefaultExpressionDigest,
        result: RuntimeNormalizedType,
        execution: RuntimeProjectFunctionExecution,
        effects: Box<[EffectId]>,
        captures: Box<[RuntimeProjectAttachedDefaultCapture]>,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        use arcweft_lang_sema::final_analysis::{
            CheckedExecutionCoordinate, CheckedExecutionSource,
        };
        if !matches!(
            definition.source(),
            CheckedExecutionSource::EvaluateValue(_)
        ) || !matches!((&coordinate, definition.coordinate()),
                (arcweft_lang_sema::semantic_coordinate::StableCheckedValueCoordinate::Expression(expected),
                CheckedExecutionCoordinate::Value(actual)) if expected == actual)
        {
            return Err(RuntimeProjectFunctionFactError::InvalidAttachedDefaultFunction);
        }
        let expected_execution = match (definition.suspension(), effects.is_empty(), definition.control()) {
            (
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::NonSuspending,
                true,
                arcweft_lang_sema::final_analysis::CheckedExecutableControlRole::ExpressionCompatible,
            ) => {
                RuntimeProjectFunctionExecution::ExpressionFunctionSite
            }
            (
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::NonSuspending,
                false,
                _,
            )
            | (
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::MaySuspend,
                _,
                _,
            )
            | (
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::NonSuspending,
                true,
                arcweft_lang_sema::final_analysis::CheckedExecutableControlRole::FlowRequired,
            ) => {
                RuntimeProjectFunctionExecution::ExecutableFunctionSite
            }
        };
        if execution != expected_execution
            || !effects.windows(2).all(|pair| pair[0] < pair[1])
            || captures.windows(2).any(|pair| {
                (pair[0].group(), pair[0].parameter()) >= (pair[1].group(), pair[1].parameter())
            })
            || captures.iter().any(|capture| {
                let bindings = capture.bindings().iter().copied().collect::<BTreeSet<_>>();
                let used = capture
                    .used_locals()
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>();
                bindings.len() != capture.bindings().len()
                    || used.is_empty()
                    || used.len() != capture.used_locals().len()
                    || !used.is_subset(&bindings)
            })
        {
            return Err(RuntimeProjectFunctionFactError::InvalidAttachedDefaultFunction);
        }
        Ok(Self {
            definition,
            coordinate,
            digest,
            result,
            execution,
            effects,
            captures,
        })
    }

    pub fn source(&self) -> ExprId {
        let arcweft_lang_sema::final_analysis::CheckedExecutionSource::EvaluateValue(source) =
            self.definition.source()
        else {
            unreachable!("validated default expression authority")
        };
        *source
    }

    pub const fn definition(
        &self,
    ) -> &std::sync::Arc<arcweft_lang_sema::final_analysis::CheckedExecutionInputAbi> {
        &self.definition
    }

    pub fn definition_identity(
        &self,
    ) -> arcweft_lang_sema::final_analysis::CheckedExecutionDefinitionIdentity {
        self.definition.definition_identity()
    }

    pub const fn coordinate(
        &self,
    ) -> &arcweft_lang_sema::semantic_coordinate::StableCheckedValueCoordinate {
        &self.coordinate
    }

    pub const fn digest(
        &self,
    ) -> arcweft_lang_sema::callable::CheckedDeclarationDefaultExpressionDigest {
        self.digest
    }

    pub const fn result(&self) -> &RuntimeNormalizedType {
        &self.result
    }

    pub fn suspension(&self) -> arcweft_lang_sema::final_analysis::CheckedSuspensionRole {
        self.definition.suspension()
    }

    pub fn control(&self) -> arcweft_lang_sema::final_analysis::CheckedExecutableControlRole {
        self.definition.control()
    }

    pub const fn execution(&self) -> RuntimeProjectFunctionExecution {
        self.execution
    }

    pub const fn effects(&self) -> &[EffectId] {
        &self.effects
    }

    pub const fn captures(&self) -> &[RuntimeProjectAttachedDefaultCapture] {
        &self.captures
    }
}

/// Exact body selected from final HIR for a closed project callable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeProjectFunctionBody {
    Function {
        scope: ScopeId,
        statements: Box<[StmtId]>,
        tail: ExprId,
    },
    Flow {
        scope: ScopeId,
    },
}

impl RuntimeProjectFunctionBody {
    pub const fn scope(&self) -> ScopeId {
        match self {
            Self::Function { scope, .. } | Self::Flow { scope } => *scope,
        }
    }

    pub const fn function_tail(&self) -> Option<ExprId> {
        match self {
            Self::Function { tail, .. } => Some(*tail),
            Self::Flow { .. } => None,
        }
    }
}

/// Complete substitution-backed semantic disposition used while lowering one
/// closed instance body. Every callable-scope expression owns a row even when
/// its semantic result is not a runtime value. Patterns and locals retain either
/// a normalized runtime type or their checked semantic-only callable type;
/// source type nodes retain the exact purpose issued
/// by accepted nominal resolution, including non-value arguments and predicates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeExecutableTypeProjection {
    /// Runtime capture data and its source binding share this type authority.
    Captured {
        capture: Arc<RuntimeCheckedCapture>,
    },
    /// Checked semantic callee data has no runtime storage representation.
    SemanticValue {
        projection: arcweft_lang_sema::final_analysis::CheckedSemanticValueProjection,
    },
    Local {
        owner: LocalId,
        ty: RuntimeNormalizedType,
        origin: arcweft_lang_sema::semantic_coordinate::CheckedLocalBindingOrigin,
        context: Option<RuntimeNormalizedType>,
    },
    Value {
        owner: HirValueTypeOwner,
        ty: RuntimeNormalizedType,
    },
    SemanticOnlyExpression {
        owner: ExprId,
    },
    SemanticOnlyType {
        owner: TypeId,
        purpose: ResolvedTypeNodePurpose,
    },
}

/// Closed runtime payload selected for one expression in a project-function
/// instance. Every expression in the sealed executable partition owns exactly
/// one variant, including structural and consumed rows, so adding a new
/// checked family cannot silently omit its runtime projection.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeProjectFunctionExpressionPayload {
    Structural,
    Consumed,
    Literal(RuntimeValue),
    ResidualValue(RuntimeResidualValue),
    Value(RuntimeResolvedValue),
    Select(RuntimeResolvedSelect),
    NominalRecord(RuntimeRecordExpressionFact),
    Variant(RuntimeResolvedVariant),
    Call(RuntimeResolvedCall),
    EvaluatedEffect {
        operation: RuntimeEvaluatedEffectFact,
        pipe: Option<RuntimePipeFact>,
    },
    PostfixCandidate(ExprId),
    Await(RuntimeAwaitFact),
    Thread,
    Choice(RuntimeChoiceFact),
    Try(RuntimeTryFact),
    ImplicitCallable {
        callable: RuntimeImplicitCallableFact,
        body: RuntimeImplicitCallableBodyFact,
    },
    Pipe(RuntimePipeFact),
    DialogueApplication {
        application: RuntimeDialogueApplication,
        fragments: Box<[RuntimeContentFragmentFact]>,
    },
    ContentApplication {
        fragments: Box<[RuntimeContentFragmentFact]>,
    },
    Closure(Box<RuntimeClosureInstanceFact>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeImplicitCallableBodyFact {
    Plain,
    Select(RuntimeResolvedSelect),
    NominalRecord(Box<RuntimeRecordExpressionFact>),
    Call(Box<RuntimeResolvedCall>),
    Try(RuntimeTryFact),
    Pipe(RuntimePipeFact),
}

impl RuntimeProjectFunctionExpressionPayload {
    pub fn call(&self) -> Option<&RuntimeResolvedCall> {
        match self {
            Self::Call(call) => Some(call),
            Self::ImplicitCallable {
                body: RuntimeImplicitCallableBodyFact::Call(call),
                ..
            } => Some(call),
            _ => None,
        }
    }
}

/// Runtime value produced by reducing one exact checked compile-time call.
///
/// The selected application digest stays attached to the value so the call
/// owner cannot be confused with an ordinary runtime invocation.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeResidualValue {
    application: CheckedCallApplicationDigest,
    value: RuntimeValue,
}

impl RuntimeResidualValue {
    pub const fn new(application: CheckedCallApplicationDigest, value: RuntimeValue) -> Self {
        Self { application, value }
    }

    pub const fn application(&self) -> CheckedCallApplicationDigest {
        self.application
    }

    pub const fn value(&self) -> &RuntimeValue {
        &self.value
    }
}

impl RuntimeProjectFunctionExpressionPayload {
    pub const fn family(&self) -> CheckedExecutableRuntimeExpressionFactFamily {
        match self {
            Self::Structural => CheckedExecutableRuntimeExpressionFactFamily::Structural,
            Self::Consumed => CheckedExecutableRuntimeExpressionFactFamily::Consumed,
            Self::Literal(_) => CheckedExecutableRuntimeExpressionFactFamily::Literal,
            Self::ResidualValue(_) => CheckedExecutableRuntimeExpressionFactFamily::ResidualValue,
            Self::Value(_) => CheckedExecutableRuntimeExpressionFactFamily::Value,
            Self::Select(_) => CheckedExecutableRuntimeExpressionFactFamily::Select,
            Self::NominalRecord(_) => CheckedExecutableRuntimeExpressionFactFamily::NominalRecord,
            Self::Variant(_) => CheckedExecutableRuntimeExpressionFactFamily::Variant,
            Self::Call(_) => CheckedExecutableRuntimeExpressionFactFamily::Call,
            Self::EvaluatedEffect { .. } => {
                CheckedExecutableRuntimeExpressionFactFamily::EvaluatedEffect
            }
            Self::PostfixCandidate(_) => {
                CheckedExecutableRuntimeExpressionFactFamily::PostfixCandidate
            }
            Self::Await(_) => CheckedExecutableRuntimeExpressionFactFamily::Await,
            Self::Thread => CheckedExecutableRuntimeExpressionFactFamily::Thread,
            Self::Choice(_) => CheckedExecutableRuntimeExpressionFactFamily::Choice,
            Self::Try(_) => CheckedExecutableRuntimeExpressionFactFamily::Try,
            Self::ImplicitCallable { .. } => {
                CheckedExecutableRuntimeExpressionFactFamily::ImplicitCallable
            }
            Self::Pipe(_) => CheckedExecutableRuntimeExpressionFactFamily::Pipe,
            Self::DialogueApplication { .. } => {
                CheckedExecutableRuntimeExpressionFactFamily::DialogueApplication
            }
            Self::ContentApplication { .. } => {
                CheckedExecutableRuntimeExpressionFactFamily::ContentApplication
            }
            Self::Closure(_) => CheckedExecutableRuntimeExpressionFactFamily::Closure,
        }
    }
}

/// One source-owner-ordered closed expression row.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeProjectFunctionExpressionSemanticFact {
    producer: Option<Box<arcweft_lang_sema::CheckedExpressionProducerDefinition>>,
    owner: ExprId,
    children: Box<[ExprId]>,
    payload: RuntimeProjectFunctionExpressionPayload,
    scope: Option<Box<super::RuntimeScopeFact>>,
    specialization: Option<super::RuntimeCallableValueSpecialization>,
}

impl RuntimeProjectFunctionExpressionSemanticFact {
    pub fn with_producer(
        mut self,
        producer: arcweft_lang_sema::CheckedExpressionProducerDefinition,
    ) -> Self {
        self.producer = Some(Box::new(producer));
        self
    }
    pub fn producer(&self) -> Option<&arcweft_lang_sema::CheckedExpressionProducerDefinition> {
        self.producer.as_deref()
    }
    pub fn new(
        owner: ExprId,
        children: Box<[ExprId]>,
        payload: RuntimeProjectFunctionExpressionPayload,
    ) -> Self {
        Self {
            producer: None,
            owner,
            children,
            payload,
            scope: None,
            specialization: None,
        }
    }

    pub const fn owner(&self) -> ExprId {
        self.owner
    }

    pub const fn children(&self) -> &[ExprId] {
        &self.children
    }

    pub const fn payload(&self) -> &RuntimeProjectFunctionExpressionPayload {
        &self.payload
    }

    pub fn with_scope(mut self, scope: super::RuntimeScopeFact) -> Self {
        self.scope = Some(Box::new(scope));
        self
    }

    pub fn scope(&self) -> Option<&super::RuntimeScopeFact> {
        self.scope.as_deref()
    }
    pub fn with_specialization(
        mut self,
        specialization: super::RuntimeCallableValueSpecialization,
    ) -> Self {
        self.specialization = Some(specialization);
        self
    }
    pub const fn specialization(&self) -> Option<&super::RuntimeCallableValueSpecialization> {
        self.specialization.as_ref()
    }
}

/// Closed runtime payload selected for one pattern in a project-function
/// instance.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeProjectFunctionPatternPayload {
    Structural,
    Literal(RuntimeValue),
    Entity(arcweft_lang_sema::final_analysis::CheckedEntityPatternProjection),
    NominalRecord(RuntimeRecordPatternFact),
    Variant(RuntimeResolvedVariant),
    TypedBinding,
}

impl RuntimeProjectFunctionPatternPayload {
    pub const fn family(&self) -> CheckedExecutableRuntimePatternFactFamily {
        match self {
            Self::Structural => CheckedExecutableRuntimePatternFactFamily::Structural,
            Self::Literal(_) => CheckedExecutableRuntimePatternFactFamily::Literal,
            Self::Entity(_) => CheckedExecutableRuntimePatternFactFamily::Entity,
            Self::NominalRecord(_) => CheckedExecutableRuntimePatternFactFamily::NominalRecord,
            Self::Variant(_) => CheckedExecutableRuntimePatternFactFamily::Variant,
            Self::TypedBinding => CheckedExecutableRuntimePatternFactFamily::TypedBinding,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeProjectFunctionPatternSemanticFact {
    owner: PatternId,
    payload: RuntimeProjectFunctionPatternPayload,
}

impl RuntimeProjectFunctionPatternSemanticFact {
    pub const fn new(owner: PatternId, payload: RuntimeProjectFunctionPatternPayload) -> Self {
        Self { owner, payload }
    }

    pub const fn owner(&self) -> PatternId {
        self.owner
    }

    pub const fn payload(&self) -> &RuntimeProjectFunctionPatternPayload {
        &self.payload
    }
}

/// Closed runtime payload selected for one statement in a project-function
/// instance. Payload-free variants remain explicit completeness evidence.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeProjectFunctionStatementPayload {
    Structural,
    Assignment(RuntimeAssignmentFact),
    RegistryWrite(super::RuntimeRegistryWriteFact),
    Assertion(RuntimeAssertionAdmission),
    Defer(RuntimeDeferFact),
    EvaluatedEffect(ExprId),
    Iteration(RuntimeIteratorFact),
    ControlTransfer,
    Trigger(RuntimeTriggerAdmission),
    UnsafeAudit,
    Select,
    SourceLocale,
    Scope(crate::semantic_facts::RuntimeScopeFact),
    Include(arcweft_lang_sema::final_analysis::CheckedIncludeFlowTarget),
    Suspension(arcweft_lang_sema::final_analysis::CheckedSuspensionStatement),
    Yield,
}

impl RuntimeProjectFunctionStatementPayload {
    pub const fn family(&self) -> CheckedExecutableRuntimeStatementFactFamily {
        match self {
            Self::Structural => CheckedExecutableRuntimeStatementFactFamily::Structural,
            Self::Assignment(_) => CheckedExecutableRuntimeStatementFactFamily::Assignment,
            Self::RegistryWrite(_) => CheckedExecutableRuntimeStatementFactFamily::RegistryWrite,
            Self::Assertion(_) => CheckedExecutableRuntimeStatementFactFamily::Assertion,
            Self::Defer(_) => CheckedExecutableRuntimeStatementFactFamily::Defer,
            Self::EvaluatedEffect(_) => {
                CheckedExecutableRuntimeStatementFactFamily::EvaluatedEffect
            }
            Self::Iteration(_) => CheckedExecutableRuntimeStatementFactFamily::Iteration,
            Self::ControlTransfer => CheckedExecutableRuntimeStatementFactFamily::ControlTransfer,
            Self::Trigger(_) => CheckedExecutableRuntimeStatementFactFamily::Trigger,
            Self::UnsafeAudit => CheckedExecutableRuntimeStatementFactFamily::UnsafeAudit,
            Self::Select => CheckedExecutableRuntimeStatementFactFamily::Select,
            Self::SourceLocale => CheckedExecutableRuntimeStatementFactFamily::SourceLocale,
            Self::Scope(_) => CheckedExecutableRuntimeStatementFactFamily::Scope,
            Self::Include(_) => CheckedExecutableRuntimeStatementFactFamily::Include,
            Self::Suspension(_) => CheckedExecutableRuntimeStatementFactFamily::Suspension,
            Self::Yield => CheckedExecutableRuntimeStatementFactFamily::Yield,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeProjectFunctionStatementSemanticFact {
    owner: StmtId,
    payload: RuntimeProjectFunctionStatementPayload,
}

impl RuntimeProjectFunctionStatementSemanticFact {
    pub const fn new(owner: StmtId, payload: RuntimeProjectFunctionStatementPayload) -> Self {
        Self { owner, payload }
    }

    pub const fn owner(&self) -> StmtId {
        self.owner
    }

    pub const fn payload(&self) -> &RuntimeProjectFunctionStatementPayload {
        &self.payload
    }
}

impl RuntimeExecutableTypeProjection {
    pub fn captured(capture: RuntimeCheckedCapture) -> Self {
        Self::Captured {
            capture: Arc::new(capture),
        }
    }

    pub fn capture(&self) -> Option<&RuntimeCheckedCapture> {
        match self {
            Self::Captured { capture } => Some(capture),
            _ => None,
        }
    }

    pub fn shared_capture(&self) -> Option<&Arc<RuntimeCheckedCapture>> {
        match self {
            Self::Captured { capture } => Some(capture),
            _ => None,
        }
    }
    pub fn semantic_value_type(
        &self,
    ) -> Option<&arcweft_lang_sema::types::CompileTimeCallableType> {
        match self {
            Self::SemanticValue { projection } => Some(projection.ty()),
            _ => None,
        }
    }
    pub fn semantic_value(
        projection: arcweft_lang_sema::final_analysis::CheckedSemanticValueProjection,
    ) -> Self {
        Self::SemanticValue { projection }
    }
    pub const fn local(
        owner: LocalId,
        ty: RuntimeNormalizedType,
        origin: arcweft_lang_sema::semantic_coordinate::CheckedLocalBindingOrigin,
    ) -> Self {
        Self::Local {
            owner,
            ty,
            origin,
            context: None,
        }
    }

    pub const fn contextual_local(
        owner: LocalId,
        ty: RuntimeNormalizedType,
        context: RuntimeNormalizedType,
        origin: arcweft_lang_sema::semantic_coordinate::CheckedLocalBindingOrigin,
    ) -> Self {
        Self::Local {
            owner,
            ty,
            origin,
            context: Some(context),
        }
    }
    pub fn local_origin(
        &self,
    ) -> Option<&arcweft_lang_sema::semantic_coordinate::CheckedLocalBindingOrigin> {
        match self {
            Self::Local { origin, .. } => Some(origin),
            _ => None,
        }
    }
    pub fn local_context(&self) -> Option<&RuntimeNormalizedType> {
        match self {
            Self::Local { context, .. } => context.as_ref(),
            _ => None,
        }
    }

    pub const fn value(owner: HirValueTypeOwner, ty: RuntimeNormalizedType) -> Self {
        Self::Value { owner, ty }
    }

    pub const fn semantic_only_expression(owner: ExprId) -> Self {
        Self::SemanticOnlyExpression { owner }
    }

    pub const fn semantic_only_type(owner: TypeId, purpose: ResolvedTypeNodePurpose) -> Self {
        Self::SemanticOnlyType { owner, purpose }
    }

    pub fn owner(&self) -> HirValueTypeOwner {
        match self {
            Self::Captured { capture } => HirValueTypeOwner::Capture(capture.capture()),
            Self::SemanticValue { projection } => projection.owner(),
            Self::Local { owner, .. } => HirValueTypeOwner::Local(*owner),
            Self::Value { owner, .. } => *owner,
            Self::SemanticOnlyExpression { owner } => HirValueTypeOwner::Expression(*owner),
            Self::SemanticOnlyType { owner, .. } => HirValueTypeOwner::Type(*owner),
        }
    }

    pub fn ty(&self) -> Option<&RuntimeNormalizedType> {
        match self {
            Self::Captured { capture } => Some(capture.ty()),
            Self::Local { ty, .. } | Self::Value { ty, .. } => Some(ty),
            Self::SemanticOnlyExpression { .. }
            | Self::SemanticOnlyType { .. }
            | Self::SemanticValue { .. } => None,
        }
    }
}

/// Closed lexical owner of a closure inside an instantiated callable body.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeClosureLexicalOwner {
    Program(arcweft_id::runtime_program::RuntimePureProgramId),
    ProjectFunction(RuntimeProjectFunctionInstanceKey),
    TraitMethod(RuntimeTraitMethodInstanceKey),
}

/// Semantic identity of one explicit closure. The checked identity owns its
/// source/revision; the enclosing owner, when present, owns the frozen generic
/// environment shared by all closures inside that callable instance.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RuntimeClosureInstanceKey {
    enclosing_owner: Option<RuntimeClosureLexicalOwner>,
    closure: CheckedClosureId,
}

impl RuntimeClosureInstanceKey {
    pub const fn new(
        enclosing_owner: Option<RuntimeClosureLexicalOwner>,
        closure: CheckedClosureId,
    ) -> Self {
        Self {
            enclosing_owner,
            closure,
        }
    }

    pub const fn enclosing_owner(&self) -> Option<&RuntimeClosureLexicalOwner> {
        self.enclosing_owner.as_ref()
    }

    pub const fn closure(&self) -> &CheckedClosureId {
        &self.closure
    }
}

/// One logical closure parameter and its closed binding type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeClosureParameterFact {
    definition: arcweft_lang_sema::final_analysis::CheckedExecutionParameter,
    ty: RuntimeNormalizedType,
}

impl RuntimeClosureParameterFact {
    pub fn try_new(
        definition: arcweft_lang_sema::final_analysis::CheckedExecutionParameter,
        ty: RuntimeNormalizedType,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        if !matches!(
            definition.origin(),
            arcweft_lang_sema::final_analysis::CheckedExecutionParameterOrigin::Closure { .. }
        ) || definition.pattern().is_none()
        {
            return Err(RuntimeProjectFunctionFactError::InvalidClosureInstance);
        }
        Ok(Self { definition, ty })
    }

    pub fn position(&self) -> u32 {
        let arcweft_lang_sema::final_analysis::CheckedExecutionParameterOrigin::Closure {
            parameter,
        } = self.definition.origin()
        else {
            unreachable!("validated closure formal")
        };
        *parameter
    }

    pub fn pattern(&self) -> PatternId {
        self.definition
            .pattern()
            .expect("validated closure formal pattern")
    }

    pub const fn definition(
        &self,
    ) -> &arcweft_lang_sema::final_analysis::CheckedExecutionParameter {
        &self.definition
    }

    pub const fn passing(&self) -> arcweft_core::plan::RuntimeFunctionParameterPassing {
        self.definition.passing()
    }

    pub const fn ty(&self) -> &RuntimeNormalizedType {
        &self.ty
    }
}

/// One source-ordered closure capture. `source` is the outer lexical local
/// evaluated once when constructing the closure value; `capture` is the exact
/// HIR capture row consumed by the nested executable partition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeClosureCaptureFact {
    origin: arcweft_lang_sema::final_analysis::CheckedClosureCaptureOrigin,
    transfer: arcweft_lang_sema::final_analysis::CheckedLocalValueTransfer,
    value: Arc<RuntimeCheckedCapture>,
}

impl RuntimeClosureCaptureFact {
    pub fn try_new(
        origin: arcweft_lang_sema::final_analysis::CheckedClosureCaptureOrigin,
        transfer: arcweft_lang_sema::final_analysis::CheckedLocalValueTransfer,
        value: Arc<RuntimeCheckedCapture>,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        if value.capture() != origin.capture()
            || value.source() != origin.source()
            || transfer.local() != origin.source()
            || !transfer.fields().is_empty()
            || transfer.mode() == arcweft_lang_sema::final_analysis::CheckedLocalReadMode::Borrow
        {
            return Err(RuntimeProjectFunctionFactError::InvalidClosureInstance);
        }
        Ok(Self {
            origin,
            transfer,
            value,
        })
    }

    pub const fn transfer(&self) -> &arcweft_lang_sema::final_analysis::CheckedLocalValueTransfer {
        &self.transfer
    }

    pub const fn position(&self) -> u32 {
        self.origin.position()
    }

    pub const fn capture(&self) -> CaptureId {
        self.origin.capture()
    }

    pub const fn source(&self) -> LocalId {
        self.origin.source()
    }

    pub const fn checked_origin(
        &self,
    ) -> &arcweft_lang_sema::semantic_coordinate::CheckedLocalBindingOrigin {
        self.origin.checked_origin()
    }

    pub const fn origin(
        &self,
    ) -> &arcweft_lang_sema::semantic_coordinate::StableCheckedBindingCoordinate {
        self.origin.origin()
    }

    pub fn ty(&self) -> &RuntimeNormalizedType {
        self.value.ty()
    }
}

/// Complete closed function-site authority for an explicit closure produced
/// inside one project-function instance.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeClosureInstanceFact {
    key: RuntimeClosureInstanceKey,
    definition: arcweft_lang_sema::final_analysis::FinalAnalysisClosureExecution,
    owner: ExprId,
    function_type: RuntimeNormalizedType,
    suspension: arcweft_lang_sema::final_analysis::CheckedSuspensionRole,
    control: arcweft_lang_sema::final_analysis::CheckedExecutableControlRole,
    execution: RuntimeProjectFunctionExecution,
    effects: Box<[EffectId]>,
    scope: ScopeId,
    body: ExprId,
    parameters: Box<[RuntimeClosureParameterFact]>,
    captures: Box<[RuntimeClosureCaptureFact]>,
    semantics: RuntimeProjectFunctionInstanceSemanticFacts,
}

impl RuntimeClosureInstanceFact {
    #[allow(
        clippy::too_many_arguments,
        reason = "one closure instance atomically owns identity, closed ABI, capture ABI, execution role, and nested semantic catalog"
    )]
    pub fn try_new(
        key: RuntimeClosureInstanceKey,
        definition: arcweft_lang_sema::final_analysis::FinalAnalysisClosureExecution,
        owner: ExprId,
        function_type: RuntimeNormalizedType,
        suspension: arcweft_lang_sema::final_analysis::CheckedSuspensionRole,
        control: arcweft_lang_sema::final_analysis::CheckedExecutableControlRole,
        execution: RuntimeProjectFunctionExecution,
        effects: Box<[EffectId]>,
        scope: ScopeId,
        body: ExprId,
        parameters: Box<[RuntimeClosureParameterFact]>,
        captures: Box<[RuntimeClosureCaptureFact]>,
        semantics: RuntimeProjectFunctionInstanceSemanticFacts,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        let RuntimeTypeShape::Function {
            parameters: function_parameters,
            result,
            ..
        } = function_type.shape()
        else {
            return Err(RuntimeProjectFunctionFactError::InvalidFunctionType);
        };
        if definition.owner() != owner
            || definition.id() != key.closure()
            || definition.suspension() != suspension
            || definition.control() != control
            || definition.captures().len() != captures.len()
            || captures
                .iter()
                .zip(definition.captures())
                .any(|(capture, origin)| &capture.origin != origin)
            || scope.module() != owner.module()
            || body.module() != owner.module()
            || semantics.partition().executable()
                != &arcweft_lang_hir::project::HirRuntimeExecutableOwner::CallableBody(owner)
            || !semantics.expression_type(body).is_some_and(|body_type| {
                let site = super::RuntimeTryBoundaryOwner::ExplicitFunctionSite(owner);
                if let Some(tried) = semantics
                    .tried(body)
                    .filter(|tried| tried.boundary() == site)
                {
                    return body_type == tried.carrier().success()
                        && tried.wrapped_success_at(site) == Some(result.as_ref());
                }
                body_type == result.as_ref() || matches!(body_type.shape(), RuntimeTypeShape::Never)
            })
        {
            return Err(RuntimeProjectFunctionFactError::InvalidClosureInstance);
        }
        if parameters.len() != function_parameters.len()
            || parameters.iter().enumerate().any(|(position, parameter)| {
                u32::try_from(position).ok() != Some(parameter.position())
                    || parameter.definition().definition_identity()
                        != definition.definition_identity()
                    || parameter.definition().authority() != semantics.local_uses()
                    || function_parameters.get(position) != Some(parameter.ty())
                    || semantics.pattern_type(parameter.pattern()) != Some(parameter.ty())
            })
            || captures.iter().enumerate().any(|(position, capture)| {
                u32::try_from(position).ok() != Some(capture.position())
                    || semantics
                        .local_uses()
                        .value_transfer_at(
                            arcweft_lang_sema::final_analysis::CheckedLocalUseSite::Capture {
                                owner,
                                local: capture.source(),
                            },
                        )
                        .as_ref()
                        != Some(capture.transfer())
                    || semantics
                        .shared_capture(capture.capture())
                        .is_none_or(|checked| !Arc::ptr_eq(checked, &capture.value))
            })
            || !effects.windows(2).all(|pair| pair[0] < pair[1])
        {
            return Err(RuntimeProjectFunctionFactError::InvalidClosureInstance);
        }
        let expected_execution = match (suspension, effects.is_empty(), control) {
            (
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::NonSuspending,
                true,
                arcweft_lang_sema::final_analysis::CheckedExecutableControlRole::ExpressionCompatible,
            ) => RuntimeProjectFunctionExecution::ExpressionFunctionSite,
            _ => RuntimeProjectFunctionExecution::ExecutableFunctionSite,
        };
        if execution != expected_execution {
            return Err(RuntimeProjectFunctionFactError::InvalidExecution);
        }
        Ok(Self {
            key,
            definition,
            owner,
            function_type,
            suspension,
            control,
            execution,
            effects,
            scope,
            body,
            parameters,
            captures,
            semantics,
        })
    }

    pub const fn key(&self) -> &RuntimeClosureInstanceKey {
        &self.key
    }

    pub const fn definition(
        &self,
    ) -> &arcweft_lang_sema::final_analysis::FinalAnalysisClosureExecution {
        &self.definition
    }

    pub const fn definition_identity(
        &self,
    ) -> arcweft_lang_sema::final_analysis::CheckedExecutionDefinitionIdentity {
        self.definition.definition_identity()
    }

    pub const fn owner(&self) -> ExprId {
        self.owner
    }

    pub const fn function_type(&self) -> &RuntimeNormalizedType {
        &self.function_type
    }

    pub const fn suspension(&self) -> arcweft_lang_sema::final_analysis::CheckedSuspensionRole {
        self.suspension
    }

    pub const fn control(&self) -> arcweft_lang_sema::final_analysis::CheckedExecutableControlRole {
        self.control
    }

    pub const fn execution(&self) -> RuntimeProjectFunctionExecution {
        self.execution
    }

    pub const fn effects(&self) -> &[EffectId] {
        &self.effects
    }

    pub const fn scope(&self) -> ScopeId {
        self.scope
    }

    pub const fn body(&self) -> ExprId {
        self.body
    }

    pub const fn parameters(&self) -> &[RuntimeClosureParameterFact] {
        &self.parameters
    }

    pub const fn captures(&self) -> &[RuntimeClosureCaptureFact] {
        &self.captures
    }

    pub const fn semantics(&self) -> &RuntimeProjectFunctionInstanceSemanticFacts {
        &self.semantics
    }

    pub fn visit_scoped_calls<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            ExprId,
            &'facts RuntimeResolvedCall,
        ),
    ) {
        self.semantics.visit_scoped_calls(
            RuntimeScopedExecutableSemanticFactView::closure(&self.key, &self.semantics),
            visitor,
        );
    }
}

/// Complete closed semantic subcatalog for one exact project-function
/// executable partition. Its local-use authority is selected as a whole.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeProjectFunctionInstanceSemanticFacts {
    partition: CheckedExecutableRuntimeFactPartition,
    local_uses: CheckedLocalUseAuthority,
    type_projection: Box<[RuntimeExecutableTypeProjection]>,
    expressions: Box<[RuntimeProjectFunctionExpressionSemanticFact]>,
    patterns: Box<[RuntimeProjectFunctionPatternSemanticFact]>,
    statements: Box<[RuntimeProjectFunctionStatementSemanticFact]>,
}

impl RuntimeProjectFunctionInstanceSemanticFacts {
    pub fn try_new(
        partition: CheckedExecutableRuntimeFactPartition,
        local_uses: CheckedLocalUseAuthority,
        type_projection: Box<[RuntimeExecutableTypeProjection]>,
        expressions: Box<[RuntimeProjectFunctionExpressionSemanticFact]>,
        patterns: Box<[RuntimeProjectFunctionPatternSemanticFact]>,
        statements: Box<[RuntimeProjectFunctionStatementSemanticFact]>,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        if type_projection
            .windows(2)
            .any(|pair| pair[0].owner() >= pair[1].owner())
        {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalTypeProjection);
        }
        if type_projection.iter().any(|row| match row {
            RuntimeExecutableTypeProjection::Local { owner, origin, .. } => {
                !origin.validate_authority(&local_uses, *owner)
            }
            RuntimeExecutableTypeProjection::Value {
                owner: HirValueTypeOwner::Local(_) | HirValueTypeOwner::Capture(_),
                ..
            } => true,
            _ => false,
        }) {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalTypeProjection);
        }
        let captures = type_projection
            .iter()
            .filter_map(RuntimeExecutableTypeProjection::capture)
            .collect::<Vec<_>>();
        if partition.expressions().len() != expressions.len()
            || partition
                .expressions()
                .iter()
                .zip(&expressions)
                .any(|(expected, actual)| {
                    expected.owner() != actual.owner()
                        || expected.family() != actual.payload().family()
                        || expected.children() != actual.children()
                        || expected.producer_kind().is_some_and(|kind| {
                            actual
                                .producer()
                                .is_none_or(|producer| producer.kind() != kind)
                        })
                })
            || partition.patterns().len() != patterns.len()
            || partition
                .patterns()
                .iter()
                .zip(&patterns)
                .any(|(expected, actual)| {
                    expected.owner() != actual.owner()
                        || expected.family() != actual.payload().family()
                })
            || partition.statements().len() != statements.len()
            || partition
                .statements()
                .iter()
                .zip(&statements)
                .any(|(expected, actual)| {
                    expected.owner() != actual.owner()
                        || expected.family() != actual.payload().family()
                })
            || partition
                .captures()
                .iter()
                .filter(|owner| {
                    partition
                        .semantic_value_type(HirValueTypeOwner::Capture(**owner))
                        .is_none()
                })
                .count()
                != captures.len()
            || partition
                .captures()
                .iter()
                .filter(|owner| {
                    partition
                        .semantic_value_type(HirValueTypeOwner::Capture(**owner))
                        .is_none()
                })
                .zip(&captures)
                .any(|(expected, actual)| *expected != actual.capture())
        {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts);
        }

        for expression in &expressions {
            let fragments = match expression.payload() {
                RuntimeProjectFunctionExpressionPayload::DialogueApplication {
                    fragments, ..
                }
                | RuntimeProjectFunctionExpressionPayload::ContentApplication { fragments } => {
                    fragments.as_ref()
                }
                _ => &[],
            };
            if fragments
                .iter()
                .flat_map(RuntimeContentFragmentFact::effects)
                .any(|effect| {
                    effect.captures().iter().any(|capture| {
                        !capture.matches_authority(
                            arcweft_lang_sema::final_analysis::CheckedLocalUseSite::Capture {
                                owner: effect.operation().root(),
                                local: capture.local(),
                            },
                            &local_uses,
                        )
                    })
                })
            {
                return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts);
            }
            if let RuntimeProjectFunctionExpressionPayload::ImplicitCallable { callable, .. } =
                expression.payload()
                && (callable.definition().owner() != expression.owner()
                    || callable.formal().authority() != &local_uses
                    || callable.captures().iter().any(|capture| {
                        local_uses
                            .value_transfer_at(
                                arcweft_lang_sema::final_analysis::CheckedLocalUseSite::Capture {
                                    owner: expression.owner(),
                                    local: capture.local(),
                                },
                            )
                            .as_ref()
                            != Some(capture.transfer())
                    }))
            {
                return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts);
            }
            let call_producer = expression
                .payload()
                .call()
                .is_some_and(RuntimeResolvedCall::requires_producer_definition);
            match expression.producer() {
                Some(producer)
                    if producer.matches_authority(expression.owner(), &local_uses)
                        && match producer.kind() {
                            arcweft_lang_sema::CheckedExpressionProducerKind::Call => call_producer,
                            arcweft_lang_sema::CheckedExpressionProducerKind::Thread => matches!(
                                expression.payload(),
                                RuntimeProjectFunctionExpressionPayload::Thread
                            ),
                        } => {}
                None if !call_producer => {}
                _ => return Err(RuntimeProjectFunctionFactError::InvalidProducerDefinition),
            }
        }
        let mut captured_locals = BTreeSet::new();
        for statement in &statements {
            if let RuntimeProjectFunctionStatementPayload::Defer(defer) = statement.payload()
                && defer.captures().iter().any(|capture| {
                    !capture.matches_authority(
                        arcweft_lang_sema::final_analysis::CheckedLocalUseSite::StatementCapture {
                            owner: statement.owner(),
                            local: capture.local(),
                        },
                        &local_uses,
                    )
                })
            {
                return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts);
            }
        }
        if captures.iter().any(|capture| {
            partition.locals().contains(&capture.source())
                || !captured_locals.insert(capture.source())
                || !capture
                    .origin
                    .validate_authority(&local_uses, capture.source())
        }) {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts);
        }
        let expected_type_owners = partition
            .expressions()
            .iter()
            .map(|row| HirValueTypeOwner::Expression(row.owner()))
            .chain(
                partition
                    .patterns()
                    .iter()
                    .map(|row| HirValueTypeOwner::Pattern(row.owner())),
            )
            .chain(
                partition
                    .locals()
                    .iter()
                    .chain(partition.input_locals())
                    .copied()
                    .map(HirValueTypeOwner::Local),
            )
            .chain(
                partition
                    .types()
                    .iter()
                    .map(|row| HirValueTypeOwner::Type(row.owner())),
            )
            .chain(
                partition
                    .captures()
                    .iter()
                    .copied()
                    .map(HirValueTypeOwner::Capture),
            )
            .collect::<BTreeSet<_>>();
        let actual_type_owners = type_projection
            .iter()
            .map(RuntimeExecutableTypeProjection::owner)
            .collect::<BTreeSet<_>>();
        if expected_type_owners != actual_type_owners
            || type_projection.iter().any(|row| matches!(row, RuntimeExecutableTypeProjection::SemanticValue { projection } if !projection.belongs_to(partition.reachability())))
            || type_projection
                .iter()
                .any(|row| row.semantic_value_type() != partition.semantic_value_type(row.owner()))
            || partition.expressions().iter().any(|expected| {
                type_projection
                    .binary_search_by_key(
                        &HirValueTypeOwner::Expression(expected.owner()),
                        RuntimeExecutableTypeProjection::owner,
                    )
                    .ok()
                    .is_none_or(|index| {
                        type_projection[index].ty().is_some() != expected.has_runtime_type()
                    })
            })
            || partition.patterns().iter().any(|expected| {
                type_projection
                    .binary_search_by_key(
                        &HirValueTypeOwner::Pattern(expected.owner()),
                        RuntimeExecutableTypeProjection::owner,
                    )
                    .ok()
                    .is_none_or(|index| {
                        type_projection[index].ty().is_none()
                            && type_projection[index].semantic_value_type().is_none()
                    })
            })
            || partition.locals().iter().any(|owner| {
                type_projection
                    .binary_search_by_key(
                        &HirValueTypeOwner::Local(*owner),
                        RuntimeExecutableTypeProjection::owner,
                    )
                    .ok()
                    .is_none_or(|index| {
                        type_projection[index].ty().is_none()
                            && type_projection[index].semantic_value_type().is_none()
                    })
            })
            || partition.types().iter().any(|expected| {
                type_projection
                    .binary_search_by_key(
                        &HirValueTypeOwner::Type(expected.owner()),
                        RuntimeExecutableTypeProjection::owner,
                    )
                    .ok()
                    .is_none_or(|index| match &type_projection[index] {
                        RuntimeExecutableTypeProjection::SemanticValue { .. } => false,
                        RuntimeExecutableTypeProjection::Value { .. } => {
                            !expected.has_runtime_type()
                        }
                        RuntimeExecutableTypeProjection::SemanticOnlyType {
                            purpose, ..
                        } => expected.has_runtime_type() || purpose != expected.purpose(),
                        _ => true,
                    })
            })
        {
            return Err(RuntimeProjectFunctionFactError::IncompleteTypeProjection);
        }

        for row in &expressions {
            if let RuntimeProjectFunctionExpressionPayload::Value(RuntimeResolvedValue::Entity(
                entity,
            )) = row.payload()
            {
                if !entity.origin().validate_authority(&local_uses, row.owner()) {
                    return Err(RuntimeProjectFunctionFactError::InvalidEntityValueOrigin {
                        expression: row.owner(),
                    });
                }
                let ty = type_projection
                    .binary_search_by_key(
                        &HirValueTypeOwner::Expression(row.owner()),
                        RuntimeExecutableTypeProjection::owner,
                    )
                    .ok()
                    .and_then(|index| type_projection[index].ty());
                if ty.is_none_or(|ty| {
                    ty.identity().as_bytes() != entity.type_identity().as_bytes()
                        || !ty.matches_entity_type(entity.ty())
                }) {
                    return Err(RuntimeProjectFunctionFactError::InvalidEntityValueType {
                        expression: row.owner(),
                    });
                }
            }
        }

        for row in &patterns {
            if let RuntimeProjectFunctionPatternPayload::Entity(entity) = row.payload() {
                if !entity.validate_authority(&local_uses, row.owner()) {
                    return Err(
                        RuntimeProjectFunctionFactError::InvalidEntityPatternOrigin {
                            pattern: row.owner(),
                        },
                    );
                }
                let ty = type_projection
                    .binary_search_by_key(
                        &HirValueTypeOwner::Pattern(row.owner()),
                        RuntimeExecutableTypeProjection::owner,
                    )
                    .ok()
                    .and_then(|index| type_projection[index].ty());
                if ty.is_none_or(|ty| {
                    ty.identity().as_bytes() != entity.type_identity().as_bytes()
                        || !ty.matches_entity_type(entity.ty())
                }) {
                    return Err(RuntimeProjectFunctionFactError::InvalidEntityPatternType {
                        pattern: row.owner(),
                    });
                }
            }
        }
        let expression_owners = expressions
            .iter()
            .map(RuntimeProjectFunctionExpressionSemanticFact::owner)
            .collect::<BTreeSet<_>>();
        if expressions.iter().any(|row| {
            row.children()
                .iter()
                .any(|child| !expression_owners.contains(child))
        }) {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts);
        }

        Ok(Self {
            partition,
            local_uses,
            type_projection,
            expressions,
            patterns,
            statements,
        })
    }

    pub const fn local_uses(&self) -> &CheckedLocalUseAuthority {
        &self.local_uses
    }

    pub const fn partition(&self) -> &CheckedExecutableRuntimeFactPartition {
        &self.partition
    }

    pub const fn type_projection(&self) -> &[RuntimeExecutableTypeProjection] {
        &self.type_projection
    }

    pub const fn expressions(&self) -> &[RuntimeProjectFunctionExpressionSemanticFact] {
        &self.expressions
    }

    pub const fn patterns(&self) -> &[RuntimeProjectFunctionPatternSemanticFact] {
        &self.patterns
    }

    pub const fn statements(&self) -> &[RuntimeProjectFunctionStatementSemanticFact] {
        &self.statements
    }

    pub fn captures(&self) -> impl Iterator<Item = &RuntimeCheckedCapture> {
        self.type_projection
            .iter()
            .filter_map(RuntimeExecutableTypeProjection::capture)
    }

    pub fn expression(
        &self,
        owner: ExprId,
    ) -> Option<&RuntimeProjectFunctionExpressionSemanticFact> {
        self.expressions
            .binary_search_by_key(&owner, RuntimeProjectFunctionExpressionSemanticFact::owner)
            .ok()
            .map(|index| &self.expressions[index])
    }

    pub fn pattern(&self, owner: PatternId) -> Option<&RuntimeProjectFunctionPatternSemanticFact> {
        self.patterns
            .binary_search_by_key(&owner, RuntimeProjectFunctionPatternSemanticFact::owner)
            .ok()
            .map(|index| &self.patterns[index])
    }

    pub fn statement(&self, owner: StmtId) -> Option<&RuntimeProjectFunctionStatementSemanticFact> {
        self.statements
            .binary_search_by_key(&owner, RuntimeProjectFunctionStatementSemanticFact::owner)
            .ok()
            .map(|index| &self.statements[index])
    }

    pub fn ty(&self, owner: HirValueTypeOwner) -> Option<&RuntimeNormalizedType> {
        self.type_projection
            .binary_search_by_key(&owner, RuntimeExecutableTypeProjection::owner)
            .ok()
            .and_then(|index| self.type_projection[index].ty())
    }

    pub fn semantic_value_type(
        &self,
        owner: HirValueTypeOwner,
    ) -> Option<&arcweft_lang_sema::types::CompileTimeCallableType> {
        self.type_projection
            .binary_search_by_key(&owner, RuntimeExecutableTypeProjection::owner)
            .ok()
            .and_then(|index| self.type_projection[index].semantic_value_type())
    }

    pub fn expression_type(&self, owner: ExprId) -> Option<&RuntimeNormalizedType> {
        self.ty(HirValueTypeOwner::Expression(owner))
    }

    pub fn expression_coordinate(
        &self,
        owner: ExprId,
    ) -> Option<&arcweft_lang_sema::semantic_coordinate::CheckedSemanticPath> {
        self.partition
            .expressions()
            .binary_search_by_key(&owner, |row| row.owner())
            .ok()
            .map(|index| self.partition.expressions()[index].coordinate())
    }

    pub fn statement_coordinate(
        &self,
        owner: StmtId,
    ) -> Option<&arcweft_lang_sema::semantic_coordinate::StableCheckedStatementCoordinate> {
        self.partition
            .statements()
            .binary_search_by_key(&owner, |row| row.owner())
            .ok()
            .map(|index| self.partition.statements()[index].coordinate())
    }
    pub fn expression_specialization(
        &self,
        owner: ExprId,
    ) -> Option<&super::RuntimeCallableValueSpecialization> {
        self.expression(owner)?.specialization()
    }
    pub fn expression_source_type(&self, owner: ExprId) -> Option<&RuntimeNormalizedType> {
        self.expression_specialization(owner)
            .map(super::RuntimeCallableValueSpecialization::source)
            .or_else(|| self.expression_type(owner))
    }

    pub fn pattern_type(&self, owner: PatternId) -> Option<&RuntimeNormalizedType> {
        self.ty(HirValueTypeOwner::Pattern(owner))
    }

    pub fn local_type(&self, owner: LocalId) -> Option<&RuntimeNormalizedType> {
        if self.partition.locals().binary_search(&owner).is_ok()
            || self.partition.input_locals().binary_search(&owner).is_ok()
        {
            self.ty(HirValueTypeOwner::Local(owner))
        } else {
            self.captures()
                .find(|capture| capture.source() == owner)
                .map(RuntimeCheckedCapture::ty)
        }
    }

    pub fn local_origin(
        &self,
        owner: LocalId,
    ) -> Option<&arcweft_lang_sema::semantic_coordinate::CheckedLocalBindingOrigin> {
        if self.partition.locals().binary_search(&owner).is_ok()
            || self.partition.input_locals().binary_search(&owner).is_ok()
        {
            let index = self
                .type_projection
                .binary_search_by_key(
                    &HirValueTypeOwner::Local(owner),
                    RuntimeExecutableTypeProjection::owner,
                )
                .ok()?;
            match &self.type_projection[index] {
                RuntimeExecutableTypeProjection::Local { origin, .. } => Some(origin),
                _ => None,
            }
        } else {
            self.captures()
                .find(|capture| capture.source() == owner)
                .map(RuntimeCheckedCapture::checked_origin)
        }
    }

    pub fn source_type(&self, owner: TypeId) -> Option<&RuntimeNormalizedType> {
        self.ty(HirValueTypeOwner::Type(owner))
    }

    pub fn expression_children(&self, owner: ExprId) -> Option<&[ExprId]> {
        self.expression(owner)
            .map(RuntimeProjectFunctionExpressionSemanticFact::children)
    }

    pub fn producer(
        &self,
        owner: ExprId,
    ) -> Option<&arcweft_lang_sema::CheckedExpressionProducerDefinition> {
        self.expressions
            .binary_search_by_key(&owner, RuntimeProjectFunctionExpressionSemanticFact::owner)
            .ok()
            .and_then(|index| self.expressions[index].producer())
    }
    pub fn call(&self, owner: ExprId) -> Option<&RuntimeResolvedCall> {
        self.expression(owner)?.payload().call()
    }

    pub(super) fn call_source_type(&self, owner: ExprId) -> Option<&RuntimeNormalizedType> {
        self.implicit_callable(owner)
            .and_then(RuntimeImplicitCallableFact::call_result)
            .or_else(|| self.expression_source_type(owner))
    }

    pub fn value(&self, owner: ExprId) -> Option<&RuntimeResolvedValue> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Value(value) => Some(value),
            _ => None,
        }
    }

    pub fn expression_literal(&self, owner: ExprId) -> Option<&RuntimeValue> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Literal(value) => Some(value),
            RuntimeProjectFunctionExpressionPayload::ResidualValue(value) => Some(value.value()),
            _ => None,
        }
    }

    pub fn select(&self, owner: ExprId) -> Option<&RuntimeResolvedSelect> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Select(value)
            | RuntimeProjectFunctionExpressionPayload::ImplicitCallable {
                body: RuntimeImplicitCallableBodyFact::Select(value),
                ..
            } => Some(value),
            _ => None,
        }
    }

    pub fn nominal_record(&self, owner: ExprId) -> Option<&RuntimeRecordExpressionFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::NominalRecord(value) => Some(value),
            RuntimeProjectFunctionExpressionPayload::ImplicitCallable {
                body: RuntimeImplicitCallableBodyFact::NominalRecord(value),
                ..
            } => Some(value),
            _ => None,
        }
    }

    pub fn expression_variant(&self, owner: ExprId) -> Option<&RuntimeResolvedVariant> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Variant(value) => Some(value),
            _ => None,
        }
    }

    pub fn postfix_candidate(&self, owner: ExprId) -> Option<ExprId> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::PostfixCandidate(value) => Some(*value),
            _ => None,
        }
    }

    pub fn awaited(&self, owner: ExprId) -> Option<&RuntimeAwaitFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Await(value) => Some(value),
            _ => None,
        }
    }

    pub fn choice(&self, owner: ExprId) -> Option<&RuntimeChoiceFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Choice(value) => Some(value),
            _ => None,
        }
    }

    pub fn tried(&self, owner: ExprId) -> Option<&RuntimeTryFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Try(value) => Some(value),
            RuntimeProjectFunctionExpressionPayload::ImplicitCallable {
                body: RuntimeImplicitCallableBodyFact::Try(value),
                ..
            } => Some(value),
            _ => None,
        }
    }

    pub fn implicit_callable(&self, owner: ExprId) -> Option<&RuntimeImplicitCallableFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::ImplicitCallable { callable, .. } => {
                Some(callable)
            }
            _ => None,
        }
    }

    pub fn pipe(&self, owner: ExprId) -> Option<&RuntimePipeFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Pipe(value)
            | RuntimeProjectFunctionExpressionPayload::ImplicitCallable {
                body: RuntimeImplicitCallableBodyFact::Pipe(value),
                ..
            }
            | RuntimeProjectFunctionExpressionPayload::EvaluatedEffect {
                pipe: Some(value), ..
            } => Some(value),
            _ => None,
        }
    }

    pub fn dialogue_application(&self, owner: ExprId) -> Option<&RuntimeDialogueApplication> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::DialogueApplication {
                application, ..
            } => Some(application),
            _ => None,
        }
    }

    /// Returns the exact closed closure instance owned by `owner` in this
    /// executable catalog. A global/open closure fact is never substituted
    /// here: callers that selected an instance view must consume this row.
    pub fn closure_instance(&self, owner: ExprId) -> Option<&RuntimeClosureInstanceFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::Closure(closure) => Some(closure),
            _ => None,
        }
    }

    pub fn dialogue_content_fragment_for_source(
        &self,
        source: ExprId,
    ) -> Option<&RuntimeContentFragmentFact> {
        self.expressions.iter().find_map(|row| match row.payload() {
            RuntimeProjectFunctionExpressionPayload::DialogueApplication { fragments, .. }
            | RuntimeProjectFunctionExpressionPayload::ContentApplication { fragments } => {
                fragments
                    .iter()
                    .find(|fragment| fragment.source() == source)
            }
            _ => None,
        })
    }

    pub fn pattern_literal(&self, owner: PatternId) -> Option<&RuntimeValue> {
        match self.pattern(owner)?.payload() {
            RuntimeProjectFunctionPatternPayload::Literal(value) => Some(value),
            _ => None,
        }
    }

    pub fn pattern_entity(
        &self,
        owner: PatternId,
    ) -> Option<&arcweft_lang_sema::final_analysis::CheckedEntityPatternProjection> {
        match self.pattern(owner)?.payload() {
            RuntimeProjectFunctionPatternPayload::Entity(value) => Some(value),
            _ => None,
        }
    }

    pub fn pattern_nominal_record(&self, owner: PatternId) -> Option<&RuntimeRecordPatternFact> {
        match self.pattern(owner)?.payload() {
            RuntimeProjectFunctionPatternPayload::NominalRecord(value) => Some(value),
            _ => None,
        }
    }

    pub fn pattern_variant(&self, owner: PatternId) -> Option<&RuntimeResolvedVariant> {
        match self.pattern(owner)?.payload() {
            RuntimeProjectFunctionPatternPayload::Variant(value) => Some(value),
            _ => None,
        }
    }

    pub fn assignment(&self, owner: StmtId) -> Option<&RuntimeAssignmentFact> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::Assignment(value) => Some(value),
            _ => None,
        }
    }

    pub fn registry_write(&self, owner: StmtId) -> Option<&super::RuntimeRegistryWriteFact> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::RegistryWrite(value) => Some(value),
            _ => None,
        }
    }

    pub fn expression_scope(
        &self,
        owner: ExprId,
    ) -> Option<&crate::semantic_facts::RuntimeScopeFact> {
        self.expression(owner)?.scope()
    }

    pub fn statement_scope(
        &self,
        owner: StmtId,
    ) -> Option<&crate::semantic_facts::RuntimeScopeFact> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::Scope(identity) => Some(identity),
            _ => None,
        }
    }

    pub fn assertion(&self, owner: StmtId) -> Option<RuntimeAssertionAdmission> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::Assertion(value) => Some(*value),
            _ => None,
        }
    }

    pub fn evaluated_effect(&self, owner: ExprId) -> Option<&RuntimeEvaluatedEffectFact> {
        match self.expression(owner)?.payload() {
            RuntimeProjectFunctionExpressionPayload::EvaluatedEffect { operation, .. } => {
                Some(operation)
            }
            _ => None,
        }
    }

    pub fn evaluated_effect_statement_site(&self, owner: StmtId) -> Option<ExprId> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::EvaluatedEffect(site) => Some(*site),
            _ => None,
        }
    }

    pub fn defer(&self, owner: StmtId) -> Option<&RuntimeDeferFact> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::Defer(value) => Some(value),
            _ => None,
        }
    }

    pub fn iteration(&self, owner: StmtId) -> Option<&RuntimeIteratorFact> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::Iteration(value) => Some(value),
            _ => None,
        }
    }

    pub fn trigger(&self, owner: StmtId) -> Option<&RuntimeTriggerAdmission> {
        match self.statement(owner)?.payload() {
            RuntimeProjectFunctionStatementPayload::Trigger(value) => Some(value),
            _ => None,
        }
    }

    pub fn capture(
        &self,
        owner: arcweft_lang_hir::identity::CaptureId,
    ) -> Option<&RuntimeCheckedCapture> {
        self.shared_capture(owner).map(Arc::as_ref)
    }

    pub fn shared_capture(&self, owner: CaptureId) -> Option<&Arc<RuntimeCheckedCapture>> {
        self.type_projection
            .binary_search_by_key(
                &HirValueTypeOwner::Capture(owner),
                RuntimeExecutableTypeProjection::owner,
            )
            .ok()
            .and_then(|index| self.type_projection[index].shared_capture())
    }

    /// Visits this catalog and its lexically nested closed closure catalogs.
    pub(crate) fn visit_catalogs<'facts>(&'facts self, visitor: &mut impl FnMut(&'facts Self)) {
        visitor(self);
        for expression in &self.expressions {
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_catalogs(visitor);
            }
        }
    }

    pub fn visit_type_projections<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(&'facts RuntimeExecutableTypeProjection),
    ) {
        for projection in &self.type_projection {
            visitor(projection);
        }
        for expression in &self.expressions {
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_type_projections(visitor);
            }
        }
    }

    /// Visits every nested closed closure in deterministic executable order.
    /// Each row is yielded before its nested closure catalog so consumers can
    /// reserve all function-site identities before defining any body.
    pub fn visit_closure_instances<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(&'facts RuntimeClosureInstanceFact),
    ) {
        for expression in &self.expressions {
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                visitor(closure);
                closure.semantics().visit_closure_instances(visitor);
            }
        }
    }

    pub fn visit_dialogue_applications<'facts>(
        &'facts self,
        scope: RuntimeScopedExecutableSemanticFactView<'facts>,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            ExprId,
            &'facts RuntimeDialogueApplication,
        ),
    ) {
        for expression in &self.expressions {
            match expression.payload() {
                RuntimeProjectFunctionExpressionPayload::DialogueApplication {
                    application,
                    ..
                } => visitor(scope, expression.owner(), application),
                RuntimeProjectFunctionExpressionPayload::Closure(closure) => {
                    let nested = RuntimeScopedExecutableSemanticFactView::closure(
                        closure.key(),
                        closure.semantics(),
                    );
                    closure
                        .semantics()
                        .visit_dialogue_applications(nested, visitor);
                }
                RuntimeProjectFunctionExpressionPayload::Structural
                | RuntimeProjectFunctionExpressionPayload::Consumed
                | RuntimeProjectFunctionExpressionPayload::Literal(_)
                | RuntimeProjectFunctionExpressionPayload::ResidualValue(_)
                | RuntimeProjectFunctionExpressionPayload::Value(_)
                | RuntimeProjectFunctionExpressionPayload::Select(_)
                | RuntimeProjectFunctionExpressionPayload::NominalRecord(_)
                | RuntimeProjectFunctionExpressionPayload::Variant(_)
                | RuntimeProjectFunctionExpressionPayload::Call(_)
                | RuntimeProjectFunctionExpressionPayload::EvaluatedEffect { .. }
                | RuntimeProjectFunctionExpressionPayload::PostfixCandidate(_)
                | RuntimeProjectFunctionExpressionPayload::Await(_)
                | RuntimeProjectFunctionExpressionPayload::Thread
                | RuntimeProjectFunctionExpressionPayload::Choice(_)
                | RuntimeProjectFunctionExpressionPayload::Try(_)
                | RuntimeProjectFunctionExpressionPayload::ImplicitCallable { .. }
                | RuntimeProjectFunctionExpressionPayload::Pipe(_)
                | RuntimeProjectFunctionExpressionPayload::ContentApplication { .. } => {}
            }
        }
    }

    pub fn visit_content_fragments<'facts>(
        &'facts self,
        scope: RuntimeScopedExecutableSemanticFactView<'facts>,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            &'facts RuntimeContentFragmentFact,
        ),
    ) {
        for expression in &self.expressions {
            match expression.payload() {
                RuntimeProjectFunctionExpressionPayload::DialogueApplication {
                    fragments, ..
                }
                | RuntimeProjectFunctionExpressionPayload::ContentApplication { fragments } => {
                    for fragment in fragments {
                        visitor(scope, fragment);
                    }
                }
                RuntimeProjectFunctionExpressionPayload::Closure(closure) => {
                    let nested = RuntimeScopedExecutableSemanticFactView::closure(
                        closure.key(),
                        closure.semantics(),
                    );
                    closure.semantics().visit_content_fragments(nested, visitor);
                }
                RuntimeProjectFunctionExpressionPayload::Structural
                | RuntimeProjectFunctionExpressionPayload::Consumed
                | RuntimeProjectFunctionExpressionPayload::Literal(_)
                | RuntimeProjectFunctionExpressionPayload::ResidualValue(_)
                | RuntimeProjectFunctionExpressionPayload::Value(_)
                | RuntimeProjectFunctionExpressionPayload::Select(_)
                | RuntimeProjectFunctionExpressionPayload::NominalRecord(_)
                | RuntimeProjectFunctionExpressionPayload::Variant(_)
                | RuntimeProjectFunctionExpressionPayload::Call(_)
                | RuntimeProjectFunctionExpressionPayload::EvaluatedEffect { .. }
                | RuntimeProjectFunctionExpressionPayload::PostfixCandidate(_)
                | RuntimeProjectFunctionExpressionPayload::Await(_)
                | RuntimeProjectFunctionExpressionPayload::Thread
                | RuntimeProjectFunctionExpressionPayload::Choice(_)
                | RuntimeProjectFunctionExpressionPayload::Try(_)
                | RuntimeProjectFunctionExpressionPayload::ImplicitCallable { .. }
                | RuntimeProjectFunctionExpressionPayload::Pipe(_) => {}
            }
        }
    }

    pub fn dialogue_content_fragment(
        &self,
        template: arcweft_core::runtime_id::RuntimeDialogueContentTemplateId,
    ) -> Option<&RuntimeContentFragmentFact> {
        self.expressions
            .iter()
            .find_map(|expression| match expression.payload() {
                RuntimeProjectFunctionExpressionPayload::DialogueApplication {
                    fragments, ..
                }
                | RuntimeProjectFunctionExpressionPayload::ContentApplication { fragments } => {
                    fragments
                        .iter()
                        .find(|fragment| fragment.template().id() == template)
                }
                RuntimeProjectFunctionExpressionPayload::Closure(closure) => {
                    closure.semantics().dialogue_content_fragment(template)
                }
                RuntimeProjectFunctionExpressionPayload::Structural
                | RuntimeProjectFunctionExpressionPayload::Consumed
                | RuntimeProjectFunctionExpressionPayload::Literal(_)
                | RuntimeProjectFunctionExpressionPayload::ResidualValue(_)
                | RuntimeProjectFunctionExpressionPayload::Value(_)
                | RuntimeProjectFunctionExpressionPayload::Select(_)
                | RuntimeProjectFunctionExpressionPayload::NominalRecord(_)
                | RuntimeProjectFunctionExpressionPayload::Variant(_)
                | RuntimeProjectFunctionExpressionPayload::Call(_)
                | RuntimeProjectFunctionExpressionPayload::EvaluatedEffect { .. }
                | RuntimeProjectFunctionExpressionPayload::PostfixCandidate(_)
                | RuntimeProjectFunctionExpressionPayload::Await(_)
                | RuntimeProjectFunctionExpressionPayload::Thread
                | RuntimeProjectFunctionExpressionPayload::Choice(_)
                | RuntimeProjectFunctionExpressionPayload::Try(_)
                | RuntimeProjectFunctionExpressionPayload::ImplicitCallable { .. }
                | RuntimeProjectFunctionExpressionPayload::Pipe(_) => None,
            })
    }

    pub fn visit_callable_values<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(
            ExprId,
            &'facts RuntimeResolvedValue,
            Option<&'facts RuntimeNormalizedType>,
        ),
    ) {
        for expression in &self.expressions {
            match expression.payload() {
                RuntimeProjectFunctionExpressionPayload::Value(
                    value @ (RuntimeResolvedValue::ProjectCallable { .. }
                    | RuntimeResolvedValue::ExternalCallable(_)),
                ) => {
                    visitor(
                        expression.owner(),
                        value,
                        self.expression_source_type(expression.owner()),
                    );
                }
                RuntimeProjectFunctionExpressionPayload::Closure(closure) => {
                    closure.semantics().visit_callable_values(visitor)
                }
                _ => {}
            }
        }
    }

    pub fn visit_calls<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(ExprId, &'facts RuntimeResolvedCall),
    ) {
        for expression in &self.expressions {
            if let Some(call) = expression.payload().call() {
                visitor(expression.owner(), call);
            }
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_calls(visitor);
            }
        }
    }

    pub fn visit_scoped_calls<'facts>(
        &'facts self,
        scope: RuntimeScopedExecutableSemanticFactView<'facts>,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            ExprId,
            &'facts RuntimeResolvedCall,
        ),
    ) {
        for expression in &self.expressions {
            if let Some(call) = expression.payload().call() {
                visitor(scope, expression.owner(), call);
            }
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_scoped_calls(
                    RuntimeScopedExecutableSemanticFactView::closure(
                        closure.key(),
                        closure.semantics(),
                    ),
                    visitor,
                );
            }
        }
    }

    pub(super) fn visit_scoped_defers<'facts>(
        &'facts self,
        scope: RuntimeScopedExecutableSemanticFactView<'facts>,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            StmtId,
            &'facts RuntimeDeferFact,
        ),
    ) {
        for statement in &self.statements {
            if let RuntimeProjectFunctionStatementPayload::Defer(fact) = statement.payload() {
                visitor(scope, statement.owner(), fact);
            }
        }
        for expression in &self.expressions {
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_scoped_defers(
                    RuntimeScopedExecutableSemanticFactView::closure(
                        closure.key(),
                        closure.semantics(),
                    ),
                    visitor,
                );
            }
        }
    }
    pub fn visit_scoped_implicit_callables<'facts>(
        &'facts self,
        scope: RuntimeScopedExecutableSemanticFactView<'facts>,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            ExprId,
            &'facts RuntimeImplicitCallableFact,
        ),
    ) {
        for expression in &self.expressions {
            match expression.payload() {
                RuntimeProjectFunctionExpressionPayload::ImplicitCallable { callable, .. } => {
                    visitor(scope, expression.owner(), callable);
                }
                RuntimeProjectFunctionExpressionPayload::Closure(closure) => {
                    closure.semantics().visit_scoped_implicit_callables(
                        RuntimeScopedExecutableSemanticFactView::closure(
                            closure.key(),
                            closure.semantics(),
                        ),
                        visitor,
                    );
                }
                _ => {}
            }
        }
    }

    pub fn visit_specializations<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(
            ExprId,
            &'facts super::RuntimeCallableValueSpecialization,
            Option<&'facts RuntimeNormalizedType>,
        ),
    ) {
        for expression in &self.expressions {
            if let Some(specialization) = expression.specialization() {
                visitor(
                    expression.owner(),
                    specialization,
                    self.expression_type(expression.owner()),
                );
            }
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_specializations(visitor);
            }
        }
    }

    pub fn visit_statement_owners(&self, visitor: &mut impl FnMut(StmtId)) {
        for statement in &self.statements {
            visitor(statement.owner());
        }
        for expression in &self.expressions {
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_statement_owners(visitor);
            }
        }
    }

    pub(crate) fn visit_includes<'a>(
        &'a self,
        visitor: &mut impl FnMut(&'a arcweft_lang_sema::final_analysis::CheckedIncludeFlowTarget),
    ) {
        for statement in &self.statements {
            if let RuntimeProjectFunctionStatementPayload::Include(target) = statement.payload() {
                visitor(target);
            }
        }
        for expression in &self.expressions {
            if let RuntimeProjectFunctionExpressionPayload::Closure(closure) = expression.payload()
            {
                closure.semantics().visit_includes(visitor);
            }
        }
    }
}

/// Compiler-produced closed executable project callable.
///
/// The complete body projection is owned here because the accepted runtime
/// type inventory is declaration-generic while this instance is closed under
/// one checked substitution. Runtime lowering must not reopen semantic maps or
/// adopt types from a call site's operand values.
#[derive(Clone, Debug)]
pub struct RuntimeProjectFunctionInstanceFact {
    key: RuntimeProjectFunctionInstanceKey,
    definition: std::sync::Arc<arcweft_lang_sema::final_analysis::CheckedExecutionInputAbi>,
    callable: RuntimeProjectCallable,
    suspension: arcweft_lang_sema::final_analysis::CheckedSuspensionRole,
    control: arcweft_lang_sema::final_analysis::CheckedExecutableControlRole,
    execution: RuntimeProjectFunctionExecution,
    callable_type: RuntimeNormalizedType,
    parameters: Box<[RuntimeProjectFunctionParameterAbi]>,
    effects: Box<[EffectId]>,
    attached_default: Option<RuntimeProjectAttachedDefaultFunctionFact>,
    body: RuntimeProjectFunctionBody,
    semantics: RuntimeProjectFunctionInstanceSemanticFacts,
}

impl RuntimeProjectFunctionInstanceFact {
    #[allow(
        clippy::too_many_arguments,
        reason = "one closed instance atomically owns identity, ABI, effect row, body, and substituted type projection"
    )]
    pub fn try_new(
        key: RuntimeProjectFunctionInstanceKey,
        definition: std::sync::Arc<arcweft_lang_sema::final_analysis::CheckedExecutionInputAbi>,
        callable: RuntimeProjectCallable,
        suspension: arcweft_lang_sema::final_analysis::CheckedSuspensionRole,
        control: arcweft_lang_sema::final_analysis::CheckedExecutableControlRole,
        execution: RuntimeProjectFunctionExecution,
        callable_type: RuntimeNormalizedType,
        parameters: Box<[RuntimeProjectFunctionParameterAbi]>,
        effects: Box<[EffectId]>,
        attached_default: Option<RuntimeProjectAttachedDefaultFunctionFact>,
        body: RuntimeProjectFunctionBody,
        semantics: RuntimeProjectFunctionInstanceSemanticFacts,
    ) -> Result<Self, RuntimeProjectFunctionFactError> {
        use arcweft_lang_hir::{
            project::HirDeclarationBodyRootRole, symbol::CallableDeclarationOwner,
        };
        use arcweft_lang_sema::final_analysis::{
            CheckedExecutionBodyOwner, CheckedExecutionParameterOrigin, CheckedExecutionSource,
        };
        let role = match (&body, callable.declaration().owner()) {
            (RuntimeProjectFunctionBody::Function { .. }, CallableDeclarationOwner::Function) => {
                HirDeclarationBodyRootRole::FunctionBody
            }
            (
                RuntimeProjectFunctionBody::Function { .. },
                CallableDeclarationOwner::InherentMethod
                | CallableDeclarationOwner::TraitImplementation,
            ) => HirDeclarationBodyRootRole::ImplFunctionBody,
            (RuntimeProjectFunctionBody::Flow { .. }, CallableDeclarationOwner::Flow)
                if key.group().get() == 0 && callable.attached_content_abi().is_none() =>
            {
                HirDeclarationBodyRootRole::FlowBody
            }
            _ => return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts),
        };
        if !matches!(definition.source(), CheckedExecutionSource::InvokeBody(CheckedExecutionBodyOwner::Declaration { declaration, role: actual }) if declaration == callable.declaration() && *actual == role)
            || definition.environment().local_uses() != semantics.local_uses()
        {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalSemanticFacts);
        }
        let expected = definition.parameters().iter().filter(|parameter| matches!(parameter.origin(), CheckedExecutionParameterOrigin::Declaration(position) if position.group().get() <= key.group().get())).collect::<Vec<_>>();
        if expected.len() != parameters.len()
            || expected
                .iter()
                .zip(&parameters)
                .any(|(expected, actual)| *expected != actual.definition())
        {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi);
        }
        if key.callable() != callable.runtime() {
            return Err(RuntimeProjectFunctionFactError::InstanceKeyMismatch);
        }
        let mut function_type = &callable_type;
        for _ in 0..key.group().get() {
            let RuntimeTypeShape::Function { result, .. } = function_type.shape() else {
                return Err(RuntimeProjectFunctionFactError::InvalidFunctionType);
            };
            function_type = result;
        }
        let RuntimeTypeShape::Function {
            parameters: function_parameters,
            ..
        } = function_type.shape()
        else {
            return Err(RuntimeProjectFunctionFactError::InvalidFunctionType);
        };
        let mut previous_coordinate = None;
        let mut expected_prefix_position = 0_u32;
        let mut expected_current_position = 0_u32;
        for parameter in &parameters {
            let coordinate = (parameter.group(), parameter.parameter());
            if previous_coordinate.is_some_and(|previous| previous >= coordinate)
                || parameter.group().get() > key.group().get()
            {
                return Err(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi);
            }
            previous_coordinate = Some(coordinate);
            if !parameter_binding_type_matches(
                parameter.kind(),
                parameter.abi_ty(),
                parameter.binding_ty(),
            ) {
                return Err(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi);
            }
            match parameter.source() {
                RuntimeProjectFunctionParameterSource::ContinuationPrefix { position }
                    if parameter.group().get() < key.group().get()
                        && position == expected_prefix_position =>
                {
                    expected_prefix_position = expected_prefix_position
                        .checked_add(1)
                        .ok_or(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi)?;
                }
                RuntimeProjectFunctionParameterSource::CurrentGroup { position }
                    if parameter.group() == key.group()
                        && position == expected_current_position =>
                {
                    expected_current_position = expected_current_position
                        .checked_add(1)
                        .ok_or(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi)?;
                }
                RuntimeProjectFunctionParameterSource::ContinuationPrefix { .. }
                | RuntimeProjectFunctionParameterSource::CurrentGroup { .. } => {
                    return Err(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi);
                }
            }
        }
        // The function arrow contains ordinary parameters. The attached body
        // has its own terminal ABI and is checked independently below.
        let expected_parameter_types = parameters
            .iter()
            .filter(|parameter| parameter.group() == key.group())
            .map(RuntimeProjectFunctionParameterAbi::abi_ty)
            .collect::<Vec<_>>();
        if let Some(attached) = callable.attached_content_abi()
            && attached.group() == key.group()
            && attached.abi_position() != expected_current_position
        {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalParameterAbi);
        }
        if function_parameters.len() != expected_parameter_types.len()
            || function_parameters
                .iter()
                .zip(expected_parameter_types)
                .any(|(actual, expected)| actual != expected)
        {
            return Err(RuntimeProjectFunctionFactError::FunctionAbiMismatch);
        }
        if !effects.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(RuntimeProjectFunctionFactError::NonCanonicalEffectRow);
        }
        let expected_execution = match (role, suspension, effects.is_empty(), control) {
            (HirDeclarationBodyRootRole::FlowBody, ..) => {
                RuntimeProjectFunctionExecution::ExecutableFunctionSite
            }
            (
                _,
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::NonSuspending,
                true,
                arcweft_lang_sema::final_analysis::CheckedExecutableControlRole::ExpressionCompatible,
            ) => RuntimeProjectFunctionExecution::ExpressionFunctionSite,
            (
                _,
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::NonSuspending,
                false,
                _,
            )
            | (
                _,
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::MaySuspend,
                _,
                _,
            )
            | (
                _,
                arcweft_lang_sema::final_analysis::CheckedSuspensionRole::NonSuspending,
                true,
                arcweft_lang_sema::final_analysis::CheckedExecutableControlRole::FlowRequired,
            ) => RuntimeProjectFunctionExecution::ExecutableFunctionSite,
        };
        if execution != expected_execution {
            return Err(RuntimeProjectFunctionFactError::InvalidExecution);
        }
        match (
            callable
                .attached_content_abi()
                .and_then(|attached| attached.default()),
            &attached_default,
        ) {
            (Some(expected), Some(default))
                if expected.source() == default.source()
                    && default.definition().environment().local_uses()
                        == semantics.local_uses()
                    && expected.coordinate() == default.coordinate()
                    && expected.digest() == default.digest()
                    && callable
                        .attached_content_abi()
                        .is_some_and(|attached| attached.binding_ty() == default.result())
                    && default
                        .effects()
                        .iter()
                        .all(|effect| effects.binary_search(effect).is_ok()) =>
            {
                for capture in default.captures() {
                    let Some(parameter) = parameters.iter().find(|parameter| {
                        parameter.group() == capture.group()
                            && parameter.parameter() == capture.parameter()
                    }) else {
                        return Err(
                            RuntimeProjectFunctionFactError::InvalidAttachedDefaultFunction,
                        );
                    };
                    if parameter != capture.formal() {
                        return Err(
                            RuntimeProjectFunctionFactError::InvalidAttachedDefaultFunction,
                        );
                    }
                }
            }
            (None, None) => {}
            _ => return Err(RuntimeProjectFunctionFactError::InvalidAttachedDefaultFunction),
        }
        let module = callable.owner().module();
        if semantics.partition().executable() != &callable.executable_owner()
            || body.scope().module() != module
            || matches!(&body, RuntimeProjectFunctionBody::Function { statements, tail, .. }
                if tail.module() != module
                    || statements.iter().any(|statement| statement.module() != module))
            || parameters.iter().any(|parameter| {
                parameter.pattern().module() != module
                    || parameter
                        .source_type()
                        .is_some_and(|ty| ty.module() != module)
                    || parameter
                        .bindings()
                        .iter()
                        .any(|binding| binding.module() != module)
            })
            || semantics
                .type_projection()
                .iter()
                .any(|projection| projection.owner().module() != module)
            || semantics
                .expressions()
                .iter()
                .any(|fact| fact.owner().module() != module)
            || semantics
                .patterns()
                .iter()
                .any(|fact| fact.owner().module() != module)
            || semantics
                .statements()
                .iter()
                .any(|fact| fact.owner().module() != module)
            || semantics
                .captures()
                .any(|fact| fact.capture().module() != module)
        {
            return Err(RuntimeProjectFunctionFactError::ForeignHirOwner);
        }
        let projected_owners = semantics
            .type_projection()
            .iter()
            .map(RuntimeExecutableTypeProjection::owner)
            .collect::<BTreeSet<_>>();
        if body
            .function_tail()
            .is_some_and(|tail| !projected_owners.contains(&HirValueTypeOwner::Expression(tail)))
            || semantics.expressions().iter().any(|fact| {
                !projected_owners.contains(&HirValueTypeOwner::Expression(fact.owner()))
            })
            || parameters.iter().any(|parameter| {
                !projected_owners.contains(&HirValueTypeOwner::Pattern(parameter.pattern()))
                    || parameter
                        .source_type()
                        .is_some_and(|ty| !projected_owners.contains(&HirValueTypeOwner::Type(ty)))
                    || parameter.bindings().iter().any(|binding| {
                        !projected_owners.contains(&HirValueTypeOwner::Local(*binding))
                    })
            })
        {
            return Err(RuntimeProjectFunctionFactError::IncompleteTypeProjection);
        }
        Ok(Self {
            key,
            definition,
            callable,
            suspension,
            control,
            execution,
            callable_type,
            parameters,
            effects,
            attached_default,
            body,
            semantics,
        })
    }

    pub const fn key(&self) -> &RuntimeProjectFunctionInstanceKey {
        &self.key
    }

    pub const fn definition(
        &self,
    ) -> &std::sync::Arc<arcweft_lang_sema::final_analysis::CheckedExecutionInputAbi> {
        &self.definition
    }

    pub fn definition_identity(
        &self,
    ) -> arcweft_lang_sema::final_analysis::CheckedExecutionDefinitionIdentity {
        self.definition.definition_identity()
    }

    pub const fn callable(&self) -> &RuntimeProjectCallable {
        &self.callable
    }

    pub const fn execution(&self) -> RuntimeProjectFunctionExecution {
        self.execution
    }

    pub const fn suspension(&self) -> arcweft_lang_sema::final_analysis::CheckedSuspensionRole {
        self.suspension
    }

    pub const fn control(&self) -> arcweft_lang_sema::final_analysis::CheckedExecutableControlRole {
        self.control
    }

    pub const fn callable_type(&self) -> &RuntimeNormalizedType {
        &self.callable_type
    }

    pub fn function_type(&self) -> &RuntimeNormalizedType {
        let mut ty = &self.callable_type;
        for _ in 0..self.key.group().get() {
            let RuntimeTypeShape::Function { result, .. } = ty.shape() else {
                unreachable!("the complete callable group chain was validated at admission");
            };
            ty = result;
        }
        ty
    }

    pub const fn parameters(&self) -> &[RuntimeProjectFunctionParameterAbi] {
        &self.parameters
    }

    pub const fn effects(&self) -> &[EffectId] {
        &self.effects
    }

    pub const fn attached_default(&self) -> Option<&RuntimeProjectAttachedDefaultFunctionFact> {
        self.attached_default.as_ref()
    }

    pub const fn body(&self) -> &RuntimeProjectFunctionBody {
        &self.body
    }

    pub const fn semantics(&self) -> &RuntimeProjectFunctionInstanceSemanticFacts {
        &self.semantics
    }

    pub const fn type_projection(&self) -> &[RuntimeExecutableTypeProjection] {
        self.semantics.type_projection()
    }

    pub fn visit_type_projections<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(&'facts RuntimeExecutableTypeProjection),
    ) {
        self.semantics.visit_type_projections(visitor);
    }

    pub fn visit_closure_instances<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(&'facts RuntimeClosureInstanceFact),
    ) {
        self.semantics.visit_closure_instances(visitor);
    }

    pub fn visit_dialogue_applications<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            ExprId,
            &'facts RuntimeDialogueApplication,
        ),
    ) {
        self.semantics.visit_dialogue_applications(
            RuntimeScopedExecutableSemanticFactView::project_function(&self.key, &self.semantics),
            visitor,
        );
    }

    pub fn visit_content_fragments<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            &'facts RuntimeContentFragmentFact,
        ),
    ) {
        self.semantics.visit_content_fragments(
            RuntimeScopedExecutableSemanticFactView::project_function(&self.key, &self.semantics),
            visitor,
        );
    }

    pub fn dialogue_content_fragment(
        &self,
        template: arcweft_core::runtime_id::RuntimeDialogueContentTemplateId,
    ) -> Option<&RuntimeContentFragmentFact> {
        self.semantics.dialogue_content_fragment(template)
    }

    pub fn visit_calls<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(ExprId, &'facts RuntimeResolvedCall),
    ) {
        self.semantics.visit_calls(visitor);
    }

    pub fn visit_scoped_calls<'facts>(
        &'facts self,
        visitor: &mut impl FnMut(
            RuntimeScopedExecutableSemanticFactView<'facts>,
            ExprId,
            &'facts RuntimeResolvedCall,
        ),
    ) {
        self.semantics.visit_scoped_calls(
            RuntimeScopedExecutableSemanticFactView::project_function(&self.key, &self.semantics),
            visitor,
        );
    }

    pub fn visit_statement_owners(&self, visitor: &mut impl FnMut(StmtId)) {
        self.semantics.visit_statement_owners(visitor);
    }
}

fn parameter_binding_type_matches(
    kind: RuntimeProjectParameterKind,
    abi_ty: &RuntimeNormalizedType,
    binding_ty: &RuntimeNormalizedType,
) -> bool {
    match (kind, binding_ty.shape()) {
        (
            RuntimeProjectParameterKind::RestPositional,
            RuntimeTypeShape::Sequence {
                kind: RuntimeSequenceKind::Vec,
                item,
            },
        ) => item.as_ref() == abi_ty,
        (RuntimeProjectParameterKind::Fixed | RuntimeProjectParameterKind::Receiver, _) => {
            binding_ty == abi_ty
        }
        (RuntimeProjectParameterKind::RestPositional, _) => false,
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum RuntimeProjectFunctionFactError {
    #[error("expression producer does not belong to its exact closed owner and authority")]
    InvalidProducerDefinition,
    #[error("project-function fact does not name an ordinary Function declaration")]
    NotOrdinaryFunction,
    #[error("project-function fact has a non-Function checked ABI type")]
    InvalidFunctionType,
    #[error("project-function continuation does not advance to a later group")]
    InvalidGroupProgression,
    #[error("project-function continuation prefix ABI is not the exact checked group product")]
    InvalidContinuationAbi,
    #[error("project-function physical operands do not form one exact logical parameter row")]
    InvalidParameterMaterialization,
    #[error("project-function invocation and closed instance keys disagree")]
    InstanceKeyMismatch,
    #[error("project-function parameter ABI positions are not canonical")]
    NonCanonicalParameterAbi,
    #[error("project-function parameter ABI does not match its closed function type")]
    FunctionAbiMismatch,
    #[error("project-function effect row is not strictly ordered and unique")]
    NonCanonicalEffectRow,
    #[error("project-function execution family disagrees with its checked suspension/control role")]
    InvalidExecution,
    #[error("project-function type projection is not strictly owner-ordered and unique")]
    NonCanonicalTypeProjection,
    #[error(
        "closed entity value for {expression:?} belongs to another accepted expression or generation"
    )]
    InvalidEntityValueOrigin { expression: ExprId },
    #[error("closed entity value for {expression:?} has a different canonical Ref type")]
    InvalidEntityValueType { expression: ExprId },
    #[error("closed entity pattern {pattern:?} belongs to another accepted owner or generation")]
    InvalidEntityPatternOrigin { pattern: PatternId },
    #[error("closed entity pattern {pattern:?} disagrees with its accepted canonical Ref type")]
    InvalidEntityPatternType { pattern: PatternId },
    #[error("project-function semantic subcatalog does not match its sealed executable partition")]
    NonCanonicalSemanticFacts,
    #[error("project-function fact refers to a HIR owner in another module")]
    ForeignHirOwner,
    #[error("project-function fact omits a required substituted body or ABI type")]
    IncompleteTypeProjection,
    #[error("project-function closure instance disagrees with its checked producer or closed ABI")]
    InvalidClosureInstance,
    #[error("project-function attached default function disagrees with its checked instance")]
    InvalidAttachedDefaultFunction,
}
