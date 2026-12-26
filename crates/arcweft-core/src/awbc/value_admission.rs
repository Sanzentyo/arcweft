//! Persistent value admission through the program's original executable rows.

use thiserror::Error;

use super::schema::{
    AwbcAgentTypeShape, AwbcProgram, AwbcRecordField, AwbcRuntimeType,
    AwbcRuntimeTypeShape as Type, AwbcStringId, AwbcTypeId, AwbcVariantIdentity,
};
use crate::entry::schema::{
    value_budget::ValidationWork,
    value_encoding::{self, ValueAdmission, ValueAdmissionOrigin, ValueValidation},
};
use crate::entry::{
    RuntimeNominalRecordShape, RuntimeSchemaError, RuntimeSchemaLimits, RuntimeValueDigest,
};
use crate::pattern::{RuntimeOpaqueTypeAdmission, RuntimeVariantIdentity};
use crate::plan::RuntimeAgentTypeProjection;
use crate::program_types::{CallableValueRelation, RuntimeValueTypeContext};
#[cfg(test)]
use crate::value::RuntimeIterator;
use crate::value::{
    RuntimeRange, RuntimeRangeIterator, RuntimeReductionProducer, RuntimeScalarView as Scalar,
    RuntimeUnsignedIntWidth, RuntimeValue, RuntimeValueView as View,
};

/// Failure to admit a value under an executable program type and encoding.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum AwbcValueAdmissionError {
    #[error("AWBC program has no runtime type {ty:?}")]
    UnknownType { ty: AwbcTypeId },
    #[error("runtime value does not satisfy AWBC type {ty:?}: {source}")]
    Value {
        ty: AwbcTypeId,
        source: RuntimeSchemaError,
    },
}

