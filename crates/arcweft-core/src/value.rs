use crate::entry::{
    FlowParameterCoordinate, RuntimeCallableId, RuntimeIdentityError, RuntimeSchemaError,
    RuntimeValueDigest,
};
use crate::math::{
    DenseMatrixBF16, DenseMatrixF16, DenseMatrixF32, DenseMatrixF64, DenseMatrixF128,
    DenseTensorBF16, DenseTensorF16, DenseTensorF32, DenseTensorF64, DenseTensorF128,
};
use crate::pattern::{RuntimeBuiltinVariantCaseIdentity, RuntimePattern, RuntimeVariantIdentity};
use crate::plan::{
    RuntimeLineId, RuntimePlanValueTypeError, RuntimePureHelperId, RuntimePureInputType,
    RuntimePureOutputType, RuntimeReceiverMode, RuntimeTraitMethodId,
};
use crate::runtime_id::{RuntimeFunctionSiteId, RuntimeLocalDeclarationId, RuntimePlanTypeId};
use crate::scope::RuntimeScopeIdentity;
use crate::time::LogicalDuration;
use arcweft_id::{DeclarationIdentityFamily, PublicId, PublicIdFamilyError};
pub use arcweft_need::Progress;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;
use thiserror::Error;

mod agent;
pub(crate) use agent::{
    RuntimeAgentSignatureError, RuntimeAgentTypeContext, RuntimeAgentTypeOperand,
};
mod asset_handle;
pub(crate) use asset_handle::standard_asset_opaque_payload_is_valid;
mod arc_error;
pub use arc_error::{
    RUNTIME_ARC_ERROR_VALUE_VERSION, RuntimeArcError, RuntimeArcErrorContextPending,
    RuntimeArcErrorDataEntry, RuntimeArcErrorFrame, RuntimeArcErrorKind,
    RuntimeArcErrorNativeBacktrace, RuntimeArcErrorSource, RuntimeArcErrorStateHash,
    RuntimeArcErrorTrace, RuntimeArcErrorValueError,
};
pub(crate) use arc_error::{RuntimeArcErrorContextKind, RuntimeArcErrorContextStart};
mod awbc_save;
pub use awbc_save::RuntimeRetainedValueAdmission;
#[cfg(test)]
pub(crate) use awbc_save::RuntimeRetainedValueAdmissionState;
pub(crate) use awbc_save::RuntimeValueRestoreContext;
mod callable;
mod canonical_transform;
pub use canonical_transform::{RuntimeValueMergeError, RuntimeValueNormalizationError};
mod character_dialogue;
mod collection;
mod float;
pub use arcweft_primitives::SumAccumulator;
pub use arcweft_primitives::float::{
    BF16, F16, F128, FloatBits, FloatFormat, StdFloatCallableId, StdFloatOperation, format_bf16,
    format_f16, format_f128, parse_bf16, parse_f16, parse_f128,
};
mod string;
pub use string::{RuntimeStringOperation, RuntimeStringResultKind};
mod color;
mod quantity;
pub(crate) use collection::evaluate_collection_intrinsic;
pub(crate) use ownership::{
    evaluate_ownership_intrinsic, validate_ownership_intrinsic_value, validate_replay_safe_node,
    validate_replay_safe_value,
};
pub(crate) use quantity::quantity_payload_is_valid;
pub use quantity::{RuntimeQuantity, RuntimeQuantityKind};
mod data_shape;
mod dense_numeric;
pub use dense_numeric::{RuntimeDenseNumericValue, RuntimeFloatSlice};
mod entity_identity;
mod entity_type;
pub(crate) use entity_identity::RuntimeEntityIdentityVisitor;
pub use entity_type::{RuntimeEntityReferenceType, RuntimeProjectEntityReferenceType};
mod env;
#[cfg(test)]
mod expression_literals;
mod expression_locals;
mod expression_semantic;
mod external_callable;
pub use external_callable::{
    RuntimeExternalCallOperand, RuntimeExternalCallOperandError, RuntimeExternalCallOperandOrder,
    RuntimeExternalCallOperandProjection, RuntimeExternalCallable,
    RuntimeExternalCallableDeclaration, RuntimeExternalCallableExport,
    RuntimeExternalCallableProvider, StandardEnvironmentId,
};
pub(crate) mod expression_tree;
pub(crate) mod float_storage_serde;
mod format_content;
mod imported_entity;
pub(crate) use imported_entity::ImportedProjectTarget;
mod integer;
pub use imported_entity::{
    RuntimeImportedProjectEntityError, RuntimeImportedProjectEntityReference,
};
mod borrowed;
mod literal_semantic;
mod nesting;
mod nominal_record;
mod nominal_record_expr;
mod opaque;
mod option_value;
mod plain_construction;
pub use plain_construction::RuntimePlainValueRecipe;
pub mod ownership;
mod place_displacement;
mod place_storage;
mod range;
mod record;
mod record_id;
mod reduction;
mod runtime_value_visit;
mod sequence_constructors;
mod sequence_storage;
pub use sequence_storage::{DenseSeq, DenseSeqKind};
mod sequence_impls;
mod shape;
mod storage;
pub(crate) use storage::{InertRuntimeValueStorage, RuntimeStoredValue};
mod view;
pub(crate) use borrowed::RetainedValueValidator;
pub use borrowed::{
    RuntimeBorrowedOpaque, RuntimeBorrowedSequence, RuntimeBorrowedTuple, RuntimeBorrowedValue,
    RuntimeBorrowedValueVisitError,
};
pub use view::RuntimeScalarView;
pub(crate) use view::runtime_value_views_equal;
mod virtual_path;

pub(crate) use view::{
    LiveRuntimeValueView, RuntimeAgentKind, RuntimeAgentView, RuntimeCallableView,
    RuntimeCommandListView, RuntimeCommandView, RuntimeDenseNumericView, RuntimeIteratorKind,
    RuntimeIteratorView, RuntimeNeedView, RuntimeNominalRecordView, RuntimeOpaqueView,
    RuntimePredicateKind, RuntimePredicateListView, RuntimePredicateView, RuntimeRecordView,
    RuntimeReductionView, RuntimeSequenceView, RuntimeTupleView, RuntimeValueSource,
    RuntimeValueView, RuntimeVariantView,
};

pub(crate) mod runtime_public_id {
    use arcweft_id::PublicId;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S>(value: &PublicId, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(value.as_str())
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<PublicId, D::Error>
    where
        D: Deserializer<'de>,
    {
        PublicId::try_new_engine_owned(String::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

pub use agent::{
    AgentPredicateOperands, AgentPredicateOperandsError, RuntimeAgentAction,
    RuntimeAgentActionDispatch, RuntimeAgentActionTarget, RuntimeAgentCaptureTarget,
    RuntimeAgentCompareOp, RuntimeAgentConstructionError, RuntimeAgentConstructor,
    RuntimeAgentExpr, RuntimeAgentField, RuntimeAgentFieldOwner, RuntimeAgentFieldResult,
    RuntimeAgentFieldValue, RuntimeAgentPath, RuntimeAgentPathExpr, RuntimeAgentPredicate,
    RuntimeAgentPredicateExpr, RuntimeAgentProbe, RuntimeAgentProbeExpr, RuntimeAgentTargetExpr,
    RuntimeAgentValue,
};
pub(crate) use arc_error::RuntimeArcErrorContextValueError;
pub use asset_handle::{
    RUNTIME_BUNDLE_ASSET_VALUE_VERSION, RuntimeAssetContentDigest, RuntimeAssetErrorValue,
    RuntimeAudioHandleValue, RuntimeBundleAssetArtifactDigest, RuntimeBundleAssetBinding,
    RuntimeBundleAssetContext, RuntimeBundleAssetFailure, RuntimeBundleAssetFailureReason,
    RuntimeBundleAssetOpaqueRole, RuntimeBundleAssetResourceId, RuntimeBundleAssetValueError,
    RuntimeImageHandleValue, RuntimeVoiceErrorValue, runtime_bundle_asset_opaque_role,
};
pub(crate) use awbc_save::source_codec::{
    PreparedRuntimeLiteralEncoding, RuntimeLiteralSourceError, RuntimeLiteralSourceLimits,
};
pub use awbc_save::{
    AwbcRuntimeCallableSnapshot, AwbcRuntimeValueSnapshot, AwbcRuntimeValueSnapshotError,
};
pub(crate) use callable::{
    RuntimeCallableApplication, RuntimeCallableBodyReference, RuntimeCallableInvocation,
    RuntimeCallableMaterializedArgument, RuntimeCallableZeroArgInvocationProof,
};
pub use callable::{
    RuntimeCallablePendingGroup, RuntimeCallablePendingSnapshot, RuntimeCallableValue,
    RuntimeCallableValueError, RuntimeInputOrder, RuntimeInputOrderError,
};
pub use character_dialogue::RuntimeCharacterDialogueProducerId;
pub use color::RuntimeColor;
pub use data_shape::{RuntimeDataShape, RuntimeDataShapeError};
pub use expression_locals::RuntimeExprFreeLocalError;
pub use expression_tree::{
    RuntimeExpressionChildRole, RuntimeExpressionChildren, RuntimeExpressionNode,
};
pub(crate) use format_content::project_display_layout;
pub use format_content::{
    RuntimeFormatAttemptError, RuntimeFormatContext, RuntimeFormatDataIdentity,
    RuntimeFormatPrimaryKind, finish_format_content_attempt, project_display_context,
    project_display_result,
};
pub use integer::{RuntimeInt, RuntimeSignedIntWidth, RuntimeUInt, RuntimeUnsignedIntWidth};
pub use nesting::{MAX_RUNTIME_VALUE_NESTING_DEPTH, RuntimeValueNestingError};
pub use nominal_record::{
    RuntimeNominalRecordError, RuntimeNominalRecordLayout, RuntimeNominalRecordLayoutError,
    RuntimeNominalRecordLayoutField, RuntimeNominalRecordValue,
};
pub use nominal_record_expr::{RuntimeNominalRecordExpr, RuntimeNominalRecordFieldExpr};
pub use opaque::{
    RUNTIME_DIALOGUE_CONTENT_VALUE_VERSION, RuntimeDialogueActionValue,
    RuntimeDialogueAdvanceAction, RuntimeDialogueContentBinding,
    RuntimeDialogueContentEffectBinding, RuntimeDialogueContentValue,
    RuntimeDialogueContentValueError, RuntimeDialogueFormattedFailureSelection,
    RuntimeDialogueFormattedOutcome, RuntimeDialogueFormattedSuccess,
    RuntimeDialogueFormattedValue, RuntimeDialogueFormattedValueError, RuntimeDialogueOpaqueRole,
    RuntimeDialoguePlainTextContextTemplateProof, RuntimeDialoguePlainTextContextTemplateRef,
    RuntimeDialogueValueError, RuntimeDialogueViewField, RuntimeDialogueViewFieldType,
    RuntimeDialogueViewValue, RuntimeHandleKind, RuntimeInlineTextValue,
    RuntimeInlineTextValueError, RuntimeOpaquePersistence, RuntimeOpaqueValue,
    RuntimeOpaqueValueClass, RuntimeOpaqueValueError,
};
pub use option_value::{
    evaluate_core_option_is_some_intrinsic, evaluate_core_option_unwrap_intrinsic,
};
pub use place_displacement::{
    RuntimeAssignment, RuntimeDisplacedField, RuntimePlaceDisplacement, RuntimePlaceInitialization,
};
pub(crate) use place_storage::RecordHeader as RuntimePlaceRecordHeader;
pub use place_storage::RuntimePlaceStorage;
pub use range::{
    RuntimeIterator, RuntimeIteratorWitness, RuntimeIteratorWitnessError, RuntimeRange,
    RuntimeRangeIterator,
};
pub use record::{RuntimeFieldValue, RuntimeRecordAdmissionError, RuntimeRecordValue};
pub use record_id::{RuntimeRecordFieldId, RuntimeRecordFieldIdError};
pub use reduction::{
    RuntimeCommand, RuntimeReductionProducer, RuntimeReductionValue, RuntimeReductionValueError,
};
pub use runtime_value_visit::visit_runtime_value_graph;
pub use sequence_constructors::{
    runtime_sequence_dense_bf16, runtime_sequence_dense_bool, runtime_sequence_dense_bytes,
    runtime_sequence_dense_chars, runtime_sequence_dense_durations,
    runtime_sequence_dense_entity_refs, runtime_sequence_dense_f16, runtime_sequence_dense_f32,
    runtime_sequence_dense_f64, runtime_sequence_dense_f128, runtime_sequence_dense_i8,
    runtime_sequence_dense_i16, runtime_sequence_dense_i32, runtime_sequence_dense_i64,
    runtime_sequence_dense_i128, runtime_sequence_dense_isize, runtime_sequence_dense_strings,
    runtime_sequence_dense_u8, runtime_sequence_dense_u16, runtime_sequence_dense_u32,
    runtime_sequence_dense_u64, runtime_sequence_dense_u128, runtime_sequence_dense_units,
    runtime_sequence_dense_usize, runtime_sequence_from_literal_values,
    runtime_sequence_repeat_value,
};
pub use sequence_impls::{RecordSeq, RecordSeqField, TupleSeq};
pub use shape::RuntimeValueShape;
pub use virtual_path::{RuntimeVirtualPath, RuntimeVirtualPathError};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RuntimeBinding {
    pub name: String,
    pub value: RuntimeValue,
}

/// One value or operand addressed by the checked Flow parameter ABI.
///
/// Route adapters use this carrier after a checked route binding has resolved
/// the external request source to an exact target parameter coordinate. The
/// diagnostic parameter name is deliberately absent and cannot become a
/// second execution authority.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeFlowParameterBinding<V = RuntimeValue> {
    pub parameter: FlowParameterCoordinate,
    pub value: V,
}

/// One binding in the plan-local structured execution domain.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage",
        deserialize = "V: InertRuntimeValueStorage"
    )
)]
pub struct RuntimeLocalBinding<V = RuntimeValue> {
    pub local: RuntimeLocalDeclarationId,
    pub value: V,
}

/// Validation failures at a native FunctionSite input boundary.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeFunctionApplyError {
    #[error("function site {site} input instantiation failed: {source}")]
    InputInstantiation {
        site: crate::runtime_id::RuntimeFunctionSiteId,
        #[source]
        source: crate::program_types::RuntimeFunctionEffectInstantiationError,
    },
    #[error("function site {site} inputs have no joint declaration effect instantiation")]
    InvalidEffectInstantiation {
        site: crate::runtime_id::RuntimeFunctionSiteId,
    },
    #[error("structured function site {site} does not belong to its owning plan")]
    UnknownStructuredSite { site: RuntimeFunctionSiteId },
    #[error("structured function site {site} requires {expected} captures, received {actual}")]
    CaptureCountMismatch {
        site: RuntimeFunctionSiteId,
        expected: usize,
        actual: usize,
    },
    #[error("structured function site {site} references unknown local declaration {local}")]
    UnknownStructuredLocal {
        site: RuntimeFunctionSiteId,
        local: RuntimeLocalDeclarationId,
    },
    #[error(
        "structured function site {site} capture {index} for local {local} does not match plan type {expected}"
    )]
    CaptureTypeMismatch {
        site: RuntimeFunctionSiteId,
        index: usize,
        local: RuntimeLocalDeclarationId,
        expected: RuntimePlanTypeId,
    },
    #[error(
        "structured function site {site} argument {index} for local {local} does not match plan type {expected}"
    )]
    ArgumentTypeMismatch {
        site: RuntimeFunctionSiteId,
        index: usize,
        local: RuntimeLocalDeclarationId,
        expected: RuntimePlanTypeId,
    },
    #[error("structured function site {site} input {input:?} requires an unrestricted value")]
    UnrestrictedInputRequired {
        site: RuntimeFunctionSiteId,
        input: crate::plan::RuntimeFunctionInputSource,
    },
    #[error("structured function site {site} local {local} requires an unrestricted bound value")]
    UnrestrictedBindingRequired {
        site: RuntimeFunctionSiteId,
        local: RuntimeLocalDeclarationId,
    },
    #[error("function has {remaining} remaining parameters, received {provided} arguments")]
    TooManyArguments { remaining: usize, provided: usize },
    #[error("structured function site {site} has an invalid bound-argument prefix")]
    InvalidBoundArgumentPrefix { site: RuntimeFunctionSiteId },
    #[error(transparent)]
    ValueType(#[from] RuntimePlanValueTypeError),
}

/// Structured payload exchanged at the host/runtime boundary.
///
/// Payloads intentionally retain `RuntimeValue` shape instead of collapsing
/// source and stream items to debug strings. Hosts may still display `label()`
/// for logs, but replay and downstream runtime consumers keep typed data.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RuntimePayload(pub RuntimeValue);

/// Deterministic value domain used by the Sans I/O flow runtime.
///
/// Floats retain their declared width. Language equality follows IEEE 754.
/// The standard bit casts expose exact payload identity.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimeValue {
    Unit,
    Bool(bool),
    Int(RuntimeInt),
    UInt(RuntimeUInt),
    F16(F16),
    BF16(BF16),
    F128(F128),
    F32(f32),
    F64(f64),
    DenseNumeric(RuntimeDenseNumericValue),
    String(String),
    Color(RuntimeColor),
    /// Opaque identity of a one-shot temporal value. The payload type is owned
    /// by the enclosing runtime type, never inferred from this identity.
    NeedHandle(crate::task::RuntimeNeedHandle),
    Char(char),
    Duration(LogicalDuration),
    Progress(Progress),
    Range(RuntimeRange),
    Iterator(RuntimeIterator),
    EntityRef(RuntimeEntityReference),
    Tuple(Vec<RuntimeValue>),
    Seq(RuntimeSeq),
    Record(RuntimeRecordValue),
    NominalRecord(RuntimeNominalRecordValue),
    Opaque(RuntimeOpaqueValue),
    PresentationResource(Box<crate::presentation::RuntimePresentationResourceValue>),
    Reduction(RuntimeReductionValue),
    Agent(RuntimeAgentValue),
    Callable(RuntimeCallableValue),
    Variant(RuntimeVariantValue),
}

/// Immutable variant header and its source-shaped owned payload.
/// Owning schema/program constructors admit candidates before publication.
///
/// External callers cannot forge a live header:
/// ```compile_fail
/// use arcweft_core::value::{RuntimeValue, RuntimeVariantValue};
/// use arcweft_core::pattern::{RuntimeVariantIdentity, RuntimeBuiltinVariantIdentity};
/// let value = RuntimeValue::Variant(RuntimeVariantValue {
///     owner: RuntimeVariantIdentity::Builtin(RuntimeBuiltinVariantIdentity::Option),
///     ordinal: 0,
///     name: "Forged".to_owned(),
///     payload: None,
///     type_instantiation: None,
/// });
/// ```
/// Payload mutation also remains inside the value owner's type-preserving operations:
/// ```compile_fail
/// use arcweft_core::value::RuntimeValue;
/// let RuntimeValue::Variant(value) = RuntimeValue::option_some(RuntimeValue::Bool(true)) else {
///     unreachable!()
/// };
/// let forged = value.try_map_payload(|_| Ok::<_, ()>(RuntimeValue::String("wrong type".into())));
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeVariantValue {
    owner: RuntimeVariantIdentity,
    ordinal: u32,
    name: String,
    type_instantiation:
        Option<std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
    payload: Option<Box<RuntimeValue>>,
}

