//! Identity, checked projections, and traversal of normalized semantic types.

use super::{
    BTreeMap, Error, HirModule, HirModuleId, RuntimeAgentTypeProjection,
    RuntimeBuiltinVariantIdentity, RuntimeBytesFormat, RuntimeCheckedRecordTypeError,
    RuntimeCheckedType, RuntimeNominalSchemaGraph, RuntimeNormalizedVariantCase,
    RuntimeOpaquePersistence, RuntimeOpaqueTypeAdmission, RuntimeOpaqueTypeOwner,
    RuntimeOpaqueTypeProducerId, RuntimeOpaqueValueClass, RuntimePlanMapKind,
    RuntimePlanRecordField, RuntimePlanSequenceKind, RuntimePlanTypeProjection,
    RuntimePlanTypeSeed, RuntimeRecordFieldId, RuntimeResolvedNominal, RuntimeSemanticFactsError,
    RuntimeSemanticTypeId, RuntimeSignedIntWidth, RuntimeTypeSchema, RuntimeUnsignedIntWidth,
    normalized_tuple_payload_matches, validate_nominal,
};

/// Exact normalized shape of a semantic type owned by the Agent Prelude.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeAgentTypeShape {
    DebugStatePath,
    ObservationFieldPath,
    Probe(Box<RuntimeNormalizedType>),
    Predicate,
    Observation,
    ObservedObject,
    BoundingBox,
    ActionName,
    ActionTarget,
    ActionResult,
    DataShape(Box<RuntimeNormalizedType>),
    EntityMetadata,
    SourceAnchor,
    ProjectGraphNeighborhood,
    ProjectGraphSymbol,
    ProjectGraphEdge,
    CaptureTarget,
    CaptureReference,
    Resource,
    RagContextPack,
    ObservedObjectId,
    Diagnostics,
    WaitError,
    ViewportPoint,
    RagError,
    SourcePosition,
    ProjectFlowControlSummary,
    ProjectGraphSummary,
    BinaryResourceBody,
    BinaryData,
}

/// Runtime-relevant shape paired with an exact semantic type identity.
///
/// `Opaque` is not an unresolved type. It is a fully resolved semantic type
/// whose runtime operations are owned by a registered producer rather than the
/// Arcweft core value algebra. Its exact identity remains in
/// [`RuntimeNormalizedType::identity`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "checked type facts preserve a direct exhaustive semantic shape; they are immutable generation-bound inputs rather than a hot runtime value representation"
)]
pub enum RuntimeTypeShape {
    PresentationResource(arcweft_interaction_model::presentation::PresentationResourceKind),
    BoundType(arcweft_core::plan::RuntimeBoundTypeReference),
    Unit,
    Never,
    Bool,
    Signed(RuntimeSignedIntWidth),
    Unsigned(RuntimeUnsignedIntWidth),
    Float(arcweft_core::value::FloatFormat),
    String,
    Color,
    Char,
    Bytes,
    Duration,
    Progress,
    DenseNumeric(arcweft_core::math::RuntimeDenseNumericType),
    EntityReference(arcweft_core::value::RuntimeEntityReferenceType<Box<RuntimeNormalizedType>>),
    AgentValue,
    Range(Box<RuntimeNormalizedType>),
    Iterator(Box<RuntimeNormalizedType>),
    Sequence {
        kind: RuntimeSequenceKind,
        item: Box<RuntimeNormalizedType>,
    },
    Array {
        item: Box<RuntimeNormalizedType>,
        length: arcweft_core::plan::RuntimeArrayLength,
    },
    Map {
        kind: RuntimePlanMapKind,
        key: Box<RuntimeNormalizedType>,
        value: Box<RuntimeNormalizedType>,
    },
    Need(Box<RuntimeNormalizedType>),
    Traversal {
        source: Box<RuntimeNormalizedType>,
        mapping: Box<RuntimeNormalizedType>,
    },
    Stream {
        item: Box<RuntimeNormalizedType>,
        error: Box<RuntimeNormalizedType>,
    },
    Parser {
        item: Box<RuntimeNormalizedType>,
        error: Box<RuntimeNormalizedType>,
    },
    Result {
        value: Box<RuntimeNormalizedType>,
        error: Box<RuntimeNormalizedType>,
        value_payload: Box<RuntimeNormalizedType>,
        error_payload: Box<RuntimeNormalizedType>,
    },
    Option {
        item: Box<RuntimeNormalizedType>,
        some_payload: Box<RuntimeNormalizedType>,
    },
    BuiltinVariant {
        owner: RuntimeBuiltinVariantIdentity,
        cases: Box<[Option<RuntimeNormalizedType>]>,
    },
    ThreadHandle(Box<RuntimeNormalizedType>),
    Shared(Box<RuntimeNormalizedType>),
    Reference(Box<RuntimeNormalizedType>),
    Function {
        contract: arcweft_core::plan::RuntimeFunctionTypeContract,
        parameters: Box<[RuntimeNormalizedType]>,
        result: Box<RuntimeNormalizedType>,
    },
    Nominal {
        nominal: RuntimeResolvedNominal,
        arguments: Box<[RuntimeNormalizedType]>,
    },
    Tuple(Box<[RuntimeNormalizedType]>),
    Record(Box<[RuntimeRecordTypeField]>),
    Choice(Box<[RuntimeNormalizedType]>),
    Opaque {
        producer: RuntimeOpaqueTypeProducerId,
        admission: RuntimeOpaqueTypeAdmission,
        value_class: RuntimeOpaqueValueClass,
        persistence: RuntimeOpaquePersistence,
        arguments: Box<[RuntimeNormalizedType]>,
    },
    Agent(RuntimeAgentTypeShape),
}

/// One declaration-ordered field of an exact anonymous record runtime type.
///
/// The label is retained for runtime record mechanics and diagnostics. Exact
/// type equality is owned by declaration position plus the recursive semantic
/// type, so a diagnostic rename cannot change Match or checked-type identity.
#[derive(Clone, Debug)]
pub struct RuntimeRecordTypeField {
    diagnostic_name: String,
    ty: RuntimeNormalizedType,
}

impl PartialEq for RuntimeRecordTypeField {
    fn eq(&self, other: &Self) -> bool {
        self.ty == other.ty
    }
}

impl Eq for RuntimeRecordTypeField {}

impl RuntimeRecordTypeField {
    pub fn new(diagnostic_name: impl Into<String>, ty: RuntimeNormalizedType) -> Self {
        Self {
            diagnostic_name: diagnostic_name.into(),
            ty,
        }
    }

    pub fn diagnostic_name(&self) -> &str {
        &self.diagnostic_name
    }

    pub const fn ty(&self) -> &RuntimeNormalizedType {
        &self.ty
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeSequenceKind {
    Vec,
    Array,
    Slice,
    Seq,
}

/// One deterministic descent from a normalized runtime type to a checked leaf.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeTypeProjectionStep {
    EntityPayload,
    TraversalSource,
    TraversalMapping,
    SequenceItem,
    MapKey,
    MapValue,
    NominalArgument(u32),
    TupleItem(u32),
    RecordField(u32),
    ChoiceAlternative(u32),
    OpaqueArgument(u32),
    ResultOk,
    ResultError,
    OptionItem,
    BuiltinVariantCase(u32),
    AgentProbeValue,
    AgentDataShapeValue,
}

/// Typed location of the first checked-type projection failure.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RuntimeTypeProjectionPath(Box<[RuntimeTypeProjectionStep]>);

impl RuntimeTypeProjectionPath {
    #[must_use]
    pub fn root() -> Self {
        Self(Box::new([]))
    }

