//! Bincode is positional. Its decoder needs the declared shape even for a
//! string, and the wire never contains field names or dynamic type tags.

use std::collections::BTreeMap;

use arcweft_data::{
    BF16, Bytes, Codec, DataError, DataErrorKind, DecodeBudget, DecodeOptions, EncodeBuffer,
    EncodeOptions, F16, F128, FieldDefaultRequest, FieldShape, FloatFormat, FormatId, Number,
    RawValue, Result, ShapeAccess, ShapeRef, TypeShape, Value, VariantShape, decode_with_shape_ref,
    encode_with_shape_ref,
};
use bincode::{Decode, Encode, config::standard};

/// Explicit interoperability with the bincode 2 standard configuration.
///
/// Match the external Rust type's declaration order, widths, and variant order.
/// Sequences, maps and byte strings carry lengths. Tuples and records do not.
/// A non-repr enum uses its zero-based u32 variant index. An explicit numeric
/// repr uses the declared integer discriminant. Named document tags and text
/// encodings of byte strings do not apply to this binary layout.
///
/// Use little-endian byte arrays of length 2, 2 and 16 on the Rust side for
/// f16, bf16 and f128 respectively. f32 and f64 use native bincode encoding.
#[derive(Clone, Copy, Debug, Default)]
pub struct BincodeInteropCodec;

impl Codec for BincodeInteropCodec {
    fn id(&self) -> FormatId {
        FormatId::new("bincode-interop")
    }

    fn media_types(&self) -> &'static [&'static str] {
        &["application/x-bincode"]
    }

    fn file_extensions(&self) -> &'static [&'static str] {
        &["bin"]
    }

    fn encode_to(
        &self,
        value: &Value,
        shape: ShapeRef<'_>,
        access: &dyn ShapeAccess,
        _options: &EncodeOptions,
        output: &mut EncodeBuffer,
    ) -> Result<()> {
        // Share the same admission rules as ArcweftBinaryCodec, including
        // map-key uniqueness, integer ranges and finite-only numeric data.
        encode_with_shape_ref(value, shape, access)?;
        Writer { output, access }.value(shape, value)
    }

    fn decode_value(
        &self,
        input: &[u8],
        shape: ShapeRef<'_>,
        access: &dyn ShapeAccess,
        options: &DecodeOptions,
    ) -> Result<Value> {
        let mut reader = Reader {
            input,
            access,
            budget: DecodeBudget::new(input.len(), &options.limits)?,
        };
        let value = reader.value(shape)?;
        if !options.limits.allow_trailing_data && !reader.input.is_empty() {
            return Err(DataError::new(
                DataErrorKind::TrailingData,
                "trailing bincode data",
            ));
        }
        encode_with_shape_ref(&value, shape, access)?;
        options.limits.validate(&value)?;
        Ok(value)
    }
}

struct Writer<'a> {
    output: &'a mut EncodeBuffer,
    access: &'a dyn ShapeAccess,
}