impl RuntimeVariantValue {
    pub(crate) fn try_from_plan_case<E>(
        case: &crate::plan::RuntimePlanVariantCase<'_>,
        payload: Option<RuntimeValue>,
        binding: Option<std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
        validate: impl FnOnce(&RuntimeValue) -> Result<(), E>,
    ) -> Result<RuntimeValue, E> {
        Self::admit(
            case.owner().clone(),
            case.ordinal(),
            case.name().to_owned(),
            payload,
            binding,
            validate,
        )
    }

    pub(crate) fn try_from_nominal_case<E>(
        identity: &crate::entry::RuntimeNominalSchemaIdentity,
        layout: crate::entry::TypeLayoutHash,
        case: &crate::entry::RuntimeNominalSchemaCase,
        payload: Option<RuntimeValue>,
        validate: impl FnOnce(&RuntimeValue) -> Result<(), E>,
    ) -> Result<RuntimeValue, E> {
        Self::admit(
            RuntimeVariantIdentity::Nominal {
                nominal: identity.nominal().clone(),
                semantic_identity: identity.semantic_identity(),
                layout,
            },
            case.ordinal(),
            case.name().to_owned(),
            payload,
            None,
            validate,
        )
    }

    pub(crate) fn try_from_program_case<E>(
        case: crate::program_types::ProgramVariantCase,
        payload: Option<RuntimeValue>,
        binding: Option<std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
        validate: impl FnOnce(&RuntimeValue) -> Result<(), E>,
    ) -> Result<RuntimeValue, E> {
        let (owner, ordinal, name) = case.into_header();
        Self::admit(owner, ordinal, name, payload, binding, validate)
    }

    fn admit<E>(
        owner: RuntimeVariantIdentity,
        ordinal: u32,
        name: String,
        payload: Option<RuntimeValue>,
        binding: Option<std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
        validate: impl FnOnce(&RuntimeValue) -> Result<(), E>,
    ) -> Result<RuntimeValue, E> {
        let value = RuntimeValue::Variant(Self {
            owner,
            ordinal,
            name,
            payload: payload.map(Box::new),
            type_instantiation: binding,
        });
        validate(&value)?;
        Ok(value)
    }
    #[must_use]
    pub fn into_payload(self) -> Option<RuntimeValue> {
        self.payload.map(|payload| *payload)
    }
    #[must_use]
    pub const fn owner(&self) -> &RuntimeVariantIdentity {
        &self.owner
    }
    #[must_use]
    pub const fn ordinal(&self) -> u32 {
        self.ordinal
    }
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
    #[must_use]
    pub fn payload(&self) -> Option<&RuntimeValue> {
        self.payload.as_deref()
    }
    #[must_use]
    pub fn type_instantiation(
        &self,
    ) -> Option<&crate::program_types::RuntimeFunctionEffectInstantiation> {
        self.type_instantiation.as_deref()
    }

    #[must_use]
    pub fn type_instantiation_lease(
        &self,
    ) -> Option<&std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>> {
        self.type_instantiation.as_ref()
    }

    /// Maps a retained child without copying or reconstructing the header.
    fn try_map_payload<E>(
        mut self,
        map: impl FnOnce(RuntimeValue) -> Result<RuntimeValue, E>,
    ) -> Result<Self, E> {
        self.payload = self
            .payload
            .map(|value| map(*value).map(Box::new))
            .transpose()?;
        Ok(self)
    }
}

impl Serialize for RuntimeVariantValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if matches!(self.owner, RuntimeVariantIdentity::Nominal { .. }) {
            return Err(serde::ser::Error::custom(
                "nominal variant values require a program-bound snapshot",
            ));
        }
        use serde::ser::SerializeStruct;
        let mut row = serializer.serialize_struct("RuntimeVariantValue", 5)?;
        row.serialize_field("owner", &self.owner)?;
        row.serialize_field("ordinal", &self.ordinal)?;
        row.serialize_field("name", &self.name)?;
        row.serialize_field("type_instantiation", &self.type_instantiation)?;
        row.serialize_field("payload", &self.payload)?;
        row.end()
    }
}

impl<'de> Deserialize<'de> for RuntimeVariantValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            owner: RuntimeVariantIdentity,
            ordinal: u32,
            name: String,
            type_instantiation:
                Option<std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
            payload: Option<Box<RuntimeValue>>,
        }
        let input = Input::deserialize(deserializer)?;
        let RuntimeVariantIdentity::Builtin(owner) = input.owner else {
            return Err(serde::de::Error::custom(
                "nominal variant values require program-bound restore",
            ));
        };
        let case = owner
            .case_at(input.ordinal)
            .ok_or_else(|| serde::de::Error::custom("unknown builtin variant case"))?;
        if input.name != case.name()
            || input.type_instantiation.is_some()
            || match (case.payload_arity(), input.payload.as_deref()) {
                (None, None) => false,
                (Some(arity), Some(RuntimeValue::Tuple(fields))) if fields.len() == arity => false,
                _ => true,
            }
        {
            return Err(serde::de::Error::custom(
                "invalid builtin variant header or payload",
            ));
        }
        Ok(Self {
            owner: RuntimeVariantIdentity::Builtin(owner),
            ordinal: input.ordinal,
            name: input.name,
            type_instantiation: None,
            payload: input.payload,
        })
    }
}

/// Rejection produced when a caller attempts to construct a builtin variant
/// without following the case schema owned by
/// [`crate::pattern::RuntimeBuiltinVariantIdentity`].
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum RuntimeBuiltinVariantValueError {
    #[error("builtin variant case belongs to a different owner")]
    WrongOwner,
    #[error("builtin variant case payload presence does not match its schema")]
    InvalidPayloadPresence,
}

impl RuntimeValue {
    /// Reads a field from either physical record representation by admitted
    /// ordinal. The executable type schema remains the field's owner.
    pub(crate) fn record_field(&self, field: RuntimeRecordFieldId) -> Option<&RuntimeValue> {
        let ordinal = field.zero_based() as usize;
        match self {
            Self::NominalRecord(record) => record.fields().get(ordinal),
            Self::Record(fields) => fields.get(ordinal).map(RuntimeFieldValue::value),
            _ => None,
        }
    }

    /// Returns whether this value graph contains a snapshot-only opaque leaf.
    #[must_use]
    pub fn contains_nonconstant_opaque(&self) -> bool {
        match self {
            Self::PresentationResource(_) => true,
            Self::Opaque(value) => {
                value.persistence() == RuntimeOpaquePersistence::SnapshotOnly
                    || matches!(
                        value.value_class(),
                        RuntimeOpaqueValueClass::AffineHandle(_)
                    )
                    || value.payload().contains_nonconstant_opaque()
            }
            Self::Tuple(values) => values.iter().any(Self::contains_nonconstant_opaque),
            Self::Record(fields) => fields
                .iter()
                .any(|field| field.value().contains_nonconstant_opaque()),
            Self::Seq(sequence) => sequence
                .clone()
                .into_values()
                .iter()
                .any(Self::contains_nonconstant_opaque),
            Self::NominalRecord(record) => record
                .fields()
                .iter()
                .any(Self::contains_nonconstant_opaque),
            Self::Reduction(value) => {
                value.state().contains_nonconstant_opaque()
                    || value
                        .commands()
                        .iter()
                        .any(|command| command.payload().0.contains_nonconstant_opaque())
            }
            Self::Agent(value) => value
                .nested_runtime_values_with_depth()
                .into_iter()
                .any(|(_, value)| value.contains_nonconstant_opaque()),
            Self::Iterator(RuntimeIterator::Values { items, .. }) => {
                items.iter().any(Self::contains_nonconstant_opaque)
            }
            Self::Iterator(RuntimeIterator::Witness(witness)) => {
                witness.state().contains_nonconstant_opaque()
            }
            Self::Variant(crate::value::RuntimeVariantValue { payload, .. }) => payload
                .as_deref()
                .is_some_and(Self::contains_nonconstant_opaque),
            Self::Unit
            | Self::Bool(_)
            | Self::Int(_)
            | Self::UInt(_)
            | Self::F16(_)
            | Self::BF16(_)
            | Self::F128(_)
            | Self::F32(_)
            | Self::F64(_)
            | Self::DenseNumeric(_)
            | Self::String(_)
            | Self::Color(_)
            | Self::Char(_)
            | Self::Duration(_)
            | Self::Progress(_)
            | Self::Range(_)
            | Self::Iterator(RuntimeIterator::Range(_))
            | Self::EntityRef(_) => false,
            Self::Callable(callable) => callable
                .retained()
                .iter()
                .any(Self::contains_nonconstant_opaque),
            Self::NeedHandle(handle) => handle
                .request_values()
                .any(Self::contains_nonconstant_opaque),
        }
    }

    /// Returns whether this value graph contains executable function state.
    ///
    /// Runtime-plan constants and pattern literals use this exhaustive owner
    /// predicate to prevent a live closure from retaining its owning plan.
    #[must_use]
    pub fn contains_function(&self) -> bool {
        match self {
            Self::PresentationResource(value) => value.body().contains_function(),
            Self::Callable(_) => true,
            Self::NeedHandle(handle) => handle.request_values().any(Self::contains_function),
            Self::Tuple(values) => values.iter().any(Self::contains_function),
            Self::Record(fields) => fields.iter().any(|field| field.value().contains_function()),
            Self::Seq(sequence) => sequence_contains_function(sequence),
            Self::NominalRecord(record) => record.fields().iter().any(Self::contains_function),
            Self::Opaque(value) => value.payload().contains_function(),
            Self::Reduction(value) => {
                value.state().contains_function()
                    || value
                        .commands()
                        .iter()
                        .any(|command| command.payload().0.contains_function())
            }
            Self::Agent(value) => value
                .nested_runtime_values_with_depth()
                .into_iter()
                .any(|(_, value)| value.contains_function()),
            Self::Iterator(RuntimeIterator::Values { items, .. }) => {
                items.iter().any(Self::contains_function)
            }
            Self::Iterator(RuntimeIterator::Witness(witness)) => {
                witness.state().contains_function()
            }
            Self::Variant(crate::value::RuntimeVariantValue {
                payload: Some(payload),
                ..
            }) => payload.contains_function(),
            Self::Unit
            | Self::Bool(_)
            | Self::Int(_)
            | Self::UInt(_)
            | Self::F16(_)
            | Self::BF16(_)
            | Self::F128(_)
            | Self::F32(_)
            | Self::F64(_)
            | Self::DenseNumeric(_)
            | Self::String(_)
            | Self::Color(_)
            | Self::Char(_)
            | Self::Duration(_)
            | Self::Progress(_)
            | Self::Range(_)
            | Self::Iterator(RuntimeIterator::Range(_))
            | Self::EntityRef(_)
            | Self::Variant(crate::value::RuntimeVariantValue { payload: None, .. }) => false,
        }
    }
}

fn sequence_contains_function(sequence: &RuntimeSeq) -> bool {
    match sequence {
        RuntimeSeq::Values(values) => values.iter().any(RuntimeValue::contains_function),
        RuntimeSeq::TupleColumns(columns) => {
            columns.columns().iter().any(sequence_contains_function)
        }
        RuntimeSeq::RecordColumns(records) => records
            .fields()
            .iter()
            .any(|field| sequence_contains_function(field.values())),
        RuntimeSeq::Dense(_) => false,
    }
}

/// Runtime call target after syntax lowering.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeCallTarget {
    Intrinsic(RuntimeIntrinsic),
    Callable(RuntimeCallableId),
    External(RuntimeExternalCallable),
    /// A Core-owned slot operation with its exact compact selector ABI.
    PresentationSlot(crate::presentation::RuntimePresentationSlotCall),
    /// Stateful construction owned by the execution's presentation bank.
    PresentationFactory(Arc<crate::presentation::RuntimePresentationFactoryCall>),
    /// Retains a View declaration and its supplied values without mounting it.
    PresentationView(Arc<crate::presentation::RuntimePresentationViewCall>),
}

impl RuntimeCallTarget {
    pub fn try_from_label(label: impl Into<String>) -> Result<Self, RuntimeIdentityError> {
        let label = label.into();
        RuntimeIntrinsic::from_label(&label)
            .map(Self::Intrinsic)
            .map_or_else(|| RuntimeCallableId::try_new(label).map(Self::Callable), Ok)
    }

    pub const fn intrinsic(intrinsic: RuntimeIntrinsic) -> Self {
        Self::Intrinsic(intrinsic)
    }

    pub const fn callable(callable: RuntimeCallableId) -> Self {
        Self::Callable(callable)
    }

    pub const fn as_intrinsic(&self) -> Option<RuntimeIntrinsic> {
        match self {
            Self::Intrinsic(intrinsic) => Some(*intrinsic),
            Self::Callable(_)
            | Self::External(_)
            | Self::PresentationSlot(_)
            | Self::PresentationFactory(_)
            | Self::PresentationView(_) => None,
        }
    }

    pub(crate) fn presentation_layout(
        &self,
    ) -> Option<crate::presentation::RuntimePresentationResourceLayoutRef<'_>> {
        use crate::presentation::RuntimePresentationResourceLayoutRef as Layout;
        match self {
            Self::PresentationFactory(call) => Some(Layout::Factory(call)),
            Self::PresentationView(call) => Some(Layout::View(call)),
            Self::Intrinsic(_)
            | Self::Callable(_)
            | Self::External(_)
            | Self::PresentationSlot(_) => None,
        }
    }

    /// Whether execution must borrow the actual presentation custody owner.
    /// Inert slot addresses do not acquire this execution requirement.
    pub const fn requires_presentation_owner(&self) -> bool {
        match self {
            Self::PresentationFactory(_) | Self::PresentationView(_) => true,
            Self::PresentationSlot(call) => !call.is_reference(),
            Self::Intrinsic(_) | Self::Callable(_) | Self::External(_) => false,
        }
    }

    pub fn as_label(&self) -> &str {
        match self {
            Self::Intrinsic(intrinsic) => intrinsic.as_label(),
            Self::Callable(callable) => callable.as_str(),
            Self::External(callable) => callable.identity().as_str(),
            Self::PresentationSlot(call) => match call.operation() {
                crate::presentation::RuntimePresentationSlotOperation::Reference => {
                    "core.presentation.slot_ref"
                }
                crate::presentation::RuntimePresentationSlotOperation::Remove => {
                    "core.presentation.remove"
                }
            },
            Self::PresentationFactory(_) => "core.presentation.factory",
            Self::PresentationView(_) => "core.presentation.view_value",
        }
    }

    /// The selected semantic identity, including calls with declaration linkage.
    pub const fn callable_identity(&self) -> Option<&RuntimeCallableId> {
        match self {
            Self::Callable(identity) => Some(identity),
            Self::External(callable) => Some(callable.identity()),
            Self::Intrinsic(_)
            | Self::PresentationSlot(_)
            | Self::PresentationFactory(_)
            | Self::PresentationView(_) => None,
        }
    }
}

impl fmt::Display for RuntimeCallTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_label())
    }
}

/// Built-in runtime calls that use typed dispatch instead of string matching.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeIntrinsic {
    Add,
    CoreRange,
    CoreIterCollect,
    CoreSeqLen,
    CoreSeqSum(SumAccumulator),
    /// Checks the actual retained graph and returns the same owned value.
    CoreRequireUnrestricted,
    /// Requires a value with a deterministic, replay-safe canonical encoding.
    CoreRequireReplaySafe,
    /// Owns a finite collection plus its validated positive fanout limit.
    CoreFanoutInputs,
    CoreRangeIntoIter,
    CoreSeqIntoIter,
    CoreStreamIntoIter,
    CoreVecIntoIter,
    CoreArrayIntoIter,
    CoreSliceIntoIter,
    CoreTupleIntoIter,
    CoreIterNext,
    CoreOptionIsSome,
    CoreOptionUnwrap,
    StdOptionContext,
    StdOptionWithContext,
    StdResultContext,
    StdResultWithContext,
    CoreIndex,
    String(RuntimeStringOperation),
    VecWithCapacity,
    StringWithCapacity,
    BytesWithCapacity,
    VecReserve,
    StringReserve,
    BytesReserve,
    VecShrinkTo,
    StringShrinkTo,
    BytesShrinkTo,
    VecShrink,
    StringShrink,
    BytesShrink,
    StdFloat(StdFloatCallableId),
    Math(crate::math::MathCallableId),
}

/// Closed capacity intrinsic family shared by execution and bytecode verification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuntimeCapacityFamily {
    Vec,
    String,
    Bytes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuntimeCapacityOperation {
    Construct,
    Hint,
    Shrink,
}

impl RuntimeIntrinsic {
    pub(crate) const fn is_ownership_guard(self) -> bool {
        matches!(
            self,
            Self::CoreRequireUnrestricted | Self::CoreRequireReplaySafe
        )
    }

