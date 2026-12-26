use std::collections::BTreeMap;

use crate::error::{DataError, Result};
use crate::shape::MapKind;

/// Exact numeric value carried across formats.
#[derive(Clone, Debug, PartialEq)]
pub enum Number {
    I(i128),
    U(u128),
    F16(arcweft_primitives::float::F16),
    BF16(arcweft_primitives::float::BF16),
    F128(arcweft_primitives::float::F128),
    F32(f32),
    F64(f64),
}

// Both trees transport the same exact scalar through a codec. Only Number
// can participate in typed arithmetic, RawValue also holds non-number nodes.
macro_rules! float_interchange {
    ($ty:ty) => {
        impl $ty {
            #[must_use]
            pub const fn float_bits(&self) -> Option<crate::FloatBits> {
                use crate::FloatBits;
                Some(match self {
                    Self::F16(n) => FloatBits::F16(n.to_bits()),
                    Self::BF16(n) => FloatBits::BF16(n.to_bits()),
                    Self::F32(n) => FloatBits::F32(n.to_bits()),
                    Self::F64(n) => FloatBits::F64(n.to_bits()),
                    Self::F128(n) => FloatBits::F128(n.to_bits()),
                    _ => return None,
                })
            }

            /// Check the numeric family, declared format and finite-only data contract.
            /// A dynamic value keeps its own format when no schema is supplied.
            pub fn finite_float_bits(
                &self,
                expected: Option<crate::FloatFormat>,
            ) -> Result<crate::FloatBits> {
                let bits = self
                    .float_bits()
                    .filter(|bits| expected.is_none_or(|format| format == bits.format()))
                    .ok_or_else(|| {
                        DataError::invalid_type(
                            expected.map_or("float", crate::FloatFormat::as_str),
                            self.type_name(),
                        )
                    })?;
                if !bits.is_finite() {
                    return Err(DataError::new(
                        crate::DataErrorKind::InvalidEncoding,
                        "non-finite floats are not valid Arcweft data values",
                    ));
                }
                Ok(bits)
            }
        }

        impl From<crate::FloatBits> for $ty {
            fn from(bits: crate::FloatBits) -> Self {
                use crate::FloatBits;
                match bits {
                    FloatBits::F16(n) => Self::F16(crate::F16::from_bits(n)),
                    FloatBits::BF16(n) => Self::BF16(crate::BF16::from_bits(n)),
                    FloatBits::F32(n) => Self::F32(f32::from_bits(n)),
                    FloatBits::F64(n) => Self::F64(f64::from_bits(n)),
                    FloatBits::F128(n) => Self::F128(crate::F128::from_bits(n)),
                }
            }
        }
    };
}
float_interchange!(Number);
float_interchange!(crate::raw::RawValue);

impl Number {
    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::I(_) => "signed integer",
            Self::U(_) => "unsigned integer",
            Self::F16(_) => "f16",
            Self::BF16(_) => "bf16",
            Self::F128(_) => "f128",
            Self::F32(_) => "f32",
            Self::F64(_) => "f64",
        }
    }
}

/// Owned byte buffer with explicit semantics.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Bytes(Vec<u8>);

impl Bytes {
    #[must_use]
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

impl From<Vec<u8>> for Bytes {
    fn from(value: Vec<u8>) -> Self {
        Self::new(value)
    }
}

impl From<&[u8]> for Bytes {
    fn from(value: &[u8]) -> Self {
        Self::new(value)
    }
}

/// Arcweft-owned dynamic data representation for codec adapters and migration.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Unit,
    Bool(bool),
    Number(Number),
    String(String),
    Char(char),
    Bytes(Bytes),
    Option(Option<Box<Value>>),
    Seq(Vec<Value>),
    Tuple(Vec<Value>),
    Map {
        kind: MapKind,
        entries: Vec<(Value, Value)>,
    },
    Record(BTreeMap<String, Value>),
    Enum {
        variant: String,
        payload: Option<Box<Value>>,
    },
}

impl Value {
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Bool(_) => "bool",
            Self::Number(number) => number.type_name(),
            Self::String(_) => "string",
            Self::Char(_) => "char",
            Self::Bytes(_) => "bytes",
            Self::Option(_) => "option",
            Self::Seq(_) => "sequence",
            Self::Tuple(_) => "tuple",
            Self::Map { .. } => "map",
            Self::Record(_) => "record",
            Self::Enum { .. } => "enum",
        }
    }

    pub fn as_record(&self) -> Result<&BTreeMap<String, Value>> {
        match self {
            Self::Record(fields) => Ok(fields),
            other => Err(DataError::invalid_type("record", other.type_name())),
        }
    }

    pub fn as_seq(&self) -> Result<&[Value]> {
        match self {
            Self::Seq(values) => Ok(values),
            other => Err(DataError::invalid_type("sequence", other.type_name())),
        }
    }

    pub fn as_tuple(&self) -> Result<&[Value]> {
        match self {
            Self::Tuple(values) => Ok(values),
            other => Err(DataError::invalid_type("tuple", other.type_name())),
        }
    }

    pub fn as_map(&self) -> Result<(MapKind, &[(Value, Value)])> {
        match self {
            Self::Map { kind, entries } => Ok((*kind, entries)),
            other => Err(DataError::invalid_type("map", other.type_name())),
        }
    }

    #[must_use]
    pub fn stringify_scalar(&self) -> Option<String> {
        match self {
            Self::Unit => Some(String::new()),
            Self::Bool(value) => Some(value.to_string()),
            Self::Number(Number::I(value)) => Some(value.to_string()),
            Self::Number(Number::U(value)) => Some(value.to_string()),
            Self::Number(Number::F16(value)) => Some(crate::format_f16(*value)),
            Self::Number(Number::BF16(value)) => Some(crate::format_bf16(*value)),
            Self::Number(Number::F128(value)) => Some(crate::format_f128(*value)),
            Self::Number(Number::F32(value)) => Some(value.to_string()),
            Self::Number(Number::F64(value)) => Some(value.to_string()),
            Self::String(value) => Some(value.clone()),
            Self::Char(value) => Some(value.to_string()),
            Self::Bytes(_)
            | Self::Option(_)
            | Self::Seq(_)
            | Self::Tuple(_)
            | Self::Map { .. }
            | Self::Record(_)
            | Self::Enum { .. } => None,
        }
    }

    #[must_use]
    pub fn map(kind: MapKind, entries: impl IntoIterator<Item = (Value, Value)>) -> Self {
        Self::Map {
            kind,
            entries: entries.into_iter().collect(),
        }
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<Bytes> for Value {
    fn from(value: Bytes) -> Self {
        Self::Bytes(value)
    }
}