impl AwbcProgram {
    pub(crate) fn validate_value_relation<
        C: crate::program_types::RuntimeValueTypeContext<AwbcTypeId>,
    >(
        &self,
        ty: AwbcTypeId,
        value: View<'_>,
        context: &mut C,
    ) -> Result<(), AwbcValueAdmissionError> {
        self.runtime_types
            .get(ty.index())
            .ok_or(AwbcValueAdmissionError::UnknownType { ty })?;
        let work = context.validation_work();
        let limits = work.limits();
        let origin = context.admission_origin();
        let mut validation = AwbcValueValidation {
            program: self,
            work,
            origin,
            context,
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
        .map_err(|source| AwbcValueAdmissionError::Value { ty, source })
    }
    /// Validates a live value through this program's exact type table.
    pub fn validate_live_value(
        &self,
        ty: AwbcTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), AwbcValueAdmissionError> {
        self.validate_live_value_view(ty, value.view(), limits)
    }

    pub(crate) fn validate_live_value_view(
        &self,
        ty: AwbcTypeId,
        value: View<'_>,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), AwbcValueAdmissionError> {
        self.with_bound_value(
            ty,
            value,
            &ValidationWork::new(limits),
            ValueAdmissionOrigin::Live,
            |validation, expected| {
                value_encoding::validate_live_view(value, limits, validation, expected)
            },
        )
    }

    /// A closed constant is an executable literal. Hash the exact same
    /// typed traversal that checks its layout and resource limits.
    pub(super) fn const_value_digest(
        &self,
        ty: AwbcTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<RuntimeValueDigest, AwbcValueAdmissionError> {
        let value = value.view();
        self.with_bound_value(
            ty,
            value,
            &ValidationWork::new(limits),
            ValueAdmissionOrigin::Live,
            |validation, expected| {
                value_encoding::validate_and_hash_const(value, limits, validation, expected)
            },
        )
    }

    /// Validates a decoded private snapshot candidate before publication.
    pub fn validate_snapshot_value(
        &self,
        ty: AwbcTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<(), AwbcValueAdmissionError> {
        self.validate_snapshot_value_view(
            ty,
            value.view(),
            &ValidationWork::new(limits),
            ValueAdmissionOrigin::Live,
        )
    }

    pub(crate) fn validate_snapshot_value_view(
        &self,
        ty: AwbcTypeId,
        value: View<'_>,
        work: &ValidationWork,
        origin: ValueAdmissionOrigin,
    ) -> Result<(), AwbcValueAdmissionError> {
        self.with_bound_value(ty, value, work, origin, |validation, expected| {
            value_encoding::validate_snapshot_view(value, work.limits(), validation, expected)
        })
    }

    fn with_bound_value<R>(
        &self,
        ty: AwbcTypeId,
        value: View<'_>,
        work: &ValidationWork,
        origin: ValueAdmissionOrigin,
        inspect: impl FnOnce(
            &mut AwbcValueValidation<'_, &mut CallableValueRelation<'_, '_, Self>>,
            Expected,
        ) -> Result<R, RuntimeSchemaError>,
    ) -> Result<R, AwbcValueAdmissionError> {
        let row = self
            .runtime_types
            .get(ty.index())
            .ok_or(AwbcValueAdmissionError::UnknownType { ty })?;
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
                let mut validation = AwbcValueValidation {
                    program: self,
                    work: context.validation_work(),
                    origin,
                    context,
                };
                inspect(&mut validation, Expected::Type(ty))
            },
        )
        .map_err(|source| AwbcValueAdmissionError::Value { ty, source })?
        .ok_or_else(|| AwbcValueAdmissionError::Value {
            ty,
            source: RuntimeSchemaError::Type {
                path: "$".to_owned(),
                expected: "admitted AWBC type binding",
                actual: value.type_name(),
            },
        })
    }

    /// Validates and hashes a persistent value against this program's type rows.
    /// Nominal recursion follows only the finite value's descendants. Diagnostic
    /// checked-type expansion is not used and no source schema is reconstructed.
    pub fn accepts_value(
        &self,
        ty: AwbcTypeId,
        value: &RuntimeValue,
        limits: RuntimeSchemaLimits,
    ) -> Result<RuntimeValueDigest, AwbcValueAdmissionError> {
        self.accepts_value_view(ty, value.view(), limits, ValueAdmissionOrigin::Live)
    }

    pub(crate) fn accepts_value_view(
        &self,
        ty: AwbcTypeId,
        value: View<'_>,
        limits: RuntimeSchemaLimits,
        origin: ValueAdmissionOrigin,
    ) -> Result<RuntimeValueDigest, AwbcValueAdmissionError> {
        self.runtime_types
            .get(ty.index())
            .ok_or(AwbcValueAdmissionError::UnknownType { ty })?;
        let mut validation = AwbcValueValidation {
            program: self,
            work: ValidationWork::new(limits),
            origin,
            context: (),
        };
        value_encoding::validate_and_hash_view(value, limits, &mut validation, Expected::Type(ty))
            .map_err(|source| AwbcValueAdmissionError::Value { ty, source })
    }
}

#[derive(Clone, Copy)]
enum Expected {
    Type(AwbcTypeId),
    Byte,
    MapEntry { key: AwbcTypeId, value: AwbcTypeId },
    Admitted,
}

enum Children<'a> {
    None,
    Any,
    Single(Expected),
    Repeated(Expected),
    Tuple(&'a [AwbcTypeId]),
    Traversal {
        source: AwbcTypeId,
        mapping: AwbcTypeId,
    },
    Record(&'a [AwbcRecordField]),
    MapEntry {
        key: AwbcTypeId,
        value: AwbcTypeId,
    },
    Reduction(AwbcTypeId),
    Callable(&'a [crate::plan::RuntimeCallableRetainedInput<AwbcTypeId>]),
}

struct Alternatives<'a>(std::slice::Iter<'a, AwbcTypeId>);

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

struct AwbcValueValidation<'a, C = ()> {
    program: &'a AwbcProgram,
    work: ValidationWork,
    origin: ValueAdmissionOrigin,
    context: C,
}

impl<'a, C: crate::program_types::RuntimeValueTypeContext<AwbcTypeId>> AwbcValueValidation<'a, C> {
    fn row(&self, ty: AwbcTypeId) -> Result<&'a AwbcRuntimeType, RuntimeSchemaError> {
        self.program
            .runtime_types
            .get(ty.index())
            .ok_or_else(|| RuntimeSchemaError::Encoding {
                message: format!("AWBC type reference {} is out of bounds", ty.0),
            })
    }