    pub(crate) const fn capacity_contract(
        self,
    ) -> Option<(RuntimeCapacityFamily, RuntimeCapacityOperation)> {
        use RuntimeCapacityFamily::{Bytes, String, Vec};
        use RuntimeCapacityOperation::{Construct, Hint, Shrink};
        Some(match self {
            Self::VecWithCapacity => (Vec, Construct),
            Self::StringWithCapacity => (String, Construct),
            Self::BytesWithCapacity => (Bytes, Construct),
            Self::VecReserve | Self::VecShrinkTo => (Vec, Hint),
            Self::StringReserve | Self::StringShrinkTo => (String, Hint),
            Self::BytesReserve | Self::BytesShrinkTo => (Bytes, Hint),
            Self::VecShrink => (Vec, Shrink),
            Self::StringShrink => (String, Shrink),
            Self::BytesShrink => (Bytes, Shrink),
            _ => return None,
        })
    }
    pub fn from_label(label: &str) -> Option<Self> {
        if let Some(operation) = label
            .strip_prefix("string.")
            .and_then(RuntimeStringOperation::from_source_name)
        {
            return Some(Self::String(operation));
        }
        if let Some(format) = label
            .strip_prefix("core.seq.sum.")
            .and_then(FloatFormat::parse)
        {
            return Some(Self::CoreSeqSum(SumAccumulator::Float(format)));
        }
        match label {
            "add" => Some(Self::Add),
            "core.range" => Some(Self::CoreRange),
            "core.iter.collect" => Some(Self::CoreIterCollect),
            "core.seq.len" => Some(Self::CoreSeqLen),
            "core.value.require_unrestricted" => Some(Self::CoreRequireUnrestricted),
            "core.value.require_replay_safe" => Some(Self::CoreRequireReplaySafe),
            "core.fanout.inputs" => Some(Self::CoreFanoutInputs),
            "core.seq.sum" => Some(Self::CoreSeqSum(SumAccumulator::I64)),
            "core.iter.into_iter.range" => Some(Self::CoreRangeIntoIter),
            "core.iter.into_iter.seq" => Some(Self::CoreSeqIntoIter),
            "core.iter.into_iter.stream" => Some(Self::CoreStreamIntoIter),
            "core.iter.into_iter.vec" => Some(Self::CoreVecIntoIter),
            "core.iter.into_iter.array" => Some(Self::CoreArrayIntoIter),
            "core.iter.into_iter.slice" => Some(Self::CoreSliceIntoIter),
            "core.iter.into_iter.tuple" => Some(Self::CoreTupleIntoIter),
            "core.iter.next" => Some(Self::CoreIterNext),
            "core.option.is_some" => Some(Self::CoreOptionIsSome),
            "core.option.unwrap" => Some(Self::CoreOptionUnwrap),
            "std.option.context" => Some(Self::StdOptionContext),
            "std.option.with_context" => Some(Self::StdOptionWithContext),
            "std.result.context" => Some(Self::StdResultContext),
            "std.result.with_context" => Some(Self::StdResultWithContext),
            "core.index" => Some(Self::CoreIndex),
            "vec.with_capacity" => Some(Self::VecWithCapacity),
            "string.with_capacity" => Some(Self::StringWithCapacity),
            "bytes.with_capacity" => Some(Self::BytesWithCapacity),
            "vec.reserve" => Some(Self::VecReserve),
            "string.reserve" => Some(Self::StringReserve),
            "bytes.reserve" => Some(Self::BytesReserve),
            "vec.shrink_to" => Some(Self::VecShrinkTo),
            "string.shrink_to" => Some(Self::StringShrinkTo),
            "bytes.shrink_to" => Some(Self::BytesShrinkTo),
            "vec.shrink" => Some(Self::VecShrink),
            "string.shrink" => Some(Self::StringShrink),
            "bytes.shrink" => Some(Self::BytesShrink),
            label if let Some(member) = label.strip_prefix("math.") => {
                crate::math::MathCallableId::from_member(member).map(Self::Math)
            }
            _ => StdFloatCallableId::from_label(label).map(Self::StdFloat),
        }
    }

    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::CoreRange => "core.range",
            Self::CoreIterCollect => "core.iter.collect",
            Self::CoreSeqLen => "core.seq.len",
            Self::CoreRequireUnrestricted => "core.value.require_unrestricted",
            Self::CoreRequireReplaySafe => "core.value.require_replay_safe",
            Self::CoreFanoutInputs => "core.fanout.inputs",
            Self::CoreSeqSum(SumAccumulator::I64) => "core.seq.sum",
            Self::CoreSeqSum(SumAccumulator::Float(format)) => match format {
                FloatFormat::F16 => "core.seq.sum.f16",
                FloatFormat::BF16 => "core.seq.sum.bf16",
                FloatFormat::F32 => "core.seq.sum.f32",
                FloatFormat::F64 => "core.seq.sum.f64",
                FloatFormat::F128 => "core.seq.sum.f128",
            },
            Self::CoreRangeIntoIter => "core.iter.into_iter.range",
            Self::CoreSeqIntoIter => "core.iter.into_iter.seq",
            Self::CoreStreamIntoIter => "core.iter.into_iter.stream",
            Self::CoreVecIntoIter => "core.iter.into_iter.vec",
            Self::CoreArrayIntoIter => "core.iter.into_iter.array",
            Self::CoreSliceIntoIter => "core.iter.into_iter.slice",
            Self::CoreTupleIntoIter => "core.iter.into_iter.tuple",
            Self::CoreIterNext => "core.iter.next",
            Self::CoreOptionIsSome => "core.option.is_some",
            Self::CoreOptionUnwrap => "core.option.unwrap",
            Self::StdOptionContext => "std.option.context",
            Self::StdOptionWithContext => "std.option.with_context",
            Self::StdResultContext => "std.result.context",
            Self::StdResultWithContext => "std.result.with_context",
            Self::CoreIndex => "core.index",
            Self::String(operation) => operation.intrinsic_label(),
            Self::VecWithCapacity => "vec.with_capacity",
            Self::StringWithCapacity => "string.with_capacity",
            Self::BytesWithCapacity => "bytes.with_capacity",
            Self::VecReserve => "vec.reserve",
            Self::StringReserve => "string.reserve",
            Self::BytesReserve => "bytes.reserve",
            Self::VecShrinkTo => "vec.shrink_to",
            Self::StringShrinkTo => "string.shrink_to",
            Self::BytesShrinkTo => "bytes.shrink_to",
            Self::VecShrink => "vec.shrink",
            Self::StringShrink => "string.shrink",
            Self::BytesShrink => "bytes.shrink",
            Self::StdFloat(id) => id.as_label(),
            Self::Math(id) => id.as_label(),
        }
    }

    #[must_use]
    pub const fn builtin_iterator_into_iter(
        family: crate::plan::RuntimeBuiltinIteratorFamily,
    ) -> Self {
        match family {
            crate::plan::RuntimeBuiltinIteratorFamily::Range => Self::CoreRangeIntoIter,
            crate::plan::RuntimeBuiltinIteratorFamily::Seq => Self::CoreSeqIntoIter,
            crate::plan::RuntimeBuiltinIteratorFamily::Stream => Self::CoreStreamIntoIter,
            crate::plan::RuntimeBuiltinIteratorFamily::Vec => Self::CoreVecIntoIter,
            crate::plan::RuntimeBuiltinIteratorFamily::Array => Self::CoreArrayIntoIter,
            crate::plan::RuntimeBuiltinIteratorFamily::Slice => Self::CoreSliceIntoIter,
            crate::plan::RuntimeBuiltinIteratorFamily::TupleHomogeneous => Self::CoreTupleIntoIter,
        }
    }

    #[must_use]
    pub const fn builtin_iterator_family(
        self,
    ) -> Option<crate::plan::RuntimeBuiltinIteratorFamily> {
        match self {
            Self::CoreRangeIntoIter => Some(crate::plan::RuntimeBuiltinIteratorFamily::Range),
            Self::CoreSeqIntoIter => Some(crate::plan::RuntimeBuiltinIteratorFamily::Seq),
            Self::CoreStreamIntoIter => Some(crate::plan::RuntimeBuiltinIteratorFamily::Stream),
            Self::CoreVecIntoIter => Some(crate::plan::RuntimeBuiltinIteratorFamily::Vec),
            Self::CoreArrayIntoIter => Some(crate::plan::RuntimeBuiltinIteratorFamily::Array),
            Self::CoreSliceIntoIter => Some(crate::plan::RuntimeBuiltinIteratorFamily::Slice),
            Self::CoreTupleIntoIter => {
                Some(crate::plan::RuntimeBuiltinIteratorFamily::TupleHomogeneous)
            }
            _ => None,
        }
    }
}

impl RuntimeValue {
    /// Constructs one core-owned builtin variant through its canonical case
    /// schema. Callers provide a semantic case coordinate, never a copied
    /// ordinal or case label.
    pub fn try_builtin_variant(
        case: RuntimeBuiltinVariantCaseIdentity,
        payload: Option<RuntimeValue>,
    ) -> Result<Self, RuntimeBuiltinVariantValueError> {
        let owner = case.owner();
        let Some((ordinal, schema)) = owner.resolve_case(case) else {
            return Err(RuntimeBuiltinVariantValueError::WrongOwner);
        };
        if schema.has_payload() != payload.is_some() {
            return Err(RuntimeBuiltinVariantValueError::InvalidPayloadPresence);
        }
        Ok(Self::Variant(crate::value::RuntimeVariantValue {
            owner: RuntimeVariantIdentity::Builtin(owner),
            ordinal,
            name: schema.name().to_owned(),
            payload: payload.map(|payload| Box::new(Self::Tuple(vec![payload]))),
            type_instantiation: None,
        }))
    }

    /// Returns the admitted semantic case coordinate and payload for one
    /// canonical builtin variant value. Malformed owner/ordinal/name/payload
    /// combinations are rejected instead of being partially interpreted.
    #[must_use]
    pub fn builtin_variant_case(
        &self,
    ) -> Option<(RuntimeBuiltinVariantCaseIdentity, Option<&RuntimeValue>)> {
        let Self::Variant(crate::value::RuntimeVariantValue {
            owner: RuntimeVariantIdentity::Builtin(owner),
            ordinal,
            name,
            payload,
            type_instantiation: _,
        }) = self
        else {
            return None;
        };
        let schema = owner.case_at(*ordinal)?;
        let payload = match (schema.payload_arity(), payload.as_deref()) {
            (None, None) => None,
            (Some(arity), Some(Self::Tuple(fields))) if fields.len() == arity => fields.first(),
            _ => return None,
        };
        (name == schema.name()).then_some((schema.identity(), payload))
    }

    /// Consumes one canonical builtin variant without cloning its payload.
    /// Malformed owner/ordinal/name/payload combinations are returned intact.
    pub fn try_into_builtin_variant_case(
        self,
    ) -> Result<(RuntimeBuiltinVariantCaseIdentity, Option<RuntimeValue>), Self> {
        let Self::Variant(crate::value::RuntimeVariantValue {
            owner: RuntimeVariantIdentity::Builtin(owner),
            ordinal,
            name,
            payload,
            type_instantiation,
        }) = self
        else {
            return Err(self);
        };
        let Some(schema) = owner.case_at(ordinal) else {
            return Err(Self::Variant(crate::value::RuntimeVariantValue {
                owner: RuntimeVariantIdentity::Builtin(owner),
                ordinal,
                name,
                payload,
                type_instantiation,
            }));
        };
        let payload = match (schema.payload_arity(), payload) {
            (None, None) => None,
            (Some(arity), Some(payload)) => match *payload {
                Self::Tuple(mut fields) if fields.len() == arity => fields.pop(),
                payload => {
                    return Err(Self::Variant(crate::value::RuntimeVariantValue {
                        owner: RuntimeVariantIdentity::Builtin(owner),
                        ordinal,
                        name,
                        payload: Some(Box::new(payload)),
                        type_instantiation,
                    }));
                }
            },
            (_, payload) => {
                return Err(Self::Variant(crate::value::RuntimeVariantValue {
                    owner: RuntimeVariantIdentity::Builtin(owner),
                    ordinal,
                    name,
                    payload,
                    type_instantiation,
                }));
            }
        };
        if name != schema.name() {
            return Err(Self::Variant(crate::value::RuntimeVariantValue {
                owner: RuntimeVariantIdentity::Builtin(owner),
                ordinal,
                name,
                payload: payload.map(|payload| Box::new(Self::Tuple(vec![payload]))),
                type_instantiation,
            }));
        }
        Ok((schema.identity(), payload))
    }

    /// Materializes the canonical runtime representation of `Result::Ok`.
    ///
    /// # Panics
    ///
    /// Panics only if the core-owned Result case schema is inconsistent with
    /// its statically defined payload cardinality.
    pub fn result_ok(value: RuntimeValue) -> Self {
        Self::try_builtin_variant(RuntimeBuiltinVariantCaseIdentity::ResultOk, Some(value))
            .expect("Result::Ok builtin schema requires exactly one payload")
    }

    /// Materializes the canonical runtime representation of `Result::Err`.
    ///
    /// # Panics
    ///
    /// Panics only if the core-owned Result case schema is inconsistent with
    /// its statically defined payload cardinality.
    pub fn result_err(error: RuntimeValue) -> Self {
        Self::try_builtin_variant(RuntimeBuiltinVariantCaseIdentity::ResultErr, Some(error))
            .expect("Result::Err builtin schema requires exactly one payload")
    }

    /// Returns this value as a nominal record without accepting anonymous
    /// structural records.
    #[must_use]
    pub const fn as_nominal_record(&self) -> Option<&RuntimeNominalRecordValue> {
        match self {
            Self::NominalRecord(record) => Some(record),
            _ => None,
        }
    }

    /// Encodes the deterministic replay/save identity of this value.
    pub fn try_canonical_bytes(
        &self,
        max_encoded_bytes: usize,
    ) -> Result<Vec<u8>, RuntimeSchemaError> {
        crate::entry::canonical_runtime_value_bytes(self, max_encoded_bytes)
    }

    /// Hashes the deterministic replay/save identity of this value.
    pub fn try_digest(
        &self,
        max_encoded_bytes: usize,
    ) -> Result<RuntimeValueDigest, RuntimeSchemaError> {
        crate::entry::canonical_runtime_value_digest(self, max_encoded_bytes)
    }

    /// Hashes persistent data with one shared logical-value budget, including
    /// opaque payloads. This does not establish nominal or producer type facts.
    pub fn try_digest_with_limits(
        &self,
        limits: crate::entry::RuntimeSchemaLimits,
    ) -> Result<RuntimeValueDigest, RuntimeSchemaError> {
        crate::entry::schema::value_encoding::validate_and_hash(
            self,
            limits,
            &mut crate::entry::schema::value_encoding::NoSchemaValidation::default(),
            (),
        )
    }

    pub const fn i8(value: i8) -> Self {
        Self::Int(RuntimeInt::i8(value))
    }

    pub const fn i16(value: i16) -> Self {
        Self::Int(RuntimeInt::i16(value))
    }

    pub const fn i32(value: i32) -> Self {
        Self::Int(RuntimeInt::i32(value))
    }

    pub const fn i64(value: i64) -> Self {
        Self::Int(RuntimeInt::i64(value))
    }

    pub const fn i128(value: i128) -> Self {
        Self::Int(RuntimeInt::i128(value))
    }

    pub const fn isize(value: i64) -> Self {
        Self::Int(RuntimeInt::isize(value))
    }

    pub const fn u8(value: u8) -> Self {
        Self::UInt(RuntimeUInt::u8(value))
    }

    pub const fn u16(value: u16) -> Self {
        Self::UInt(RuntimeUInt::u16(value))
    }

    pub const fn u32(value: u32) -> Self {
        Self::UInt(RuntimeUInt::u32(value))
    }

    pub const fn u64(value: u64) -> Self {
        Self::UInt(RuntimeUInt::u64(value))
    }

    pub const fn u128(value: u128) -> Self {
        Self::UInt(RuntimeUInt::u128(value))
    }

    pub const fn usize(value: u64) -> Self {
        Self::UInt(RuntimeUInt::usize(value))
    }

    pub const fn f16(value: F16) -> Self {
        Self::F16(value)
    }

    pub const fn bf16(value: BF16) -> Self {
        Self::BF16(value)
    }

    pub const fn f128(value: F128) -> Self {
        Self::F128(value)
    }

    pub const fn f32(value: f32) -> Self {
        Self::F32(value)
    }

    pub const fn f64(value: f64) -> Self {
        Self::F64(value)
    }

    pub fn matrix_f16(value: DenseMatrixF16) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::MatrixF16(value))
    }

    pub fn matrix_bf16(value: DenseMatrixBF16) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::MatrixBF16(value))
    }

    pub fn matrix_f128(value: DenseMatrixF128) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::MatrixF128(value))
    }

    pub fn matrix_f32(value: DenseMatrixF32) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::MatrixF32(value))
    }

    pub fn matrix_f64(value: DenseMatrixF64) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::MatrixF64(value))
    }

    pub fn tensor_f16(value: DenseTensorF16) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::TensorF16(value))
    }

    pub fn tensor_bf16(value: DenseTensorBF16) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::TensorBF16(value))
    }

    pub fn tensor_f128(value: DenseTensorF128) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::TensorF128(value))
    }

    pub fn tensor_f32(value: DenseTensorF32) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::TensorF32(value))
    }

    pub fn tensor_f64(value: DenseTensorF64) -> Self {
        Self::DenseNumeric(RuntimeDenseNumericValue::TensorF64(value))
    }

    pub fn as_identifier(&self) -> Option<String> {
        match self {
            Self::EntityRef(value) => Some(value.runtime_label()),
            Self::String(value) => Some(value.clone()),
            _ => None,
        }
    }

    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn try_i64(&self) -> Option<i64> {
        match self {
            Self::Int(value) => value.try_into_i64(),
            Self::UInt(value) => value.try_into_i64(),
            _ => None,
        }
    }

    pub fn try_u64(&self) -> Option<u64> {
        match self {
            Self::UInt(value) => value.try_into_u64(),
            Self::Int(value) => value
                .try_into_i64()
                .and_then(|value| u64::try_from(value).ok()),
            _ => None,
        }
    }
}

/// Storage strategy for runtime sequence values.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum RuntimeSeq {
    Values(Vec<RuntimeValue>),
    Dense(DenseSeq),
    TupleColumns(TupleSeq),
    RecordColumns(RecordSeq),
}

#[derive(Clone, Debug, Error, PartialEq)]
pub enum RuntimeSeqError {
    #[error("sequence column {ordinal} length {actual} does not match expected length {expected}")]
    ColumnLength {
        ordinal: usize,
        expected: usize,
        actual: usize,
    },
    #[error("invalid record sequence field inventory: {0}")]
    RecordFields(#[from] RuntimeRecordAdmissionError),
}

/// Storage value for `isize`-semantic runtime integers.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[repr(transparent)]
pub struct RuntimeISizeValue(i64);

impl RuntimeISizeValue {
    pub const fn new(value: i64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    #[must_use]
    pub fn wrapping_neg(self) -> Self {
        Self(self.0.wrapping_neg())
    }
}

impl std::fmt::Display for RuntimeISizeValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Storage value for `usize`-semantic runtime integers.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[repr(transparent)]
pub struct RuntimeUSizeValue(u64);

impl RuntimeUSizeValue {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for RuntimeUSizeValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Exact integer storage that can cross runtime pure-helper fast paths without widening.
pub trait RuntimeExactInteger: Copy + 'static {
    const INPUT_TYPE: RuntimePureInputType;
    const OUTPUT_TYPE: RuntimePureOutputType;

