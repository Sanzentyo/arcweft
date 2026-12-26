use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

use crate::{
    Bytes, DataError, DataErrorKind, Number, Result,
    shape::{EnumRepr, EnumTagStyle, FieldShape, TypeShape, VariantShape},
    shape_graph::{EmptyShapeAccess, ShapeAccess, ShapeRef},
    value::Value,
};

/// Format-capability-preserving syntax value used between concrete codecs and
/// Arcweft's typed `Value`.
#[derive(Clone, Debug, PartialEq)]
pub enum RawValue {
    Null,
    Bool(bool),
    Signed(i128),
    Unsigned(u128),
    F16(arcweft_primitives::float::F16),
    BF16(arcweft_primitives::float::BF16),
    F128(arcweft_primitives::float::F128),
    F32(f32),
    F64(f64),
    String(String),
    Bytes(Vec<u8>),
    Option(Option<Box<RawValue>>),
    Seq(Vec<RawValue>),
    Map(Vec<(RawValue, RawValue)>),
}

impl RawValue {
    /// Project a decimal token directly to its declared width.
    pub fn parse_float(text: &str, shape: &TypeShape) -> Result<Self> {
        let TypeShape::Float(format) = shape else {
            return Err(DataError::invalid_type("float", shape.type_name()));
        };
        let raw = format.parse_finite(text).map(Self::from);
        raw.ok_or_else(|| {
            DataError::new(
                DataErrorKind::NumberOutOfRange,
                format!("invalid or out-of-range {}", shape.type_name()),
            )
        })
    }

    /// A codec may already have parsed the token into a binary64 number.
    /// Round once from that value, and reject overflow at the target width.
    pub fn from_float(value: f64, shape: &TypeShape) -> Result<Self> {
        let TypeShape::Float(format) = shape else {
            return Err(DataError::invalid_type("float", shape.type_name()));
        };
        let bits = crate::FloatBits::F64(value.to_bits()).converted(*format);
        bits.is_finite().then(|| Self::from(bits)).ok_or_else(|| {
            DataError::new(
                DataErrorKind::NumberOutOfRange,
                format!("number is out of range for {format}"),
            )
        })
    }

    /// Rewrites explicit option values into collision-safe tagged maps for formats whose
    /// native value model has no option node.
    #[must_use]
    pub fn into_tagged_options(self) -> Self {
        match self {
            Self::Option(None) => tagged_option(None),
            Self::Option(Some(value)) => tagged_option(Some((*value).into_tagged_options())),
            Self::Seq(values) => {
                Self::Seq(values.into_iter().map(Self::into_tagged_options).collect())
            }
            Self::Map(entries) => Self::Map(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.into_tagged_options(), value.into_tagged_options()))
                    .collect(),
            ),
            other => other,
        }
    }

    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Signed(_) => "signed integer",
            Self::Unsigned(_) => "unsigned integer",
            Self::F16(_) => "f16",
            Self::BF16(_) => "bf16",
            Self::F128(_) => "f128",
            Self::F32(_) => "f32",
            Self::F64(_) => "f64",
            Self::String(_) => "string",
            Self::Bytes(_) => "bytes",
            Self::Option(_) => "option",
            Self::Seq(_) => "sequence",
            Self::Map(_) => "map",
        }
    }
}

const OPTION_TAG_KEY: &str = "$arcweft";
const OPTION_TAG_VALUE: &str = "option";
const OPTION_PRESENT_KEY: &str = "present";
const OPTION_VALUE_KEY: &str = "value";

fn tagged_option(value: Option<RawValue>) -> RawValue {
    let mut entries = vec![
        (
            RawValue::String(OPTION_TAG_KEY.to_owned()),
            RawValue::String(OPTION_TAG_VALUE.to_owned()),
        ),
        (
            RawValue::String(OPTION_PRESENT_KEY.to_owned()),
            RawValue::Bool(value.is_some()),
        ),
    ];
    if let Some(value) = value {
        entries.push((RawValue::String(OPTION_VALUE_KEY.to_owned()), value));
    }
    RawValue::Map(entries)
}

fn tagged_option_value(raw: &RawValue) -> Result<Option<&RawValue>> {
    let RawValue::Map(entries) = raw else {
        return Err(DataError::invalid_type(
            "tagged option map",
            raw.type_name(),
        ));
    };
    let fields = string_map(entries)?;
    if !matches!(fields.get(OPTION_TAG_KEY), Some(RawValue::String(tag)) if tag == OPTION_TAG_VALUE)
    {
        return Err(DataError::invalid_type("tagged option map", "map"));
    }
    match fields.get(OPTION_PRESENT_KEY) {
        Some(RawValue::Bool(false)) if fields.len() == 2 => Ok(None),
        Some(RawValue::Bool(true)) if fields.len() == 3 => match fields.get(OPTION_VALUE_KEY) {
            Some(value) => Ok(Some(value)),
            None => Err(DataError::new(
                DataErrorKind::MissingField,
                "tagged present option is missing its value",
            )
            .at_field(OPTION_VALUE_KEY)),
        },
        Some(RawValue::Bool(_)) => Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            "tagged option fields do not match its presence marker",
        )),
        Some(other) => Err(
            DataError::invalid_type("bool option presence", other.type_name())
                .at_field(OPTION_PRESENT_KEY),
        ),
        None => Err(DataError::new(
            DataErrorKind::MissingField,
            "tagged option is missing its presence marker",
        )
        .at_field(OPTION_PRESENT_KEY)),
    }
}