    fn string(&self, id: AwbcStringId) -> Result<&'a str, RuntimeSchemaError> {
        self.program
            .strings
            .get(id.index())
            .map(String::as_str)
            .ok_or_else(|| RuntimeSchemaError::Encoding {
                message: format!("AWBC string reference {} is out of bounds", id.0),
            })
    }

    fn mismatch(value: View<'_>) -> RuntimeSchemaError {
        RuntimeSchemaError::Type {
            path: "$".to_owned(),
            expected: "admitted AWBC type",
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

    fn fields(
        &self,
        ty: AwbcTypeId,
        shape: RuntimeNominalRecordShape,
        fields: &[AwbcRecordField],
    ) -> Result<(), RuntimeSchemaError> {
        self.work.collection(fields.len())?;
        self.program
            .validate_record_fields(ty, shape, fields)
            .map_err(|error| RuntimeSchemaError::Encoding {
                message: error.to_string(),
            })
    }

    fn variant(
        &mut self,
        ty: AwbcTypeId,
        row: &AwbcRuntimeType,
        value: View<'_>,
    ) -> Result<Children<'a>, RuntimeSchemaError> {
        let Type::Variant {
            owner: expected_owner,
            arguments,
            cases,
        } = row.shape()
        else {
            unreachable!("the selected row is a variant")
        };
        self.work.collection(cases.len())?;
        self.work.collection(arguments.len())?;
        self.program
            .validate_variant_fields(ty, expected_owner, arguments, cases)
            .map_err(|error| RuntimeSchemaError::Encoding {
                message: error.to_string(),
            })?;
        let View::Variant(variant) = value else {
            return Err(Self::mismatch(value));
        };
        let owner = variant.owner();
        let ordinal = variant.ordinal();
        let name = variant.name();
        let payload = variant.payload();
        let type_instantiation = variant.type_instantiation();
        let owner_matches = match (expected_owner, owner) {
            (AwbcVariantIdentity::Builtin(expected), RuntimeVariantIdentity::Builtin(actual)) => {
                expected == actual
            }
            (
                AwbcVariantIdentity::Nominal { .. },
                RuntimeVariantIdentity::Nominal {
                    nominal,
                    semantic_identity,
                    layout: actual_layout,
                },
            ) => {
                let actual_ty = self
                    .program
                    .semantic_type_id(*semantic_identity)
                    .ok_or_else(|| Self::mismatch(value))?;
                let actual_row = self.row(actual_ty)?;
                let Type::Variant {
                    owner: AwbcVariantIdentity::Nominal { public_id, layout },
                    arguments,
                    cases,
                } = actual_row.shape()
                else {
                    return Err(Self::mismatch(value));
                };
                self.program
                    .validate_variant_fields(
                        actual_ty,
                        &AwbcVariantIdentity::Nominal {
                            public_id: *public_id,
                            layout: *layout,
                        },
                        arguments,
                        cases,
                    )
                    .map_err(|_| Self::mismatch(value))?;
                let actual_case = usize::try_from(ordinal)
                    .ok()
                    .and_then(|index| cases.get(index))
                    .ok_or_else(|| Self::mismatch(value))?;
                self.string(*public_id)? == nominal.as_str()
                    && layout == actual_layout.as_bytes()
                    && self.string(actual_case.name)? == name
                    && actual_case.payload.is_some() == payload.is_some()
                    && self.context.nominal(ty, actual_ty, type_instantiation)
            }
            _ => false,
        };
        if !owner_matches {
            return Err(Self::mismatch(value));
        }
        let case = usize::try_from(ordinal)
            .ok()
            .and_then(|index| cases.get(index))
            .ok_or_else(|| RuntimeSchemaError::UnknownVariant {
                path: "$".to_owned(),
                variant: name.to_owned(),
            })?;
        if self.string(case.name)? != name {
            return Err(RuntimeSchemaError::UnknownVariant {
                path: "$".to_owned(),
                variant: name.to_owned(),
            });
        }
        match (case.payload, payload.is_some()) {
            (None, false) => Ok(Children::None),
            (Some(ty), true) => Ok(Children::Single(Expected::Type(ty))),
            _ => Err(RuntimeSchemaError::VariantPayload {
                path: "$".to_owned(),
            }),
        }
    }

    fn range(&self, item: AwbcTypeId, range: &RuntimeRange) -> Result<bool, RuntimeSchemaError> {
        Ok(match self.row(item)?.shape() {
            Type::Int(width) => range.signed_width() == Some((*width).into()),
            Type::UInt(width) => range.unsigned_width() == Some((*width).into()),
            _ => false,
        })
    }

    fn check(
        &mut self,
        ty: AwbcTypeId,
        value: View<'_>,
    ) -> Result<Children<'a>, RuntimeSchemaError> {
        let row = self.row(ty)?;
        match (row.shape(), value) {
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
            (Type::EntityRef(expected), View::Scalar(Scalar::EntityRef(value)))
                if expected.accepts(value) =>
            {
                Ok(Children::None)
            }
            (Type::DenseNumeric(ty), View::DenseNumeric(actual)) if *ty == actual.ty() => {
                Ok(Children::None)
            }
            (Type::Int(kind), View::Scalar(Scalar::Int(actual)))
                if actual.width() == (*kind).into() =>
            {
                Ok(Children::None)
            }
            (Type::Need(item), View::Need(handle))
                if matches!(
                    handle.handle_type(),
                    crate::task::TaskHandleType::Need { .. }
                ) && crate::pattern::RuntimeSemanticTypeId::from_bytes(
                    *handle.handle_type().payload_type().as_bytes(),
                ) == self.row(*item)?.semantic_identity() =>
            {
                Ok(Children::None)
            }
            (Type::Task(item), View::Need(handle))
                if matches!(
                    handle.handle_type(),
                    crate::task::TaskHandleType::ThreadHandle { .. }
                ) && handle.requires_producer_custody()
                    && crate::pattern::RuntimeSemanticTypeId::from_bytes(
                        *handle.handle_type().payload_type().as_bytes(),
                    ) == self.row(*item)?.semantic_identity() =>
            {
                Ok(Children::None)
            }
            (Type::Range(item), View::Range(range)) if self.range(*item, range)? => {
                Ok(Children::None)
            }
            (Type::UInt(kind), View::Scalar(Scalar::UInt(actual)))
                if actual.width() == (*kind).into() =>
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
            (Type::Array { item, length }, View::Sequence(actual)) => {
                let Some(expected) = length.constant() else {
                    return Err(RuntimeSchemaError::Type {
                        path: "$".to_owned(),
                        expected: "array with a concrete length",
                        actual: "array with a bound length",
                    });
                };
                if u64::try_from(actual.len()?) != Ok(expected) {
                    return Err(RuntimeSchemaError::ArrayLength {
                        path: "$".to_owned(),
                        expected,
                        actual: actual.len()?,
                    });
                }
                Ok(Children::Repeated(Expected::Type(*item)))
            }
            (Type::Map { key, value, .. }, View::Sequence(_)) => {
                Ok(Children::Repeated(Expected::MapEntry {
                    key: *key,
                    value: *value,
                }))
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
            (Type::Record { fields, .. }, View::Record(actual)) => {
                self.fields(ty, RuntimeNominalRecordShape::Record, fields)?;
                Self::arity(fields.len(), actual.len())?;
                for (index, field) in fields.iter().enumerate() {
                    let (id, name, _) = actual.get(index).expect("record arity was checked");
                    if id != field.field
                        || field.name.map(|id| self.string(id)).transpose()? != Some(name)
                    {
                        return Err(RuntimeSchemaError::RecordField {
                            path: "$".to_owned(),
                            ordinal: index,
                        });
                    }
                }
                Ok(Children::Record(fields))
            }
            (Type::NominalRecord { shape, fields, .. }, View::NominalRecord(actual)) => {
                self.fields(ty, *shape, fields)?;
                let actual_ty = self
                    .program
                    .semantic_type_id(actual.semantic_identity())
                    .ok_or_else(|| Self::mismatch(value))?;
                let actual_row = self.row(actual_ty)?;
                let Type::NominalRecord {
                    public_id,
                    layout,
                    shape,
                    fields: actual_fields,
                    ..
                } = actual_row.shape()
                else {
                    return Err(Self::mismatch(value));
                };
                self.fields(actual_ty, *shape, actual_fields)?;
                if self.string(*public_id)? != actual.type_id().as_str() {
                    return Err(RuntimeSchemaError::NominalIdentity {
                        path: "$".to_owned(),
                        expected: self.string(*public_id)?.to_owned(),
                        actual: actual.type_id().as_str().to_owned(),
                    });
                }
                if layout != actual.layout().as_bytes() {
                    return Err(RuntimeSchemaError::NominalLayout {
                        path: "$".to_owned(),
                    });
                }
                Self::arity(actual_fields.len(), actual.fields().len())?;
                for (ordinal, field) in actual_fields.iter().enumerate() {
                    if actual.field_id(ordinal) != Some(field.field) {
                        return Err(RuntimeSchemaError::RecordField {
                            path: "$".to_owned(),
                            ordinal,
                        });
                    }
                }
                if !self
                    .context
                    .nominal(ty, actual_ty, actual.type_instantiation())
                {
                    return Err(Self::mismatch(value));
                }
                Self::arity(fields.len(), actual.fields().len())?;
                crate::entry::RuntimeRecordLengthInvariant::validate_all(
                    actual_row.length_invariants(),
                    actual,
                    || self.work.charge(0),
                )?;
                Ok(Children::Record(fields))
            }
            (Type::Function { .. }, View::Callable(callable)) => {
                if !self.origin.accepts_program(
                    crate::program_types::RuntimeProgramTypes::Awbc(self.program),
                    callable.owner(),
                ) {
                    return Err(Self::mismatch(value));
                }
                let state = self
                    .program
                    .callable_states
                    .get(callable.state().index())
                    .ok_or_else(|| Self::mismatch(value))?;
                if !self.context.callable(ty, state.function_type) {
                    return Err(Self::mismatch(value));
                }
                Self::arity(state.retained.len(), callable.retained().len())?;
                Ok(Children::Callable(&state.retained))
            }
            (Type::PresentationResource(kind), View::PresentationResource(resource))
                if resource.layout().resource() == *kind
                    && resource.layout().resource_type() == self.row(ty)?.semantic_identity() =>
            {
                Ok(Children::Any)
            }
            (Type::Iterator(item), View::Iterator(iterator)) => match iterator.kind() {
                crate::value::RuntimeIteratorKind::Values(_) => {
                    Ok(Children::Repeated(Expected::Type(*item)))
                }
                crate::value::RuntimeIteratorKind::Range(range) => {
                    if range.validated_end().is_none() {
                        return Err(Self::mismatch(value));
                    }
                    let matches = match (self.row(*item)?.shape(), range) {
                        (Type::Int(expected), RuntimeRangeIterator::Int { width, .. }) => {
                            crate::value::RuntimeSignedIntWidth::from(*expected) == *width
                        }
                        (Type::UInt(expected), RuntimeRangeIterator::UInt { width, .. }) => {
                            crate::value::RuntimeUnsignedIntWidth::from(*expected) == *width
                        }
                        _ => false,
                    };
                    if matches {
                        Ok(Children::None)
                    } else {
                        Err(Self::mismatch(value))
                    }
                }
                crate::value::RuntimeIteratorKind::Witness(witness) => {
                    if !self.origin.accepts_program(
                        crate::program_types::RuntimeProgramTypes::Awbc(self.program),
                        witness.owner(),
                    ) {
                        return Err(Self::mismatch(value));
                    }
                    let (state, actual_item) =
                        crate::program_types::RuntimeProgramTypes::Awbc(self.program)
                            .iterator_witness_types(witness.next_method())
                            .ok_or_else(|| Self::mismatch(value))?;
                    if actual_item != self.row(*item)?.semantic_identity() {
                        return Err(Self::mismatch(value));
                    }
                    Ok(Children::Single(Expected::Type(
                        self.program
                            .semantic_type_id(state)
                            .ok_or_else(|| Self::mismatch(value))?,
                    )))
                }
            },
            (Type::Variant { .. }, _) => self.variant(ty, row, value),
            (Type::Opaque { arguments, .. }, _) => {
                let owner = row
                    .try_opaque_owner(&self.program.strings)
                    .map_err(|error| RuntimeSchemaError::Encoding {
                        message: error.to_string(),
                    })?
                    .expect("the selected row is opaque");
                match value {
                    View::Opaque(actual) if owner.accepts_opaque_view(actual) => Ok(Children::Any),
                    View::Reduction(actual)
                        if owner.admission() == RuntimeOpaqueTypeAdmission::ExactIdentity
                            && RuntimeReductionProducer::accepts(owner.producer())
                            && actual.owner() == &owner =>
                    {
                        let [state] = arguments.as_slice() else {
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
            (Type::Agent(AwbcAgentTypeShape::DataShape(_)), View::Agent(shape)) if matches!(shape.kind(), crate::value::RuntimeAgentKind::DataShape(shape) if shape.matches_awbc(self.program, row.semantic_identity())) => {
                Ok(Children::None)
            }
            (Type::Agent(AwbcAgentTypeShape::Probe(result)), View::Agent(actual))
                if matches!(actual.kind(), crate::value::RuntimeAgentKind::Probe(_)) =>
            {
                self.row(*result)?;
                Ok(Children::None)
            }
            (Type::Agent(AwbcAgentTypeShape::Leaf(expected)), View::Agent(actual))
                if RuntimeAgentTypeProjection::<AwbcTypeId>::try_leaf(*expected).is_some()
                    && *expected == actual.operational_type() =>
            {
                Ok(Children::Any)
            }
            (Type::Agent(AwbcAgentTypeShape::Leaf(expected)), View::Record(_))
                if expected.accepts_protocol_record() =>
            {
                Ok(Children::Any)
            }
            (Type::Dynamic, _) => Ok(Children::Any),
            _ => Err(Self::mismatch(value)),
        }
    }
}

#[cfg(test)]
mod tests;

impl<'a, C: crate::program_types::RuntimeValueTypeContext<AwbcTypeId>> ValueValidation
    for AwbcValueValidation<'a, C>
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
                    let row = self.row(ty)?;
                    if !self.context.permits_scope(row.scope()) {
                        return Err(Self::mismatch(value));
                    }
                    let (Type::Shared(inner) | Type::Reference(inner)) = row.shape() else {
                        break;
                    };
                    qualifier_depth = self.work.descend(qualifier_depth)?;
                    ty = *inner;
                }
                if let Type::Choice(alternatives) = self.row(ty)?.shape() {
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
            Children::Record(fields) => fields.get(index).map(|field| Expected::Type(field.ty)),
            Children::MapEntry { key, .. } if index == 0 => Some(Expected::Type(*key)),
            Children::MapEntry { value, .. } if index == 1 => Some(Expected::Type(*value)),
            Children::Reduction(state) if index == 0 => Some(Expected::Type(*state)),
            Children::Callable(retained) => {
                retained.get(index).map(|input| Expected::Type(input.ty))
            }
            Children::Any | Children::Reduction(_) => Some(Expected::Admitted),
            Children::None | Children::Single(_) | Children::MapEntry { .. } => None,
        };
        child.ok_or_else(|| RuntimeSchemaError::Encoding {
            message: "validated AWBC value has an unexpected child".to_owned(),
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
