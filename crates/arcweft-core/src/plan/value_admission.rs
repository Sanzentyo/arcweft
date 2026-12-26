//! Value admission against the existing plan tables, including recursive domains.
//!
//! The building and complete-inventory phases borrow the same authorities. No checked-type
//! tree or additional nominal catalog is materialized for executable acceptance.

use thiserror::Error;

mod literal_source;
pub(crate) use literal_source::RuntimePlanLiteralMaterialization;

use crate::entry::schema::{
    value_budget::ValidationWork,
    value_encoding::{self, ValueAdmission, ValueAdmissionOrigin, ValueValidation},
};
use crate::entry::{
    RuntimeNominalSchemaIdentity, RuntimeSchemaError, RuntimeSchemaLimits, RuntimeValueDigest,
};
use crate::pattern::{RuntimeOpaqueTypeAdmission, RuntimeOpaqueTypeOwner};
use crate::program_types::RuntimeValueTypeContext;
use crate::runtime_id::RuntimePlanTypeId;
#[cfg(test)]
use crate::value::RuntimeIterator;
use crate::value::{
    RuntimeRange, RuntimeRangeIterator, RuntimeReductionProducer, RuntimeScalarView as Scalar,
    RuntimeUnsignedIntWidth, RuntimeValue, RuntimeValueView as View,
};

use super::{
    RuntimeAgentTypeProjection, RuntimeNominalRecordDomain, RuntimeNominalRecordDomainField,
    RuntimePlan, RuntimePlanRecordField, RuntimePlanTypeDeclaration,
    RuntimePlanTypeProjection as Type, RuntimeVariantDomain,
    nominal_record_domains::RuntimeNominalRecordDomainTableBuilder,
    type_table::RuntimePlanTypeTableBuilder, variant_domains::RuntimeVariantDomainTableBuilder,
};

/// A value cannot be admitted under a plan-local type and the selected limits.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimePlanValueAdmissionError {
    #[error("scoped runtime type {ty} cannot admit an executable value")]
    ScopedType { ty: RuntimePlanTypeId },
    #[error("runtime plan has no type {ty}")]
    UnknownType { ty: RuntimePlanTypeId },
    #[error("runtime value does not satisfy plan type {ty}: {source}")]
    Value {
        ty: RuntimePlanTypeId,
        source: RuntimeSchemaError,
    },
}

impl RuntimePlan {
    /// Validates a live value against this plan's exact type/domain tables,
    /// including recursive nominal descendants, without persistence encoding.
    pub fn validate_live_value(
        &self,
        ty: RuntimePlanTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        self.inventory.validate_live_value(ty, value, limits)
    }

    pub(crate) fn validate_live_value_view_with_work(
        &self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
        work: &ValidationWork,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        self.inventory
            .validate_live_value_view_with_work(ty, value, work)
    }

    /// Validates a decoded private snapshot candidate before publication.
    pub fn validate_snapshot_value(
        &self,
        ty: RuntimePlanTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        self.inventory.validate_snapshot_value(ty, value, limits)
    }

    /// Validates the complete finite value through the plan's type and nominal
    /// domain tables, and hashes its canonical persistent representation.
    /// Recursive type edges are followed only when the value has a descendant.
    pub fn accepts_value(
        &self,
        ty: RuntimePlanTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<RuntimeValueDigest, RuntimePlanValueAdmissionError> {
        self.inventory.accepts_value(ty, value, limits)
    }
}

impl super::RuntimePlanInventory {
    pub(crate) fn validate_value_relation<
        C: crate::program_types::RuntimeValueTypeContext<RuntimePlanTypeId>,
    >(
        &self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
        context: &mut C,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        self.type_table()
            .get(ty)
            .ok_or(RuntimePlanValueAdmissionError::UnknownType { ty })?;
        let work = context.validation_work();
        let limits = work.limits();
        let origin = context.admission_origin();
        let mut validation = PlanValueValidation {
            authority: PlanValueAuthority::Inventory(self),
            work,
            origin,
            context,
            mode: PlanValueValidationMode::Value,
        };
        match origin {
            ValueAdmissionOrigin::Live => value_encoding::validate_live_view(
                value,
                limits,
                &mut validation,
                Expected::Type(ty),
            ),
            ValueAdmissionOrigin::InertSnapshot => value_encoding::validate_snapshot_view(
                value,
                limits,
                &mut validation,
                Expected::Type(ty),
            ),
        }
        .map_err(|source| RuntimePlanValueAdmissionError::Value { ty, source })
    }
    /// Validates a live value against this plan's exact type/domain tables,
    /// including recursive nominal descendants, without persistence encoding.
    pub fn validate_live_value(
        &self,
        ty: RuntimePlanTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        self.validate_live_value_view(ty, value.view(), limits)
    }