    fn into_runtime_value(self) -> RuntimeValue;
    fn try_from_runtime_value(helper: &str, value: RuntimeValue) -> Result<Self, RuntimeEvalError>;
    /// Admits exactly one source value before the wrapping i64 fold.
    fn try_sum_as_i64(self) -> Result<i64, RuntimeEvalError>;
    fn exact_slice(values: &[Self]) -> RuntimeExactIntegerSlice<'_>;
    fn exact_slice_mut(values: &mut [Self]) -> RuntimeExactIntegerSliceMut<'_>;
    fn seq_slice(seq: &RuntimeSeq) -> Option<&[Self]>;
    fn dense_sequence(values: Vec<Self>) -> RuntimeValue;
}

/// Borrowed exact-width integer slice used at runtime fast-path boundaries.
#[derive(Clone, Copy, Debug)]
pub enum RuntimeExactIntegerSlice<'a> {
    I8(&'a [i8]),
    I16(&'a [i16]),
    I32(&'a [i32]),
    I128(&'a [i128]),
    ISize(&'a [RuntimeISizeValue]),
    U8(&'a [u8]),
    U16(&'a [u16]),
    U32(&'a [u32]),
    U64(&'a [u64]),
    U128(&'a [u128]),
    USize(&'a [RuntimeUSizeValue]),
}

/// Mutable exact-width integer slice used at runtime fast-path output boundaries.
#[derive(Debug)]
pub enum RuntimeExactIntegerSliceMut<'a> {
    I8(&'a mut [i8]),
    I16(&'a mut [i16]),
    I32(&'a mut [i32]),
    I128(&'a mut [i128]),
    ISize(&'a mut [RuntimeISizeValue]),
    U8(&'a mut [u8]),
    U16(&'a mut [u16]),
    U32(&'a mut [u32]),
    U64(&'a mut [u64]),
    U128(&'a mut [u128]),
    USize(&'a mut [RuntimeUSizeValue]),
}

/// Generic backing store for one dense homogeneous sequence.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DenseSeqStorage<T> {
    values: Vec<T>,
}

/// One recursively typed expression admitted into a runtime plan.
///
/// Construction is owned by `RuntimePlanBuilder`; the private type identity
/// and kind cannot be assembled independently or deserialized as a second
/// plan authority.
#[derive(Clone, PartialEq)]
pub struct RuntimeExpr {
    node: Arc<RuntimeExprData>,
}

/// One immutable admitted expression. Cloning a source reference retains this
/// complete owner, including guard obligations, without copying its value tree.
#[derive(Debug, PartialEq)]
struct RuntimeExprData {
    ty: RuntimePlanTypeId,
    kind: RuntimeExprKind,
    guard_copy_locals: Vec<RuntimeLocalDeclarationId>,
}

impl fmt::Debug for RuntimeExpr {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeExpr")
            .field("ty", &self.ty())
            .field("kind", self.kind())
            .field("guard_copy_locals", &self.guard_copy_locals())
            .finish()
    }
}

/// How one checked local use transfers the value from its owning binding.
#[derive(
    Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
)]
pub enum RuntimeLocalReadMode {
    Copy,
    Move,
}

/// One plan-owned local read. The semantic producer selects its transfer mode;
/// runtime execution never infers a move from the current value alone.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RuntimeLocalRead {
    local: RuntimeLocalDeclarationId,
    mode: RuntimeLocalReadMode,
    fields: Box<[RuntimeRecordFieldId]>,
}

impl RuntimeLocalRead {
    pub(crate) fn from_admitted_parts(
        local: RuntimeLocalDeclarationId,
        mode: RuntimeLocalReadMode,
    ) -> Self {
        Self {
            local,
            mode,
            fields: Box::new([]),
        }
    }

    pub(crate) const fn from_admitted_place(
        local: RuntimeLocalDeclarationId,
        mode: RuntimeLocalReadMode,
        fields: Box<[RuntimeRecordFieldId]>,
    ) -> Self {
        Self {
            local,
            mode,
            fields,
        }
    }

    #[must_use]
    pub const fn local(&self) -> RuntimeLocalDeclarationId {
        self.local
    }

    #[must_use]
    pub const fn mode(&self) -> RuntimeLocalReadMode {
        self.mode
    }
    pub fn fields(&self) -> &[RuntimeRecordFieldId] {
        &self.fields
    }
}

/// Parameter identity retained by a checked standard `fmt` expression.
///
/// Core cannot depend on the language semantic crate, so this closed runtime
/// coordinate is the owner-neutral representation of the selected schema
/// parameter. Its index mapping matches the standard `fmt` schema order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeFmtParameterId {
    Value,
    Style,
    Locale,
    Currency,
    NoneValue,
    Color,
    OnError,
    Fallback,
    DiscardError,
}

impl RuntimeFmtParameterId {
    /// Resolves the stable parameter coordinate used by the selected `fmt` schema.
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Value),
            1 => Some(Self::Style),
            2 => Some(Self::Locale),
            3 => Some(Self::Currency),
            4 => Some(Self::NoneValue),
            5 => Some(Self::Color),
            6 => Some(Self::OnError),
            7 => Some(Self::Fallback),
            8 => Some(Self::DiscardError),
            _ => None,
        }
    }

    /// Returns the stable parameter coordinate used by the selected `fmt` schema.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Value => 0,
            Self::Style => 1,
            Self::Locale => 2,
            Self::Currency => 3,
            Self::NoneValue => 4,
            Self::Color => 5,
            Self::OnError => 6,
            Self::Fallback => 7,
            Self::DiscardError => 8,
        }
    }
}

/// One selected `fmt` operand retained in authored source order.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeFormatContentOperand {
    definition: crate::plan::RuntimeFunctionDefinitionIdentity,
    parameter: RuntimeFmtParameterId,
    expression: RuntimeExpr,
}

impl RuntimeFormatContentOperand {
    pub(crate) const fn from_admitted_parts(
        definition: crate::plan::RuntimeFunctionDefinitionIdentity,
        parameter: RuntimeFmtParameterId,
        expression: RuntimeExpr,
    ) -> Self {
        Self {
            definition,
            parameter,
            expression,
        }
    }

    #[must_use]
    pub const fn parameter(&self) -> RuntimeFmtParameterId {
        self.parameter
    }

    #[must_use]
    pub const fn definition(&self) -> crate::plan::RuntimeFunctionDefinitionIdentity {
        self.definition
    }

    #[must_use]
    pub const fn expression(&self) -> &RuntimeExpr {
        &self.expression
    }
}

/// Writable place admitted as a local or a complete stored record field path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeMutablePlace {
    Local(RuntimeLocalDeclarationId),
    Fields {
        base: RuntimeLocalDeclarationId,
        fields: Box<[RuntimeRecordFieldId]>,
    },
}

impl RuntimeMutablePlace {
    pub fn fields(&self) -> &[RuntimeRecordFieldId] {
        match self {
            Self::Local(_) => &[],
            Self::Fields { fields, .. } => fields,
        }
    }
    pub const fn local(&self) -> RuntimeLocalDeclarationId {
        match self {
            Self::Local(local) | Self::Fields { base: local, .. } => *local,
        }
    }
}

/// Checked runtime identity retained by an entity-reference expression or
/// pattern. Project identities preserve their accepted declaration family;
/// structural dialogue lines retain their typed runtime ID.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum RuntimeEntityReference {
    /// Inert target or typed slot identity; no declaration or lease authority.
    PresentationAddress(arcweft_interaction_model::presentation::PresentationAddressIdentity),
    StructuralFlow(crate::plan::FlowRuntimeId),
    ImportedProject(RuntimeImportedProjectEntityReference),
    Project {
        family: DeclarationIdentityFamily,
        #[serde(with = "runtime_public_id")]
        public_id: PublicId,
    },
    DialogueLine(RuntimeLineId),
    CharacterLook {
        character: arcweft_character::id::CharacterId,
        look: arcweft_character::id::CharacterLookId,
    },
}

/// Closed projection coordinate exposed by entity-reference values.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeEntityReferenceField {
    Id,
    Family,
    Name,
}

impl RuntimeEntityReferenceField {
    pub const ALL: [Self; 3] = [Self::Id, Self::Family, Self::Name];

    /// Resolves an exact source/wire field label through the closed vocabulary.
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|field| field.as_label() == label)
    }

    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Family => "family",
            Self::Name => "name",
        }
    }
}

/// Closed field coordinates of the standard runtime Progress value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeProgressField {
    Ratio,
    Label,
}

impl RuntimeProgressField {
    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Ratio => "ratio",
            Self::Label => "label",
        }
    }
}

/// An operation evaluates an owned value or inspects an initialized stored
/// owner. Inspection is synchronous and may return only an unrestricted value;
/// the stored owner is never cloned or reconstructed for the operation.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeValueTarget {
    Value(Box<RuntimeExpr>),
    /// Move this initialized owner only after the operation's preflight.
    Take {
        place: RuntimeMutablePlace,
        ty: RuntimePlanTypeId,
    },
    Inspect {
        place: RuntimeMutablePlace,
        ty: RuntimePlanTypeId,
    },
}

impl From<Box<RuntimeExpr>> for RuntimeValueTarget {
    fn from(value: Box<RuntimeExpr>) -> Self {
        Self::Value(value)
    }
}

impl RuntimeValueTarget {
    pub fn value(&self) -> Option<&RuntimeExpr> {
        match self {
            Self::Value(value) => Some(value),
            Self::Inspect { .. } | Self::Take { .. } => None,
        }
    }
    pub fn ty(&self) -> RuntimePlanTypeId {
        match self {
            Self::Value(value) => value.ty(),
            Self::Inspect { ty, .. } | Self::Take { ty, .. } => *ty,
        }
    }
}

/// Checked field projection retained by a runtime expression.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeFieldProjection {
    Nominal(RuntimeRecordFieldId),
    OpaqueRecord {
        owner: crate::pattern::RuntimeOpaqueTypeOwner,
        field: RuntimeRecordFieldId,
    },
    Agent(RuntimeAgentField),
    EntityReference(RuntimeEntityReferenceField),
    Progress(RuntimeProgressField),
}

impl RuntimeFieldProjection {
    /// Copies only the selected unrestricted child, never the complete owner.
    pub(crate) fn inspect(&self, value: &RuntimeValue) -> Result<RuntimeValue, RuntimeEvalError> {
        let selected = match (self, value) {
            (Self::Nominal(field), value) => value.record_field(*field),
            (Self::OpaqueRecord { owner, field }, RuntimeValue::Opaque(value))
                if owner.accepts_opaque_value(value) =>
            {
                match value.payload() {
                    RuntimeValue::Tuple(fields) => fields.get(field.zero_based() as usize),
                    _ => None,
                }
            }
            (Self::Agent(field), RuntimeValue::Record(fields))
                if field.permits_protocol_record() =>
            {
                fields
                    .iter()
                    .find(|entry| entry.name() == field.as_label())
                    .map(RuntimeFieldValue::value)
            }
            _ => None,
        };
        if let Some(selected) = selected {
            if !selected.ownership().permits_copy() {
                return Err(RuntimeEvalError::AffineFieldCopy);
            }
            return Ok(selected.clone());
        }
        let projected = match (self, value) {
            (Self::EntityReference(field), RuntimeValue::EntityRef(id)) => {
                Some(RuntimeValue::String(id.field_value(*field)))
            }
            (Self::Agent(field), RuntimeValue::Agent(value)) => value.project_typed_field(*field),
            (Self::Progress(field), RuntimeValue::Progress(progress)) => Some(match field {
                RuntimeProgressField::Ratio => RuntimeValue::F32(progress.ratio()),
                RuntimeProgressField::Label => progress
                    .label()
                    .map_or_else(RuntimeValue::option_none, |label| {
                        RuntimeValue::option_some(RuntimeValue::String(label.to_owned()))
                    }),
            }),
            _ => None,
        }
        .ok_or_else(|| RuntimeEvalError::MissingField {
            field: self.label(),
            value: runtime_value_label(value),
        })?;
        if !projected.ownership().permits_copy() {
            return Err(RuntimeEvalError::AffineFieldCopy);
        }
        Ok(projected)
    }

    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Nominal(field) => format!("field#{}", field.zero_based()),
            Self::OpaqueRecord { owner, field } => {
                format!("opaque:{owner:?}.field#{}", field.zero_based())
            }
            Self::Agent(field) => field.as_label().to_owned(),
            Self::EntityReference(field) => field.as_label().to_owned(),
            Self::Progress(field) => field.as_label().to_owned(),
        }
    }
}

impl RuntimeEntityReference {
    pub fn try_project(
        family: DeclarationIdentityFamily,
        public_id: PublicId,
    ) -> Result<Self, PublicIdFamilyError> {
        family.validate_public_id(&public_id)?;
        Ok(Self::Project { family, public_id })
    }

    #[must_use]
    pub const fn project_family(&self) -> Option<DeclarationIdentityFamily> {
        match self {
            Self::Project { family, .. } => Some(*family),
            Self::PresentationAddress(_) => None,
            Self::ImportedProject(value) => value.family().declaration_family(),
            Self::StructuralFlow(_) => Some(DeclarationIdentityFamily::Flow),
            Self::DialogueLine(_) | Self::CharacterLook { .. } => None,
        }
    }

    #[must_use]
    pub const fn character_look(
        &self,
    ) -> Option<(
        &arcweft_character::id::CharacterId,
        &arcweft_character::id::CharacterLookId,
    )> {
        match self {
            Self::CharacterLook { character, look } => Some((character, look)),
            Self::PresentationAddress(_) => None,
            Self::Project { .. }
            | Self::ImportedProject(_)
            | Self::StructuralFlow(_)
            | Self::DialogueLine(_) => None,
        }
    }

    #[must_use]
    pub fn runtime_label(&self) -> String {
        match self {
            Self::PresentationAddress(identity) => identity.public_id().as_str().to_owned(),
            Self::Project { public_id, .. } => public_id.as_str().to_owned(),
            Self::ImportedProject(value) => value.line().map_or_else(
                || value.public_id().as_str().to_owned(),
                RuntimeLineId::canonical_label,
            ),
            Self::StructuralFlow(flow) => flow.public_label().as_str().to_owned(),
            Self::DialogueLine(line) => line.canonical_label(),
            Self::CharacterLook { character, look } => {
                format!("{character}.look.{}", look.as_str())
            }
        }
    }

    /// Projects the typed reference into one of its explicit string fields.
    ///
    /// This is the only string projection used by field consumers; the
    /// resulting label is never interpreted as a new runtime identity.
    #[must_use]
    pub fn field_value(&self, field: RuntimeEntityReferenceField) -> String {
        let label = self.runtime_label();
        match field {
            RuntimeEntityReferenceField::Id => label,
            RuntimeEntityReferenceField::Family => label
                .split_once('.')
                .map_or_else(|| label.clone(), |(family, _)| family.to_owned()),
            RuntimeEntityReferenceField::Name => label
                .split_once('.')
                .map_or_else(String::new, |(_, name)| name.to_owned()),
        }
    }
}

impl RuntimeExpr {
    pub(crate) const fn source_node_storage_bytes() -> usize {
        size_of::<RuntimeExprData>() + 2 * size_of::<usize>() + size_of::<Self>()
    }

    pub(crate) fn from_admitted_parts(ty: RuntimePlanTypeId, kind: RuntimeExprKind) -> Self {
        Self::from_admitted_parts_with_guard_copy_locals(ty, kind, Vec::new())
    }

    pub(crate) fn from_admitted_parts_with_guard_copy_locals(
        ty: RuntimePlanTypeId,
        kind: RuntimeExprKind,
        guard_copy_locals: Vec<RuntimeLocalDeclarationId>,
    ) -> Self {
        Self {
            node: Arc::new(RuntimeExprData {
                ty,
                kind,
                guard_copy_locals,
            }),
        }
    }

    #[must_use]
    /// Pattern-local Copy leaves issued for this guard transaction.
    pub fn guard_copy_locals(&self) -> &[RuntimeLocalDeclarationId] {
        &self.node.guard_copy_locals
    }

    /// Constructs an admitted `DialogueContent` expression with effect-site
    /// callback captures.  The plan builder has already sealed the template,
    /// callback sites, and expression types before this constructor is used.
    pub(crate) fn dialogue_content_with_effects(
        ty: RuntimePlanTypeId,
        template: crate::runtime_id::RuntimeDialogueContentTemplateId,
        values: Vec<Self>,
        effects: Vec<RuntimeDialogueContentEffectBindingExpr>,
    ) -> Self {
        Self::from_admitted_parts(
            ty,
            RuntimeExprKind::DialogueContent {
                template,
                values,
                effects,
            },
        )
    }

    #[must_use]
    pub fn ty(&self) -> RuntimePlanTypeId {
        self.node.ty
    }

    #[must_use]
    pub fn kind(&self) -> &RuntimeExprKind {
        &self.node.kind
    }
}