    #[must_use]
    pub fn pushed(&self, step: RuntimeTypeProjectionStep) -> Self {
        let mut steps = self.0.to_vec();
        steps.push(step);
        Self(steps.into_boxed_slice())
    }

    #[must_use]
    pub const fn steps(&self) -> &[RuntimeTypeProjectionStep] {
        &self.0
    }
}

/// Closed diagnostic category for shapes outside the checked value algebra.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeUnsupportedTypeShape {
    Traversal,
    Bound,
    Range,
    Iterator,
    Stream,
    Parser,
    ThreadHandle,
    Shared,
    Reference,
    Function,
}

/// Failure to project a normalized semantic type into the closed runtime algebra.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeCheckedTypeProjectionError {
    #[error("runtime type `{type_label}` has no opaque producer evidence")]
    MissingOpaqueProducerEvidence {
        semantic_identity: RuntimeSemanticTypeId,
        path: RuntimeTypeProjectionPath,
        type_label: String,
    },
    #[error("runtime type shape `{shape:?}` is not representable")]
    UnsupportedRuntimeShape {
        semantic_identity: RuntimeSemanticTypeId,
        path: RuntimeTypeProjectionPath,
        shape: RuntimeUnsupportedTypeShape,
    },
    #[error("builtin variant `{owner:?}` has a non-canonical payload schema")]
    InvalidBuiltinVariant {
        semantic_identity: RuntimeSemanticTypeId,
        path: RuntimeTypeProjectionPath,
        owner: RuntimeBuiltinVariantIdentity,
    },
    #[error("record runtime type has a non-canonical field schema")]
    InvalidRecord {
        semantic_identity: RuntimeSemanticTypeId,
        path: RuntimeTypeProjectionPath,
        reason: RuntimeCheckedRecordTypeError,
    },
}

/// One normalized semantic type that can be compared without source spelling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeNormalizedType {
    identity: RuntimeSemanticTypeId,
    scope: arcweft_core::plan::RuntimeTypeScope,
    shape: RuntimeTypeShape,
}

/// One exact case selected directly from a normalized runtime variant type.
///
/// This borrowed view retains the exact normalized payload under the core
/// builtin case schema. Synthetic lowering paths cannot substitute a raw
/// item type for the case's structural payload type or erase its identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RuntimeNormalizedVariantSelection<'a> {
    owner: &'a RuntimeNormalizedType,
    ordinal: u32,
    payload: Option<&'a RuntimeNormalizedType>,
}

impl RuntimeNormalizedVariantSelection<'_> {
    pub(crate) const fn owner(&self) -> &RuntimeNormalizedType {
        self.owner
    }

    pub(crate) const fn ordinal(&self) -> u32 {
        self.ordinal
    }

    pub(crate) const fn payload(&self) -> Option<&RuntimeNormalizedType> {
        self.payload
    }

    pub(crate) fn single_payload_item(
        &self,
    ) -> Result<Option<&RuntimeNormalizedType>, RuntimeNormalizedVariantSelectionError> {
        match self.payload {
            Some(payload) => match payload.shape() {
                RuntimeTypeShape::Tuple(items) if items.len() == 1 => Ok(items.first()),
                RuntimeTypeShape::Tuple(items) => {
                    Err(RuntimeNormalizedVariantSelectionError::PayloadArity {
                        owner: self.owner.identity(),
                        ordinal: self.ordinal,
                        actual: items.len(),
                    })
                }
                _ => Err(RuntimeNormalizedVariantSelectionError::NonTuplePayload {
                    owner: self.owner.identity(),
                    ordinal: self.ordinal,
                }),
            },
            None => Ok(None),
        }
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub(crate) enum RuntimeNormalizedVariantSelectionError {
    #[error("normalized type {owner:?} is not a closed runtime variant owner")]
    InvalidOwner { owner: RuntimeSemanticTypeId },
    #[error("normalized variant type {owner:?} disagrees with the {builtin:?} case schema")]
    InvalidCaseSchema {
        owner: RuntimeSemanticTypeId,
        builtin: RuntimeBuiltinVariantIdentity,
    },
    #[error("normalized variant type {owner:?} has {count} cases, exceeding u32 ordinals")]
    CaseCountOverflow {
        owner: RuntimeSemanticTypeId,
        count: usize,
    },
    #[error("normalized variant type {owner:?} has no case {ordinal} among {case_count} cases")]
    CaseOrdinal {
        owner: RuntimeSemanticTypeId,
        ordinal: u32,
        case_count: u32,
    },
    #[error("normalized variant type {owner:?} case {ordinal} disagrees with its declared payload")]
    PayloadMismatch {
        owner: RuntimeSemanticTypeId,
        ordinal: u32,
    },
    #[error("normalized variant type {owner:?} case {ordinal} payload is not a tuple")]
    NonTuplePayload {
        owner: RuntimeSemanticTypeId,
        ordinal: u32,
    },
    #[error(
        "normalized variant type {owner:?} case {ordinal} payload has {actual} fields instead of one"
    )]
    PayloadArity {
        owner: RuntimeSemanticTypeId,
        ordinal: u32,
        actual: usize,
    },
}

impl RuntimeNormalizedType {
    pub const fn new(identity: RuntimeSemanticTypeId, shape: RuntimeTypeShape) -> Self {
        Self {
            identity,
            scope: arcweft_core::plan::RuntimeTypeScope::root(),
            shape,
        }
    }

    #[must_use]
    pub fn with_scope(mut self, scope: arcweft_core::plan::RuntimeTypeScope) -> Self {
        self.scope = scope;
        self
    }

    pub const fn scope(&self) -> &arcweft_core::plan::RuntimeTypeScope {
        &self.scope
    }

    pub const fn identity(&self) -> RuntimeSemanticTypeId {
        self.identity
    }

    pub const fn shape(&self) -> &RuntimeTypeShape {
        &self.shape
    }

    pub(crate) fn is_function_suffix_of(&self, declaration: &Self, first_parameter: usize) -> bool {
        match (self.shape(), declaration.shape()) {
            (
                RuntimeTypeShape::Function {
                    contract,
                    parameters,
                    result,
                },
                RuntimeTypeShape::Function {
                    contract: declared_contract,
                    parameters: declared_parameters,
                    result: declared_result,
                },
            ) => {
                contract == declared_contract
                    && result == declared_result
                    && declared_parameters.get(first_parameter..) == Some(parameters.as_ref())
            }
            _ => false,
        }
    }

    pub(super) fn matches_entity_type(
        &self,
        expected: &arcweft_lang_sema::types::TypeKind,
    ) -> bool {
        let RuntimeTypeShape::EntityReference(actual) = self.shape() else {
            return false;
        };
        let arcweft_lang_sema::types::TypeKind::Ref(entity) = expected else {
            return false;
        };
        entity.runtime_reference_type().is_some_and(|expected| {
            expected.matches_type(actual, |expected, actual| {
                expected
                    .semantic_identity_digest()
                    .is_ok_and(|identity| identity.as_bytes() == actual.identity().as_bytes())
            })
        })
    }