    pub(crate) fn validate_live_value_view(
        &self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        self.validate_live_value_view_with_work(ty, value, &ValidationWork::new(limits))
    }

    pub(crate) fn validate_live_value_view_with_work(
        &self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
        work: &ValidationWork,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        let limits = work.limits();
        let row = self
            .type_table()
            .get(ty)
            .ok_or(RuntimePlanValueAdmissionError::UnknownType { ty })?;
        let binding = value
            .construction_instantiation()
            .filter(|(identity, _)| !row.scope().is_root() && *identity == row.semantic_identity())
            .map(|(_, binding)| binding);
        crate::program_types::RuntimeFunctionEffectInstantiation::with_value_relation(
            self,
            ValueAdmissionOrigin::Live,
            binding,
            work,
            |context| {
                let mut validation = PlanValueValidation {
                    authority: PlanValueAuthority::Inventory(self),
                    work: context.validation_work(),
                    origin: ValueAdmissionOrigin::Live,
                    context,
                    mode: PlanValueValidationMode::Value,
                };
                value_encoding::validate_live_view(
                    value,
                    limits,
                    &mut validation,
                    Expected::Type(ty),
                )
            },
        )
        .map_err(|source| RuntimePlanValueAdmissionError::Value { ty, source })?
        .ok_or_else(|| RuntimePlanValueAdmissionError::Value {
            ty,
            source: RuntimeSchemaError::Type {
                path: "$".to_owned(),
                expected: "admitted plan type binding",
                actual: value.type_name(),
            },
        })
    }

    /// Validates a decoded private snapshot candidate before publication.
    pub fn validate_snapshot_value(
        &self,
        ty: RuntimePlanTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        self.validate_snapshot_value_view(
            ty,
            value.view(),
            &ValidationWork::new(limits),
            ValueAdmissionOrigin::Live,
        )
    }

    pub(crate) fn validate_snapshot_value_view(
        &self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
        work: &ValidationWork,
        origin: ValueAdmissionOrigin,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        let limits = work.limits();
        let row = self
            .type_table()
            .get(ty)
            .ok_or(RuntimePlanValueAdmissionError::UnknownType { ty })?;
        let binding = value
            .construction_instantiation()
            .filter(|(identity, _)| !row.scope().is_root() && *identity == row.semantic_identity())
            .map(|(_, binding)| binding);
        crate::program_types::RuntimeFunctionEffectInstantiation::with_value_relation(
            self,
            origin,
            binding,
            work,
            |context| {
                let mut validation = PlanValueValidation {
                    authority: PlanValueAuthority::Inventory(self),
                    work: context.validation_work(),
                    origin,
                    context,
                    mode: PlanValueValidationMode::Value,
                };
                value_encoding::validate_snapshot_view(
                    value,
                    limits,
                    &mut validation,
                    Expected::Type(ty),
                )
            },
        )
        .map_err(|source| RuntimePlanValueAdmissionError::Value { ty, source })?
        .ok_or_else(|| RuntimePlanValueAdmissionError::Value {
            ty,
            source: RuntimeSchemaError::Type {
                path: "$".to_owned(),
                expected: "admitted plan type binding",
                actual: value.type_name(),
            },
        })
    }

    /// Validates the complete finite value through the plan's type and nominal
    /// domain tables, and hashes its canonical persistent representation.
    /// Recursive type edges are followed only when the value has a descendant.
    pub fn accepts_value(
        &self,
        ty: RuntimePlanTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<RuntimeValueDigest, RuntimePlanValueAdmissionError> {
        self.accepts_value_view(ty, value.view(), limits, ValueAdmissionOrigin::Live)
    }

    pub(crate) fn accepts_value_view(
        &self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
        limits: RuntimeSchemaLimits,
        origin: ValueAdmissionOrigin,
    ) -> Result<RuntimeValueDigest, RuntimePlanValueAdmissionError> {
        let mut validation =
            PlanValueValidation::new(PlanValueAuthority::Inventory(self), ty, limits)?;
        validation.origin = origin;
        value_encoding::validate_and_hash_view(value, limits, &mut validation, Expected::Type(ty))
            .map_err(|source| RuntimePlanValueAdmissionError::Value { ty, source })
    }
}

/// Borrowed phase context; every lookup uses the original admitted tables.
#[derive(Clone, Copy)]
pub(crate) enum PlanValueAuthority<'a> {
    Inventory(&'a super::RuntimePlanInventory),
    Building {
        types: &'a RuntimePlanTypeTableBuilder,
        records: &'a RuntimeNominalRecordDomainTableBuilder,
        variants: &'a RuntimeVariantDomainTableBuilder,
    },
}

impl<'a> PlanValueAuthority<'a> {
    pub(crate) fn get(&self, ty: RuntimePlanTypeId) -> Option<&'a RuntimePlanTypeDeclaration> {
        match self {
            Self::Inventory(plan) => plan.type_table().get(ty),
            Self::Building { types, .. } => types.get(ty),
        }
    }