/// Closed expression algebra. Every recursive value child is another typed
/// [`RuntimeExpr`]; spread is call-argument metadata rather than a fake node.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeExprKind {
    Value(RuntimeValue),
    Agent(RuntimeAgentExpr),
    Local(RuntimeLocalRead),
    /// Reads an unrestricted value from the reached registry. The enclosing
    /// expression owns the checked result type, including `Option` for an optional read.
    RegistryRead {
        key: arcweft_id::LifetimeRegistryKey,
        kind: crate::effect::RuntimeRegistryReadKind,
    },
    /// Removes the first item from an admitted Vec place and returns `Option<T>`.
    SequencePopFront {
        place: RuntimeMutablePlace,
    },
    /// Appends one item to an admitted mutable Vec/Seq place and returns `Unit`.
    SequencePush {
        place: RuntimeMutablePlace,
        value: Box<RuntimeExpr>,
    },
    /// Removes the last item from an admitted Vec place and returns `Option<T>`.
    SequencePopBack {
        place: RuntimeMutablePlace,
    },
    EntityRef(RuntimeEntityReference),
    Let {
        binding: RuntimeLocalDeclarationId,
        expr: Box<RuntimeExpr>,
        body: Box<RuntimeExpr>,
    },
    Scope {
        identity: RuntimeScopeIdentity,
        body: Box<RuntimeExpr>,
    },
    Tuple(Vec<RuntimeExpr>),
    /// Constructs an exact `DialogueContent` envelope from values evaluated
    /// against the plan-owned immutable template manifest.
    DialogueContent {
        template: crate::runtime_id::RuntimeDialogueContentTemplateId,
        values: Vec<RuntimeExpr>,
        effects: Vec<RuntimeDialogueContentEffectBindingExpr>,
    },
    /// Evaluates selected standard `fmt` operands once in authored order and
    /// constructs one exact Formatted Content binding against its template.
    FormatContent {
        template: crate::runtime_id::RuntimeDialogueContentTemplateId,
        attempt: Option<crate::runtime_id::RuntimeFormatAttemptId>,
        operands: Vec<RuntimeFormatContentOperand>,
        project_method: Option<RuntimeTraitMethodId>,
        project_option: bool,
    },
    /// One checked CharacterDialogue factory or immutable reconfiguration.
    /// Every authored Set contribution remains an executable child.
    CharacterDialogue {
        operation: arcweft_interaction_model::dialogue::CharacterDialogueOperation,
        target: Box<RuntimeExpr>,
        fields: Vec<arcweft_interaction_model::dialogue::CharacterDialoguePatchField<RuntimeExpr>>,
    },
    BracketSeq(Vec<RuntimeExpr>),
    RepeatSeq {
        value: Box<RuntimeExpr>,
        len: usize,
    },
    /// Consumes a homogeneous Vec as the exact Array result type. The active
    /// type context checks its complete value before publication; no element
    /// is copied or replaced during this ownership transfer.
    ArrayFromVec {
        value: Box<RuntimeExpr>,
    },
    Range {
        start: Option<Box<RuntimeExpr>>,
        end: Option<Box<RuntimeExpr>>,
        inclusive: bool,
    },
    NominalRecord(RuntimeNominalRecordExpr),
    Variant {
        ordinal: u32,
        payload: Option<Box<RuntimeExpr>>,
    },
    Field {
        target: RuntimeValueTarget,
        field: RuntimeFieldProjection,
    },
    PresentationHandleMethod {
        method: arcweft_interaction_model::presentation::PresentationHandleMethodId,
        target: RuntimeValueTarget,
    },
    ProjectTuple {
        target: Box<RuntimeExpr>,
        ordinal: usize,
    },
    ProjectRecord {
        target: Box<RuntimeExpr>,
        ordinal: usize,
    },
    Assign {
        place: RuntimeAssignment,
        expr: Box<RuntimeExpr>,
        body: Box<RuntimeExpr>,
    },
    Call {
        callee: RuntimeCallTarget,
        args: Vec<RuntimeCallArgument>,
    },
    /// Constructs a structured function value from the exact outer-scope
    /// capture expressions supplied by the checked caller.  The function
    /// site's `Capture` input rows describe the callee ABI destination; they
    /// are never looked up in the outer environment by input-local id.
    MakeCallable {
        state: crate::runtime_id::RuntimeCallableStateId,
        captures: Vec<RuntimeExpr>,
    },
    SpecializeCallable {
        value: Box<RuntimeExpr>,
        specialization: crate::runtime_id::RuntimeCallableSpecializationId,
    },
    ApplyGroup {
        callee: Box<RuntimeExpr>,
        args: Vec<RuntimeCallArgument>,
    },
    TraitCall {
        callable: RuntimeTraitMethodId,
        receiver: Box<RuntimeExpr>,
        receiver_mode: RuntimeReceiverMode,
        args: Vec<RuntimeCallArgument>,
    },
    PureCall {
        helper: RuntimePureHelperId,
        args: Vec<RuntimeCallArgument>,
    },
    Sum {
        source: Box<RuntimeExpr>,
    },
    Unary {
        op: RuntimeUnaryOp,
        expr: Box<RuntimeExpr>,
    },
    Binary {
        lhs: Box<RuntimeExpr>,
        op: RuntimeBinaryOp,
        rhs: Box<RuntimeExpr>,
    },
    If {
        condition: Box<RuntimeExpr>,
        then_expr: Box<RuntimeExpr>,
        else_expr: Box<RuntimeExpr>,
    },
    IfLet {
        pattern: RuntimePattern,
        expr: Box<RuntimeExpr>,
        guard: Option<Box<RuntimeExpr>>,
        then_expr: Box<RuntimeExpr>,
        else_expr: Box<RuntimeExpr>,
    },
    Match {
        scrutinee: Box<RuntimeExpr>,
        arms: Vec<RuntimeExprMatchArm>,
    },
    /// Core `Reduction.unchanged` construction; no anonymous record or empty
    /// sequence is fabricated below the accepted call-result type.
    ReductionUnchanged {
        state: Box<RuntimeExpr>,
    },
}

/// Final plan-local callback binding for one content effect site.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeDialogueContentEffectBindingExpr {
    pub site: crate::runtime_id::RuntimeDialogueEffectSiteId,
    pub state: crate::runtime_id::RuntimeCallableStateId,
    pub captures: Vec<RuntimeExpr>,
}

/// The checked callback schedule. Only map preserves input cardinality.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeTransformKind {
    VecMap,
    SeqMap,
    ArrayMap,
    SliceMap,
    OptionMap,
    ResultMap,
    Filter,
}

/// One call operand in resolved runtime order.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeCallArgument {
    value: RuntimeExpr,
    mode: RuntimeCallArgumentMode,
    abi_position: u32,
}

impl RuntimeCallArgument {
    pub(crate) const fn from_admitted_parts(
        value: RuntimeExpr,
        mode: RuntimeCallArgumentMode,
        abi_position: u32,
    ) -> Self {
        Self {
            value,
            mode,
            abi_position,
        }
    }

    #[must_use]
    pub const fn value(&self) -> &RuntimeExpr {
        &self.value
    }

    #[must_use]
    pub const fn mode(&self) -> RuntimeCallArgumentMode {
        self.mode
    }

    /// Returns the first logical ABI position occupied by this source
    /// argument. A spread argument occupies the statically admitted range
    /// beginning at this position; source evaluation remains in vector order.
    #[must_use]
    pub const fn abi_position(&self) -> u32 {
        self.abi_position
    }
}

/// Closed call-edge modifier after argument order has been resolved.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeCallArgumentMode {
    Value,
    Spread,
}

impl RuntimeExpr {
    /// Returns whether this expression can use the allocation-light scalar pure evaluator.
    pub fn supports_scalar_pure_eval(&self) -> bool {
        match self.kind() {
            RuntimeExprKind::Value(
                RuntimeValue::Bool(_)
                | RuntimeValue::Int(_)
                | RuntimeValue::UInt(_)
                | RuntimeValue::F16(_)
                | RuntimeValue::BF16(_)
                | RuntimeValue::F128(_)
                | RuntimeValue::F32(_)
                | RuntimeValue::F64(_),
            )
            | RuntimeExprKind::Local(_) => true,
            RuntimeExprKind::Let { expr, body, .. } => {
                expr.supports_scalar_pure_eval() && body.supports_scalar_pure_eval()
            }
            RuntimeExprKind::Scope { body, .. } => body.supports_scalar_pure_eval(),
            RuntimeExprKind::Unary { expr, .. } => expr.supports_scalar_pure_eval(),
            RuntimeExprKind::Binary { lhs, rhs, .. } => {
                lhs.supports_scalar_pure_eval() && rhs.supports_scalar_pure_eval()
            }
            RuntimeExprKind::If {
                condition,
                then_expr,
                else_expr,
            } => {
                condition.supports_scalar_pure_eval()
                    && then_expr.supports_scalar_pure_eval()
                    && else_expr.supports_scalar_pure_eval()
            }
            RuntimeExprKind::Value(_)
            | RuntimeExprKind::Agent(_)
            | RuntimeExprKind::EntityRef(_)
            | RuntimeExprKind::Tuple(_)
            | RuntimeExprKind::DialogueContent { .. }
            | RuntimeExprKind::FormatContent { .. }
            | RuntimeExprKind::CharacterDialogue { .. }
            | RuntimeExprKind::BracketSeq(_)
            | RuntimeExprKind::RepeatSeq { .. }
            | RuntimeExprKind::ArrayFromVec { .. }
            | RuntimeExprKind::RegistryRead { .. }
            | RuntimeExprKind::Range { .. }
            | RuntimeExprKind::NominalRecord(_)
            | RuntimeExprKind::Variant { .. }
            | RuntimeExprKind::Field { .. }
            | RuntimeExprKind::PresentationHandleMethod { .. }
            | RuntimeExprKind::ProjectTuple { .. }
            | RuntimeExprKind::ProjectRecord { .. }
            | RuntimeExprKind::Assign { .. }
            | RuntimeExprKind::Call { .. }
            | RuntimeExprKind::MakeCallable { .. }
            | RuntimeExprKind::SpecializeCallable { .. }
            | RuntimeExprKind::ApplyGroup { .. }
            | RuntimeExprKind::TraitCall { .. }
            | RuntimeExprKind::PureCall { .. }
            | RuntimeExprKind::Sum { .. }
            | RuntimeExprKind::SequencePopFront { .. }
            | RuntimeExprKind::SequencePush { .. }
            | RuntimeExprKind::SequencePopBack { .. }
            | RuntimeExprKind::IfLet { .. }
            | RuntimeExprKind::Match { .. }
            | RuntimeExprKind::ReductionUnchanged { .. } => false,
        }
    }
}

impl fmt::Display for RuntimeExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind() {
            RuntimeExprKind::Value(value) => f.write_str(&runtime_value_label(value)),
            RuntimeExprKind::Agent(agent) => write!(f, "agent/{:?}", agent.constructor()),
            RuntimeExprKind::Local(read) => write!(f, "local#{}", read.local()),
            RuntimeExprKind::RegistryRead { key, kind } => {
                write!(f, "'{}", key.scope().as_str())?;
                for segment in key.segments() {
                    write!(f, ".{}", segment.as_str())?;
                }
                if *kind == crate::effect::RuntimeRegistryReadKind::Optional {
                    f.write_str("?")?;
                }
                Ok(())
            }
            RuntimeExprKind::SequencePopFront { place } => match place {
                RuntimeMutablePlace::Local(local) => {
                    write!(f, "vec_pop_front/local#{local}")
                }
                RuntimeMutablePlace::Fields { base, fields } => {
                    write!(f, "vec_pop_front/local#{base}")?;
                    for field in fields {
                        write!(f, ".field#{}", field.zero_based())?;
                    }
                    Ok(())
                }
            },
            RuntimeExprKind::SequencePush { place, .. } => match place {
                RuntimeMutablePlace::Local(local) => {
                    write!(f, "vec_push/local#{local}")
                }
                RuntimeMutablePlace::Fields { base, fields } => {
                    write!(f, "vec_push/local#{base}")?;
                    for field in fields {
                        write!(f, ".field#{}", field.zero_based())?;
                    }
                    Ok(())
                }
            },
            RuntimeExprKind::SequencePopBack { place } => match place {
                RuntimeMutablePlace::Local(local) => {
                    write!(f, "vec_pop_back/local#{local}")
                }
                RuntimeMutablePlace::Fields { base, fields } => {
                    write!(f, "vec_pop_back/local#{base}")?;
                    for field in fields {
                        write!(f, ".field#{}", field.zero_based())?;
                    }
                    Ok(())
                }
            },
            RuntimeExprKind::EntityRef(target) => write!(f, "@{}", target.runtime_label()),
            RuntimeExprKind::Let { binding, .. } => write!(f, "let local#{binding}"),
            RuntimeExprKind::Scope { identity, .. } => match identity.name() {
                Some(name) => write!(f, "scope {}", name.as_str()),
                None => f.write_str("scope"),
            },
            RuntimeExprKind::Tuple(items) => write!(f, "tuple/{}", items.len()),
            RuntimeExprKind::DialogueContent {
                template,
                values,
                effects,
            } => {
                write!(
                    f,
                    "dialogue_content/{template}/{}+{}",
                    values.len(),
                    effects.len()
                )
            }
            RuntimeExprKind::FormatContent {
                template,
                attempt,
                operands,
                project_method,
                project_option,
            } => {
                write!(
                    f,
                    "format_content/{template}/attempt={attempt:?}/{}/project={project_method:?}/option={project_option}",
                    operands.len(),
                )
            }
            RuntimeExprKind::CharacterDialogue {
                operation, fields, ..
            } => write!(f, "character_dialogue/{operation:?}/{}", fields.len()),
            RuntimeExprKind::BracketSeq(items) => write!(f, "bracket_seq/{}", items.len()),
            RuntimeExprKind::RepeatSeq { len, .. } => write!(f, "repeat_seq/{len}"),
            RuntimeExprKind::ArrayFromVec { .. } => f.write_str("array_from_vec"),
            RuntimeExprKind::Range { inclusive, .. } => f.write_str(if *inclusive {
                "range/inclusive"
            } else {
                "range"
            }),
            RuntimeExprKind::NominalRecord(record) => {
                write!(f, "nominal_record/{}", record.initializers().len())
            }
            RuntimeExprKind::Variant { ordinal, .. } => write!(f, "variant#{ordinal}"),
            RuntimeExprKind::Field { field, .. } => write!(f, ".{}", field.label()),
            RuntimeExprKind::PresentationHandleMethod { method, .. } => {
                write!(f, "presentation.handle.{method:?}()")
            }
            RuntimeExprKind::ProjectTuple { ordinal, .. } => write!(f, ".{ordinal}"),
            RuntimeExprKind::ProjectRecord { ordinal, .. } => write!(f, ".#{ordinal}"),
            RuntimeExprKind::Assign { place, .. } => {
                write!(f, "assign {place:?}")
            }
            RuntimeExprKind::Call { callee, .. } => write!(f, "{callee}()"),
            RuntimeExprKind::MakeCallable { state, captures } => {
                write!(f, "callable#{state}/retained{}", captures.len())
            }
            RuntimeExprKind::SpecializeCallable { specialization, .. } => {
                write!(f, "specialize#{specialization}")
            }
            RuntimeExprKind::ApplyGroup { .. } => f.write_str("apply"),
            RuntimeExprKind::TraitCall { callable, .. } => write!(f, "trait#{}()", callable.0),
            RuntimeExprKind::PureCall { helper, .. } => write!(f, "pure#{}()", helper.0),
            RuntimeExprKind::Sum { .. } => f.write_str("sum"),
            RuntimeExprKind::Unary { op, .. } => f.write_str(op.as_label()),
            RuntimeExprKind::Binary { op, .. } => f.write_str(op.as_label()),
            RuntimeExprKind::If { .. } => f.write_str("if"),
            RuntimeExprKind::IfLet { .. } => f.write_str("if let"),
            RuntimeExprKind::Match { .. } => f.write_str("match"),
            RuntimeExprKind::ReductionUnchanged { .. } => f.write_str("Reduction.unchanged"),
        }
    }
}

impl fmt::Display for RuntimeUnaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_label())
    }
}

impl fmt::Display for RuntimeBinaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_label())
    }
}

/// One value-producing `match` arm in a runtime expression.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeExprMatchArm {
    pattern: RuntimePattern,
    guard: Option<RuntimeExpr>,
    value: RuntimeExpr,
}

impl RuntimeExprMatchArm {
    pub(crate) const fn from_admitted_parts(
        pattern: RuntimePattern,
        guard: Option<RuntimeExpr>,
        value: RuntimeExpr,
    ) -> Self {
        Self {
            pattern,
            guard,
            value,
        }
    }

    pub const fn pattern(&self) -> &RuntimePattern {
        &self.pattern
    }

    pub const fn guard(&self) -> Option<&RuntimeExpr> {
        self.guard.as_ref()
    }

    pub const fn value(&self) -> &RuntimeExpr {
        &self.value
    }
}

/// Unary operator supported by the Sans I/O expression evaluator.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimeUnaryOp {
    Not,
    Neg,
}

impl RuntimeUnaryOp {
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Not => "!",
            Self::Neg => "-",
        }
    }
}

/// Binary operator supported by the Sans I/O expression evaluator.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimeBinaryOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    And,
    Or,
    Rem,
}

impl RuntimeBinaryOp {
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::And => "&&",
            Self::Or => "||",
            Self::Rem => "%",
        }
    }

    pub(crate) fn compare<T: RuntimeDeterministicNumeric + PartialOrd>(
        self,
        lhs: T,
        rhs: T,
    ) -> bool {
        match self {
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Gt => lhs > rhs,
            Self::Ge => lhs >= rhs,
            _ => unreachable!("only ordered comparison operators reach comparison"),
        }
    }

    pub(crate) fn unsupported_error(
        self,
        lhs: &RuntimeValue,
        rhs: &RuntimeValue,
    ) -> RuntimeEvalError {
        RuntimeEvalError::UnsupportedBinary {
            op: self,
            lhs: runtime_value_label(lhs),
            rhs: runtime_value_label(rhs),
        }
    }
}

/// Native lexical storage. Live environments cannot be duplicated without
/// selecting and checking their unrestricted captures.
///
/// ```compile_fail
/// use arcweft_core::value::RuntimeEnv;
/// fn copy(env: &RuntimeEnv) { let _: RuntimeEnv = env.clone(); }
/// ```
/// ```compile_fail
/// use arcweft_core::value::RuntimeEnv;
/// let _: RuntimeEnv = serde_json::from_str("{}").unwrap();
/// ```
#[derive(Debug, Deserialize, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: InertRuntimeValueStorage, RuntimePlaceStorage<V>: Serialize, G: Serialize",
        deserialize = "V: InertRuntimeValueStorage, RuntimePlaceStorage<V>: Deserialize<'de>, G: Deserialize<'de>"
    )
)]
pub struct RuntimeEnv<V = RuntimeValue, G = crate::presentation::RuntimePresentationScopeBinding> {
    #[serde(deserialize_with = "env::decode_lexical_rows")]
    scopes: Vec<RuntimeScope<V, G>>,
    #[serde(skip)]
    spare_scopes: Vec<RuntimeScope<V, G>>,
    assignment_discards: crate::line_task::RuntimeHandleDropAuthorization,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "T: InertRuntimeValueStorage, RuntimePlaceStorage<T>: Serialize, G: Serialize",
        deserialize = "T: InertRuntimeValueStorage, RuntimePlaceStorage<T>: Deserialize<'de>, G: Deserialize<'de>"
    )
)]
struct RuntimeScope<T = RuntimeValue, G = crate::presentation::RuntimePresentationScopeBinding> {
    identity: RuntimeScopeIdentity,
    presentation_scope: Option<G>,
    flow_registry: Option<crate::effect::RuntimeScopeRegistry>,
    function_context: RuntimeScopeFunctionContext,
    #[serde(deserialize_with = "env::decode_lexical_rows")]
    slots: Vec<RuntimeLocalSlot<T>>,
}

impl<T, G> Default for RuntimeScope<T, G> {
    fn default() -> Self {
        Self {
            identity: RuntimeScopeIdentity::default(),
            presentation_scope: None,
            flow_registry: None,
            function_context: RuntimeScopeFunctionContext::default(),
            slots: Vec::new(),
        }
    }
}

/// Lexical inheritance or the authenticated execution context of a function.
/// Suspended operations retain this same context independently of later calls.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum RuntimeScopeFunctionContext {
    #[default]
    Lexical,
    Function {
        #[serde(with = "crate::plan::code::function_coordinate")]
        site: crate::runtime_id::RuntimeFunctionSiteId,
        input_order: std::sync::Arc<RuntimeInputOrder>,
        #[serde(with = "crate::program_types::effect_instantiation_lease")]
        instantiation:
            Option<std::sync::Arc<crate::program_types::RuntimeFunctionEffectInstantiation>>,
    },
}