/// Validates and projects a typed value into a raw value according to shape.
pub fn encode_with_shape(value: &Value, shape: &TypeShape) -> Result<RawValue> {
    encode_inner(value, ShapeRef::Inline(shape), &EmptyShapeAccess)
}

/// Encodes a value through a root shape identity and its finite shape graph.
pub fn encode_with_shape_ref(
    value: &Value,
    shape: ShapeRef<'_>,
    access: &dyn ShapeAccess,
) -> Result<RawValue> {
    encode_inner(value, shape, access)
}

fn encode_inner(
    value: &Value,
    shape_ref: ShapeRef<'_>,
    access: &dyn ShapeAccess,
) -> Result<RawValue> {
    let shape = shape_ref.resolve(access)?;
    match shape.as_ref() {
        TypeShape::Ref(id) => encode_inner(value, ShapeRef::Id(*id), access),
        TypeShape::Unit => match value {
            Value::Unit => Ok(RawValue::Null),
            other => Err(DataError::invalid_type("unit", other.type_name())),
        },
        TypeShape::Bool => match value {
            Value::Bool(value) => Ok(RawValue::Bool(*value)),
            other => Err(DataError::invalid_type("bool", other.type_name())),
        },
        TypeShape::String => match value {
            Value::String(value) => Ok(RawValue::String(value.clone())),
            other => Err(DataError::invalid_type("string", other.type_name())),
        },
        TypeShape::Char => match value {
            Value::Char(value) => Ok(RawValue::String(value.to_string())),
            other => Err(DataError::invalid_type("char", other.type_name())),
        },
        TypeShape::Bytes { .. } => match value {
            Value::Bytes(bytes) => Ok(RawValue::Bytes(bytes.as_slice().to_vec())),
            other => Err(DataError::invalid_type("bytes", other.type_name())),
        },
        TypeShape::Option(inner) => match value {
            Value::Option(None) => Ok(RawValue::Option(None)),
            Value::Option(Some(value)) => encode_inner(value, ShapeRef::Inline(inner), access)
                .map(Box::new)
                .map(Some)
                .map(RawValue::Option),
            other => Err(DataError::invalid_type("option", other.type_name())),
        },
        TypeShape::Seq(inner) => match value {
            Value::Seq(values) => values
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    encode_inner(value, ShapeRef::Inline(inner), access)
                        .map_err(|error| error.at_index(index))
                })
                .collect::<Result<Vec<_>>>()
                .map(RawValue::Seq),
            other => Err(DataError::invalid_type("sequence", other.type_name())),
        },
        TypeShape::Tuple(items) => match value {
            Value::Tuple(values) if values.len() == items.len() => values
                .iter()
                .zip(items)
                .enumerate()
                .map(|(index, (value, item_shape))| {
                    encode_inner(value, ShapeRef::Inline(item_shape), access)
                        .map_err(|error| error.at_index(index))
                })
                .collect::<Result<Vec<_>>>()
                .map(RawValue::Seq),
            Value::Tuple(values) => Err(tuple_arity_error(items.len(), values.len())),
            other => Err(DataError::invalid_type("tuple", other.type_name())),
        },
        TypeShape::Map {
            key,
            value: inner,
            kind,
        } => match value {
            Value::Map {
                kind: value_kind,
                entries,
            } if kind == value_kind => {
                validate_unique_map_keys(entries)?;
                entries
                    .iter()
                    .enumerate()
                    .map(|(index, (key_value, value))| {
                        let raw_key = encode_inner(key_value, ShapeRef::Inline(key), access)
                            .map_err(|error| error.at_index(index))?;
                        let raw_value = encode_inner(value, ShapeRef::Inline(inner), access)
                            .map_err(|error| error.at_index(index))?;
                        Ok((raw_key, raw_value))
                    })
                    .collect::<Result<Vec<_>>>()
                    .map(RawValue::Map)
            }
            Value::Map { .. } => Err(DataError::invalid_type(
                format!("map with {kind:?} ordering"),
                "map with different ordering",
            )),
            other => Err(DataError::invalid_type("map", other.type_name())),
        },
        TypeShape::Record { fields, policy, .. } => encode_record(value, fields, *policy, access),
        TypeShape::Enum {
            variants,
            tag,
            repr,
            ..
        } => encode_enum(value, variants, tag, *repr, access),
        TypeShape::I8
        | TypeShape::I16
        | TypeShape::I32
        | TypeShape::I64
        | TypeShape::I128
        | TypeShape::Isize
        | TypeShape::U8
        | TypeShape::U16
        | TypeShape::U32
        | TypeShape::U64
        | TypeShape::U128
        | TypeShape::Usize
        | TypeShape::Float(_) => encode_number(value, shape.as_ref()),
    }
}