    pub(crate) fn type_for_semantic(
        self,
        semantic_type: crate::pattern::RuntimeSemanticTypeId,
    ) -> Result<&'a RuntimePlanTypeDeclaration, crate::program_types::RuntimeProgramTypeError> {
        self.by_semantic(semantic_type)
            .and_then(|ty| self.get(ty))
            .ok_or(crate::program_types::RuntimeProgramTypeError::Missing { semantic_type })
    }

    fn declaration(&self, ty: RuntimePlanTypeId) -> &'a RuntimePlanTypeDeclaration {
        self.get(ty)
            .expect("admission established every type/domain reference")
    }
    fn by_semantic(
        &self,
        semantic: crate::pattern::RuntimeSemanticTypeId,
    ) -> Option<RuntimePlanTypeId> {
        match self {
            Self::Inventory(plan) => plan.type_table().id_for_semantic(semantic),
            Self::Building { types, .. } => types.id_for_semantic(semantic),
        }
    }

    pub(crate) fn record(&self, ty: RuntimePlanTypeId) -> Option<&'a RuntimeNominalRecordDomain> {
        match self {
            Self::Inventory(plan) => plan.nominal_record_domains().get(ty),
            Self::Building { records, .. } => records.get(ty),
        }
    }

    pub(crate) fn variant(&self, ty: RuntimePlanTypeId) -> Option<&'a RuntimeVariantDomain> {
        match self {
            Self::Inventory(plan) => plan.variant_domains().get(ty),
            Self::Building { variants, .. } => variants.get(ty),
        }
    }

    pub(super) fn validate_literal(
        self,
        ty: RuntimePlanTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), RuntimePlanValueAdmissionError> {
        let mut validation = PlanValueValidation::with_work(
            self,
            ty,
            ValidationWork::new(limits),
            ValueAdmissionOrigin::Live,
            PlanValueValidationMode::LiteralSource,
        )?;
        value_encoding::validate_literal(value, limits, &mut validation, Expected::Type(ty))
            .map_err(|source| RuntimePlanValueAdmissionError::Value { ty, source })
    }
}

#[derive(Clone, Copy)]
enum Expected {
    Type(RuntimePlanTypeId),
    Byte,
    MapEntry {
        key: RuntimePlanTypeId,
        value: RuntimePlanTypeId,
    },
    Admitted,
    LiteralAny,
}