/// One declaration identity and its current complete or partial place storage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(bound(
    serialize = "RuntimePlaceStorage<T>: Serialize",
    deserialize = "RuntimePlaceStorage<T>: Deserialize<'de>"
))]
pub struct RuntimeLocalSlot<T = RuntimeValue> {
    local: RuntimeLocalDeclarationId,
    value: RuntimePlaceStorage<T>,
}

impl<T> RuntimeLocalSlot<T> {
    pub(crate) const fn new(
        local: RuntimeLocalDeclarationId,
        value: RuntimePlaceStorage<T>,
    ) -> Self {
        Self { local, value }
    }
    pub const fn local(&self) -> RuntimeLocalDeclarationId {
        self.local
    }
    pub const fn storage(&self) -> &RuntimePlaceStorage<T> {
        &self.value
    }
    pub fn into_values(self) -> Vec<T> {
        self.value.into_values()
    }
}

impl RuntimeLocalSlot<AwbcRuntimeValueSnapshot> {
    pub(crate) fn into_admitted_live_for_program<'a>(
        self,
        owner: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> Result<RuntimeLocalSlot, AwbcRuntimeValueSnapshotError> {
        let owner = owner.into();
        Ok(RuntimeLocalSlot::new(
            self.local,
            self.value.into_admitted_live_for_program(owner)?,
        ))
    }
}

impl From<RuntimeLocalBinding> for RuntimeLocalSlot {
    fn from(binding: RuntimeLocalBinding) -> Self {
        Self::new(binding.local, binding.value.into())
    }
}

/// Pure runtime program consumed by the minimal Sans I/O engine.