/// Validates and projects a raw value into Arcweft's typed value according to shape.
pub fn decode_with_shape(raw: &RawValue, shape: &TypeShape) -> Result<Value> {
    decode_inner(raw, ShapeRef::Inline(shape), &EmptyShapeAccess)
}

/// Decodes a raw value through a root shape identity and its finite shape graph.
pub fn decode_with_shape_ref(
    raw: &RawValue,
    shape: ShapeRef<'_>,
    access: &dyn ShapeAccess,
) -> Result<Value> {
    decode_inner(raw, shape, access)
}

fn decode_inner(
    raw: &RawValue,
    shape_ref: ShapeRef<'_>,
    access: &dyn ShapeAccess,
) -> Result<Value> {
    let shape = shape_ref.resolve(access)?;
    match shape.as_ref() {
        TypeShape::Ref(id) => decode_inner(raw, ShapeRef::Id(*id), access),
        TypeShape::Unit => match raw {
            RawValue::Null => Ok(Value::Unit),
            other => Err(DataError::invalid_type("unit", other.type_name())),
        },
        TypeShape::Bool => match raw {
            RawValue::Bool(value) => Ok(Value::Bool(*value)),
            other => Err(DataError::invalid_type("bool", other.type_name())),
        },
        TypeShape::String => match raw {
            RawValue::String(value) => Ok(Value::String(value.clone())),
            other => Err(DataError::invalid_type("string", other.type_name())),
        },
        TypeShape::Char => match raw {
            RawValue::String(value) => {
                let mut chars = value.chars();
                let Some(ch) = chars.next() else {
                    return Err(DataError::invalid_type(
                        "single char string",
                        "empty string",
                    ));
                };
                if chars.next().is_some() {
                    return Err(DataError::invalid_type(
                        "single char string",
                        "multi-char string",
                    ));
                }
                Ok(Value::Char(ch))
            }
            other => Err(DataError::invalid_type("char", other.type_name())),
        },
        TypeShape::Bytes { .. } => match raw {
            RawValue::Bytes(bytes) => Ok(Value::Bytes(Bytes::new(bytes.clone()))),
            other => Err(DataError::invalid_type("bytes", other.type_name())),
        },
        TypeShape::Option(inner) => match raw {
            RawValue::Option(None) => Ok(Value::Option(None)),
            RawValue::Option(Some(raw)) => decode_inner(raw, ShapeRef::Inline(inner), access)
                .map(Box::new)
                .map(Some)
                .map(Value::Option),
            RawValue::Map(_) => match tagged_option_value(raw)? {
                Some(raw) => decode_inner(raw, ShapeRef::Inline(inner), access)
                    .map(Box::new)
                    .map(Some)
                    .map(Value::Option),
                None => Ok(Value::Option(None)),
            },
            other => Err(DataError::invalid_type("tagged option", other.type_name())),
        },
        TypeShape::Seq(inner) => match raw {
            RawValue::Seq(values) => values
                .iter()
                .enumerate()
                .map(|(index, raw)| {
                    decode_inner(raw, ShapeRef::Inline(inner), access)
                        .map_err(|error| error.at_index(index))
                })
                .collect::<Result<Vec<_>>>()
                .map(Value::Seq),
            other => Err(DataError::invalid_type("sequence", other.type_name())),
        },
        TypeShape::Tuple(items) => match raw {
            RawValue::Seq(values) if values.len() == items.len() => values
                .iter()
                .zip(items)
                .enumerate()
                .map(|(index, (raw, item_shape))| {
                    decode_inner(raw, ShapeRef::Inline(item_shape), access)
                        .map_err(|error| error.at_index(index))
                })
                .collect::<Result<Vec<_>>>()
                .map(Value::Tuple),
            RawValue::Seq(values) => Err(tuple_arity_error(items.len(), values.len())),
            other => Err(DataError::invalid_type("tuple sequence", other.type_name())),
        },
        TypeShape::Map { key, value, kind } => match raw {
            RawValue::Map(raw_entries) => {
                let entries = raw_entries
                    .iter()
                    .enumerate()
                    .map(|(index, (raw_key, raw_value))| {
                        let key = decode_inner(raw_key, ShapeRef::Inline(key), access)
                            .map_err(|error| error.at_index(index))?;
                        let value = decode_inner(raw_value, ShapeRef::Inline(value), access)
                            .map_err(|error| error.at_index(index))?;
                        Ok((key, value))
                    })
                    .collect::<Result<Vec<_>>>()?;
                validate_unique_map_keys(&entries)?;
                Ok(Value::map(*kind, entries))
            }
            other => Err(DataError::invalid_type("map", other.type_name())),
        },
        TypeShape::Record { fields, policy, .. } => {
            decode_record(raw, shape_ref, fields, *policy, access)
        }
        TypeShape::Enum {
            variants,
            tag,
            repr,
            ..
        } => decode_enum(raw, variants, tag, *repr, access),
        TypeShape::I8
        | TypeShape::I16
        | TypeShape::I32
        | TypeShape::I64
        | TypeShape::I128
        | TypeShape::Isize
        | TypeShape::U8
        | TypeShape::U16
        | TypeShape::U32
        | TypeShape::U64
        | TypeShape::U128
        | TypeShape::Usize
        | TypeShape::Float(_) => decode_number(raw, shape.as_ref()),
    }
}

