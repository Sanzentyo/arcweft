//! Projection from verified AWBC type rows to native runtime owners.

mod type_graph;
mod variant;

use super::schema::{
    AwbcAgentTypeShape, AwbcProgram, AwbcRecordField, AwbcRuntimeType, AwbcRuntimeTypeShape,
    AwbcTypeId, AwbcVariantCase, AwbcVariantIdentity,
};
use crate::entry::{RuntimeIdentityError, RuntimeNominalTypeId, TypeLayoutHash};
use crate::entry::{RuntimeNominalRecordShape, RuntimeNominalRecordShapeError};
use crate::pattern::{
    RuntimeBuiltinVariantIdentity, RuntimeCheckedRecordTypeError, RuntimeCheckedType,
    RuntimeCheckedVariantCase, RuntimeOpaqueTypeOwner, RuntimeOpaqueTypeProducerId,
    RuntimeSemanticTypeId,
};
use crate::plan::RuntimeAgentTypeProjection;
use crate::value::{
    RuntimeNominalRecordLayout, RuntimeNominalRecordLayoutError, RuntimeNominalRecordLayoutField,
    RuntimeRecordFieldId,
};
use std::collections::BTreeSet;
use thiserror::Error;

/// Failure to reify an AWBC runtime type as its native checked owner.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum AwbcTypeProjectionError {
    #[error("AWBC runtime type index {index} is out of bounds")]
    RuntimeTypeOutOfBounds { index: u32 },
    #[error("AWBC opaque producer string index {index} is out of bounds")]
    ProducerStringOutOfBounds { index: u32 },
    #[error("AWBC opaque producer at string index {index} is invalid: {source}")]
    InvalidOpaqueProducer {
        index: u32,
        source: RuntimeIdentityError,
    },
    #[error("AWBC string index {index} is out of bounds while projecting {role}")]
    StringOutOfBounds { index: u32, role: &'static str },
    #[error("AWBC nominal identity at string index {index} is invalid: {source}")]
    InvalidNominalIdentity {
        index: u32,
        source: RuntimeIdentityError,
    },
    #[error("AWBC runtime type {index} is not in the closed checked-type image")]
    UnsupportedCheckedType { index: u32 },
    #[error("AWBC checked-type graph contains a cycle at runtime type {index}")]
    CheckedTypeCycle { index: u32 },
    #[error("AWBC checked-type graph exceeds the 64-level nesting limit")]
    CheckedTypeDepth,
    #[error("AWBC built-in variant runtime type {index} has an invalid checked shape")]
    InvalidBuiltinVariant { index: u32 },
    #[error("AWBC variant runtime type {index} has an empty or duplicate name at case {ordinal}")]
    InvalidVariantCaseName { index: u32, ordinal: usize },
    #[error("AWBC nominal-record descriptor is invalid: {source}")]
    InvalidNominalRecordLayout {
        source: RuntimeNominalRecordLayoutError,
    },
    #[error("AWBC runtime record type {index} has an invalid checked schema: {source}")]
    InvalidRecord {
        index: u32,
        source: RuntimeCheckedRecordTypeError,
    },
    #[error("AWBC runtime record type {index} has an invalid source shape: {source}")]
    InvalidRecordShape {
        index: u32,
        source: RuntimeNominalRecordShapeError,
    },
}

impl AwbcRuntimeType {
    /// Reifies an opaque row through the same native owner used by checked
    /// execution. Non-opaque rows return `None`.
    pub fn try_opaque_owner(
        &self,
        strings: &[String],
    ) -> Result<Option<RuntimeOpaqueTypeOwner>, AwbcTypeProjectionError> {
        let AwbcRuntimeTypeShape::Opaque {
            producer,
            admission,
            value_class,
            persistence,
            arguments: _,
        } = self.shape()
        else {
            return Ok(None);
        };
        let spelling = strings
            .get(producer.index())
            .ok_or(AwbcTypeProjectionError::ProducerStringOutOfBounds { index: producer.0 })?;
        let producer =
            RuntimeOpaqueTypeProducerId::try_new(spelling.clone()).map_err(|source| {
                AwbcTypeProjectionError::InvalidOpaqueProducer {
                    index: producer.0,
                    source,
                }
            })?;
        Ok(Some(RuntimeOpaqueTypeOwner::with_admission(
            producer,
            self.semantic_identity(),
            *admission,
            *value_class,
            *persistence,
        )))
    }
}