#[derive(Clone, Debug, Error, PartialEq)]
pub enum RuntimeEvalError {
    #[error(transparent)]
    FlowInvocation(Box<crate::plan::RuntimeFlowInvocationError>),
    #[error(transparent)]
    ExternalArguments(#[from] Box<crate::pure::RuntimeExternalCallArgumentError>),
    #[error(transparent)]
    Quantity(#[from] RuntimeOpaqueValueError),
    #[error(transparent)]
    ValueOwnership(#[from] ownership::RuntimeValueOwnershipAdmissionError),
    #[error("input capture repeats local {local:?}")]
    DuplicateLocalCapture { local: RuntimeLocalDeclarationId },
    #[error("native task request evaluation failed: {message}")]
    HostTaskRequest { message: String },
    #[error(transparent)]
    Presentation(#[from] crate::presentation::RuntimePresentationError),
    #[error(transparent)]
    PresentationLayout(#[from] crate::presentation::RuntimePresentationResourceLayoutError),
    #[error(transparent)]
    Scope(#[from] crate::scope::RuntimeScopeExitError),
    #[error("native work admission failed: {source}")]
    NativeWorkAdmission {
        #[source]
        source: Box<AwbcRuntimeValueSnapshotError>,
    },
    #[error("registry read has no reached execution scope")]
    RegistryReadContextRequired,
    #[error("registry read admission failed: {0}")]
    RegistryReadAdmission(#[source] Box<AwbcRuntimeValueSnapshotError>),
    #[error(transparent)]
    RootRuntime(Box<crate::root::RootRuntimeError>),
    #[error(transparent)]
    IteratorWitness(#[from] RuntimeIteratorWitnessError),
    #[error("program {program} input {position} cannot transfer detached custody: {source}")]
    ProgramInputCustody {
        program: arcweft_id::runtime_program::RuntimePureProgramId,
        position: usize,
        #[source]
        source: ownership::RuntimeDetachedValueError,
    },
    #[error(transparent)]
    DetachedValueCustody(#[from] ownership::RuntimeDetachedValueError),
    #[error(transparent)]
    RecoverableExpression(#[from] RuntimeExpressionFailure),
    #[error("runtime fiber/execution identity space is exhausted")]
    FiberIdentityOverflow,
    #[error("scheduled dialogue callback has an invalid runtime lifecycle state")]
    InvalidScheduledLineTaskState,
    #[error("scheduled callback action has no live typed capture packet")]
    MissingScheduledCapturePacket,
    #[error("scheduled callback action has more than one live typed capture packet")]
    AmbiguousScheduledCapturePacket,
    #[error("scheduled callback action has more than one schedule owner")]
    AmbiguousScheduledCaptureOwner,
    #[error("scheduled callback affine capture graph violates its typed ownership packet")]
    InvalidScheduledCaptureGraph,
    #[error("unknown runtime binding `{0}`")]
    UnknownBinding(String),
    #[error("unknown runtime local declaration {0}")]
    UnknownLocal(RuntimeLocalDeclarationId),
    #[error("runtime local declaration {0} has no initialized value")]
    UninitializedLocal(RuntimeLocalDeclarationId),
    #[error("discarded runtime value has an invalid affine handle graph")]
    InvalidDiscardGraph,
    #[error("runtime local {0} contains an affine value and cannot be copied")]
    AffineLocalCopy(RuntimeLocalDeclarationId),
    #[error(transparent)]
    GuardReadInventory(#[from] RuntimeExprFreeLocalError),
    #[error("guard local {local} moves a pattern binding while later arms retain the scrutinee")]
    GuardMovedPatternBinding { local: RuntimeLocalDeclarationId },
    #[error("guard local {local} has no selected Copy obligation")]
    MissingGuardCopyRequirement { local: RuntimeLocalDeclarationId },
    #[error("a runtime expression literal contains an affine value and cannot be copied")]
    AffineLiteralCopy,
    #[error("an affine field cannot be copied by inspection")]
    AffineFieldCopy,
    #[error("unknown runtime plan type {0}")]
    UnknownPlanType(RuntimePlanTypeId),
    #[error("runtime plan type {0} has no nominal-record domain")]
    MissingNominalRecordDomain(RuntimePlanTypeId),
    #[error(transparent)]
    VariantCase(#[from] crate::plan::RuntimePlanVariantCaseError),
    #[error("runtime DialogueContent construction failed: {0}")]
    DialogueContentConstruction(String),
    #[error("runtime DialogueContent construction requires an artifact-bound plan")]
    DialogueContentUnboundArtifact,
    #[error("runtime CharacterDialogue construction requires an accepted generation producer")]
    CharacterDialogueProducerUnavailable,
    #[error("runtime CharacterDialogue construction failed: {0}")]
    CharacterDialogueConstruction(String),
    #[error("recording `{}` is absent from the dialogue voice catalog", .0.as_str())]
    MissingDialogueVoice(arcweft_id::VoiceResourceId),
    #[error(
        "runtime DialogueContent evaluated binding count {actual} does not match template count {expected}"
    )]
    DialogueContentBindingCount { expected: usize, actual: usize },
    #[error("runtime plan has no dialogue content template manifest for {template}")]
    MissingDialogueTemplateManifest {
        template: crate::runtime_id::RuntimeDialogueContentTemplateId,
    },
    #[error("runtime plan type {0} is not valid for this expression kind")]
    InvalidExpressionType(RuntimePlanTypeId),
    #[error(transparent)]
    PlanValueType(#[from] RuntimePlanValueTypeError),
    #[error("cannot construct Array type {ty} from {actual}")]
    ArrayConstruction {
        ty: RuntimePlanTypeId,
        actual: String,
    },
    #[error("nominal record type {ty} has no initializer for field {field}")]
    MissingRecordInitializer {
        ty: RuntimePlanTypeId,
        field: RuntimeRecordFieldId,
    },
    #[error("expected bool expression, found {0}")]
    ExpectedBool(String),
    #[error("expected integer expression, found {0}")]
    ExpectedInt(String),
    #[error("expected a boolean or numeric scalar, found {0}")]
    ExpectedPureScalar(String),
    #[error("expected entity reference expression, found {0}")]
    ExpectedEntityRef(String),
    #[error(transparent)]
    DynamicFlowTarget(#[from] crate::plan::RuntimeFlowTargetError),
    #[error("expected bracket sequence expression, found {0}")]
    ExpectedBracketSeq(String),
    #[error("expected a mutable runtime sequence, found {0}")]
    ExpectedSequence(String),
    #[error("runtime range is invalid: {reason}")]
    InvalidRange { reason: String },
    #[error("field `{field}` does not exist on {value}")]
    MissingField { field: String, value: String },
    #[error("cannot assign field `{field}` on {value}")]
    InvalidFieldAssignment { field: String, value: String },
    #[error("spread argument requires a tuple or bracket sequence, found {0}")]
    InvalidSpread(String),
    #[error("spread argument cannot be evaluated outside a call argument list")]
    SpreadOutsideCall,
    #[error("expected runtime function expression, found {0}")]
    ExpectedFunction(String),
    #[error("runtime function expected {expected} argument(s), found {found}")]
    FunctionArgumentCount { expected: usize, found: usize },
    #[error("pure helper `{helper}` requires a homogeneous {element:?} signature")]
    NumericSignatureMismatch {
        helper: String,
        element: RuntimePureOutputType,
    },
    #[error("pure batch cannot address {rows} rows with i64 indices")]
    BatchRowCount { rows: usize },
    #[error("pure batch has {inputs} inputs for {rows} rows of arity {arity}")]
    BatchShape {
        inputs: usize,
        rows: usize,
        arity: usize,
    },
    #[error("pure batch requires {rows} output slots, got {outputs}")]
    BatchOutputCount { rows: usize, outputs: usize },
    #[error("pure batch for `{helper}` belongs to another admitted plan")]
    ForeignBatchPlan { helper: String },
    #[error(transparent)]
    FunctionApply(#[from] RuntimeFunctionApplyError),
    #[error(transparent)]
    Callable(#[from] RuntimeCallableValueError),
    #[error("structured function site {site} belongs to a different admitted runtime plan")]
    ForeignStructuredFunction { site: RuntimeFunctionSiteId },
    #[error("runtime defer site {site} has no executable body in this plan")]
    UnknownDeferredSite {
        site: crate::runtime_id::RuntimeDeferSiteId,
    },
    #[error("structured function site {site} exhausted without a typed return")]
    FunctionFallthrough { site: RuntimeFunctionSiteId },
    #[error("structured function site {site} capture local {local} is not bound")]
    UnboundStructuredCapture {
        site: RuntimeFunctionSiteId,
        local: RuntimeLocalDeclarationId,
    },
    #[error(
        "runtime pure helper `{helper}` expected at most {max} fast-path argument(s), found {found}"
    )]
    TooManyPureArgs {
        helper: String,
        max: usize,
        found: usize,
    },
    #[error("runtime pure helper id {0} does not exist")]
    UnknownPureHelper(usize),
    #[error("runtime trait method id {0} does not exist")]
    UnknownTraitMethod(usize),
    #[error("trait method `{method}` expected {expected} argument(s), found {found}")]
    TraitMethodArgumentCount {
        method: String,
        expected: usize,
        found: usize,
    },
    #[error("trait method `{method}` cannot update receiver `{receiver}`")]
    InvalidTraitReceiverUpdate { method: String, receiver: String },
    #[error("signed integer {0:?} cannot be represented in an i64 sum")]
    SignedSumOutOfRange(RuntimeInt),
    #[error("unsigned integer {0:?} cannot be represented in an i64 sum")]
    UnsignedSumOutOfRange(RuntimeUInt),
    #[error("operator `{op}` is not supported for {lhs} and {rhs}")]
    UnsupportedBinary {
        op: RuntimeBinaryOp,
        lhs: String,
        rhs: String,
    },
    #[error("operator `{op}` is not supported for {value}")]
    UnsupportedUnary { op: RuntimeUnaryOp, value: String },
    #[error("pure helper `{name}` cannot evaluate {reason}")]
    UnsupportedPure { name: String, reason: String },
    #[error("standalone VM invocation of {name} exhausted its {max_ops}-operation budget")]
    PureBudgetExhausted { name: String, max_ops: usize },
    #[error("standalone VM invocation of {name} failed: {source}")]
    PureInvocationFailed {
        name: String,
        #[source]
        source: Box<crate::step::RuntimeDiagnostic>,
    },
    #[error("pattern did not match {0}")]
    PatternMismatch(String),
    #[error(transparent)]
    Pattern(#[from] crate::pattern::RuntimePatternMatchError),
    #[error("pattern binds `{0}` more than once")]
    DuplicateBinding(String),
    #[error("break value can only be consumed by a value-producing loop")]
    BreakValueOutsideValueLoop,
    #[error("loop control `{0}` reached a non-loop runtime context")]
    MisplacedLoopControl(&'static str),
    #[error("audio command error: {0}")]
    Audio(String),
    #[error(transparent)]
    StreamYield(#[from] crate::stream::RuntimeStreamYieldError),
    #[error("runtime effect error: {0}")]
    Effect(String),
    #[error("Agent value construction failed: {0}")]
    AgentConstruction(String),
    #[error("audio command expected {expected}, found {actual}")]
    AudioValue {
        expected: &'static str,
        actual: String,
    },
}

impl From<crate::root::RootRuntimeError> for RuntimeEvalError {
    fn from(error: crate::root::RootRuntimeError) -> Self {
        Self::RootRuntime(Box::new(error))
    }
}

/// A checked language-expression failure that a selected formatter may retain
/// as a failed display attempt. Other runtime errors remain fatal.
#[derive(Clone, Debug, Error, PartialEq)]
pub enum RuntimeExpressionFailure {
    #[error("division by zero")]
    DivisionByZero,
    #[error("core.option.unwrap called on None")]
    OptionUnwrapNone,
    #[error("index {index} is outside length {length}")]
    IndexOutOfBounds { index: String, length: usize },
}

impl RuntimeEvalError {
    pub const fn recoverable_expression(&self) -> Option<&RuntimeExpressionFailure> {
        match self {
            Self::RecoverableExpression(failure) => Some(failure),
            _ => None,
        }
    }
}

impl RuntimePayload {
    pub const fn new(value: RuntimeValue) -> Self {
        Self(value)
    }

    pub const fn value(&self) -> &RuntimeValue {
        &self.0
    }

    pub fn into_value(self) -> RuntimeValue {
        self.0
    }

    pub fn label(&self) -> String {
        runtime_value_label(&self.0)
    }
}

impl From<RuntimeValue> for RuntimePayload {
    fn from(value: RuntimeValue) -> Self {
        Self(value)
    }
}

impl From<RuntimePayload> for RuntimeValue {
    fn from(payload: RuntimePayload) -> Self {
        payload.into_value()
    }
}

impl From<String> for RuntimePayload {
    fn from(value: String) -> Self {
        Self(RuntimeValue::String(value))
    }
}

impl From<&str> for RuntimePayload {
    fn from(value: &str) -> Self {
        Self(RuntimeValue::String(value.to_owned()))
    }
}

pub(crate) fn evaluate_unary(
    op: RuntimeUnaryOp,
    value: RuntimeValue,
) -> Result<RuntimeValue, RuntimeEvalError> {
    match (op, value) {
        (RuntimeUnaryOp::Not, RuntimeValue::Bool(value)) => Ok(RuntimeValue::Bool(!value)),
        (RuntimeUnaryOp::Neg, RuntimeValue::Int(value)) => {
            Ok(RuntimeValue::Int(evaluate_signed_integer_neg(value)))
        }
        (RuntimeUnaryOp::Neg, RuntimeValue::F16(value)) => Ok(RuntimeValue::F16(-value)),
        (RuntimeUnaryOp::Neg, RuntimeValue::BF16(value)) => Ok(RuntimeValue::BF16(-value)),
        (RuntimeUnaryOp::Neg, RuntimeValue::F128(value)) => Ok(RuntimeValue::F128(-value)),
        (RuntimeUnaryOp::Neg, RuntimeValue::F32(value)) => Ok(RuntimeValue::F32(-value)),
        (RuntimeUnaryOp::Neg, RuntimeValue::F64(value)) => Ok(RuntimeValue::F64(-value)),
        (RuntimeUnaryOp::Neg, RuntimeValue::Opaque(value)) => {
            let quantity = RuntimeQuantity::from_value(&value)
                .and_then(RuntimeQuantity::checked_neg)
                .ok_or_else(|| RuntimeEvalError::UnsupportedUnary {
                    op,
                    value: format!("opaque/{}", value.producer().as_str()),
                })?;
            Ok(quantity.into_runtime_value(value.semantic_identity())?)
        }
        (op, value) => Err(RuntimeEvalError::UnsupportedUnary {
            op,
            value: runtime_value_label(&value),
        }),
    }
}

pub(crate) fn evaluate_binary(
    lhs: RuntimeValue,
    op: RuntimeBinaryOp,
    rhs: RuntimeValue,
) -> Result<RuntimeValue, RuntimeEvalError> {
    match op {
        RuntimeBinaryOp::Eq => Ok(RuntimeValue::Bool(lhs == rhs)),
        RuntimeBinaryOp::Ne => Ok(RuntimeValue::Bool(lhs != rhs)),
        RuntimeBinaryOp::And => match (lhs, rhs) {
            (RuntimeValue::Bool(lhs), RuntimeValue::Bool(rhs)) => {
                Ok(RuntimeValue::Bool(lhs && rhs))
            }
            (lhs, rhs) => Err(op.unsupported_error(&lhs, &rhs)),
        },
        RuntimeBinaryOp::Or => match (lhs, rhs) {
            (RuntimeValue::Bool(lhs), RuntimeValue::Bool(rhs)) => {
                Ok(RuntimeValue::Bool(lhs || rhs))
            }
            (lhs, rhs) => Err(op.unsupported_error(&lhs, &rhs)),
        },
        RuntimeBinaryOp::Lt | RuntimeBinaryOp::Le | RuntimeBinaryOp::Gt | RuntimeBinaryOp::Ge => {
            match (lhs, rhs) {
                (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                    evaluate_signed_integer_compare(lhs, op, rhs).map(RuntimeValue::Bool)
                }
                (RuntimeValue::UInt(lhs), RuntimeValue::UInt(rhs)) => {
                    evaluate_unsigned_integer_compare(lhs, op, rhs).map(RuntimeValue::Bool)
                }
                (RuntimeValue::F16(lhs), RuntimeValue::F16(rhs)) => {
                    Ok(RuntimeValue::Bool(op.compare(lhs, rhs)))
                }
                (RuntimeValue::BF16(lhs), RuntimeValue::BF16(rhs)) => {
                    Ok(RuntimeValue::Bool(op.compare(lhs, rhs)))
                }
                (RuntimeValue::F128(lhs), RuntimeValue::F128(rhs)) => {
                    Ok(RuntimeValue::Bool(op.compare(lhs, rhs)))
                }
                (RuntimeValue::F32(lhs), RuntimeValue::F32(rhs)) => {
                    Ok(RuntimeValue::Bool(op.compare(lhs, rhs)))
                }
                (RuntimeValue::F64(lhs), RuntimeValue::F64(rhs)) => {
                    Ok(RuntimeValue::Bool(op.compare(lhs, rhs)))
                }
                (lhs, rhs) => Err(op.unsupported_error(&lhs, &rhs)),
            }
        }
        RuntimeBinaryOp::Add
        | RuntimeBinaryOp::Sub
        | RuntimeBinaryOp::Mul
        | RuntimeBinaryOp::Div
        | RuntimeBinaryOp::Rem => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                evaluate_signed_integer_op(lhs, op, rhs).map(RuntimeValue::Int)
            }
            (RuntimeValue::UInt(lhs), RuntimeValue::UInt(rhs)) => {
                evaluate_unsigned_integer_op(lhs, op, rhs).map(RuntimeValue::UInt)
            }
            (RuntimeValue::F16(lhs), RuntimeValue::F16(rhs)) => {
                evaluate_numeric_op(lhs, op, rhs).map(RuntimeValue::F16)
            }
            (RuntimeValue::BF16(lhs), RuntimeValue::BF16(rhs)) => {
                evaluate_numeric_op(lhs, op, rhs).map(RuntimeValue::BF16)
            }
            (RuntimeValue::F128(lhs), RuntimeValue::F128(rhs)) => {
                evaluate_numeric_op(lhs, op, rhs).map(RuntimeValue::F128)
            }
            (RuntimeValue::F32(lhs), RuntimeValue::F32(rhs)) => {
                evaluate_numeric_op(lhs, op, rhs).map(RuntimeValue::F32)
            }
            (RuntimeValue::F64(lhs), RuntimeValue::F64(rhs)) => {
                evaluate_numeric_op(lhs, op, rhs).map(RuntimeValue::F64)
            }
            (lhs, rhs) => Err(op.unsupported_error(&lhs, &rhs)),
        },
    }
}

impl RuntimeIntrinsic {
    /// Executes the intrinsic families that operate on values alone.
    /// A missing result leaves all arguments for the caller's backend.
    /// Ownership and iterator operations may consume their inputs on success.
    ///
    /// # Errors
    /// Returns the selected operation's type, bounds or ownership error.
    pub fn evaluate_values(
        self,
        args: &mut Vec<RuntimeValue>,
    ) -> Result<Option<RuntimeValue>, RuntimeEvalError> {
        match self {
            Self::Add => match args.as_slice() {
                [RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)] => evaluate_binary(
                    RuntimeValue::Int(*lhs),
                    RuntimeBinaryOp::Add,
                    RuntimeValue::Int(*rhs),
                )
                .map(Some),
                _ => Ok(None),
            },
            Self::CoreRange => evaluate_core_range_intrinsic(args).map(Some),
            Self::CoreRequireUnrestricted | Self::CoreRequireReplaySafe => {
                evaluate_ownership_intrinsic(self, args)
            }
            Self::CoreSeqLen | Self::CoreSeqSum(_) | Self::CoreFanoutInputs => {
                evaluate_collection_intrinsic(self, args)
            }
            Self::StdFloat(_) => evaluate_std_float_intrinsic(self, args),
            Self::String(_) => evaluate_string_intrinsic(self, args),
            Self::VecWithCapacity
            | Self::StringWithCapacity
            | Self::BytesWithCapacity
            | Self::VecReserve
            | Self::StringReserve
            | Self::BytesReserve
            | Self::VecShrinkTo
            | Self::StringShrinkTo
            | Self::BytesShrinkTo
            | Self::VecShrink
            | Self::StringShrink
            | Self::BytesShrink => evaluate_capacity_intrinsic(self, args),
            Self::CoreIndex => evaluate_index_intrinsic(self, args),
            Self::CoreIterCollect
            | Self::CoreRangeIntoIter
            | Self::CoreSeqIntoIter
            | Self::CoreStreamIntoIter
            | Self::CoreVecIntoIter
            | Self::CoreArrayIntoIter
            | Self::CoreSliceIntoIter
            | Self::CoreTupleIntoIter
            | Self::CoreIterNext
            | Self::CoreOptionIsSome
            | Self::CoreOptionUnwrap => evaluate_core_iterator_intrinsic(self, args).transpose(),
            Self::StdOptionContext
            | Self::StdOptionWithContext
            | Self::StdResultContext
            | Self::StdResultWithContext
            | Self::Math(_) => Ok(None),
        }
    }
}

pub fn evaluate_std_float_intrinsic(
    intrinsic: RuntimeIntrinsic,
    args: &[RuntimeValue],
) -> Result<Option<RuntimeValue>, RuntimeEvalError> {
    match intrinsic {
        RuntimeIntrinsic::StdFloat(id) => float::evaluate(id, args).map(Some),
        _ => Ok(None),
    }
}

pub fn evaluate_string_intrinsic(
    intrinsic: RuntimeIntrinsic,
    args: &[RuntimeValue],
) -> Result<Option<RuntimeValue>, RuntimeEvalError> {
    let value = match (intrinsic, args) {
        (RuntimeIntrinsic::String(operation), [RuntimeValue::String(value)]) => {
            operation.evaluate(value)?
        }
        (RuntimeIntrinsic::String(_), _) => {
            return Err(RuntimeEvalError::UnsupportedPure {
                name: intrinsic.as_label().to_owned(),
                reason: "expected one String receiver".to_owned(),
            });
        }
        _ => return Ok(None),
    };
    Ok(Some(value))
}

/// Evaluates the closed capacity surface. Capacity is not observable, but
/// selected operands still have to be evaluated and checked exactly once.
pub fn evaluate_capacity_intrinsic(
    intrinsic: RuntimeIntrinsic,
    args: &[RuntimeValue],
) -> Result<Option<RuntimeValue>, RuntimeEvalError> {
    let Some((family, operation)) = intrinsic.capacity_contract() else {
        return Ok(None);
    };
    let wrong_args = || RuntimeEvalError::UnsupportedPure {
        name: intrinsic.as_label().to_owned(),
        reason: "expected the selected collection receiver and usize capacity argument".to_owned(),
    };
    let receiver_matches = |value: &RuntimeValue| match (family, value) {
        (RuntimeCapacityFamily::Vec, RuntimeValue::Seq(_))
        | (RuntimeCapacityFamily::String, RuntimeValue::String(_)) => true,
        (RuntimeCapacityFamily::Bytes, RuntimeValue::Seq(sequence)) => {
            sequence.dense_kind() == Some(DenseSeqKind::Bytes)
        }
        _ => false,
    };
    let has_usize =
        |value: &RuntimeValue| matches!(value, RuntimeValue::UInt(RuntimeUInt::USize(_)));
    match operation {
        RuntimeCapacityOperation::Construct if matches!(args, [hint] if has_usize(hint)) => {
            Ok(Some(match family {
                RuntimeCapacityFamily::Vec => RuntimeValue::Seq(RuntimeSeq::values(Vec::new())),
                RuntimeCapacityFamily::String => RuntimeValue::String(String::new()),
                RuntimeCapacityFamily::Bytes => {
                    RuntimeValue::Seq(RuntimeSeq::dense_bytes(Vec::new()))
                }
            }))
        }
        RuntimeCapacityOperation::Hint if matches!(args, [receiver, hint] if receiver_matches(receiver) && has_usize(hint)) => {
            Ok(Some(RuntimeValue::Unit))
        }
        RuntimeCapacityOperation::Shrink if matches!(args, [receiver] if receiver_matches(receiver)) => {
            Ok(Some(RuntimeValue::Unit))
        }
        _ => Err(wrong_args()),
    }
}

pub fn evaluate_index_intrinsic(
    intrinsic: RuntimeIntrinsic,
    args: &[RuntimeValue],
) -> Result<Option<RuntimeValue>, RuntimeEvalError> {
    if intrinsic != RuntimeIntrinsic::CoreIndex {
        return Ok(None);
    }
    let [target, index] = args else {
        return Err(index_intrinsic_error(
            "expected a target and an integer index",
        ));
    };
    let length = match target {
        RuntimeValue::Seq(sequence) if sequence.ownership().permits_copy() => sequence.len(),
        RuntimeValue::Seq(_) => {
            return Err(index_intrinsic_error(
                "cannot index a sequence with affine elements",
            ));
        }
        RuntimeValue::String(value) => value.chars().count(),
        _ => {
            return Err(index_intrinsic_error(
                "target is not an indexable runtime value",
            ));
        }
    };
    let numeric_index = match index {
        RuntimeValue::Int(value) => usize::try_from(value.as_i128()).ok(),
        RuntimeValue::UInt(value) => usize::try_from(value.as_u128()).ok(),
        _ => {
            return Err(index_intrinsic_error(
                "index is not an integer runtime value",
            ));
        }
    };
    let Some(numeric_index) = numeric_index.filter(|index| *index < length) else {
        return Err(RuntimeExpressionFailure::IndexOutOfBounds {
            index: runtime_value_label(index),
            length,
        }
        .into());
    };
    match target {
        RuntimeValue::Seq(sequence) => Ok(Some(sequence.value_at(numeric_index))),
        RuntimeValue::String(value) => Ok(Some(
            value
                .chars()
                .nth(numeric_index)
                .map(RuntimeValue::Char)
                .ok_or_else(|| index_intrinsic_error("String index changed during evaluation"))?,
        )),
        _ => Err(index_intrinsic_error(
            "indexable target changed during evaluation",
        )),
    }
}

fn index_intrinsic_error(reason: &str) -> RuntimeEvalError {
    RuntimeEvalError::UnsupportedPure {
        name: RuntimeIntrinsic::CoreIndex.as_label().to_owned(),
        reason: reason.to_owned(),
    }
}

fn evaluate_signed_integer_compare(
    lhs: RuntimeInt,
    op: RuntimeBinaryOp,
    rhs: RuntimeInt,
) -> Result<bool, RuntimeEvalError> {
    match (lhs, rhs) {
        (RuntimeInt::I8(lhs), RuntimeInt::I8(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeInt::I16(lhs), RuntimeInt::I16(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeInt::I32(lhs), RuntimeInt::I32(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeInt::I64(lhs), RuntimeInt::I64(rhs))
        | (RuntimeInt::ISize(lhs), RuntimeInt::ISize(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeInt::I128(lhs), RuntimeInt::I128(rhs)) => Ok(op.compare(lhs, rhs)),
        (lhs, rhs) => Err(op.unsupported_error(&RuntimeValue::Int(lhs), &RuntimeValue::Int(rhs))),
    }
}

fn evaluate_unsigned_integer_compare(
    lhs: RuntimeUInt,
    op: RuntimeBinaryOp,
    rhs: RuntimeUInt,
) -> Result<bool, RuntimeEvalError> {
    match (lhs, rhs) {
        (RuntimeUInt::U8(lhs), RuntimeUInt::U8(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeUInt::U16(lhs), RuntimeUInt::U16(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeUInt::U32(lhs), RuntimeUInt::U32(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeUInt::U64(lhs), RuntimeUInt::U64(rhs))
        | (RuntimeUInt::USize(lhs), RuntimeUInt::USize(rhs)) => Ok(op.compare(lhs, rhs)),
        (RuntimeUInt::U128(lhs), RuntimeUInt::U128(rhs)) => Ok(op.compare(lhs, rhs)),
        (lhs, rhs) => Err(op.unsupported_error(&RuntimeValue::UInt(lhs), &RuntimeValue::UInt(rhs))),
    }
}

fn evaluate_signed_integer_neg(value: RuntimeInt) -> RuntimeInt {
    match value {
        RuntimeInt::I8(value) => RuntimeInt::I8(value.wrapping_neg()),
        RuntimeInt::I16(value) => RuntimeInt::I16(value.wrapping_neg()),
        RuntimeInt::I32(value) => RuntimeInt::I32(value.wrapping_neg()),
        RuntimeInt::I64(value) => RuntimeInt::I64(value.wrapping_neg()),
        RuntimeInt::I128(value) => RuntimeInt::I128(value.wrapping_neg()),
        RuntimeInt::ISize(value) => RuntimeInt::ISize(value.wrapping_neg()),
    }
}

fn evaluate_signed_integer_op(
    lhs: RuntimeInt,
    op: RuntimeBinaryOp,
    rhs: RuntimeInt,
) -> Result<RuntimeInt, RuntimeEvalError> {
    match (lhs, rhs) {
        (RuntimeInt::I8(lhs), RuntimeInt::I8(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeInt::I8)
        }
        (RuntimeInt::I16(lhs), RuntimeInt::I16(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeInt::I16)
        }
        (RuntimeInt::I32(lhs), RuntimeInt::I32(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeInt::I32)
        }
        (RuntimeInt::I64(lhs), RuntimeInt::I64(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeInt::I64)
        }
        (RuntimeInt::I128(lhs), RuntimeInt::I128(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeInt::I128)
        }
        (RuntimeInt::ISize(lhs), RuntimeInt::ISize(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeInt::ISize)
        }
        (lhs, rhs) => Err(op.unsupported_error(&RuntimeValue::Int(lhs), &RuntimeValue::Int(rhs))),
    }
}

fn evaluate_unsigned_integer_op(
    lhs: RuntimeUInt,
    op: RuntimeBinaryOp,
    rhs: RuntimeUInt,
) -> Result<RuntimeUInt, RuntimeEvalError> {
    match (lhs, rhs) {
        (RuntimeUInt::U8(lhs), RuntimeUInt::U8(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeUInt::U8)
        }
        (RuntimeUInt::U16(lhs), RuntimeUInt::U16(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeUInt::U16)
        }
        (RuntimeUInt::U32(lhs), RuntimeUInt::U32(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeUInt::U32)
        }
        (RuntimeUInt::U64(lhs), RuntimeUInt::U64(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeUInt::U64)
        }
        (RuntimeUInt::U128(lhs), RuntimeUInt::U128(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeUInt::U128)
        }
        (RuntimeUInt::USize(lhs), RuntimeUInt::USize(rhs)) => {
            evaluate_numeric_op(lhs, op, rhs).map(RuntimeUInt::USize)
        }
        (lhs, rhs) => Err(op.unsupported_error(&RuntimeValue::UInt(lhs), &RuntimeValue::UInt(rhs))),
    }
}

pub(crate) trait RuntimeDeterministicNumeric: Copy {
    fn add(lhs: Self, rhs: Self) -> Self;
    fn sub(lhs: Self, rhs: Self) -> Self;
    fn mul(lhs: Self, rhs: Self) -> Self;
    fn div(lhs: Self, rhs: Self) -> Option<Self>;
    fn rem(lhs: Self, rhs: Self) -> Option<Self>;
}

macro_rules! impl_wrapping_numeric {
    ($($ty:ty),* $(,)?) => {
        $(
            impl RuntimeDeterministicNumeric for $ty {
                fn add(lhs: Self, rhs: Self) -> Self {
                    lhs.wrapping_add(rhs)
                }

                fn sub(lhs: Self, rhs: Self) -> Self {
                    lhs.wrapping_sub(rhs)
                }

                fn mul(lhs: Self, rhs: Self) -> Self {
                    lhs.wrapping_mul(rhs)
                }

                fn div(lhs: Self, rhs: Self) -> Option<Self> {
                    (rhs != 0).then(|| lhs.wrapping_div(rhs))
                }

                fn rem(lhs: Self, rhs: Self) -> Option<Self> {
                    (rhs != 0).then(|| lhs.wrapping_rem(rhs))
                }
            }
        )*
    };
}

macro_rules! impl_float_numeric {
    ($($ty:ty),* $(,)?) => {
        $(
            impl RuntimeDeterministicNumeric for $ty {
                fn add(lhs: Self, rhs: Self) -> Self {
                    lhs + rhs
                }

                fn sub(lhs: Self, rhs: Self) -> Self {
                    lhs - rhs
                }

                fn mul(lhs: Self, rhs: Self) -> Self {
                    lhs * rhs
                }

                fn div(lhs: Self, rhs: Self) -> Option<Self> {
                    Some(lhs / rhs)
                }

                fn rem(lhs: Self, rhs: Self) -> Option<Self> {
                    Some(lhs % rhs)
                }
            }
        )*
    };
}

impl_wrapping_numeric!(i8, i16, i32, i64, i128, u8, u16, u32, u64, u128);
impl_float_numeric!(F16, BF16, f32, f64, F128);

impl RuntimeDeterministicNumeric for RuntimeISizeValue {
    fn add(lhs: Self, rhs: Self) -> Self {
        Self(lhs.0.wrapping_add(rhs.0))
    }

    fn sub(lhs: Self, rhs: Self) -> Self {
        Self(lhs.0.wrapping_sub(rhs.0))
    }

    fn mul(lhs: Self, rhs: Self) -> Self {
        Self(lhs.0.wrapping_mul(rhs.0))
    }

    fn div(lhs: Self, rhs: Self) -> Option<Self> {
        (rhs.0 != 0).then(|| Self(lhs.0.wrapping_div(rhs.0)))
    }

    fn rem(lhs: Self, rhs: Self) -> Option<Self> {
        (rhs.0 != 0).then(|| Self(lhs.0.wrapping_rem(rhs.0)))
    }
}

impl RuntimeDeterministicNumeric for RuntimeUSizeValue {
    fn add(lhs: Self, rhs: Self) -> Self {
        Self(lhs.0.wrapping_add(rhs.0))
    }

    fn sub(lhs: Self, rhs: Self) -> Self {
        Self(lhs.0.wrapping_sub(rhs.0))
    }

    fn mul(lhs: Self, rhs: Self) -> Self {
        Self(lhs.0.wrapping_mul(rhs.0))
    }

    fn div(lhs: Self, rhs: Self) -> Option<Self> {
        (rhs.0 != 0).then(|| Self(lhs.0.wrapping_div(rhs.0)))
    }

    fn rem(lhs: Self, rhs: Self) -> Option<Self> {
        (rhs.0 != 0).then(|| Self(lhs.0.wrapping_rem(rhs.0)))
    }
}

pub(crate) fn evaluate_numeric_op<T: RuntimeDeterministicNumeric>(
    lhs: T,
    op: RuntimeBinaryOp,
    rhs: T,
) -> Result<T, RuntimeEvalError> {
    let value = match op {
        RuntimeBinaryOp::Add => Some(T::add(lhs, rhs)),
        RuntimeBinaryOp::Sub => Some(T::sub(lhs, rhs)),
        RuntimeBinaryOp::Mul => Some(T::mul(lhs, rhs)),
        RuntimeBinaryOp::Div => T::div(lhs, rhs),
        RuntimeBinaryOp::Rem => T::rem(lhs, rhs),
        _ => unreachable!(),
    };
    value.ok_or(RuntimeExpressionFailure::DivisionByZero.into())
}

pub(crate) fn sum_i64_sequence_ref(items: &[RuntimeValue]) -> Result<i64, RuntimeEvalError> {
    items.iter().try_fold(0_i64, |acc, item| match item {
        RuntimeValue::Int(value) => value.try_sum_as_i64().map(|value| acc.wrapping_add(value)),
        RuntimeValue::UInt(value) => value.try_sum_as_i64().map(|value| acc.wrapping_add(value)),
        value => Err(RuntimeEvalError::UnsupportedBinary {
            op: RuntimeBinaryOp::Add,
            lhs: "int".to_owned(),
            rhs: runtime_value_label(value),
        }),
    })
}

pub(crate) fn materialize_i64_sequence(items: Vec<i64>) -> Vec<RuntimeValue> {
    items.into_iter().map(RuntimeValue::i64).collect()
}

pub fn evaluate_core_range_intrinsic(
    args: &[RuntimeValue],
) -> Result<RuntimeValue, RuntimeEvalError> {
    let [start, end, RuntimeValue::Bool(inclusive)] = args else {
        return Err(RuntimeEvalError::InvalidRange {
            reason: format!(
                "core.range expected (start|(), end|(), bool), got ({})",
                args.iter()
                    .map(runtime_value_label)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    };
    let start = range_intrinsic_bound(start);
    let end = range_intrinsic_bound(end);
    RuntimeRange::new(start, end, *inclusive).map(RuntimeValue::Range)
}

fn range_intrinsic_bound(value: &RuntimeValue) -> Option<RuntimeValue> {
    if matches!(value, RuntimeValue::Unit) {
        None
    } else {
        Some(value.clone())
    }
}

pub fn evaluate_core_iter_collect_intrinsic(
    value: RuntimeValue,
) -> Result<RuntimeValue, RuntimeEvalError> {
    RuntimeIterator::from_value(value)
        .map(Iterator::collect)
        .map(runtime_sequence_values)
        .map_err(|value| RuntimeEvalError::ExpectedBracketSeq(runtime_value_label(&value)))
}

pub fn evaluate_core_iter_into_iter_intrinsic(
    value: RuntimeValue,
    family: crate::plan::RuntimeBuiltinIteratorFamily,
) -> Result<RuntimeValue, RuntimeEvalError> {
    RuntimeIterator::from_value_with_builtin_family(value, family)
        .map(RuntimeValue::Iterator)
        .map_err(|value| RuntimeEvalError::ExpectedBracketSeq(runtime_value_label(&value)))
}

pub fn evaluate_core_iter_next_intrinsic(
    value: RuntimeValue,
) -> Result<RuntimeValue, RuntimeEvalError> {
    let RuntimeValue::Iterator(mut iterator) = value else {
        return Err(RuntimeEvalError::ExpectedBracketSeq(format!(
            "core.iter.next expected iterator, found {}",
            runtime_value_label(&value)
        )));
    };
    let item = iterator
        .next()
        .map_or_else(RuntimeValue::option_none, RuntimeValue::option_some);
    Ok(RuntimeValue::Tuple(vec![
        RuntimeValue::Iterator(iterator),
        item,
    ]))
}

pub(crate) fn evaluate_core_iterator_intrinsic(
    intrinsic: RuntimeIntrinsic,
    args: &mut Vec<RuntimeValue>,
) -> Option<Result<RuntimeValue, RuntimeEvalError>> {
    match (intrinsic, args.as_slice()) {
        (RuntimeIntrinsic::CoreIterCollect, [_]) => Some(evaluate_core_iter_collect_intrinsic(
            args.pop().expect("one matched core iterator argument"),
        )),
        (intrinsic, [_]) if intrinsic.builtin_iterator_family().is_some() => {
            Some(evaluate_core_iter_into_iter_intrinsic(
                args.pop().expect("one matched core iterator argument"),
                intrinsic
                    .builtin_iterator_family()
                    .expect("guard retains a built-in iterator family"),
            ))
        }
        (RuntimeIntrinsic::CoreIterNext, [_]) => Some(evaluate_core_iter_next_intrinsic(
            args.pop().expect("one matched core iterator argument"),
        )),
        (RuntimeIntrinsic::CoreOptionIsSome, [value]) => {
            Some(evaluate_core_option_is_some_intrinsic(value))
        }
        (RuntimeIntrinsic::CoreOptionUnwrap, [_]) => Some(evaluate_core_option_unwrap_intrinsic(
            args.pop().expect("one matched core iterator argument"),
        )),
        _ => None,
    }
}

pub fn runtime_sequence_values(values: Vec<RuntimeValue>) -> RuntimeValue {
    RuntimeValue::Seq(RuntimeSeq::values(values))
}

pub(crate) fn runtime_value_into_sequence_values(
    value: RuntimeValue,
) -> Result<Vec<RuntimeValue>, RuntimeValue> {
    match value {
        RuntimeValue::Seq(seq) => Ok(seq.into_values()),
        RuntimeValue::Tuple(values) => Ok(values),
        value => Err(value),
    }
}

impl RuntimeValue {
    /// A compact diagnostic label shared with persisted values.
    #[must_use]
    pub fn label(&self) -> String {
        runtime_value_label(self)
    }
}

pub(crate) fn runtime_value_label(value: &RuntimeValue) -> String {
    value
        .view()
        .label(None)
        .expect("live storage has representable dimensions")
        .into_owned()
}

impl RuntimeLocalReadMode {
    pub(crate) const fn semantic_tag(self) -> u8 {
        match self {
            Self::Copy => 0,
            Self::Move => 1,
        }
    }

    pub(crate) const fn from_semantic_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Copy),
            1 => Some(Self::Move),
            _ => None,
        }
    }
}

impl RuntimeCallArgumentMode {
    pub(crate) const fn semantic_tag(self) -> u8 {
        match self {
            Self::Value => 0,
            Self::Spread => 1,
        }
    }
}

impl RuntimeTransformKind {
    pub(crate) const fn from_semantic_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::VecMap),
            1 => Some(Self::SeqMap),
            2 => Some(Self::ArrayMap),
            3 => Some(Self::SliceMap),
            4 => Some(Self::OptionMap),
            5 => Some(Self::ResultMap),
            6 => Some(Self::Filter),
            _ => None,
        }
    }

    pub(crate) const fn semantic_tag(self) -> u8 {
        match self {
            Self::VecMap => 0,
            Self::SeqMap => 1,
            Self::ArrayMap => 2,
            Self::SliceMap => 3,
            Self::OptionMap => 4,
            Self::ResultMap => 5,
            Self::Filter => 6,
        }
    }
}

impl RuntimeUnaryOp {
    pub(crate) const fn semantic_tag(self) -> u8 {
        match self {
            Self::Not => 0,
            Self::Neg => 1,
        }
    }
}

impl RuntimeBinaryOp {
    pub(crate) const fn semantic_tag(self) -> u8 {
        match self {
            Self::Eq => 0,
            Self::Ne => 1,
            Self::Lt => 2,
            Self::Le => 3,
            Self::Gt => 4,
            Self::Ge => 5,
            Self::Add => 6,
            Self::Sub => 7,
            Self::Mul => 8,
            Self::Div => 9,
            Self::And => 10,
            Self::Or => 11,
            Self::Rem => 12,
        }
    }

    pub(crate) const fn from_semantic_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Eq),
            1 => Some(Self::Ne),
            2 => Some(Self::Lt),
            3 => Some(Self::Le),
            4 => Some(Self::Gt),
            5 => Some(Self::Ge),
            6 => Some(Self::Add),
            7 => Some(Self::Sub),
            8 => Some(Self::Mul),
            9 => Some(Self::Div),
            10 => Some(Self::And),
            11 => Some(Self::Or),
            12 => Some(Self::Rem),
            _ => None,
        }
    }
}

impl RuntimeExprKind {
    pub(crate) const fn semantic_tag(&self) -> u8 {
        match self {
            Self::Value(_) => 0,
            Self::Agent(_) => 1,
            Self::Local(_) => 2,
            Self::SequencePopFront { .. } => 3,
            Self::SequencePush { .. } => 4,
            Self::SequencePopBack { .. } => 5,
            Self::EntityRef(_) => 6,
            Self::Let { .. } => 7,
            Self::Scope { .. } => 8,
            Self::Tuple(_) => 9,
            Self::DialogueContent { .. } => 10,
            Self::FormatContent { .. } => 11,
            Self::CharacterDialogue { .. } => 12,
            Self::BracketSeq(_) => 13,
            Self::RepeatSeq { .. } => 14,
            Self::Range { .. } => 15,
            Self::NominalRecord(_) => 16,
            Self::Variant { .. } => 17,
            Self::Field { .. } => 18,
            Self::ProjectTuple { .. } => 19,
            Self::ProjectRecord { .. } => 20,
            Self::Assign { .. } => 21,
            Self::Call { .. } => 22,
            Self::MakeCallable { .. } => 23,
            Self::SpecializeCallable { .. } => 24,
            Self::ApplyGroup { .. } => 25,
            Self::TraitCall { .. } => 26,
            Self::PureCall { .. } => 27,
            Self::Sum { .. } => 29,
            Self::Unary { .. } => 30,
            Self::Binary { .. } => 31,
            Self::If { .. } => 32,
            Self::IfLet { .. } => 33,
            Self::Match { .. } => 34,
            Self::ReductionUnchanged { .. } => 35,
            Self::ArrayFromVec { .. } => 36,
            Self::RegistryRead { .. } => 38,
            Self::PresentationHandleMethod { .. } => 37,
        }
    }
}

impl RuntimeIntrinsic {
    /// Numeric intrinsics take homogeneous operands. Both plan admission and
    /// bytecode verification project this signature to their own type algebra.
    pub(crate) fn numeric_signature<T>(self) -> Option<(usize, T, T)>
    where
        T: From<arcweft_primitives::float::FloatOperand>
            + From<crate::math::RuntimeDenseNumericType>,
    {
        match self {
            Self::StdFloat(id) => {
                let sig = id.signature();
                Some((usize::from(sig.arity), sig.input.into(), sig.output.into()))
            }
            Self::Math(id) => Some((2, id.ty().into(), id.ty().into())),
            _ => None,
        }
    }

    /// The first byte selects the intrinsic family. The second is its closed member ID.
    pub(crate) const fn semantic_tag(self) -> [u8; 2] {
        let core = match self {
            Self::Add => 0,
            Self::CoreRange => 1,
            Self::CoreIterCollect => 2,
            Self::CoreRangeIntoIter => 3,
            Self::CoreSeqIntoIter => 4,
            Self::CoreStreamIntoIter => 5,
            Self::CoreVecIntoIter => 6,
            Self::CoreArrayIntoIter => 7,
            Self::CoreSliceIntoIter => 8,
            Self::CoreTupleIntoIter => 9,
            Self::CoreIterNext => 10,
            Self::CoreOptionIsSome => 11,
            Self::CoreOptionUnwrap => 12,
            Self::StdOptionContext => 13,
            Self::StdOptionWithContext => 14,
            Self::StdResultContext => 15,
            Self::StdResultWithContext => 16,
            Self::CoreIndex => 17,
            Self::String(operation) => operation.intrinsic_tag(),
            Self::VecWithCapacity => 20,
            Self::StringWithCapacity => 21,
            Self::BytesWithCapacity => 22,
            Self::VecReserve => 23,
            Self::StringReserve => 24,
            Self::BytesReserve => 25,
            Self::VecShrinkTo => 26,
            Self::StringShrinkTo => 27,
            Self::BytesShrinkTo => 28,
            Self::VecShrink => 29,
            Self::StringShrink => 30,
            Self::BytesShrink => 31,
            Self::StdFloat(id) => return [1, id.packed()],
            Self::Math(id) => return [2, id.semantic_tag()],
            Self::CoreSeqLen => 90,
            Self::CoreSeqSum(accumulator) => return [3, accumulator.semantic_tag()],
            Self::CoreRequireUnrestricted => 92,
            Self::CoreFanoutInputs => 93,
            Self::CoreRequireReplaySafe => 95,
        };
        [0, core]
    }

    pub(crate) const fn from_source_tag([family, tag]: [u8; 2]) -> Option<Self> {
        match family {
            0 => {}
            1 => {
                return match StdFloatCallableId::from_packed(tag) {
                    Some(id) => Some(Self::StdFloat(id)),
                    None => None,
                };
            }
            2 => {
                return match crate::math::MathCallableId::from_semantic_tag(tag) {
                    Some(id) => Some(Self::Math(id)),
                    None => None,
                };
            }
            3 => {
                return match SumAccumulator::from_semantic_tag(tag) {
                    Some(accumulator) => Some(Self::CoreSeqSum(accumulator)),
                    None => None,
                };
            }
            _ => return None,
        }
        if let Some(operation) = RuntimeStringOperation::from_intrinsic_tag(tag) {
            return Some(Self::String(operation));
        }
        match tag {
            0 => Some(Self::Add),
            1 => Some(Self::CoreRange),
            2 => Some(Self::CoreIterCollect),
            3 => Some(Self::CoreRangeIntoIter),
            4 => Some(Self::CoreSeqIntoIter),
            5 => Some(Self::CoreStreamIntoIter),
            6 => Some(Self::CoreVecIntoIter),
            7 => Some(Self::CoreArrayIntoIter),
            8 => Some(Self::CoreSliceIntoIter),
            9 => Some(Self::CoreTupleIntoIter),
            10 => Some(Self::CoreIterNext),
            11 => Some(Self::CoreOptionIsSome),
            12 => Some(Self::CoreOptionUnwrap),
            13 => Some(Self::StdOptionContext),
            14 => Some(Self::StdOptionWithContext),
            15 => Some(Self::StdResultContext),
            16 => Some(Self::StdResultWithContext),
            17 => Some(Self::CoreIndex),
            20 => Some(Self::VecWithCapacity),
            21 => Some(Self::StringWithCapacity),
            22 => Some(Self::BytesWithCapacity),
            23 => Some(Self::VecReserve),
            24 => Some(Self::StringReserve),
            25 => Some(Self::BytesReserve),
            26 => Some(Self::VecShrinkTo),
            27 => Some(Self::StringShrinkTo),
            28 => Some(Self::BytesShrinkTo),
            29 => Some(Self::VecShrink),
            30 => Some(Self::StringShrink),
            31 => Some(Self::BytesShrink),
            90 => Some(Self::CoreSeqLen),
            92 => Some(Self::CoreRequireUnrestricted),
            93 => Some(Self::CoreFanoutInputs),
            95 => Some(Self::CoreRequireReplaySafe),
            _ => None,
        }
    }
}

#[derive(Eq, Hash, Ord, PartialEq, PartialOrd)]
enum EntityReferenceLogicalIdentity<'a> {
    Project(DeclarationIdentityFamily, &'a PublicId),
    Graph(arcweft_id::ProjectEntityReferenceFamily, &'a PublicId),
    Flow(&'a crate::plan::FlowRuntimeId),
    Line(&'a crate::runtime_id::RuntimeIdPath),
    Look(
        &'a arcweft_character::id::CharacterId,
        &'a arcweft_character::id::CharacterLookId,
    ),
}

impl RuntimeEntityReference {
    /// Borrowed logical identity. Admission provenance is retained in the
    /// value/codec but is not mistaken for a second logical entity identity.
    fn logical_identity(&self) -> EntityReferenceLogicalIdentity<'_> {
        match self {
            Self::PresentationAddress(identity) => EntityReferenceLogicalIdentity::Graph(
                identity.kind().family(),
                identity.public_id(),
            ),
            Self::Project { family, public_id } => {
                EntityReferenceLogicalIdentity::Project(*family, public_id)
            }
            Self::StructuralFlow(flow) => EntityReferenceLogicalIdentity::Flow(flow),
            Self::ImportedProject(entity) => {
                if let Some(flow) = entity.flow() {
                    return EntityReferenceLogicalIdentity::Flow(flow);
                }
                if let Some(line) = entity.line() {
                    return EntityReferenceLogicalIdentity::Line(line.path());
                }
                match entity.family().declaration_family() {
                    Some(family) => {
                        EntityReferenceLogicalIdentity::Project(family, entity.public_id())
                    }
                    None => {
                        EntityReferenceLogicalIdentity::Graph(entity.family(), entity.public_id())
                    }
                }
            }
            Self::DialogueLine(line) => EntityReferenceLogicalIdentity::Line(line.path()),
            Self::CharacterLook { character, look } => {
                EntityReferenceLogicalIdentity::Look(character, look)
            }
        }
    }

    /// Exact identity projection used by dynamic control. Display labels
    /// remain host/UI selectors; they cannot recreate this owner.
    pub fn exact_flow_identity(&self) -> Option<&crate::plan::FlowRuntimeId> {
        match self {
            Self::PresentationAddress(_) => None,
            Self::StructuralFlow(flow) => Some(flow),
            Self::ImportedProject(entity) => entity.flow(),
            Self::Project { .. } | Self::DialogueLine(_) | Self::CharacterLook { .. } => None,
        }
    }

    pub fn line_identity(&self) -> Option<&RuntimeLineId> {
        match self {
            Self::PresentationAddress(_) => None,
            Self::DialogueLine(line) => Some(line),
            Self::ImportedProject(entity) => entity.line(),
            Self::Project { .. } | Self::StructuralFlow(_) | Self::CharacterLook { .. } => None,
        }
    }
}

impl PartialEq for RuntimeEntityReference {
    fn eq(&self, other: &Self) -> bool {
        self.logical_identity() == other.logical_identity()
    }
}
impl Eq for RuntimeEntityReference {}
impl std::hash::Hash for RuntimeEntityReference {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.logical_identity(), state);
    }
}
impl Ord for RuntimeEntityReference {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.logical_identity().cmp(&other.logical_identity())
    }
}
impl PartialOrd for RuntimeEntityReference {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl RuntimeEntityReference {
    /// Borrows the typed declaration identity without projecting or parsing a
    /// display label. Executable authority remains with the selected program.
    pub(crate) fn project_public_id(
        &self,
        expected: DeclarationIdentityFamily,
    ) -> Option<&PublicId> {
        if self.project_family() != Some(expected) {
            return None;
        }
        match self {
            Self::Project { public_id, .. } => Some(public_id),
            Self::ImportedProject(entity) => Some(entity.public_id()),
            Self::StructuralFlow(_)
            | Self::PresentationAddress(_)
            | Self::DialogueLine(_)
            | Self::CharacterLook { .. } => None,
        }
    }

    /// Borrows the admitted public label for an exact declaration family.
    /// Imported provenance and structural Flow identity remain in this value;
    /// a presentation consumer cannot turn this label into execution authority.
    pub fn project_label(&self, expected: DeclarationIdentityFamily) -> Option<&str> {
        if self.project_family() != Some(expected) {
            return None;
        }
        match self {
            Self::PresentationAddress(_) => None,
            Self::Project { public_id, .. } => Some(public_id.as_str()),
            Self::StructuralFlow(flow) => Some(flow.public_label_ref().as_str()),
            Self::ImportedProject(entity) => Some(entity.public_id().as_str()),
            Self::DialogueLine(_) | Self::CharacterLook { .. } => None,
        }
    }
}