fn tuple_arity_error(expected: usize, actual: usize) -> DataError {
    DataError::invalid_type(
        format!("tuple with {expected} fields"),
        format!("tuple with {actual} fields"),
    )
}

fn validate_unique_map_keys(entries: &[(Value, Value)]) -> Result<()> {
    let mut keys_by_fingerprint: HashMap<u64, Vec<&Value>> = HashMap::new();
    for (index, (key, _)) in entries.iter().enumerate() {
        let mut hasher = DefaultHasher::new();
        hash_value_key(key, &mut hasher);
        let equal_keys = keys_by_fingerprint.entry(hasher.finish()).or_default();
        if equal_keys.contains(&key) {
            return Err(DataError::new(
                DataErrorKind::DuplicateField,
                format!("duplicate map key in entry {index}"),
            )
            .at_index(index));
        }
        equal_keys.push(key);
    }
    Ok(())
}

// These fingerprints only group candidates for the equality check above.
// They are never persisted, so the enum discriminants are the type tags.
fn hash_value_key(value: &Value, hasher: &mut impl Hasher) {
    std::mem::discriminant(value).hash(hasher);
    match value {
        Value::Unit => {}
        Value::Bool(value) => value.hash(hasher),
        Value::Number(number) => hash_number_key(number, hasher),
        Value::String(value) => value.hash(hasher),
        Value::Char(value) => value.hash(hasher),
        Value::Bytes(value) => value.as_slice().hash(hasher),
        Value::Option(value) => hash_optional_key(value.as_deref(), hasher),
        Value::Seq(values) | Value::Tuple(values) => {
            values.len().hash(hasher);
            for item in values {
                hash_value_key(item, hasher);
            }
        }
        Value::Map { kind, entries } => {
            kind.hash(hasher);
            entries.len().hash(hasher);
            for (key, value) in entries {
                hash_value_key(key, hasher);
                hash_value_key(value, hasher);
            }
        }
        Value::Record(fields) => {
            fields.len().hash(hasher);
            for (name, value) in fields {
                name.hash(hasher);
                hash_value_key(value, hasher);
            }
        }
        Value::Enum { variant, payload } => {
            variant.hash(hasher);
            hash_optional_key(payload.as_deref(), hasher);
        }
    }
}

fn hash_optional_key(value: Option<&Value>, hasher: &mut impl Hasher) {
    value.is_some().hash(hasher);
    if let Some(value) = value {
        hash_value_key(value, hasher);
    }
}

fn hash_number_key(number: &Number, hasher: &mut impl Hasher) {
    std::mem::discriminant(number).hash(hasher);
    match number {
        Number::I(value) => value.hash(hasher),
        Number::U(value) => value.hash(hasher),
        _ => number
            .float_bits()
            .map(crate::FloatBits::normalized_zero)
            .hash(hasher),
    }
}

fn encode_record(
    value: &Value,
    fields: &[FieldShape],
    policy: crate::shape::RecordPolicy,
    access: &dyn ShapeAccess,
) -> Result<RawValue> {
    let Value::Record(values) = value else {
        return Err(DataError::invalid_type("record", value.type_name()));
    };
    if policy.deny_unknown_fields {
        let known = fields
            .iter()
            .map(|field| field.wire_name.as_str())
            .collect::<BTreeSet<_>>();
        if let Some(unknown) = values.keys().find(|key| !known.contains(key.as_str())) {
            return Err(DataError::new(
                DataErrorKind::UnknownField,
                format!("unknown record field `{unknown}`"),
            )
            .at_field(unknown.clone()));
        }
    }
    fields
        .iter()
        .filter(|field| !field.skip)
        .map(|field| {
            let Some(value) = values.get(&field.wire_name) else {
                return Err(DataError::new(
                    DataErrorKind::MissingField,
                    format!("missing record field `{}`", field.wire_name),
                )
                .at_field(field.wire_name.clone()));
            };
            let value_shape = field
                .resolve_value_shape(access)
                .map_err(|error| error.at_field(field.wire_name.clone()))?;
            encode_inner(value, ShapeRef::Inline(value_shape.as_ref()), access)
                .map(|raw| (RawValue::String(field.wire_name.clone()), raw))
                .map_err(|error| error.at_field(field.wire_name.clone()))
        })
        .collect::<Result<Vec<_>>>()
        .map(RawValue::Map)
}