    /// Borrows the result of the accepted awaitable constructor, preserving
    /// the distinction between a Need and a scoped Thread handle.
    pub(crate) fn awaited_payload(&self) -> Option<&Self> {
        match self.shape() {
            RuntimeTypeShape::Need(item) | RuntimeTypeShape::ThreadHandle(item) => Some(item),
            _ => None,
        }
    }

    pub(crate) fn variant_selection(
        &self,
        ordinal: u32,
    ) -> Result<RuntimeNormalizedVariantSelection<'_>, RuntimeNormalizedVariantSelectionError> {
        match self.shape() {
            RuntimeTypeShape::Result {
                value,
                error,
                value_payload,
                error_payload,
            } => {
                self.validate_unary_case_payload(0, value, value_payload)?;
                self.validate_unary_case_payload(1, error, error_payload)?;
                self.select_builtin_case(
                    RuntimeBuiltinVariantIdentity::Result,
                    ordinal,
                    [Some(value_payload.as_ref()), Some(error_payload.as_ref())].into_iter(),
                )
            }
            RuntimeTypeShape::Option { item, some_payload } => {
                self.validate_unary_case_payload(0, item, some_payload)?;
                self.select_builtin_case(
                    RuntimeBuiltinVariantIdentity::Option,
                    ordinal,
                    [Some(some_payload.as_ref()), None].into_iter(),
                )
            }
            RuntimeTypeShape::BuiltinVariant { owner, cases } => {
                self.select_builtin_case(*owner, ordinal, cases.iter().map(Option::as_ref))
            }
            _ => Err(RuntimeNormalizedVariantSelectionError::InvalidOwner {
                owner: self.identity(),
            }),
        }
    }

    fn validate_unary_case_payload(
        &self,
        ordinal: u32,
        item: &Self,
        payload: &Self,
    ) -> Result<(), RuntimeNormalizedVariantSelectionError> {
        // The aggregate type inventory owns each identity's definition. A
        // unary case must reference that exact item, not an equal checked shape.
        if matches!(payload.shape(), RuntimeTypeShape::Tuple(items)
            if matches!(items.as_ref(), [actual] if actual.identity() == item.identity()))
        {
            Ok(())
        } else {
            Err(RuntimeNormalizedVariantSelectionError::PayloadMismatch {
                owner: self.identity(),
                ordinal,
            })
        }
    }

    fn select_builtin_case<'a>(
        &'a self,
        builtin: RuntimeBuiltinVariantIdentity,
        ordinal: u32,
        cases: impl ExactSizeIterator<Item = Option<&'a Self>>,
    ) -> Result<RuntimeNormalizedVariantSelection<'a>, RuntimeNormalizedVariantSelectionError> {
        let schemas = builtin.cases();
        let case_count = u32::try_from(cases.len()).map_err(|_| {
            RuntimeNormalizedVariantSelectionError::CaseCountOverflow {
                owner: self.identity(),
                count: cases.len(),
            }
        })?;
        if cases.len() != schemas.len() {
            return Err(RuntimeNormalizedVariantSelectionError::InvalidCaseSchema {
                owner: self.identity(),
                builtin,
            });
        }
        if ordinal >= case_count {
            return Err(RuntimeNormalizedVariantSelectionError::CaseOrdinal {
                owner: self.identity(),
                ordinal,
                case_count,
            });
        }
        let mut selected = None;
        for ((index, payload), schema) in cases.enumerate().zip(schemas) {
            if schema.has_payload() != payload.is_some() {
                return Err(RuntimeNormalizedVariantSelectionError::InvalidCaseSchema {
                    owner: self.identity(),
                    builtin,
                });
            }
            if u32::try_from(index).ok() == Some(ordinal) {
                selected = payload;
            }
        }
        Ok(RuntimeNormalizedVariantSelection {
            owner: self,
            ordinal,
            payload: selected,
        })
    }

    pub fn checked_type(&self) -> Result<RuntimeCheckedType, RuntimeCheckedTypeProjectionError> {
        self.checked_type_at(&RuntimeTypeProjectionPath::root())
    }

    /// Projects this accepted semantic type into the single plan-owned type
    /// graph. Child references remain semantic identities until the aggregate
    /// builder atomically rewrites the complete batch to plan-local IDs.
    #[must_use]
    pub fn runtime_plan_type_seed(&self) -> RuntimePlanTypeSeed {
        RuntimePlanTypeSeed::new(self.identity, self.runtime_plan_type_projection())
            .with_scope(self.scope.clone())
    }

    fn runtime_plan_type_projection(&self) -> RuntimePlanTypeProjection<RuntimeSemanticTypeId> {
        let child = |ty: &RuntimeNormalizedType| ty.identity();
        match self.shape() {
            RuntimeTypeShape::BoundType(reference) => {
                RuntimePlanTypeProjection::BoundType(*reference)
            }
            RuntimeTypeShape::Never => RuntimePlanTypeProjection::Never,
            RuntimeTypeShape::Unit => RuntimePlanTypeProjection::Unit,
            RuntimeTypeShape::Bool => RuntimePlanTypeProjection::Bool,
            RuntimeTypeShape::Signed(width) => RuntimePlanTypeProjection::Signed(*width),
            RuntimeTypeShape::Unsigned(width) => RuntimePlanTypeProjection::Unsigned(*width),
            RuntimeTypeShape::Float(format) => RuntimePlanTypeProjection::Float(*format),
            RuntimeTypeShape::String => RuntimePlanTypeProjection::String,
            RuntimeTypeShape::Color => RuntimePlanTypeProjection::Color,
            RuntimeTypeShape::Char => RuntimePlanTypeProjection::Char,
            RuntimeTypeShape::Bytes => RuntimePlanTypeProjection::Bytes,
            RuntimeTypeShape::Duration => RuntimePlanTypeProjection::Duration,
            RuntimeTypeShape::Progress => RuntimePlanTypeProjection::Progress,
            RuntimeTypeShape::DenseNumeric(dense) => {
                RuntimePlanTypeProjection::DenseNumeric(*dense)
            }
            RuntimeTypeShape::EntityReference(reference) => {
                RuntimePlanTypeProjection::EntityReference(
                    reference.as_ref().map(|payload| payload.identity()),
                )
            }
            RuntimeTypeShape::AgentValue => RuntimePlanTypeProjection::AgentValue,
            RuntimeTypeShape::PresentationResource(kind) => {
                RuntimePlanTypeProjection::PresentationResource(*kind)
            }
            RuntimeTypeShape::Range(item) => RuntimePlanTypeProjection::Range(child(item)),
            RuntimeTypeShape::Iterator(item) => RuntimePlanTypeProjection::Iterator(child(item)),
            RuntimeTypeShape::Sequence { kind, item } => RuntimePlanTypeProjection::Sequence {
                kind: kind.runtime_plan_kind(),
                item: child(item),
            },
            RuntimeTypeShape::Array { item, length } => RuntimePlanTypeProjection::Array {
                item: child(item),
                length: *length,
            },
            RuntimeTypeShape::Map { kind, key, value } => RuntimePlanTypeProjection::Map {
                kind: *kind,
                key: child(key),
                value: child(value),
            },
            RuntimeTypeShape::Need(item) => RuntimePlanTypeProjection::Need(child(item)),
            RuntimeTypeShape::Traversal { source, mapping } => {
                RuntimePlanTypeProjection::Traversal {
                    source: child(source),
                    mapping: child(mapping),
                }
            }
            RuntimeTypeShape::Stream { item, error } => RuntimePlanTypeProjection::Stream {
                item: child(item),
                error: child(error),
            },
            RuntimeTypeShape::Parser { .. } => {
                unreachable!("unsupported Parser shape cannot enter RuntimePlan type admission")
            }
            RuntimeTypeShape::Result {
                value,
                error,
                value_payload,
                error_payload,
            } => RuntimePlanTypeProjection::Result {
                value: child(value),
                error: child(error),
                value_payload: child(value_payload),
                error_payload: child(error_payload),
            },
            RuntimeTypeShape::Option { item, some_payload } => RuntimePlanTypeProjection::Option {
                item: child(item),
                some_payload: child(some_payload),
            },
            RuntimeTypeShape::BuiltinVariant { owner, cases } => {
                RuntimePlanTypeProjection::BuiltinVariant {
                    owner: *owner,
                    cases: cases
                        .iter()
                        .map(|payload| payload.as_ref().map(RuntimeNormalizedType::identity))
                        .collect(),
                }
            }
            RuntimeTypeShape::ThreadHandle(result) => {
                RuntimePlanTypeProjection::ThreadHandle(child(result))
            }
            RuntimeTypeShape::Shared(inner) => RuntimePlanTypeProjection::Shared(child(inner)),
            RuntimeTypeShape::Reference(inner) => {
                RuntimePlanTypeProjection::Reference(child(inner))
            }
            RuntimeTypeShape::Function {
                contract,
                parameters,
                result,
            } => RuntimePlanTypeProjection::Function {
                contract: contract.clone(),
                parameters: parameters
                    .iter()
                    .map(RuntimeNormalizedType::identity)
                    .collect(),
                result: child(result),
            },
            RuntimeTypeShape::Nominal { nominal, arguments } => {
                RuntimePlanTypeProjection::Nominal {
                    nominal: nominal.runtime_nominal_id(),
                    layout: nominal.layout(),
                    arguments: arguments
                        .iter()
                        .map(RuntimeNormalizedType::identity)
                        .collect(),
                }
            }
            RuntimeTypeShape::Tuple(items) => RuntimePlanTypeProjection::Tuple(
                items.iter().map(RuntimeNormalizedType::identity).collect(),
            ),
            RuntimeTypeShape::Record(fields) => RuntimePlanTypeProjection::Record(
                fields
                    .iter()
                    .map(|field| {
                        RuntimePlanRecordField::new(field.diagnostic_name(), field.ty().identity())
                    })
                    .collect(),
            ),
            RuntimeTypeShape::Choice(items) => RuntimePlanTypeProjection::Choice(
                items.iter().map(RuntimeNormalizedType::identity).collect(),
            ),
            RuntimeTypeShape::Opaque {
                producer,
                admission,
                value_class,
                persistence,
                arguments,
            } => RuntimePlanTypeProjection::Opaque {
                producer: producer.clone(),
                admission: *admission,
                value_class: *value_class,
                persistence: *persistence,
                arguments: arguments
                    .iter()
                    .map(RuntimeNormalizedType::identity)
                    .collect(),
            },
            RuntimeTypeShape::Agent(agent) => {
                RuntimePlanTypeProjection::Agent(agent.runtime_plan_projection())
            }
        }
    }

    pub(crate) fn append_runtime_plan_type_seeds(&self, seeds: &mut Vec<RuntimePlanTypeSeed>) {
        seeds.extend(Self::walk(vec![self]).map(Self::runtime_plan_type_seed));
    }

    /// Preorder, with a single stack for the forest. Child order is part of
    /// projection and diagnostic order, including Agent payloads.
    pub(super) fn walk(mut pending: Vec<&Self>) -> impl Iterator<Item = &Self> {
        pending.reverse();
        std::iter::from_fn(move || {
            let node = pending.pop()?;
            let start = pending.len();
            node.push_children(&mut pending);
            pending[start..].reverse();
            Some(node)
        })
    }

    fn push_children<'a>(&'a self, children: &mut Vec<&'a Self>) {
        match self.shape() {
            RuntimeTypeShape::EntityReference(reference) => {
                children.extend(reference.payload().map(Box::as_ref));
            }
            RuntimeTypeShape::Range(item)
            | RuntimeTypeShape::Iterator(item)
            | RuntimeTypeShape::ThreadHandle(item)
            | RuntimeTypeShape::Shared(item)
            | RuntimeTypeShape::Reference(item)
            | RuntimeTypeShape::Sequence { item, .. }
            | RuntimeTypeShape::Array { item, .. }
            | RuntimeTypeShape::Need(item)
            | RuntimeTypeShape::Agent(
                RuntimeAgentTypeShape::Probe(item) | RuntimeAgentTypeShape::DataShape(item),
            ) => children.push(item),
            RuntimeTypeShape::Map { key, value, .. }
            | RuntimeTypeShape::Traversal {
                source: key,
                mapping: value,
            }
            | RuntimeTypeShape::Stream {
                item: key,
                error: value,
            }
            | RuntimeTypeShape::Parser {
                item: key,
                error: value,
            } => children.extend([key.as_ref(), value.as_ref()]),
            RuntimeTypeShape::Result {
                value: key,
                error: value,
                value_payload,
                error_payload,
            } => children.extend([
                key.as_ref(),
                value.as_ref(),
                value_payload.as_ref(),
                error_payload.as_ref(),
            ]),
            RuntimeTypeShape::Option { item, some_payload } => {
                children.extend([item.as_ref(), some_payload.as_ref()]);
            }
            RuntimeTypeShape::BuiltinVariant { cases, .. } => {
                children.extend(cases.iter().flatten());
            }
            RuntimeTypeShape::Function {
                parameters, result, ..
            } => {
                children.extend(parameters);
                children.push(result);
            }
            RuntimeTypeShape::Nominal { arguments, .. }
            | RuntimeTypeShape::Tuple(arguments)
            | RuntimeTypeShape::Choice(arguments)
            | RuntimeTypeShape::Opaque { arguments, .. } => children.extend(arguments),
            RuntimeTypeShape::Record(fields) => {
                children.extend(fields.iter().map(RuntimeRecordTypeField::ty));
            }
            RuntimeTypeShape::BoundType(_)
            | RuntimeTypeShape::PresentationResource(_)
            | RuntimeTypeShape::Unit
            | RuntimeTypeShape::Never
            | RuntimeTypeShape::Bool
            | RuntimeTypeShape::Signed(_)
            | RuntimeTypeShape::Unsigned(_)
            | RuntimeTypeShape::Float(_)
            | RuntimeTypeShape::String
            | RuntimeTypeShape::Color
            | RuntimeTypeShape::Char
            | RuntimeTypeShape::Bytes
            | RuntimeTypeShape::Duration
            | RuntimeTypeShape::Progress
            | RuntimeTypeShape::DenseNumeric(_)
            | RuntimeTypeShape::AgentValue
            | RuntimeTypeShape::Agent(
                RuntimeAgentTypeShape::DebugStatePath
                | RuntimeAgentTypeShape::ObservationFieldPath
                | RuntimeAgentTypeShape::Predicate
                | RuntimeAgentTypeShape::Observation
                | RuntimeAgentTypeShape::ObservedObject
                | RuntimeAgentTypeShape::BoundingBox
                | RuntimeAgentTypeShape::ActionName
                | RuntimeAgentTypeShape::ActionTarget
                | RuntimeAgentTypeShape::ActionResult
                | RuntimeAgentTypeShape::EntityMetadata
                | RuntimeAgentTypeShape::SourceAnchor
                | RuntimeAgentTypeShape::ProjectGraphNeighborhood
                | RuntimeAgentTypeShape::ProjectGraphSymbol
                | RuntimeAgentTypeShape::ProjectGraphEdge
                | RuntimeAgentTypeShape::CaptureTarget
                | RuntimeAgentTypeShape::CaptureReference
                | RuntimeAgentTypeShape::Resource
                | RuntimeAgentTypeShape::RagContextPack
                | RuntimeAgentTypeShape::ObservedObjectId
                | RuntimeAgentTypeShape::Diagnostics
                | RuntimeAgentTypeShape::WaitError
                | RuntimeAgentTypeShape::ViewportPoint
                | RuntimeAgentTypeShape::RagError
                | RuntimeAgentTypeShape::SourcePosition
                | RuntimeAgentTypeShape::ProjectFlowControlSummary
                | RuntimeAgentTypeShape::ProjectGraphSummary
                | RuntimeAgentTypeShape::BinaryResourceBody
                | RuntimeAgentTypeShape::BinaryData,
            ) => {}
        }
    }

    fn checked_type_at(
        &self,
        path: &RuntimeTypeProjectionPath,
    ) -> Result<RuntimeCheckedType, RuntimeCheckedTypeProjectionError> {
        if matches!(
            self.shape(),
            RuntimeTypeShape::Function { .. } | RuntimeTypeShape::Need(_)
        ) {
            return Ok(RuntimeCheckedType::ExecutableRef(self.identity()));
        }
        if let Some(checked) = self.checked_leaf_type() {
            return Ok(checked);
        }
        if let Some(shape) = unsupported_runtime_shape(self.shape()) {
            return Err(self.unsupported(path, shape));
        }
        Ok(match self.shape() {
            RuntimeTypeShape::PresentationResource(kind) => {
                RuntimeCheckedType::PresentationResource(*kind)
            }
            RuntimeTypeShape::Sequence { item, .. } => RuntimeCheckedType::Sequence(Box::new(
                item.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::SequenceItem))?,
            )),
            RuntimeTypeShape::Map { kind, key, value } => RuntimeCheckedType::Map {
                kind: *kind,
                key: Box::new(
                    key.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::MapKey))?,
                ),
                value: Box::new(
                    value.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::MapValue))?,
                ),
            },
            RuntimeTypeShape::Array { item, length } => RuntimeCheckedType::Array {
                item: Box::new(
                    item.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::SequenceItem))?,
                ),
                length: length
                    .constant()
                    .ok_or_else(|| self.unsupported(path, RuntimeUnsupportedTypeShape::Bound))?,
            },
            RuntimeTypeShape::Nominal { nominal, arguments } => RuntimeCheckedType::Nominal {
                nominal: nominal.runtime_nominal_id(),
                semantic_identity: self.identity(),
                layout: nominal.layout(),
                arguments: arguments
                    .iter()
                    .enumerate()
                    .map(|(index, argument)| {
                        argument.checked_type_at(&path.pushed(
                            RuntimeTypeProjectionStep::NominalArgument(projection_index(index)),
                        ))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            },
            RuntimeTypeShape::Choice(alternatives) => RuntimeCheckedType::Choice(
                alternatives
                    .iter()
                    .enumerate()
                    .map(|(index, alternative)| {
                        alternative.checked_type_at(&path.pushed(
                            RuntimeTypeProjectionStep::ChoiceAlternative(projection_index(index)),
                        ))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            RuntimeTypeShape::Tuple(items) => RuntimeCheckedType::Tuple(
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        item.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::TupleItem(
                            projection_index(index),
                        )))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            RuntimeTypeShape::Record(fields) => {
                let mut checked = Vec::with_capacity(fields.len());
                for (index, field) in fields.iter().enumerate() {
                    let field_path = path.pushed(RuntimeTypeProjectionStep::RecordField(
                        projection_index(index),
                    ));
                    let field_id = RuntimeRecordFieldId::try_from_zero_based_ordinal(index)
                        .map_err(|_| RuntimeCheckedTypeProjectionError::InvalidRecord {
                            semantic_identity: self.identity(),
                            path: field_path.clone(),
                            reason: RuntimeCheckedRecordTypeError::FieldOrdinalOverflow,
                        })?;
                    checked.push((
                        field_id,
                        field.diagnostic_name().to_owned(),
                        field.ty().checked_type_at(&field_path)?,
                    ));
                }
                RuntimeCheckedType::try_record(checked).map_err(|reason| {
                    RuntimeCheckedTypeProjectionError::InvalidRecord {
                        semantic_identity: self.identity(),
                        path: path.clone(),
                        reason,
                    }
                })?
            }
            RuntimeTypeShape::Result {
                value,
                error,
                value_payload,
                error_payload,
            } => {
                let value =
                    value.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::ResultOk))?;
                let error =
                    error.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::ResultError))?;
                let checked_value_payload = value_payload.checked_type_at(
                    &path.pushed(RuntimeTypeProjectionStep::BuiltinVariantCase(0)),
                )?;
                let checked_error_payload = error_payload.checked_type_at(
                    &path.pushed(RuntimeTypeProjectionStep::BuiltinVariantCase(1)),
                )?;
                if checked_value_payload != RuntimeCheckedType::Tuple(vec![value.clone()])
                    || checked_error_payload != RuntimeCheckedType::Tuple(vec![error.clone()])
                {
                    return Err(RuntimeCheckedTypeProjectionError::InvalidBuiltinVariant {
                        semantic_identity: self.identity(),
                        path: path.clone(),
                        owner: RuntimeBuiltinVariantIdentity::Result,
                    });
                }
                RuntimeCheckedType::Result {
                    ok: Box::new(value),
                    error: Box::new(error),
                }
            }
            RuntimeTypeShape::Option { item, some_payload } => {
                let item =
                    item.checked_type_at(&path.pushed(RuntimeTypeProjectionStep::OptionItem))?;
                let checked_payload = some_payload.checked_type_at(
                    &path.pushed(RuntimeTypeProjectionStep::BuiltinVariantCase(0)),
                )?;
                if checked_payload != RuntimeCheckedType::Tuple(vec![item.clone()]) {
                    return Err(RuntimeCheckedTypeProjectionError::InvalidBuiltinVariant {
                        semantic_identity: self.identity(),
                        path: path.clone(),
                        owner: RuntimeBuiltinVariantIdentity::Option,
                    });
                }
                RuntimeCheckedType::Option(Box::new(item))
            }
            RuntimeTypeShape::BuiltinVariant { owner, cases } => {
                let payloads = cases
                    .iter()
                    .enumerate()
                    .map(|(index, payload)| {
                        payload
                            .as_ref()
                            .map(|payload| {
                                payload.checked_type_at(&path.pushed(
                                    RuntimeTypeProjectionStep::BuiltinVariantCase(
                                        projection_index(index),
                                    ),
                                ))
                            })
                            .transpose()
                    })
                    .collect::<Result<Vec<_>, RuntimeCheckedTypeProjectionError>>()?;
                RuntimeCheckedType::try_builtin_variant(*owner, payloads).map_err(|_| {
                    RuntimeCheckedTypeProjectionError::InvalidBuiltinVariant {
                        semantic_identity: self.identity(),
                        path: path.clone(),
                        owner: *owner,
                    }
                })?
            }
            RuntimeTypeShape::Opaque {
                producer,
                admission,
                value_class,
                persistence,
                ..
            } => RuntimeCheckedType::Opaque {
                owner: RuntimeOpaqueTypeOwner::with_admission(
                    producer.clone(),
                    self.identity(),
                    *admission,
                    *value_class,
                    *persistence,
                ),
            },
            RuntimeTypeShape::BoundType(_)
            | RuntimeTypeShape::Never
            | RuntimeTypeShape::Unit
            | RuntimeTypeShape::Bool
            | RuntimeTypeShape::Signed(_)
            | RuntimeTypeShape::Unsigned(_)
            | RuntimeTypeShape::Float(_)
            | RuntimeTypeShape::String
            | RuntimeTypeShape::Color
            | RuntimeTypeShape::Char
            | RuntimeTypeShape::Bytes
            | RuntimeTypeShape::Duration
            | RuntimeTypeShape::Progress
            | RuntimeTypeShape::DenseNumeric(_)
            | RuntimeTypeShape::EntityReference(_)
            | RuntimeTypeShape::AgentValue
            | RuntimeTypeShape::Range(_)
            | RuntimeTypeShape::Iterator(_)
            | RuntimeTypeShape::Need(_)
            | RuntimeTypeShape::Traversal { .. }
            | RuntimeTypeShape::Stream { .. }
            | RuntimeTypeShape::Parser { .. }
            | RuntimeTypeShape::ThreadHandle(_)
            | RuntimeTypeShape::Shared(_)
            | RuntimeTypeShape::Reference(_)
            | RuntimeTypeShape::Function { .. } => {
                unreachable!("leaf and unsupported shapes returned before recursive projection")
            }
            RuntimeTypeShape::Agent(agent) => {
                RuntimeCheckedType::Agent(agent.try_project(|child, step| {
                    child.checked_type_at(&path.pushed(step)).map(Box::new)
                })?)
            }
        })
    }

    fn checked_leaf_type(&self) -> Option<RuntimeCheckedType> {
        match self.shape() {
            RuntimeTypeShape::Never => Some(RuntimeCheckedType::Never),
            RuntimeTypeShape::Unit => Some(RuntimeCheckedType::Unit),
            RuntimeTypeShape::Bool => Some(RuntimeCheckedType::Bool),
            RuntimeTypeShape::Signed(width) => Some(RuntimeCheckedType::Signed(*width)),
            RuntimeTypeShape::Unsigned(width) => Some(RuntimeCheckedType::Unsigned(*width)),
            RuntimeTypeShape::Float(format) => Some(RuntimeCheckedType::Float(*format)),
            RuntimeTypeShape::String => Some(RuntimeCheckedType::String),
            RuntimeTypeShape::Color => Some(RuntimeCheckedType::Color),
            RuntimeTypeShape::Char => Some(RuntimeCheckedType::Char),
            RuntimeTypeShape::Bytes => Some(RuntimeCheckedType::Bytes),
            RuntimeTypeShape::Duration => Some(RuntimeCheckedType::Duration),
            RuntimeTypeShape::Progress => Some(RuntimeCheckedType::Progress),
            RuntimeTypeShape::DenseNumeric(dense) => Some(RuntimeCheckedType::DenseNumeric(*dense)),
            RuntimeTypeShape::EntityReference(reference) => {
                Some(RuntimeCheckedType::EntityReference(
                    reference.as_ref().map(|payload| payload.identity()),
                ))
            }
            RuntimeTypeShape::AgentValue => Some(RuntimeCheckedType::AgentValue),
            _ => None,
        }
    }

    fn unsupported(
        &self,
        path: &RuntimeTypeProjectionPath,
        shape: RuntimeUnsupportedTypeShape,
    ) -> RuntimeCheckedTypeProjectionError {
        RuntimeCheckedTypeProjectionError::UnsupportedRuntimeShape {
            semantic_identity: self.identity(),
            path: path.clone(),
            shape,
        }
    }
}