impl Writer<'_> {
    fn scalar(&mut self, value: impl Encode) -> Result<()> {
        bincode::encode_into_std_write(value, self.output, standard())
            .map(|_| ())
            .map_err(|error| DataError::new(DataErrorKind::InvalidEncoding, error.to_string()))
    }

    fn integer<T: Encode>(&mut self, value: impl TryInto<T>) -> Result<()> {
        self.scalar(value.try_into().map_err(|_| {
            DataError::new(
                DataErrorKind::NumberOutOfRange,
                "integer outside its bincode width",
            )
        })?)
    }

    fn number(&mut self, shape: &TypeShape, number: &Number) -> Result<()> {
        match (shape, number) {
            (TypeShape::I8, Number::I(n)) => self.integer::<i8>(*n),
            (TypeShape::I16, Number::I(n)) => self.integer::<i16>(*n),
            (TypeShape::I32, Number::I(n)) => self.integer::<i32>(*n),
            (TypeShape::I64, Number::I(n)) => self.integer::<i64>(*n),
            (TypeShape::I128, Number::I(n)) => self.scalar(*n),
            (TypeShape::Isize, Number::I(n)) => self.integer::<isize>(*n),
            (TypeShape::U8, Number::U(n)) => self.integer::<u8>(*n),
            (TypeShape::U16, Number::U(n)) => self.integer::<u16>(*n),
            (TypeShape::U32, Number::U(n)) => self.integer::<u32>(*n),
            (TypeShape::U64, Number::U(n)) => self.integer::<u64>(*n),
            (TypeShape::U128, Number::U(n)) => self.scalar(*n),
            (TypeShape::Usize, Number::U(n)) => self.integer::<usize>(*n),
            (TypeShape::Float(FloatFormat::F16), Number::F16(n)) => self.scalar(n.to_le_bytes()),
            (TypeShape::Float(FloatFormat::BF16), Number::BF16(n)) => self.scalar(n.to_le_bytes()),
            (TypeShape::Float(FloatFormat::F32), Number::F32(n)) => self.scalar(*n),
            (TypeShape::Float(FloatFormat::F64), Number::F64(n)) => self.scalar(*n),
            (TypeShape::Float(FloatFormat::F128), Number::F128(n)) => self.scalar(n.to_le_bytes()),
            _ => Err(DataError::invalid_type(
                shape.type_name(),
                number.type_name(),
            )),
        }
    }

    fn value(&mut self, source: ShapeRef<'_>, value: &Value) -> Result<()> {
        let shape = source.resolve(self.access)?;
        match (shape.as_ref(), value) {
            (TypeShape::Unit, Value::Unit) => Ok(()),
            (TypeShape::Bool, Value::Bool(value)) => self.scalar(*value),
            (TypeShape::Char, Value::Char(value)) => self.scalar(*value),
            (TypeShape::String, Value::String(value)) => self.scalar(value.as_str()),
            (TypeShape::Bytes { .. }, Value::Bytes(value)) => self.scalar(value.as_slice()),
            (TypeShape::Option(inner), Value::Option(item)) => {
                self.scalar(item.is_some())?;
                if let Some(item) = item {
                    self.value(ShapeRef::Inline(inner), item)?;
                }
                Ok(())
            }
            (TypeShape::Seq(inner), Value::Seq(items)) => {
                self.scalar(items.len())?;
                items.iter().enumerate().try_for_each(|(index, item)| {
                    self.value(ShapeRef::Inline(inner), item)
                        .map_err(|error| error.at_index(index))
                })
            }
            (TypeShape::Tuple(fields), Value::Tuple(items)) => fields
                .iter()
                .zip(items)
                .enumerate()
                .try_for_each(|(index, (field, item))| {
                    self.value(ShapeRef::Inline(field), item)
                        .map_err(|error| error.at_index(index))
                }),
            (TypeShape::Map { key, value, .. }, Value::Map { entries, .. }) => {
                self.scalar(entries.len())?;
                entries.iter().enumerate().try_for_each(|(index, (k, v))| {
                    self.value(ShapeRef::Inline(key), k)
                        .and_then(|()| self.value(ShapeRef::Inline(value), v))
                        .map_err(|error| error.at_index(index))
                })
            }
            (TypeShape::Record { fields, .. }, Value::Record(items)) => fields
                .iter()
                .filter(|field| !field.skip)
                .try_for_each(|field| {
                    let key = &field.wire_name;
                    let item = items.get(key).ok_or_else(|| {
                        DataError::new(DataErrorKind::MissingField, "missing bincode field")
                            .at_field(key)
                    })?;
                    self.value(ShapeRef::Inline(&field.shape), item)
                        .map_err(|error| error.at_field(key))
                }),
            (
                TypeShape::Enum {
                    repr: Some(repr), ..
                },
                _,
            ) => {
                let number = match encode_with_shape_ref(value, source, self.access)? {
                    RawValue::Signed(n) => Number::I(n),
                    RawValue::Unsigned(n) => Number::U(n),
                    other => {
                        return Err(DataError::invalid_type(
                            "enum discriminant",
                            other.type_name(),
                        ));
                    }
                };
                self.number(&repr.type_shape(), &number)
            }
            (TypeShape::Enum { variants, .. }, Value::Enum { variant, payload }) => {
                let (index, case) = variants
                    .iter()
                    .enumerate()
                    .find(|(_, case)| case.wire_name == *variant)
                    .ok_or_else(|| {
                        DataError::new(DataErrorKind::InvalidEnumTag, "unknown bincode variant")
                    })?;
                self.integer::<u32>(index)?;
                if let (Some(shape), Some(item)) = (&case.payload, payload) {
                    self.value(ShapeRef::Inline(shape), item)
                        .map_err(|error| error.at_variant(variant))?;
                }
                Ok(())
            }
            (shape, Value::Number(number)) => self.number(shape, number),
            (shape, value) => Err(DataError::invalid_type(
                shape.type_name(),
                value.type_name(),
            )),
        }
    }
}