fn decode_record(
    raw: &RawValue,
    record_shape: ShapeRef<'_>,
    fields: &[FieldShape],
    policy: crate::shape::RecordPolicy,
    access: &dyn ShapeAccess,
) -> Result<Value> {
    let RawValue::Map(entries) = raw else {
        return Err(DataError::invalid_type("record map", raw.type_name()));
    };
    let raw_fields = string_map(entries)?;
    let known = fields
        .iter()
        .map(|field| field.wire_name.as_str())
        .collect::<BTreeSet<_>>();
    if policy.deny_unknown_fields
        && let Some(unknown) = raw_fields.keys().find(|key| !known.contains(key.as_str()))
    {
        return Err(DataError::new(
            DataErrorKind::UnknownField,
            format!("unknown record field `{unknown}`"),
        )
        .at_field(unknown.clone()));
    }
    fields
        .iter()
        .enumerate()
        .map(|(ordinal, field)| {
            let raw = (!field.skip)
                .then(|| raw_fields.get(&field.wire_name))
                .flatten();
            let Some(raw) = raw else {
                return field
                    .missing_value(
                        crate::FieldDefaultRequest::new(record_shape, ordinal),
                        access,
                    )
                    .map(|value| (field.wire_name.clone(), value))
                    .map_err(|error| error.at_field(field.wire_name.clone()));
            };
            // Concrete codecs have normalized the byte representation already.
            // Retain this original graph edge for nested field-default requests.
            decode_inner(raw, ShapeRef::Inline(&field.shape), access)
                .map(|value| (field.wire_name.clone(), value))
                .map_err(|error| error.at_field(field.wire_name.clone()))
        })
        .collect::<Result<BTreeMap<_, _>>>()
        .map(Value::Record)
}

fn encode_enum(
    value: &Value,
    variants: &[VariantShape],
    tag: &EnumTagStyle,
    repr: Option<EnumRepr>,
    access: &dyn ShapeAccess,
) -> Result<RawValue> {
    if let Some(repr) = repr {
        return encode_repr_enum(value, variants, repr);
    }
    match tag {
        EnumTagStyle::External => encode_external_enum(value, variants, access),
        EnumTagStyle::Internal { tag } => encode_internal_enum(value, variants, tag, access),
        EnumTagStyle::Adjacent { tag, content } => {
            encode_adjacent_enum(value, variants, tag, content, access)
        }
    }
}

fn encode_external_enum(
    value: &Value,
    variants: &[VariantShape],
    access: &dyn ShapeAccess,
) -> Result<RawValue> {
    let Value::Enum { variant, payload } = value else {
        return Err(DataError::invalid_type("enum", value.type_name()));
    };
    let shape = variants
        .iter()
        .find(|shape| shape.wire_name == *variant)
        .ok_or_else(|| {
            DataError::new(
                DataErrorKind::InvalidEnumTag,
                format!("unknown enum variant `{variant}`"),
            )
        })?;
    let mut entries = vec![(
        RawValue::String("variant".to_owned()),
        RawValue::String(variant.clone()),
    )];
    match (&shape.payload, payload) {
        (Some(shape), Some(payload)) => {
            entries.push((
                RawValue::String("payload".to_owned()),
                encode_inner(payload, ShapeRef::Inline(shape), access)
                    .map_err(|error| error.at_variant(variant))?,
            ));
        }
        (None, None) => {}
        (Some(_), None) => {
            return Err(DataError::new(
                DataErrorKind::MissingField,
                format!("missing payload for enum variant `{variant}`"),
            )
            .at_variant(variant));
        }
        (None, Some(_)) => {
            return Err(DataError::invalid_type("unit enum variant", "payload").at_variant(variant));
        }
    }
    Ok(RawValue::Map(entries))
}

fn encode_adjacent_enum(
    value: &Value,
    variants: &[VariantShape],
    tag: &str,
    content: &str,
    access: &dyn ShapeAccess,
) -> Result<RawValue> {
    let (variant, payload, shape) = enum_parts(value, variants)?;
    let mut entries = vec![(
        RawValue::String(tag.to_owned()),
        RawValue::String(variant.to_owned()),
    )];
    match (&shape.payload, payload) {
        (Some(shape), Some(payload)) => {
            entries.push((
                RawValue::String(content.to_owned()),
                encode_inner(payload, ShapeRef::Inline(shape), access)
                    .map_err(|error| error.at_variant(variant))?,
            ));
        }
        (None, None) => {}
        (Some(_), None) => {
            return Err(DataError::new(
                DataErrorKind::MissingField,
                format!("missing payload for enum variant `{variant}`"),
            )
            .at_variant(variant));
        }
        (None, Some(_)) => {
            return Err(DataError::invalid_type("unit enum variant", "payload").at_variant(variant));
        }
    }
    Ok(RawValue::Map(entries))
}