struct CheckedVariantProjection<'owner, 'visiting> {
    ty: AwbcTypeId,
    semantic_identity: RuntimeSemanticTypeId,
    owner: &'owner AwbcVariantIdentity,
    arguments: &'owner [AwbcTypeId],
    cases: &'owner [AwbcVariantCase],
    depth: usize,
    visiting: &'visiting mut BTreeSet<AwbcTypeId>,
}

impl AwbcProgram {
    pub(crate) fn has_timeout_types(
        &self,
        source: AwbcTypeId,
        after: AwbcTypeId,
        output: AwbcTypeId,
    ) -> bool {
        use crate::task::RuntimeTimeoutContract as Timeout;
        use AwbcRuntimeTypeShape as Shape;
        let row = |ty: AwbcTypeId| self.runtime_types.get(ty.index());
        let shape = |ty| row(ty).map(|row| row.shape());
        let (Some(Shape::Need(source)), Some(Shape::Need(result))) = (shape(source), shape(output))
        else {
            return false;
        };
        if !row(after).is_some_and(|row| {
            matches!(row.shape(), Shape::Duration)
                && row.semantic_identity()
                    == crate::pattern::RuntimeCheckedType::Duration.semantic_identity_digest()
        }) {
            return false;
        }
        let Some(Shape::Variant {
            owner:
                crate::awbc::schema::AwbcVariantIdentity::Builtin(
                    crate::pattern::RuntimeBuiltinVariantIdentity::Result,
                ),
            arguments,
            cases,
        }) = shape(*result)
        else {
            return false;
        };
        let [ok, err] = cases.as_slice() else {
            return false;
        };
        if !arguments.is_empty()
            || !matches!(ok.payload.and_then(shape), Some(Shape::Tuple(fields)) if fields == &[*source])
        {
            return false;
        }
        let Some(Shape::Tuple(fields)) = err.payload.and_then(shape) else {
            return false;
        };
        let [error] = fields.as_slice() else {
            return false;
        };
        let Some(error) = row(*error) else {
            return false;
        };
        let Shape::NominalRecord {
            public_id,
            arguments,
            shape,
            fields,
            ..
        } = error.shape()
        else {
            return false;
        };
        error.semantic_identity() == Timeout::error_type()
            && self
                .strings
                .get(public_id.index())
                .is_some_and(|name| name == Timeout::RUNTIME_RECORD_ID)
            && arguments.is_empty()
            && *shape == crate::entry::RuntimeNominalRecordShape::Record
            && matches!(fields.as_slice(), [field] if field.ty == after && field.name
                .and_then(|name| self.strings.get(name.index())).is_some_and(|name| name == Timeout::LIMIT_FIELD))
    }

    /// Reifies one indexed opaque row through its canonical string table.
    pub fn opaque_owner(
        &self,
        ty: AwbcTypeId,
    ) -> Result<Option<RuntimeOpaqueTypeOwner>, AwbcTypeProjectionError> {
        self.runtime_types
            .get(ty.index())
            .ok_or(AwbcTypeProjectionError::RuntimeTypeOutOfBounds { index: ty.0 })?
            .try_opaque_owner(&self.strings)
    }

    /// Reifies one executable nominal-record descriptor through its checked
    /// field-type graph. Non-nominal-record rows return `None`.
    pub(crate) fn nominal_record_layout(
        &self,
        ty: AwbcTypeId,
    ) -> Result<Option<RuntimeNominalRecordLayout>, AwbcTypeProjectionError> {
        let row = self
            .runtime_types
            .get(ty.index())
            .ok_or(AwbcTypeProjectionError::RuntimeTypeOutOfBounds { index: ty.0 })?;
        let AwbcRuntimeTypeShape::NominalRecord {
            public_id,
            layout,
            arguments,
            shape,
            fields,
        } = row.shape()
        else {
            return Ok(None);
        };
        self.validate_record_fields(ty, *shape, fields)?;
        let nominal = self.nominal_identity(*public_id)?;
        let mut visiting = BTreeSet::new();
        let arguments = arguments
            .iter()
            .map(|argument| self.checked_type_at_depth(*argument, 0, &mut visiting))
            .collect::<Result<Vec<_>, _>>()?;
        let fields = fields
            .iter()
            .map(|field| {
                let name = field.name.map(|name| self.strings[name.index()].clone());
                self.checked_type_at_depth(field.ty, 0, &mut visiting)
                    .map(|checked| RuntimeNominalRecordLayoutField::new(field.field, name, checked))
            })
            .collect::<Result<Vec<_>, _>>()?;
        RuntimeNominalRecordLayout::try_from_checked_projection(
            nominal,
            row.semantic_identity(),
            TypeLayoutHash::from_bytes(*layout),
            *shape,
            arguments,
            fields,
        )
        .map(Some)
        .map_err(|source| AwbcTypeProjectionError::InvalidNominalRecordLayout { source })
    }