enum Children<'a> {
    None,
    Any,
    Single(Expected),
    Repeated(Expected),
    Tuple(&'a [RuntimePlanTypeId]),
    Traversal {
        source: RuntimePlanTypeId,
        mapping: RuntimePlanTypeId,
    },
    Record(&'a [RuntimePlanRecordField<RuntimePlanTypeId>]),
    NominalRecord(&'a [RuntimeNominalRecordDomainField]),
    MapEntry {
        key: RuntimePlanTypeId,
        value: RuntimePlanTypeId,
    },
    Reduction(RuntimePlanTypeId),
    Callable(&'a [super::RuntimeCallableRetainedInput<RuntimePlanTypeId>]),
}

struct Alternatives<'a>(std::slice::Iter<'a, RuntimePlanTypeId>);

impl Iterator for Alternatives<'_> {
    type Item = Expected;
    fn next(&mut self) -> Option<Expected> {
        self.0.next().copied().map(Expected::Type)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for Alternatives<'_> {}

struct PlanValueValidation<'a, C = ()> {
    authority: PlanValueAuthority<'a>,
    work: ValidationWork,
    origin: ValueAdmissionOrigin,
    context: C,
    mode: PlanValueValidationMode,
}

#[derive(Clone, Copy)]
enum PlanValueValidationMode {
    Value,
    LiteralSource,
}

impl<'a> PlanValueValidation<'a> {
    fn new(
        authority: PlanValueAuthority<'a>,
        ty: RuntimePlanTypeId,
        limits: RuntimeSchemaLimits,
    ) -> Result<Self, RuntimePlanValueAdmissionError> {
        Self::with_work(
            authority,
            ty,
            ValidationWork::new(limits),
            ValueAdmissionOrigin::Live,
            PlanValueValidationMode::Value,
        )
    }

    fn with_work(
        authority: PlanValueAuthority<'a>,
        ty: RuntimePlanTypeId,
        work: ValidationWork,
        origin: ValueAdmissionOrigin,
        mode: PlanValueValidationMode,
    ) -> Result<Self, RuntimePlanValueAdmissionError> {
        let declaration = authority
            .get(ty)
            .ok_or(RuntimePlanValueAdmissionError::UnknownType { ty })?;
        if !declaration.scope().is_root() {
            return Err(RuntimePlanValueAdmissionError::ScopedType { ty });
        }
        Ok(Self {
            authority,
            work,
            origin,
            context: (),
            mode,
        })
    }
}

impl<'a, C: crate::program_types::RuntimeValueTypeContext<RuntimePlanTypeId>>
    PlanValueValidation<'a, C>
{
    fn mismatch(value: View<'_>) -> RuntimeSchemaError {
        RuntimeSchemaError::Type {
            path: "$".to_owned(),
            expected: "admitted plan type",
            actual: value.type_name(),
        }
    }

    fn arity(expected: usize, actual: usize) -> Result<(), RuntimeSchemaError> {
        if expected == actual {
            Ok(())
        } else {
            Err(RuntimeSchemaError::Arity {
                path: "$".to_owned(),
                expected,
                actual,
            })
        }
    }

    fn variant(
        &mut self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
    ) -> Result<Children<'a>, RuntimeSchemaError> {
        let View::Variant(variant) = value else {
            return Err(Self::mismatch(value));
        };
        let owner = variant.owner();
        let ordinal = variant.ordinal();
        let name = variant.name();
        let payload = variant.payload();
        let type_instantiation = variant.type_instantiation();
        let declaration = self.authority.declaration(ty);
        let case = declaration
            .select_variant_case(ty, self.authority.variant(ty), ordinal)
            .map_err(|_| RuntimeSchemaError::UnknownVariant {
                path: "$".to_owned(),
                variant: name.to_owned(),
            })?;
        let actual_ty = match owner {
            crate::pattern::RuntimeVariantIdentity::Nominal {
                semantic_identity, ..
            } => self
                .authority
                .by_semantic(*semantic_identity)
                .ok_or_else(|| Self::mismatch(value))?,
            crate::pattern::RuntimeVariantIdentity::Builtin(_) => ty,
        };
        let actual_case = self
            .authority
            .declaration(actual_ty)
            .select_variant_case(actual_ty, self.authority.variant(actual_ty), ordinal)
            .map_err(|_| Self::mismatch(value))?;
        if actual_case.owner() != owner
            || actual_case.name() != name
            || actual_case.payload().is_some() != payload.is_some()
            || case.name() != name
            || (matches!(
                owner,
                crate::pattern::RuntimeVariantIdentity::Nominal { .. }
            ) && !self.context.nominal(ty, actual_ty, type_instantiation))
        {
            return Err(Self::mismatch(value));
        }
        match (case.payload(), payload.is_some()) {
            (None, false) => Ok(Children::None),
            (Some(ty), true) => Ok(Children::Single(Expected::Type(ty))),
            _ => Err(RuntimeSchemaError::VariantPayload {
                path: "$".to_owned(),
            }),
        }
    }

    fn nominal(
        &mut self,
        ty: RuntimePlanTypeId,
        nominal: &crate::entry::RuntimeNominalTypeId,
        value: View<'_>,
    ) -> Result<Children<'a>, RuntimeSchemaError> {
        if self.authority.variant(ty).is_some() {
            return self.variant(ty, value);
        }
        let domain =
            self.authority
                .record(ty)
                .ok_or_else(|| RuntimeSchemaError::UnresolvedNominal {
                    identity: RuntimeNominalSchemaIdentity::new(
                        nominal.clone(),
                        self.authority.declaration(ty).semantic_identity(),
                    ),
                })?;
        let View::NominalRecord(record) = value else {
            return Err(Self::mismatch(value));
        };
        let actual_ty = self
            .authority
            .by_semantic(record.semantic_identity())
            .ok_or_else(|| Self::mismatch(value))?;
        let Type::Nominal {
            nominal: actual_nominal,
            layout: actual_layout,
            ..
        } = self.authority.declaration(actual_ty).projection()
        else {
            return Err(Self::mismatch(value));
        };
        if record.type_id() != actual_nominal {
            return Err(RuntimeSchemaError::NominalIdentity {
                path: "$".to_owned(),
                expected: actual_nominal.as_str().to_owned(),
                actual: record.type_id().as_str().to_owned(),
            });
        }
        if record.layout() != *actual_layout {
            return Err(RuntimeSchemaError::NominalLayout {
                path: "$".to_owned(),
            });
        }
        let actual_domain = self
            .authority
            .record(actual_ty)
            .ok_or_else(|| Self::mismatch(value))?;
        Self::arity(actual_domain.fields().len(), record.fields().len())?;
        for (ordinal, field) in actual_domain.fields().iter().enumerate() {
            if record.field_id(ordinal) != Some(field.field()) {
                return Err(RuntimeSchemaError::RecordField {
                    path: "$".to_owned(),
                    ordinal,
                });
            }
        }
        if !self
            .context
            .nominal(ty, actual_ty, record.type_instantiation())
        {
            return Err(Self::mismatch(value));
        }
        Self::arity(domain.fields().len(), record.fields().len())?;
        crate::entry::RuntimeRecordLengthInvariant::validate_all(
            actual_domain.length_invariants(),
            record,
            || self.work.charge(0),
        )?;
        Ok(Children::NominalRecord(domain.fields()))
    }

    fn opaque(
        &mut self,
        ty: RuntimePlanTypeId,
        owner: &RuntimeOpaqueTypeOwner,
        arguments: &[RuntimePlanTypeId],
        value: View<'_>,
    ) -> Result<Children<'a>, RuntimeSchemaError> {
        if self.authority.variant(ty).is_some() {
            return self.variant(ty, value);
        }
        match value {
            View::Opaque(actual) if owner.accepts_opaque_view(actual) => Ok(Children::Any),
            View::Reduction(actual)
                if owner.admission() == RuntimeOpaqueTypeAdmission::ExactIdentity
                    && RuntimeReductionProducer::accepts(owner.producer())
                    && actual.owner() == owner =>
            {
                let [state] = arguments else {
                    return Err(RuntimeSchemaError::OpaqueOwner {
                        path: "$".to_owned(),
                    });
                };
                Ok(Children::Reduction(*state))
            }
            _ => Err(RuntimeSchemaError::OpaqueOwner {
                path: "$".to_owned(),
            }),
        }
    }

    fn range(&self, item: RuntimePlanTypeId, range: &RuntimeRange) -> bool {
        match self.authority.declaration(item).projection() {
            Type::Signed(width) => range.signed_width() == Some(*width),
            Type::Unsigned(width) => range.unsigned_width() == Some(*width),
            _ => false,
        }
    }

    fn iterator(
        &self,
        item: RuntimePlanTypeId,
        iterator: crate::value::RuntimeIteratorView<'_>,
    ) -> Option<Children<'a>> {
        match iterator.kind() {
            crate::value::RuntimeIteratorKind::Values(_) => {
                Some(Children::Repeated(Expected::Type(item)))
            }
            crate::value::RuntimeIteratorKind::Range(range) => {
                range.validated_end()?;
                let matches = match (self.authority.declaration(item).projection(), range) {
                    (Type::Signed(expected), RuntimeRangeIterator::Int { width, .. }) => {
                        expected == width
                    }
                    (Type::Unsigned(expected), RuntimeRangeIterator::UInt { width, .. }) => {
                        expected == width
                    }
                    _ => false,
                };
                matches.then_some(Children::None)
            }
            crate::value::RuntimeIteratorKind::Witness(witness) => {
                let PlanValueAuthority::Inventory(plan) = &self.authority else {
                    return None;
                };
                if !self.origin.accepts_program(
                    crate::program_types::RuntimeProgramTypes::Plan(plan),
                    witness.owner(),
                ) {
                    return None;
                }
                let (state, actual_item) = crate::program_types::RuntimeProgramTypes::Plan(plan)
                    .iterator_witness_types(witness.next_method())?;
                if actual_item != self.authority.declaration(item).semantic_identity() {
                    return None;
                }
                Some(Children::Single(Expected::Type(
                    self.authority.by_semantic(state)?,
                )))
            }
        }
    }

    fn check(
        &mut self,
        ty: RuntimePlanTypeId,
        value: View<'_>,
    ) -> Result<Children<'a>, RuntimeSchemaError> {
        let declaration = self.authority.declaration(ty);
        match (declaration.projection(), value) {
            (Type::Unit, View::Scalar(Scalar::Unit))
            | (Type::Bool, View::Scalar(Scalar::Bool(_)))
            | (
                Type::Float(arcweft_primitives::float::FloatFormat::F16),
                View::Scalar(Scalar::F16(_)),
            )
            | (
                Type::Float(arcweft_primitives::float::FloatFormat::BF16),
                View::Scalar(Scalar::BF16(_)),
            )
            | (
                Type::Float(arcweft_primitives::float::FloatFormat::F128),
                View::Scalar(Scalar::F128(_)),
            )
            | (
                Type::Float(arcweft_primitives::float::FloatFormat::F32),
                View::Scalar(Scalar::F32(_)),
            )
            | (
                Type::Float(arcweft_primitives::float::FloatFormat::F64),
                View::Scalar(Scalar::F64(_)),
            )
            | (Type::String, View::Scalar(Scalar::String(_)))
            | (Type::Color, View::Scalar(Scalar::Color(_)))
            | (Type::Char, View::Scalar(Scalar::Char(_)))
            | (Type::Duration, View::Scalar(Scalar::Duration(_)))
            | (Type::Progress, View::Scalar(Scalar::Progress { .. })) => Ok(Children::None),
            (Type::EntityReference(expected), View::Scalar(Scalar::EntityRef(value)))
                if expected.accepts(value) =>
            {
                Ok(Children::None)
            }
            (Type::DenseNumeric(expected), View::DenseNumeric(value))
                if value.ty() == *expected =>
            {
                Ok(Children::None)
            }
            (Type::Need(item), View::Need(handle))
                if matches!(
                    handle.handle_type(),
                    crate::task::TaskHandleType::Need { .. }
                ) && handle.handle_type().payload_type().as_bytes()
                    == self
                        .authority
                        .declaration(*item)
                        .semantic_identity()
                        .as_bytes() =>
            {
                Ok(Children::None)
            }
            (Type::ThreadHandle(item), View::Need(handle))
                if matches!(
                    handle.handle_type(),
                    crate::task::TaskHandleType::ThreadHandle { .. }
                ) && handle.requires_producer_custody()
                    && handle.handle_type().payload_type().as_bytes()
                        == self
                            .authority
                            .declaration(*item)
                            .semantic_identity()
                            .as_bytes() =>
            {
                Ok(Children::None)
            }
            (Type::Signed(width), View::Scalar(Scalar::Int(actual)))
                if actual.width() == *width =>
            {
                Ok(Children::None)
            }
            (Type::Unsigned(width), View::Scalar(Scalar::UInt(actual)))
                if actual.width() == *width =>
            {
                Ok(Children::None)
            }
            (Type::AgentValue, value) if value.is_agent_value_node() => {
                Ok(Children::Repeated(Expected::Type(ty)))
            }
            (Type::Bytes, View::Sequence(_)) => Ok(Children::Repeated(Expected::Byte)),
            (Type::Sequence { item, .. }, View::Sequence(_)) => {
                Ok(Children::Repeated(Expected::Type(*item)))
            }
            (Type::Map { key, value, .. }, View::Sequence(_)) => {
                Ok(Children::Repeated(Expected::MapEntry {
                    key: *key,
                    value: *value,
                }))
            }
            (Type::Array { item, length }, View::Sequence(actual)) => {
                let length = length.constant().ok_or_else(|| Self::mismatch(value))?;
                if u64::try_from(actual.len()?) != Ok(length) {
                    return Err(RuntimeSchemaError::ArrayLength {
                        path: "$".to_owned(),
                        expected: length,
                        actual: actual.len()?,
                    });
                }
                Ok(Children::Repeated(Expected::Type(*item)))
            }
            (Type::Traversal { source, mapping }, View::Tuple(actual)) => {
                Self::arity(2, actual.len())?;
                Ok(Children::Traversal {
                    source: *source,
                    mapping: *mapping,
                })
            }
            (Type::Tuple(items), View::Tuple(actual)) => {
                Self::arity(items.len(), actual.len())?;
                Ok(Children::Tuple(items))
            }
            (Type::Record(fields), View::Record(actual)) => {
                Self::arity(fields.len(), actual.len())?;
                for (index, field) in fields.iter().enumerate() {
                    let (id, name, _) = actual.get(index).expect("record arity was checked");
                    if id.zero_based() as usize != index || name != field.diagnostic_name() {
                        return Err(RuntimeSchemaError::RecordField {
                            path: "$".to_owned(),
                            ordinal: index,
                        });
                    }
                }
                Ok(Children::Record(fields))
            }
            (Type::Nominal { nominal, .. }, _) => self.nominal(ty, nominal, value),
            (Type::Option { .. } | Type::Result { .. } | Type::BuiltinVariant { .. }, _) => {
                self.variant(ty, value)
            }
            (
                Type::Opaque {
                    producer,
                    admission,
                    value_class,
                    persistence,
                    arguments,
                },
                _,
            ) => self.opaque(
                ty,
                &RuntimeOpaqueTypeOwner::with_admission(
                    producer.clone(),
                    declaration.semantic_identity(),
                    *admission,
                    *value_class,
                    *persistence,
                ),
                arguments,
                value,
            ),
            (Type::Function { .. }, View::Callable(callable)) => {
                let PlanValueAuthority::Inventory(plan) = &self.authority else {
                    return Err(Self::mismatch(value));
                };
                if !self.origin.accepts_program(
                    crate::program_types::RuntimeProgramTypes::Plan(plan),
                    callable.owner(),
                ) {
                    return Err(Self::mismatch(value));
                }
                let state = plan
                    .callable_states()
                    .get(callable.state())
                    .ok_or_else(|| Self::mismatch(value))?;
                if !self.context.callable(ty, state.function_type) {
                    return Err(Self::mismatch(value));
                }
                Self::arity(state.retained.len(), callable.retained().len())?;
                Ok(Children::Callable(&state.retained))
            }
            (Type::PresentationResource(kind), View::PresentationResource(resource))
                if resource.layout().resource() == *kind
                    && resource.layout().resource_type() == declaration.semantic_identity() =>
            {
                // The storage owner validates the retained tuple with the
                // resource's original invocation, rather than this caller's.
                Ok(Children::Any)
            }
            (Type::Range(item), View::Range(range)) if self.range(*item, range) => {
                Ok(Children::None)
            }
            (Type::Iterator(item), View::Iterator(iterator)) => self
                .iterator(*item, iterator)
                .ok_or_else(|| Self::mismatch(value)),
            (Type::Agent(RuntimeAgentTypeProjection::DataShape(_)), View::Agent(shape)) if matches!((&self.authority, shape.kind()), (PlanValueAuthority::Inventory(plan), crate::value::RuntimeAgentKind::DataShape(shape)) if shape.matches_plan(plan, declaration.semantic_identity())) => {
                Ok(Children::None)
            }
            (Type::Agent(RuntimeAgentTypeProjection::Probe(_)), View::Agent(actual))
                if matches!(actual.kind(), crate::value::RuntimeAgentKind::Probe(_)) =>
            {
                Ok(Children::None)
            }
            (Type::Agent(expected), View::Agent(actual))
                if !matches!(
                    expected,
                    RuntimeAgentTypeProjection::Probe(_) | RuntimeAgentTypeProjection::DataShape(_)
                ) && expected.operational_type() == actual.operational_type() =>
            {
                Ok(Children::Any)
            }
            (Type::Agent(expected), View::Record(_))
                if expected.operational_type().accepts_protocol_record() =>
            {
                Ok(Children::Any)
            }
            _ => Err(Self::mismatch(value)),
        }
    }
}