fn encode_internal_enum(
    value: &Value,
    variants: &[VariantShape],
    tag: &str,
    access: &dyn ShapeAccess,
) -> Result<RawValue> {
    let (variant, payload, shape) = enum_parts(value, variants)?;
    let mut entries = vec![(
        RawValue::String(tag.to_owned()),
        RawValue::String(variant.to_owned()),
    )];
    match (&shape.payload, payload) {
        (Some(shape), Some(payload)) => {
            let RawValue::Map(payload_entries) =
                encode_inner(payload, ShapeRef::Inline(shape), access)
                    .map_err(|error| error.at_variant(variant))?
            else {
                return Err(DataError::unsupported(
                    "internally tagged enum payload must be a record",
                )
                .at_variant(variant));
            };
            if payload_entries
                .iter()
                .any(|(key, _)| matches!(key, RawValue::String(key) if key == tag))
            {
                return Err(DataError::new(
                    DataErrorKind::DuplicateField,
                    format!("internal enum payload duplicates tag field `{tag}`"),
                )
                .at_variant(variant)
                .at_field(tag.to_owned()));
            }
            entries.extend(payload_entries);
        }
        (None, None) => {}
        (Some(_), None) => {
            return Err(DataError::new(
                DataErrorKind::MissingField,
                format!("missing payload for enum variant `{variant}`"),
            )
            .at_variant(variant));
        }
        (None, Some(_)) => {
            return Err(DataError::invalid_type("unit enum variant", "payload").at_variant(variant));
        }
    }
    Ok(RawValue::Map(entries))
}

fn encode_repr_enum(value: &Value, variants: &[VariantShape], repr: EnumRepr) -> Result<RawValue> {
    let discriminant = match value {
        Value::Enum { variant, payload } => {
            if payload.is_some() {
                return Err(DataError::invalid_type("unit repr enum variant", "payload")
                    .at_variant(variant));
            }
            enum_shape(variants, variant)?.discriminant.ok_or_else(|| {
                DataError::new(
                    DataErrorKind::MissingField,
                    format!("missing discriminant for enum variant `{variant}`"),
                )
                .at_variant(variant)
            })?
        }
        Value::Number(Number::I(value)) => *value,
        Value::Number(Number::U(value)) => i128::try_from(*value).map_err(|_| {
            DataError::new(
                DataErrorKind::NumberOutOfRange,
                "repr enum discriminant exceeds i128",
            )
        })?,
        other => return Err(DataError::invalid_type("repr enum", other.type_name())),
    };
    let shape = enum_shape_by_discriminant(variants, discriminant)?;
    let number = if repr.is_unsigned() {
        let value = u128::try_from(discriminant).map_err(|_| {
            DataError::new(
                DataErrorKind::NumberOutOfRange,
                "negative discriminant cannot encode as unsigned repr enum",
            )
            .at_variant(shape.wire_name.clone())
        })?;
        Value::Number(Number::U(value))
    } else {
        Value::Number(Number::I(discriminant))
    };
    encode_number(&number, &repr.type_shape()).map_err(|error| error.at_variant(&shape.wire_name))
}

fn enum_parts<'a>(
    value: &'a Value,
    variants: &'a [VariantShape],
) -> Result<(&'a str, Option<&'a Value>, &'a VariantShape)> {
    let Value::Enum { variant, payload } = value else {
        return Err(DataError::invalid_type("enum", value.type_name()));
    };
    let shape = enum_shape(variants, variant)?;
    Ok((variant, payload.as_deref(), shape))
}

fn enum_shape<'a>(variants: &'a [VariantShape], variant: &str) -> Result<&'a VariantShape> {
    variants
        .iter()
        .find(|shape| shape.wire_name == variant)
        .ok_or_else(|| {
            DataError::new(
                DataErrorKind::InvalidEnumTag,
                format!("unknown enum variant `{variant}`"),
            )
        })
}

fn enum_shape_by_discriminant(
    variants: &[VariantShape],
    discriminant: i128,
) -> Result<&VariantShape> {
    variants
        .iter()
        .find(|shape| shape.discriminant == Some(discriminant))
        .ok_or_else(|| {
            DataError::new(
                DataErrorKind::InvalidEnumTag,
                format!("unknown enum discriminant `{discriminant}`"),
            )
        })
}

fn decode_enum(
    raw: &RawValue,
    variants: &[VariantShape],
    tag: &EnumTagStyle,
    repr: Option<EnumRepr>,
    access: &dyn ShapeAccess,
) -> Result<Value> {
    if let Some(repr) = repr {
        return decode_repr_enum(raw, variants, repr);
    }
    match tag {
        EnumTagStyle::External => decode_external_enum(raw, variants, access),
        EnumTagStyle::Internal { tag } => decode_internal_enum(raw, variants, tag, access),
        EnumTagStyle::Adjacent { tag, content } => {
            decode_adjacent_enum(raw, variants, tag, content, access)
        }
    }
}