    fn nominal_identity(
        &self,
        public_id: super::schema::AwbcStringId,
    ) -> Result<RuntimeNominalTypeId, AwbcTypeProjectionError> {
        let spelling = self.strings.get(public_id.index()).cloned().ok_or(
            AwbcTypeProjectionError::StringOutOfBounds {
                index: public_id.0,
                role: "nominal identity",
            },
        )?;
        RuntimeNominalTypeId::try_new(spelling).map_err(|source| {
            AwbcTypeProjectionError::InvalidNominalIdentity {
                index: public_id.0,
                source,
            }
        })
    }

    /// Reifies one indexed AWBC runtime type as the shared checked-type owner.
    pub fn checked_type(
        &self,
        ty: AwbcTypeId,
    ) -> Result<RuntimeCheckedType, AwbcTypeProjectionError> {
        self.checked_type_at_depth(ty, 0, &mut BTreeSet::new())
    }

    fn checked_type_at_depth(
        &self,
        ty: AwbcTypeId,
        depth: usize,
        visiting: &mut BTreeSet<AwbcTypeId>,
    ) -> Result<RuntimeCheckedType, AwbcTypeProjectionError> {
        if depth > 64 {
            return Err(AwbcTypeProjectionError::CheckedTypeDepth);
        }
        let row = self
            .runtime_types
            .get(ty.index())
            .ok_or(AwbcTypeProjectionError::RuntimeTypeOutOfBounds { index: ty.0 })?;
        if !visiting.insert(ty) {
            return Err(AwbcTypeProjectionError::CheckedTypeCycle { index: ty.0 });
        }
        let result = match row.shape() {
            AwbcRuntimeTypeShape::PresentationResource(kind) => {
                Ok(RuntimeCheckedType::PresentationResource(*kind))
            }
            AwbcRuntimeTypeShape::Function { .. } => {
                Ok(RuntimeCheckedType::ExecutableRef(row.semantic_identity()))
            }
            AwbcRuntimeTypeShape::Never => Ok(RuntimeCheckedType::Never),
            AwbcRuntimeTypeShape::Unit => Ok(RuntimeCheckedType::Unit),
            AwbcRuntimeTypeShape::Bool => Ok(RuntimeCheckedType::Bool),
            AwbcRuntimeTypeShape::Int(kind) => Ok(RuntimeCheckedType::Signed((*kind).into())),
            AwbcRuntimeTypeShape::UInt(kind) => Ok(RuntimeCheckedType::Unsigned((*kind).into())),
            AwbcRuntimeTypeShape::F32 => Ok(RuntimeCheckedType::F32),
            AwbcRuntimeTypeShape::F64 => Ok(RuntimeCheckedType::F64),
            AwbcRuntimeTypeShape::String => Ok(RuntimeCheckedType::String),
            AwbcRuntimeTypeShape::Color => Ok(RuntimeCheckedType::Color),
            AwbcRuntimeTypeShape::Char => Ok(RuntimeCheckedType::Char),
            AwbcRuntimeTypeShape::Duration => Ok(RuntimeCheckedType::Duration),
            AwbcRuntimeTypeShape::Progress => Ok(RuntimeCheckedType::Progress),
            shape @ (AwbcRuntimeTypeShape::MatrixF32
            | AwbcRuntimeTypeShape::MatrixF64
            | AwbcRuntimeTypeShape::TensorF32
            | AwbcRuntimeTypeShape::TensorF64) => Ok(RuntimeCheckedType::DenseNumeric(
                shape
                    .dense_numeric_type()
                    .expect("matched dense type family"),
            )),
            AwbcRuntimeTypeShape::EntityRef(reference) => Ok(RuntimeCheckedType::EntityReference(
                reference.as_ref().try_map(|child| {
                    self.runtime_types
                        .get(child.index())
                        .map(|row| row.semantic_identity())
                        .ok_or(AwbcTypeProjectionError::RuntimeTypeOutOfBounds { index: child.0 })
                })?,
            )),
            AwbcRuntimeTypeShape::AgentValue => Ok(RuntimeCheckedType::AgentValue),
            AwbcRuntimeTypeShape::Bytes => Ok(RuntimeCheckedType::Bytes),
            AwbcRuntimeTypeShape::Sequence { item, .. } => self
                .checked_type_at_depth(*item, depth + 1, visiting)
                .map(Box::new)
                .map(RuntimeCheckedType::Sequence),
            AwbcRuntimeTypeShape::Map { kind, key, value } => {
                let key = self.checked_type_at_depth(*key, depth + 1, visiting)?;
                let value = self.checked_type_at_depth(*value, depth + 1, visiting)?;
                Ok(RuntimeCheckedType::Map {
                    kind: *kind,
                    key: Box::new(key),
                    value: Box::new(value),
                })
            }
            AwbcRuntimeTypeShape::Array { item, length } => match length.constant() {
                Some(length) => {
                    self.checked_type_at_depth(*item, depth + 1, visiting)
                        .map(|item| RuntimeCheckedType::Array {
                            item: Box::new(item),
                            length,
                        })
                }
                None => Err(AwbcTypeProjectionError::UnsupportedCheckedType { index: ty.0 }),
            },
            AwbcRuntimeTypeShape::Tuple(items) => items
                .iter()
                .map(|item| self.checked_type_at_depth(*item, depth + 1, visiting))
                .collect::<Result<Vec<_>, _>>()
                .map(RuntimeCheckedType::Tuple),
            AwbcRuntimeTypeShape::Record { fields, .. } => {
                self.checked_record_type(ty, fields, depth, visiting)
            }
            AwbcRuntimeTypeShape::Choice(alternatives) => alternatives
                .iter()
                .map(|item| self.checked_type_at_depth(*item, depth + 1, visiting))
                .collect::<Result<Vec<_>, _>>()
                .map(RuntimeCheckedType::Choice),
            AwbcRuntimeTypeShape::Nominal {
                public_id,
                layout,
                arguments,
            }
            | AwbcRuntimeTypeShape::NominalRecord {
                public_id,
                layout,
                arguments,
                ..
            } => self.checked_nominal_type(
                row.semantic_identity(),
                *public_id,
                *layout,
                arguments,
                depth,
                visiting,
            ),
            AwbcRuntimeTypeShape::Opaque { .. } => self
                .opaque_owner(ty)?
                .map(|owner| RuntimeCheckedType::Opaque { owner })
                .ok_or(AwbcTypeProjectionError::UnsupportedCheckedType { index: ty.0 }),
            AwbcRuntimeTypeShape::Variant { .. } => {
                self.checked_variant_row(ty, row, depth, visiting)
            }
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::Leaf(agent)) => {
                RuntimeAgentTypeProjection::try_leaf(*agent)
                    .map(RuntimeCheckedType::Agent)
                    .ok_or(AwbcTypeProjectionError::UnsupportedCheckedType { index: ty.0 })
            }
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::Probe(result)) => self
                .checked_type_at_depth(*result, depth + 1, visiting)
                .map(|result| {
                    RuntimeCheckedType::Agent(RuntimeAgentTypeProjection::Probe(Box::new(result)))
                }),
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::DataShape(result)) => self
                .checked_type_at_depth(*result, depth + 1, visiting)
                .map(|result| {
                    RuntimeCheckedType::Agent(RuntimeAgentTypeProjection::DataShape(Box::new(
                        result,
                    )))
                }),
            AwbcRuntimeTypeShape::Range(_)
            | AwbcRuntimeTypeShape::Iterator(_)
            | AwbcRuntimeTypeShape::Need(_)
            | AwbcRuntimeTypeShape::Task(_)
            | AwbcRuntimeTypeShape::Traversal { .. }
            | AwbcRuntimeTypeShape::Stream { .. }
            | AwbcRuntimeTypeShape::Shared(_)
            | AwbcRuntimeTypeShape::Reference(_)
            | AwbcRuntimeTypeShape::BoundType(_)
            | AwbcRuntimeTypeShape::Dynamic => {
                Err(AwbcTypeProjectionError::UnsupportedCheckedType { index: ty.0 })
            }
        };
        visiting.remove(&ty);
        result
    }

    fn checked_record_type(
        &self,
        ty: AwbcTypeId,
        fields: &[AwbcRecordField],
        depth: usize,
        visiting: &mut BTreeSet<AwbcTypeId>,
    ) -> Result<RuntimeCheckedType, AwbcTypeProjectionError> {
        self.validate_record_fields(ty, RuntimeNominalRecordShape::Record, fields)?;
        let mut checked = Vec::with_capacity(fields.len());
        for field in fields {
            let name = field.name.expect("record shape validation requires names");
            let diagnostic_name = self.strings[name.index()].clone();
            let field_ty = self.checked_type_at_depth(field.ty, depth + 1, visiting)?;
            checked.push((field.field, diagnostic_name, field_ty));
        }
        RuntimeCheckedType::try_record(checked).map_err(|source| {
            AwbcTypeProjectionError::InvalidRecord {
                index: ty.0,
                source,
            }
        })
    }

    /// Validates record coordinates, references and source shape without
    /// unfolding nominal back-edges into a diagnostic checked-type tree.
    pub(crate) fn validate_record_fields(
        &self,
        ty: AwbcTypeId,
        shape: RuntimeNominalRecordShape,
        fields: &[AwbcRecordField],
    ) -> Result<(), AwbcTypeProjectionError> {
        for (ordinal, field) in fields.iter().enumerate() {
            let expected =
                RuntimeRecordFieldId::try_from_zero_based_ordinal(ordinal).map_err(|_| {
                    AwbcTypeProjectionError::InvalidRecord {
                        index: ty.0,
                        source: RuntimeCheckedRecordTypeError::FieldOrdinalOverflow,
                    }
                })?;
            if field.field != expected {
                return Err(AwbcTypeProjectionError::InvalidRecord {
                    index: ty.0,
                    source: RuntimeCheckedRecordTypeError::InvalidFieldCoordinate {
                        expected,
                        actual: field.field,
                    },
                });
            }
            if let Some(name) = field.name {
                self.strings.get(name.index()).ok_or(
                    AwbcTypeProjectionError::StringOutOfBounds {
                        index: name.0,
                        role: "record field name",
                    },
                )?;
            }
            self.runtime_types
                .get(field.ty.index())
                .ok_or(AwbcTypeProjectionError::RuntimeTypeOutOfBounds { index: field.ty.0 })?;
        }
        shape
            .validate_field_names(
                fields
                    .iter()
                    .map(|field| field.name.map(|name| self.strings[name.index()].as_str())),
            )
            .map_err(|source| AwbcTypeProjectionError::InvalidRecordShape {
                index: ty.0,
                source,
            })
    }

    fn checked_nominal_type(
        &self,
        semantic_identity: RuntimeSemanticTypeId,
        public_id: super::schema::AwbcStringId,
        layout: [u8; 32],
        arguments: &[AwbcTypeId],
        depth: usize,
        visiting: &mut BTreeSet<AwbcTypeId>,
    ) -> Result<RuntimeCheckedType, AwbcTypeProjectionError> {
        Ok(RuntimeCheckedType::Nominal {
            nominal: self.nominal_identity(public_id)?,
            semantic_identity,
            layout: TypeLayoutHash::from_bytes(layout),
            arguments: self.checked_children(arguments, depth, visiting)?,
        })
    }

    fn checked_variant_row(
        &self,
        ty: AwbcTypeId,
        row: &AwbcRuntimeType,
        depth: usize,
        visiting: &mut BTreeSet<AwbcTypeId>,
    ) -> Result<RuntimeCheckedType, AwbcTypeProjectionError> {
        let AwbcRuntimeTypeShape::Variant {
            owner,
            arguments,
            cases,
        } = row.shape()
        else {
            unreachable!("checked_variant_row called for a non-variant AWBC row");
        };
        self.checked_variant_type(CheckedVariantProjection {
            ty,
            semantic_identity: row.semantic_identity(),
            owner,
            arguments,
            cases,
            depth,
            visiting,
        })
    }

    fn checked_variant_type(
        &self,
        projection: CheckedVariantProjection<'_, '_>,
    ) -> Result<RuntimeCheckedType, AwbcTypeProjectionError> {
        let CheckedVariantProjection {
            ty,
            semantic_identity,
            owner,
            arguments,
            cases,
            depth,
            visiting,
        } = projection;
        self.validate_variant_fields(ty, owner, arguments, cases)?;
        let projected_arguments = self.checked_children(arguments, depth, visiting)?;
        let projected = cases
            .iter()
            .map(|case| {
                let name = self.strings.get(case.name.index()).cloned().ok_or(
                    AwbcTypeProjectionError::StringOutOfBounds {
                        index: case.name.0,
                        role: "variant case name",
                    },
                )?;
                let payload = case
                    .payload
                    .map(|payload| self.checked_type_at_depth(payload, depth + 1, visiting))
                    .transpose()?
                    .map(Box::new);
                Ok(RuntimeCheckedVariantCase { name, payload })
            })
            .collect::<Result<Vec<_>, AwbcTypeProjectionError>>()?;
        match owner {
            AwbcVariantIdentity::Nominal { public_id, layout } => Ok(RuntimeCheckedType::Variant {
                owner: crate::pattern::RuntimeVariantIdentity::Nominal {
                    nominal: self.nominal_identity(*public_id)?,
                    semantic_identity,
                    layout: TypeLayoutHash::from_bytes(*layout),
                },
                arguments: projected_arguments,
                cases: projected,
            }),
            AwbcVariantIdentity::Builtin(RuntimeBuiltinVariantIdentity::Result)
                if projected_arguments.is_empty() =>
            {
                match projected.as_slice() {
                    [
                        RuntimeCheckedVariantCase {
                            name: ok_name,
                            payload: Some(ok),
                        },
                        RuntimeCheckedVariantCase {
                            name: error_name,
                            payload: Some(error),
                        },
                    ] if ok_name == "Ok" && error_name == "Err" => Ok(RuntimeCheckedType::Result {
                        ok: unwrap_single_field_tuple(ok).ok_or(
                            AwbcTypeProjectionError::InvalidBuiltinVariant { index: ty.0 },
                        )?,
                        error: unwrap_single_field_tuple(error).ok_or(
                            AwbcTypeProjectionError::InvalidBuiltinVariant { index: ty.0 },
                        )?,
                    }),
                    _ => Err(AwbcTypeProjectionError::InvalidBuiltinVariant { index: ty.0 }),
                }
            }
            AwbcVariantIdentity::Builtin(RuntimeBuiltinVariantIdentity::Option)
                if projected_arguments.is_empty() =>
            {
                match projected.as_slice() {
                    [
                        RuntimeCheckedVariantCase {
                            name: some_name,
                            payload: Some(item),
                        },
                        RuntimeCheckedVariantCase {
                            name: none_name,
                            payload: None,
                        },
                    ] if some_name == "Some" && none_name == "None" => {
                        unwrap_single_field_tuple(item)
                            .map(RuntimeCheckedType::Option)
                            .ok_or(AwbcTypeProjectionError::InvalidBuiltinVariant { index: ty.0 })
                    }
                    _ => Err(AwbcTypeProjectionError::InvalidBuiltinVariant { index: ty.0 }),
                }
            }
            AwbcVariantIdentity::Builtin(owner) if projected_arguments.is_empty() => {
                Ok(RuntimeCheckedType::Variant {
                    owner: crate::pattern::RuntimeVariantIdentity::Builtin(*owner),
                    arguments: projected_arguments,
                    cases: projected,
                })
            }
            AwbcVariantIdentity::Builtin(_) => {
                Err(AwbcTypeProjectionError::InvalidBuiltinVariant { index: ty.0 })
            }
        }
    }

    fn checked_children(
        &self,
        children: &[AwbcTypeId],
        depth: usize,
        visiting: &mut BTreeSet<AwbcTypeId>,
    ) -> Result<Vec<RuntimeCheckedType>, AwbcTypeProjectionError> {
        children
            .iter()
            .map(|child| self.checked_type_at_depth(*child, depth + 1, visiting))
            .collect()
    }
}

fn unwrap_single_field_tuple(payload: &RuntimeCheckedType) -> Option<Box<RuntimeCheckedType>> {
    let RuntimeCheckedType::Tuple(fields) = payload else {
        return None;
    };
    let [field] = fields.as_slice() else {
        return None;
    };
    Some(Box::new(field.clone()))
}