fn projection_index(index: usize) -> u32 {
    u32::try_from(index).expect("normalized type collections fit the u32 contract")
}

fn unsupported_runtime_shape(shape: &RuntimeTypeShape) -> Option<RuntimeUnsupportedTypeShape> {
    match shape {
        RuntimeTypeShape::BoundType(_) => Some(RuntimeUnsupportedTypeShape::Bound),
        RuntimeTypeShape::Range(_) => Some(RuntimeUnsupportedTypeShape::Range),
        RuntimeTypeShape::Iterator(_) => Some(RuntimeUnsupportedTypeShape::Iterator),
        RuntimeTypeShape::Traversal { .. } => Some(RuntimeUnsupportedTypeShape::Traversal),
        RuntimeTypeShape::Stream { .. } => Some(RuntimeUnsupportedTypeShape::Stream),
        RuntimeTypeShape::Parser { .. } => Some(RuntimeUnsupportedTypeShape::Parser),
        RuntimeTypeShape::ThreadHandle(_) => Some(RuntimeUnsupportedTypeShape::ThreadHandle),
        RuntimeTypeShape::Shared(_) => Some(RuntimeUnsupportedTypeShape::Shared),
        RuntimeTypeShape::Reference(_) => Some(RuntimeUnsupportedTypeShape::Reference),
        RuntimeTypeShape::Function { .. } => Some(RuntimeUnsupportedTypeShape::Function),
        _ => None,
    }
}