fn decode_external_enum(
    raw: &RawValue,
    variants: &[VariantShape],
    access: &dyn ShapeAccess,
) -> Result<Value> {
    let RawValue::Map(entries) = raw else {
        return Err(DataError::invalid_type("enum map", raw.type_name()));
    };
    let fields = string_map(entries)?;
    let variant = match fields.get("variant") {
        Some(RawValue::String(value)) => value,
        Some(other) => {
            return Err(DataError::invalid_type(
                "enum variant string",
                other.type_name(),
            ));
        }
        None => {
            return Err(DataError::new(
                DataErrorKind::MissingField,
                "missing enum variant field",
            ));
        }
    };
    let shape = variants
        .iter()
        .find(|shape| shape.wire_name == *variant)
        .ok_or_else(|| {
            DataError::new(
                DataErrorKind::InvalidEnumTag,
                format!("unknown enum variant `{variant}`"),
            )
        })?;
    let payload = match (&shape.payload, fields.get("payload")) {
        (Some(shape), Some(raw)) => Some(Box::new(
            decode_inner(raw, ShapeRef::Inline(shape), access)
                .map_err(|error| error.at_variant(variant))?,
        )),
        (None, None) => None,
        (Some(_), None) => {
            return Err(DataError::new(
                DataErrorKind::MissingField,
                format!("missing payload for enum variant `{variant}`"),
            )
            .at_variant(variant));
        }
        (None, Some(_)) => {
            return Err(DataError::invalid_type("unit enum variant", "payload").at_variant(variant));
        }
    };
    Ok(Value::Enum {
        variant: variant.clone(),
        payload,
    })
}

fn decode_adjacent_enum(
    raw: &RawValue,
    variants: &[VariantShape],
    tag: &str,
    content: &str,
    access: &dyn ShapeAccess,
) -> Result<Value> {
    let RawValue::Map(entries) = raw else {
        return Err(DataError::invalid_type("enum map", raw.type_name()));
    };
    let fields = string_map(entries)?;
    let variant = enum_tag_field(&fields, tag)?;
    let shape = enum_shape(variants, variant)?;
    let payload = match (&shape.payload, fields.get(content)) {
        (Some(shape), Some(raw)) => Some(Box::new(
            decode_inner(raw, ShapeRef::Inline(shape), access)
                .map_err(|error| error.at_variant(variant))?,
        )),
        (None, None) => None,
        (Some(_), None) => {
            return Err(DataError::new(
                DataErrorKind::MissingField,
                format!("missing enum content field `{content}`"),
            )
            .at_variant(variant)
            .at_field(content.to_owned()));
        }
        (None, Some(_)) => {
            return Err(DataError::invalid_type("unit enum variant", "payload").at_variant(variant));
        }
    };
    Ok(Value::Enum {
        variant: variant.to_owned(),
        payload,
    })
}

fn decode_internal_enum(
    raw: &RawValue,
    variants: &[VariantShape],
    tag: &str,
    access: &dyn ShapeAccess,
) -> Result<Value> {
    let RawValue::Map(entries) = raw else {
        return Err(DataError::invalid_type("enum map", raw.type_name()));
    };
    let fields = string_map(entries)?;
    let variant = enum_tag_field(&fields, tag)?;
    let shape = enum_shape(variants, variant)?;
    let payload = match &shape.payload {
        Some(shape) => {
            let payload_entries = entries
                .iter()
                .filter(|(key, _)| !matches!(key, RawValue::String(key) if key == tag))
                .cloned()
                .collect::<Vec<_>>();
            Some(Box::new(
                decode_inner(
                    &RawValue::Map(payload_entries),
                    ShapeRef::Inline(shape),
                    access,
                )
                .map_err(|error| error.at_variant(variant))?,
            ))
        }
        None if fields.len() == 1 => None,
        None => {
            return Err(DataError::new(
                DataErrorKind::UnknownField,
                format!("unexpected fields for unit enum variant `{variant}`"),
            )
            .at_variant(variant));
        }
    };
    Ok(Value::Enum {
        variant: variant.to_owned(),
        payload,
    })
}

fn decode_repr_enum(raw: &RawValue, variants: &[VariantShape], repr: EnumRepr) -> Result<Value> {
    let decoded = decode_number(raw, &repr.type_shape())?;
    let discriminant = match decoded {
        Value::Number(Number::I(value)) => value,
        Value::Number(Number::U(value)) => i128::try_from(value).map_err(|_| {
            DataError::new(
                DataErrorKind::NumberOutOfRange,
                "repr enum discriminant exceeds i128",
            )
        })?,
        other => unreachable!("decode_number returned {}", other.type_name()),
    };
    let shape = enum_shape_by_discriminant(variants, discriminant)?;
    Ok(Value::Enum {
        variant: shape.wire_name.clone(),
        payload: None,
    })
}