impl<'a, C: crate::program_types::RuntimeValueTypeContext<RuntimePlanTypeId>> ValueValidation
    for PlanValueValidation<'a, C>
{
    type Expected = Expected;
    type Children = Children<'a>;
    type Alternatives = Alternatives<'a>;

    fn preflight(&mut self, expected: &Expected, depth: usize) -> Result<(), RuntimeSchemaError> {
        if !Self::is_admitted(expected) {
            self.work.charge(depth)?;
        }
        Ok(())
    }

    fn alternative(&mut self, depth: usize) -> Result<(), RuntimeSchemaError> {
        self.work.charge(depth)
    }

    fn is_admitted(expected: &Expected) -> bool {
        matches!(expected, Expected::Admitted)
    }

    fn admitted_children() -> Children<'a> {
        Children::Any
    }

    fn enter(
        &mut self,
        expected: Expected,
        value: View<'_>,
    ) -> Result<ValueAdmission<Children<'a>, Alternatives<'a>>, RuntimeSchemaError> {
        match expected {
            Expected::Admitted => Ok(ValueAdmission::Admitted),
            Expected::LiteralAny => {
                let semantic = match value {
                    View::NominalRecord(record) => Some(record.semantic_identity()),
                    View::Variant(variant) => match variant.owner() {
                        crate::pattern::RuntimeVariantIdentity::Nominal {
                            semantic_identity,
                            ..
                        } => Some(*semantic_identity),
                        crate::pattern::RuntimeVariantIdentity::Builtin(_) => {
                            if value.builtin_variant_case().is_none() {
                                return Err(Self::mismatch(value));
                            }
                            None
                        }
                    },
                    _ => None,
                };
                if let Some(semantic) = semantic {
                    let ty = self
                        .authority
                        .by_semantic(semantic)
                        .ok_or_else(|| Self::mismatch(value))?;
                    self.enter(Expected::Type(ty), value)
                } else {
                    Ok(ValueAdmission::Children(Children::Any))
                }
            }
            Expected::Byte => {
                if matches!(value, View::Scalar(Scalar::UInt(actual)) if actual.width() == RuntimeUnsignedIntWidth::U8)
                {
                    Ok(ValueAdmission::Children(Children::None))
                } else {
                    Err(Self::mismatch(value))
                }
            }
            Expected::MapEntry { key, value: mapped } => {
                let View::Tuple(actual) = value else {
                    return Err(Self::mismatch(value));
                };
                Self::arity(2, actual.len())?;
                Ok(ValueAdmission::Children(Children::MapEntry {
                    key,
                    value: mapped,
                }))
            }
            Expected::Type(ty) => {
                let mut ty = ty;
                let mut qualifier_depth = 0;
                loop {
                    let row = self.authority.declaration(ty);
                    if !self.context.permits_scope(row.scope()) {
                        return Err(Self::mismatch(value));
                    }
                    let (Type::Shared(inner) | Type::Reference(inner)) = row.projection() else {
                        break;
                    };
                    qualifier_depth = self.work.descend(qualifier_depth)?;
                    ty = *inner;
                }
                if let Type::Choice(alternatives) = self.authority.declaration(ty).projection() {
                    self.work.collection(alternatives.len())?;
                    Ok(ValueAdmission::Choice(Alternatives(alternatives.iter())))
                } else {
                    let admission = self.check(ty, value);
                    match self.work.failure() {
                        Some(error) => Err(error),
                        None => admission.map(ValueAdmission::Children),
                    }
                }
            }
        }
    }

    fn child(
        &mut self,
        children: &Children<'a>,
        index: usize,
    ) -> Result<Expected, RuntimeSchemaError> {
        let child = match children {
            Children::Single(expected) if index == 0 => Some(*expected),
            Children::Repeated(expected) => Some(*expected),
            Children::Tuple(items) => items.get(index).copied().map(Expected::Type),
            Children::Traversal { source, mapping } => match index {
                0 => Some(Expected::Type(*source)),
                1 => Some(Expected::Type(*mapping)),
                _ => None,
            },
            Children::Record(fields) => fields.get(index).map(|field| Expected::Type(*field.ty())),
            Children::NominalRecord(fields) => {
                fields.get(index).map(|field| Expected::Type(field.ty()))
            }
            Children::MapEntry { key, .. } if index == 0 => Some(Expected::Type(*key)),
            Children::MapEntry { value, .. } if index == 1 => Some(Expected::Type(*value)),
            Children::Reduction(state) if index == 0 => Some(Expected::Type(*state)),
            Children::Callable(retained) => {
                retained.get(index).map(|input| Expected::Type(input.ty))
            }
            Children::Any | Children::Reduction(_) => Some(match self.mode {
                PlanValueValidationMode::Value => Expected::Admitted,
                PlanValueValidationMode::LiteralSource => Expected::LiteralAny,
            }),
            Children::None | Children::Single(_) | Children::MapEntry { .. } => None,
        };
        child.ok_or_else(|| RuntimeSchemaError::Encoding {
            message: "validated plan value has an unexpected child".to_owned(),
        })
    }
    fn begin_choice(&mut self) {
        self.context.begin_choice();
    }
    fn begin_alternative(&mut self) {
        self.context.begin_alternative();
    }
    fn finish_alternative(&mut self, accepted: bool) {
        self.context.finish_alternative(accepted);
    }
    fn finish_choice(&mut self, admitted: bool) {
        self.context.finish_choice(admitted);
    }
}

#[cfg(test)]
mod tests;