impl RuntimeAgentTypeShape {
    fn runtime_plan_projection(&self) -> RuntimeAgentTypeProjection<RuntimeSemanticTypeId> {
        self.try_project(|value, _step| Ok::<_, std::convert::Infallible>(value.identity()))
            .unwrap_or_else(|impossible| match impossible {})
    }

    fn try_project<R, E>(
        &self,
        mut project: impl FnMut(&RuntimeNormalizedType, RuntimeTypeProjectionStep) -> Result<R, E>,
    ) -> Result<RuntimeAgentTypeProjection<R>, E> {
        Ok(match self {
            Self::DebugStatePath => RuntimeAgentTypeProjection::DebugStatePath,
            Self::ObservationFieldPath => RuntimeAgentTypeProjection::ObservationFieldPath,
            Self::Probe(value) => RuntimeAgentTypeProjection::Probe(project(
                value,
                RuntimeTypeProjectionStep::AgentProbeValue,
            )?),
            Self::Predicate => RuntimeAgentTypeProjection::Predicate,
            Self::Observation => RuntimeAgentTypeProjection::Observation,
            Self::ObservedObject => RuntimeAgentTypeProjection::ObservedObject,
            Self::BoundingBox => RuntimeAgentTypeProjection::BoundingBox,
            Self::ActionName => RuntimeAgentTypeProjection::ActionName,
            Self::ActionTarget => RuntimeAgentTypeProjection::ActionTarget,
            Self::ActionResult => RuntimeAgentTypeProjection::ActionResult,
            Self::DataShape(value) => RuntimeAgentTypeProjection::DataShape(project(
                value,
                RuntimeTypeProjectionStep::AgentDataShapeValue,
            )?),
            Self::EntityMetadata => RuntimeAgentTypeProjection::EntityMetadata,
            Self::SourceAnchor => RuntimeAgentTypeProjection::SourceAnchor,
            Self::ProjectGraphNeighborhood => RuntimeAgentTypeProjection::ProjectGraphNeighborhood,
            Self::ProjectGraphSymbol => RuntimeAgentTypeProjection::ProjectGraphSymbol,
            Self::ProjectGraphEdge => RuntimeAgentTypeProjection::ProjectGraphEdge,
            Self::CaptureTarget => RuntimeAgentTypeProjection::CaptureTarget,
            Self::CaptureReference => RuntimeAgentTypeProjection::CaptureReference,
            Self::Resource => RuntimeAgentTypeProjection::Resource,
            Self::RagContextPack => RuntimeAgentTypeProjection::RagContextPack,
            Self::ObservedObjectId => RuntimeAgentTypeProjection::ObservedObjectId,
            Self::Diagnostics => RuntimeAgentTypeProjection::Diagnostics,
            Self::WaitError => RuntimeAgentTypeProjection::WaitError,
            Self::ViewportPoint => RuntimeAgentTypeProjection::ViewportPoint,
            Self::RagError => RuntimeAgentTypeProjection::RagError,
            Self::SourcePosition => RuntimeAgentTypeProjection::SourcePosition,
            Self::ProjectFlowControlSummary => {
                RuntimeAgentTypeProjection::ProjectFlowControlSummary
            }
            Self::ProjectGraphSummary => RuntimeAgentTypeProjection::ProjectGraphSummary,
            Self::BinaryResourceBody => RuntimeAgentTypeProjection::BinaryResourceBody,
            Self::BinaryData => RuntimeAgentTypeProjection::BinaryData,
        })
    }
}