struct Reader<'input, 'context> {
    input: &'input [u8],
    access: &'context dyn ShapeAccess,
    budget: DecodeBudget<'context>,
}

impl<'input> Reader<'input, '_> {
    fn scalar<T: Decode<()>>(&mut self) -> Result<T> {
        let (value, consumed) = bincode::decode_from_slice(self.input, standard())
            .map_err(|error| DataError::new(DataErrorKind::InvalidEncoding, error.to_string()))?;
        self.input = &self.input[consumed..];
        Ok(value)
    }

    fn take(&mut self, len: usize) -> Result<&'input [u8]> {
        let (bytes, rest) = self.input.split_at_checked(len).ok_or_else(|| {
            DataError::new(DataErrorKind::InvalidEncoding, "truncated bincode payload")
        })?;
        self.input = rest;
        Ok(bytes)
    }

    fn number(&mut self, shape: &TypeShape) -> Result<RawValue> {
        Ok(match shape {
            TypeShape::I8 => RawValue::Signed(self.scalar::<i8>()?.into()),
            TypeShape::I16 => RawValue::Signed(self.scalar::<i16>()?.into()),
            TypeShape::I32 => RawValue::Signed(self.scalar::<i32>()?.into()),
            TypeShape::I64 => RawValue::Signed(self.scalar::<i64>()?.into()),
            TypeShape::I128 => RawValue::Signed(self.scalar()?),
            TypeShape::Isize => RawValue::Signed(self.scalar::<isize>()? as i128),
            TypeShape::U8 => RawValue::Unsigned(self.scalar::<u8>()?.into()),
            TypeShape::U16 => RawValue::Unsigned(self.scalar::<u16>()?.into()),
            TypeShape::U32 => RawValue::Unsigned(self.scalar::<u32>()?.into()),
            TypeShape::U64 => RawValue::Unsigned(self.scalar::<u64>()?.into()),
            TypeShape::U128 => RawValue::Unsigned(self.scalar()?),
            TypeShape::Usize => RawValue::Unsigned(self.scalar::<usize>()? as u128),
            TypeShape::Float(format) => match format {
                FloatFormat::F16 => RawValue::F16(F16::from_le_bytes(self.scalar()?)),
                FloatFormat::BF16 => RawValue::BF16(BF16::from_le_bytes(self.scalar()?)),
                FloatFormat::F32 => RawValue::F32(self.scalar()?),
                FloatFormat::F64 => RawValue::F64(self.scalar()?),
                FloatFormat::F128 => RawValue::F128(F128::from_le_bytes(self.scalar()?)),
            },
            _ => return Err(DataError::invalid_type("number", shape.type_name())),
        })
    }

    fn value(&mut self, source: ShapeRef<'_>) -> Result<Value> {
        self.budget.enter_node()?;
        let result = self.body(source);
        self.budget.exit_node();
        result
    }

    fn body(&mut self, source: ShapeRef<'_>) -> Result<Value> {
        let shape = source.resolve(self.access)?;
        match shape.as_ref() {
            TypeShape::Unit => Ok(Value::Unit),
            TypeShape::Bool => self.scalar().map(Value::Bool),
            TypeShape::Char => {
                let ch: char = self.scalar()?;
                self.budget.string_len(ch.len_utf8())?;
                Ok(Value::Char(ch))
            }
            TypeShape::String => {
                let len = self.scalar()?;
                self.budget.string_len(len)?;
                let text = std::str::from_utf8(self.take(len)?).map_err(|error| {
                    DataError::new(DataErrorKind::InvalidEncoding, error.to_string())
                })?;
                Ok(Value::String(text.to_owned()))
            }
            TypeShape::Bytes { .. } => {
                let len = self.scalar()?;
                self.budget.bytes_len(len)?;
                Ok(Value::Bytes(Bytes::from(self.take(len)?)))
            }
            TypeShape::Option(inner) => {
                let present: bool = self.scalar()?;
                present
                    .then(|| self.value(ShapeRef::Inline(inner)).map(Box::new))
                    .transpose()
                    .map(Value::Option)
            }
            TypeShape::Seq(inner) => {
                let len = self.scalar()?;
                self.budget.sequence_len(len)?;
                let mut values = Vec::new();
                for index in 0..len {
                    values.push(
                        self.value(ShapeRef::Inline(inner))
                            .map_err(|error| error.at_index(index))?,
                    );
                }
                Ok(Value::Seq(values))
            }
            TypeShape::Tuple(fields) => {
                self.budget.sequence_len(fields.len())?;
                fields
                    .iter()
                    .enumerate()
                    .map(|(index, shape)| {
                        self.value(ShapeRef::Inline(shape))
                            .map_err(|error| error.at_index(index))
                    })
                    .collect::<Result<_>>()
                    .map(Value::Tuple)
            }
            TypeShape::Map { key, value, kind } => {
                let len = self.scalar()?;
                self.budget.map_len(len)?;
                let mut entries = Vec::new();
                for index in 0..len {
                    let k = self
                        .value(ShapeRef::Inline(key))
                        .map_err(|error| error.at_index(index))?;
                    let v = self
                        .value(ShapeRef::Inline(value))
                        .map_err(|error| error.at_index(index))?;
                    entries.push((k, v));
                }
                Ok(Value::Map {
                    kind: *kind,
                    entries,
                })
            }
            TypeShape::Record { fields, .. } => self.record(source, fields),
            TypeShape::Enum {
                repr: Some(repr), ..
            } => {
                let raw = self.number(&repr.type_shape())?;
                decode_with_shape_ref(&raw, source, self.access)
            }
            TypeShape::Enum { variants, .. } => self.variant(variants),
            TypeShape::Ref(_) => unreachable!("ShapeRef::resolve follows reference chains"),
            number @ (TypeShape::Float(_)
            | TypeShape::I8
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
            | TypeShape::Usize) => {
                let raw = self.number(number)?;
                decode_with_shape_ref(&raw, source, self.access)
            }
        }
    }

    fn record(&mut self, source: ShapeRef<'_>, fields: &[FieldShape]) -> Result<Value> {
        self.budget.map_len(fields.len())?;
        let mut values = BTreeMap::new();
        for (ordinal, field) in fields.iter().enumerate() {
            let name = &field.wire_name;
            self.budget.string_len(name.len())?;
            let value = if field.skip {
                field.missing_value(FieldDefaultRequest::new(source, ordinal), self.access)
            } else {
                self.value(ShapeRef::Inline(&field.shape))
            }
            .map_err(|error| error.at_field(name))?;
            if values.insert(name.clone(), value).is_some() {
                return Err(DataError::new(
                    DataErrorKind::DuplicateField,
                    "duplicate bincode record field",
                )
                .at_field(name));
            }
        }
        Ok(Value::Record(values))
    }

    fn variant(&mut self, variants: &[VariantShape]) -> Result<Value> {
        let ordinal = self.scalar::<u32>()?;
        let case = variants.get(ordinal as usize).ok_or_else(|| {
            DataError::new(
                DataErrorKind::InvalidEnumTag,
                format!("unknown bincode variant index {ordinal}"),
            )
        })?;
        self.budget.string_len(case.wire_name.len())?;
        let payload = case
            .payload
            .as_ref()
            .map(|shape| {
                self.value(ShapeRef::Inline(shape))
                    .map(Box::new)
                    .map_err(|error| error.at_variant(&case.wire_name))
            })
            .transpose()?;
        Ok(Value::Enum {
            variant: case.wire_name.clone(),
            payload,
        })
    }
}