fn enum_tag_field<'a>(fields: &'a BTreeMap<String, &RawValue>, tag: &str) -> Result<&'a str> {
    match fields.get(tag) {
        Some(RawValue::String(value)) => Ok(value),
        Some(other) => Err(
            DataError::invalid_type("enum tag string", other.type_name()).at_field(tag.to_owned()),
        ),
        None => Err(DataError::new(
            DataErrorKind::MissingField,
            format!("missing enum tag field `{tag}`"),
        )
        .at_field(tag.to_owned())),
    }
}

fn string_map(entries: &[(RawValue, RawValue)]) -> Result<BTreeMap<String, &RawValue>> {
    let mut out = BTreeMap::new();
    for (key, value) in entries {
        let RawValue::String(key) = key else {
            return Err(DataError::invalid_type("string map key", key.type_name()));
        };
        if out.insert(key.clone(), value).is_some() {
            return Err(DataError::new(
                DataErrorKind::DuplicateField,
                format!("duplicate map key `{key}`"),
            )
            .at_field(key));
        }
    }
    Ok(out)
}

fn encode_number(value: &Value, shape: &TypeShape) -> Result<RawValue> {
    let Value::Number(number) = value else {
        return Err(DataError::invalid_type("number", value.type_name()));
    };
    match (shape, number) {
        (TypeShape::Float(format), number) => {
            number.finite_float_bits(Some(*format)).map(RawValue::from)
        }
        (shape, Number::I(value))
            if shape
                .signed_bounds()
                .is_some_and(|(min, max)| *value >= min && *value <= max) =>
        {
            Ok(RawValue::Signed(*value))
        }
        (shape, Number::U(value)) if shape.unsigned_max().is_some_and(|max| *value <= max) => {
            Ok(RawValue::Unsigned(*value))
        }
        (shape, Number::I(_) | Number::U(_)) => Err(DataError::new(
            DataErrorKind::NumberOutOfRange,
            format!("number is out of range for {}", shape.type_name()),
        )),
        _ => Err(DataError::invalid_type("integer", number.type_name())),
    }
}

fn decode_number(raw: &RawValue, shape: &TypeShape) -> Result<Value> {
    if let TypeShape::Float(target) = shape
        && let Some(source) = raw.float_bits()
    {
        if !source.is_finite() {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                "non-finite floats are not valid Arcweft data values",
            ));
        }
        // Binary transports may provide an exact embedding in a wider
        // format. Equal-size bfloat16 and binary16 are never interchangeable.
        if source.format() != *target && source.format().bytes() <= target.bytes() {
            return Err(DataError::invalid_type(shape.type_name(), raw.type_name()));
        }
        let restored = source.converted(*target);
        if !restored.is_finite() || restored.converted(source.format()) != source {
            return Err(DataError::new(
                DataErrorKind::NumberOutOfRange,
                format!("inexact {target} encoding"),
            ));
        }
        return Ok(Value::Number(Number::from(restored)));
    }
    match (shape, raw) {
        (shape, RawValue::Signed(value))
            if shape
                .signed_bounds()
                .is_some_and(|(min, max)| *value >= min && *value <= max) =>
        {
            Ok(Value::Number(Number::I(*value)))
        }
        (shape, RawValue::Signed(value))
            if shape
                .unsigned_max()
                .is_some_and(|max| signed_fits_unsigned(*value, max)) =>
        {
            Ok(Value::Number(Number::U(
                u128::try_from(*value).expect("guard checked unsigned range"),
            )))
        }
        (shape, RawValue::Unsigned(value))
            if shape
                .signed_bounds()
                .is_some_and(|(_, max)| unsigned_fits_signed(*value, max)) =>
        {
            Ok(Value::Number(Number::I(
                i128::try_from(*value).expect("guard checked signed range"),
            )))
        }
        (shape, RawValue::Unsigned(value))
            if shape.unsigned_max().is_some_and(|max| *value <= max) =>
        {
            Ok(Value::Number(Number::U(*value)))
        }
        (TypeShape::Float(_), other) => Err(DataError::invalid_type(
            shape.type_name(),
            other.type_name(),
        )),
        (_, RawValue::Signed(_) | RawValue::Unsigned(_)) => Err(DataError::new(
            DataErrorKind::NumberOutOfRange,
            format!("number is out of range for {}", shape.type_name()),
        )),
        (_, other) => Err(DataError::invalid_type("number", other.type_name())),
    }
}

fn signed_fits_unsigned(value: i128, max: u128) -> bool {
    value >= 0 && u128::try_from(value).is_ok_and(|value| value <= max)
}

fn unsigned_fits_signed(value: u128, max: i128) -> bool {
    i128::try_from(value).is_ok_and(|value| value <= max)
}