impl RuntimeSequenceKind {
    const fn runtime_plan_kind(self) -> RuntimePlanSequenceKind {
        match self {
            Self::Vec => RuntimePlanSequenceKind::Vec,
            Self::Array => RuntimePlanSequenceKind::Array,
            Self::Slice => RuntimePlanSequenceKind::Slice,
            Self::Seq => RuntimePlanSequenceKind::Seq,
        }
    }
}

pub(super) fn normalized_payload_matches_schema(
    normalized: Option<&RuntimeNormalizedType>,
    schema: Option<&RuntimeTypeSchema>,
    graph: &RuntimeNominalSchemaGraph,
) -> bool {
    match (normalized, schema) {
        (None, None) => true,
        (Some(normalized), Some(schema)) => {
            normalized_type_matches_schema(normalized, schema, graph)
        }
        _ => false,
    }
}

/// Correlates the complete normalized payload with the sealed source graph.
/// Nominal references terminate recursive schemas at their exact instance ID.
pub(super) fn normalized_type_matches_schema(
    normalized: &RuntimeNormalizedType,
    schema: &RuntimeTypeSchema,
    graph: &RuntimeNominalSchemaGraph,
) -> bool {
    let mut pending = vec![(normalized, schema)];
    while let Some((normalized, schema)) = pending.pop() {
        if let RuntimeTypeSchema::ExecutableRef(identity) = schema {
            if normalized.identity() != *identity {
                return false;
            }
            continue;
        }
        match (normalized.shape(), schema) {
            (RuntimeTypeShape::Float(a), RuntimeTypeSchema::Float(b)) if a == b => {}
            (RuntimeTypeShape::Unit, RuntimeTypeSchema::Unit)
            | (RuntimeTypeShape::Never, RuntimeTypeSchema::Never)
            | (RuntimeTypeShape::Bool, RuntimeTypeSchema::Bool)
            | (RuntimeTypeShape::Signed(RuntimeSignedIntWidth::I8), RuntimeTypeSchema::I8)
            | (RuntimeTypeShape::Signed(RuntimeSignedIntWidth::I16), RuntimeTypeSchema::I16)
            | (RuntimeTypeShape::Signed(RuntimeSignedIntWidth::I32), RuntimeTypeSchema::I32)
            | (RuntimeTypeShape::Signed(RuntimeSignedIntWidth::I64), RuntimeTypeSchema::I64)
            | (RuntimeTypeShape::Signed(RuntimeSignedIntWidth::I128), RuntimeTypeSchema::I128)
            | (RuntimeTypeShape::Signed(RuntimeSignedIntWidth::ISize), RuntimeTypeSchema::ISize)
            | (RuntimeTypeShape::Unsigned(RuntimeUnsignedIntWidth::U8), RuntimeTypeSchema::U8)
            | (RuntimeTypeShape::Unsigned(RuntimeUnsignedIntWidth::U16), RuntimeTypeSchema::U16)
            | (RuntimeTypeShape::Unsigned(RuntimeUnsignedIntWidth::U32), RuntimeTypeSchema::U32)
            | (RuntimeTypeShape::Unsigned(RuntimeUnsignedIntWidth::U64), RuntimeTypeSchema::U64)
            | (
                RuntimeTypeShape::Unsigned(RuntimeUnsignedIntWidth::U128),
                RuntimeTypeSchema::U128,
            )
            | (
                RuntimeTypeShape::Unsigned(RuntimeUnsignedIntWidth::USize),
                RuntimeTypeSchema::USize,
            )
            | (RuntimeTypeShape::String, RuntimeTypeSchema::String)
            | (RuntimeTypeShape::Color, RuntimeTypeSchema::Color)
            | (RuntimeTypeShape::Char, RuntimeTypeSchema::Char)
            | (RuntimeTypeShape::Duration, RuntimeTypeSchema::Duration)
            | (RuntimeTypeShape::Progress, RuntimeTypeSchema::Progress)
            | (RuntimeTypeShape::AgentValue, RuntimeTypeSchema::AgentValue)
            | (
                RuntimeTypeShape::Bytes,
                RuntimeTypeSchema::Bytes {
                    format: RuntimeBytesFormat::Binary,
                },
            ) => {}
            (
                RuntimeTypeShape::EntityReference(expected),
                RuntimeTypeSchema::EntityReference(actual),
            ) if expected.as_ref().map(|payload| payload.identity()) == *actual => {}
            (RuntimeTypeShape::DenseNumeric(expected), RuntimeTypeSchema::DenseNumeric(actual))
                if expected == actual => {}
            (RuntimeTypeShape::Sequence { kind, item }, RuntimeTypeSchema::Seq(schema))
                if !matches!(kind, RuntimeSequenceKind::Array) =>
            {
                pending.push((item, schema));
            }
            (
                RuntimeTypeShape::Array { item, length },
                RuntimeTypeSchema::Array {
                    item: schema,
                    length: expected,
                },
            ) if length.constant() == Some(*expected) => {
                pending.push((item, schema));
            }
            (
                RuntimeTypeShape::Map { kind, key, value },
                RuntimeTypeSchema::Map {
                    kind: expected,
                    key: schema_key,
                    value: schema_value,
                },
            ) if kind == expected => {
                pending.push((key, schema_key));
                pending.push((value, schema_value));
            }
            (
                RuntimeTypeShape::Option { item, some_payload },
                RuntimeTypeSchema::Builtin(schema),
            ) if schema.owner() == RuntimeBuiltinVariantIdentity::Option
                && matches!(some_payload.shape(), RuntimeTypeShape::Tuple(fields)
                    if matches!(fields.as_ref(), [wrapped] if wrapped == item.as_ref())) =>
            {
                let [expected] = schema.payloads() else {
                    return false;
                };
                pending.push((item, expected));
            }
            (
                RuntimeTypeShape::Result {
                    value,
                    error,
                    value_payload,
                    error_payload,
                },
                RuntimeTypeSchema::Builtin(schema),
            ) if schema.owner() == RuntimeBuiltinVariantIdentity::Result
                && matches!(value_payload.shape(), RuntimeTypeShape::Tuple(fields)
                    if matches!(fields.as_ref(), [wrapped] if wrapped == value.as_ref()))
                && matches!(error_payload.shape(), RuntimeTypeShape::Tuple(fields)
                    if matches!(fields.as_ref(), [wrapped] if wrapped == error.as_ref())) =>
            {
                let [expected_value, expected_error] = schema.payloads() else {
                    return false;
                };
                pending.push((value, expected_value));
                pending.push((error, expected_error));
            }
            (
                RuntimeTypeShape::BuiltinVariant { owner, cases },
                RuntimeTypeSchema::Builtin(schema),
            ) if *owner == schema.owner() && cases.len() == owner.cases().len() => {
                for (ordinal, case) in cases.iter().enumerate() {
                    let Some((_, expected)) = schema.case(ordinal) else {
                        return false;
                    };
                    match (case, expected) {
                        (None, None) => {}
                        (Some(payload), Some(expected)) => {
                            let RuntimeTypeShape::Tuple(fields) = payload.shape() else {
                                return false;
                            };
                            let [field] = fields.as_ref() else {
                                return false;
                            };
                            pending.push((field, expected));
                        }
                        _ => return false,
                    }
                }
            }
            (RuntimeTypeShape::Tuple(items), RuntimeTypeSchema::Tuple(expected))
            | (RuntimeTypeShape::Choice(items), RuntimeTypeSchema::Choice(expected))
                if items.len() == expected.len() =>
            {
                pending.extend(items.iter().zip(expected.iter()));
            }
            (
                RuntimeTypeShape::Record(fields),
                RuntimeTypeSchema::RecordValue { fields: expected },
            ) if fields.len() == expected.len() => {
                for (ordinal, (field, expected)) in fields.iter().zip(expected.iter()).enumerate() {
                    if u32::try_from(ordinal).ok() != Some(expected.field().zero_based())
                        || field.diagnostic_name() != expected.name()
                    {
                        return false;
                    }
                    pending.push((field.ty(), expected.schema()));
                }
            }
            (
                RuntimeTypeShape::Nominal { nominal, arguments },
                RuntimeTypeSchema::NominalRef(expected),
            ) if nominal.identity() == expected.semantic_identity()
                && nominal.runtime_nominal_id() == expected.nominal().clone() =>
            {
                let Some(definition) = graph.definition(expected.semantic_identity()) else {
                    return false;
                };
                if definition.identity() != expected
                    || definition.arguments().len() != arguments.len()
                {
                    return false;
                }
                pending.extend(arguments.iter().zip(definition.arguments()));
            }
            (
                RuntimeTypeShape::Opaque {
                    producer,
                    admission,
                    value_class,
                    persistence,
                    arguments,
                },
                RuntimeTypeSchema::ExactOpaque {
                    owner,
                    arguments: expected,
                },
            ) if owner
                == &RuntimeOpaqueTypeOwner::with_admission(
                    producer.clone(),
                    normalized.identity(),
                    *admission,
                    *value_class,
                    *persistence,
                )
                && arguments.len() == expected.len() =>
            {
                pending.extend(arguments.iter().zip(expected.iter()));
            }
            _ => return false,
        }
    }
    true
}

pub(super) fn validate_normalized_variant_payloads(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    cases: &[RuntimeNormalizedVariantCase],
) -> Result<(), RuntimeSemanticFactsError> {
    for case in cases {
        if let Some(payload) = case.payload() {
            validate_normalized_type(modules, payload)?;
        }
    }
    Ok(())
}

pub(super) fn validate_normalized_type(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    ty: &RuntimeNormalizedType,
) -> Result<(), RuntimeSemanticFactsError> {
    for ty in RuntimeNormalizedType::walk(vec![ty]) {
        match ty.shape() {
            RuntimeTypeShape::Traversal { source, mapping } => {
                let invalid = || RuntimeSemanticFactsError::InvalidTraversalType {
                    identity: ty.identity(),
                };
                let (RuntimeTypeShape::Sequence { item: input, .. }
                | RuntimeTypeShape::Array { item: input, .. }) = source.shape()
                else {
                    return Err(invalid());
                };
                let RuntimeTypeShape::Function {
                    parameters, result, ..
                } = mapping.shape()
                else {
                    return Err(invalid());
                };
                if parameters.len() != 1 || parameters[0].identity() != input.identity() {
                    return Err(invalid());
                }
                let RuntimeTypeShape::Need(payload) = result.shape() else {
                    return Err(invalid());
                };
                if !matches!(payload.shape(), RuntimeTypeShape::Result { .. }) {
                    return Err(invalid());
                }
            }
            RuntimeTypeShape::Option { item, some_payload } => {
                if !normalized_tuple_payload_matches(some_payload, &[item.as_ref()]) {
                    return Err(RuntimeSemanticFactsError::WrongVariantIdentity);
                }
            }
            RuntimeTypeShape::Result {
                value,
                error,
                value_payload,
                error_payload,
            } => {
                if !normalized_tuple_payload_matches(value_payload, &[value.as_ref()])
                    || !normalized_tuple_payload_matches(error_payload, &[error.as_ref()])
                {
                    return Err(RuntimeSemanticFactsError::WrongVariantIdentity);
                }
            }
            RuntimeTypeShape::BuiltinVariant { .. } | RuntimeTypeShape::Record(_) => {
                ty.checked_type()
                    .map_err(|_| RuntimeSemanticFactsError::WrongVariantIdentity)?;
            }
            RuntimeTypeShape::Nominal { nominal, .. } => validate_nominal(modules, nominal)?,
            _ => {}
        }
    }
    Ok(())
}
