//! One storage inventory drives live dispatch, save tags and diagnostic labels.
//! Explicit wire tags are independent of declaration order.
use super::{
    BF16, DenseSeqStorage, F16, F128, LogicalDuration, RuntimeEntityReference, RuntimeISizeValue,
    RuntimeInt, RuntimeSeq, RuntimeUInt, RuntimeUSizeValue, RuntimeValue, float_storage_serde,
};
use serde::{Deserialize, Serialize};

// Match a scalar or rebuild it, including the width inside an integer.
// The same constructor pattern is used in both directions.
macro_rules! scalar {
    ($item:tt, $variant:ident) => {
        RuntimeValue::$variant($item)
    };
    ($item:tt, $variant:ident, $width:path) => {
        RuntimeValue::$variant($width($item))
    };
}

macro_rules! dense_storage {
    ($($name:ident($(#[$attr:meta])* $storage:ty) = $tag:literal, $label:literal $(=> $build:ident($variant:ident $(, $width:path)?))?;)+) => {
        /// Homogeneous storage kind used by a dense runtime sequence.
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[repr(u8)]
        pub enum DenseSeqKind { $($name = $tag,)+ }

        impl DenseSeqKind {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];

            pub const fn label(self) -> &'static str {
                match self { $(Self::$name => $label,)+ }
            }

            pub(super) const fn source_tag(self) -> u8 { self as u8 }

            pub(super) const fn from_source_tag(tag:u8) -> Option<Self> {
                match tag { $($tag => Some(Self::$name),)+ _ => None }
            }
        }

        /// Dense sequence storage for homogeneous scalar data.
        #[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
        pub enum DenseSeq { $($name($(#[$attr])* $storage),)+ }

        impl DenseSeq {
            pub const fn kind(&self) -> DenseSeqKind {
                match self { $(Self::$name(_) => DenseSeqKind::$name,)+ }
            }
        }

        impl RuntimeSeq {
            pub(super) fn repeat_value(value: &RuntimeValue, len: usize) -> Self {
                match value {
                    RuntimeValue::Unit => Self::dense_units(len),
                    $($(scalar!(item, $variant $(, $width)?) =>
                        Self::Dense(DenseSeq::$build(vec![item.clone(); len])),)?)+
                    other => Self::Values(vec![other.clone(); len]),
                }
            }

            /// Move homogeneous scalars directly into their typed storage.
            /// An untyped empty literal and mixed literals keep their values.
            pub(super) fn pack_scalars(values: Vec<RuntimeValue>) -> Self {
                let len = values.len();
                match values.first() {
                    Some(RuntimeValue::Unit) if values.iter().all(|v| matches!(v, RuntimeValue::Unit)) =>
                        Self::dense_units(len),
                    $($(Some(scalar!(_, $variant $(, $width)?)) => {
                        let mut dense = Vec::with_capacity(len);
                        let mut iter = values.into_iter();
                        while let Some(value) = iter.next() {
                            let scalar!(item, $variant $(, $width)?) = value else {
                                // Reconstruct only the consumed prefix, preserving the
                                // mismatched value and the untouched tail in order.
                                let mut mixed = Vec::with_capacity(len);
                                mixed.extend(dense.into_iter().map(|item| scalar!(item, $variant $(, $width)?)));
                                mixed.push(value);
                                mixed.extend(iter);
                                return Self::Values(mixed);
                            };
                            dense.push(item);
                        }
                        Self::Dense(DenseSeq::$build(dense))
                    },)?)+
                    _ => Self::Values(values),
                }
            }
        }
    }
}

// Units need only a length. Byte storage is explicit, since an ordinary
// unsigned 8-bit literal belongs to U8. Only scalar rows need a projection.
dense_storage! {
    Units(usize) = 0, "units";
    I8(DenseSeqStorage<i8>) = 1, "i8" => i8(Int, RuntimeInt::I8);
    I16(DenseSeqStorage<i16>) = 2, "i16" => i16(Int, RuntimeInt::I16);
    I32(DenseSeqStorage<i32>) = 3, "i32" => i32(Int, RuntimeInt::I32);
    I64(DenseSeqStorage<i64>) = 4, "i64" => i64(Int, RuntimeInt::I64);
    I128(DenseSeqStorage<i128>) = 5, "i128" => i128(Int, RuntimeInt::I128);
    ISize(DenseSeqStorage<RuntimeISizeValue>) = 6, "isize" => isize(Int, RuntimeInt::ISize);
    U8(DenseSeqStorage<u8>) = 7, "u8" => u8(UInt, RuntimeUInt::U8);
    U16(DenseSeqStorage<u16>) = 8, "u16" => u16(UInt, RuntimeUInt::U16);
    U32(DenseSeqStorage<u32>) = 9, "u32" => u32(UInt, RuntimeUInt::U32);
    U64(DenseSeqStorage<u64>) = 10, "u64" => u64(UInt, RuntimeUInt::U64);
    U128(DenseSeqStorage<u128>) = 11, "u128" => u128(UInt, RuntimeUInt::U128);
    USize(DenseSeqStorage<RuntimeUSizeValue>) = 12, "usize" => usize(UInt, RuntimeUInt::USize);
    F16(#[serde(with = "float_storage_serde::width16")] DenseSeqStorage<F16>) = 21, "f16" => f16(F16);
    BF16(#[serde(with = "float_storage_serde::bfloat16")] DenseSeqStorage<BF16>) = 22, "bf16" => bf16(BF16);
    F128(DenseSeqStorage<F128>) = 23, "f128" => f128(F128);
    F32(#[serde(with = "float_storage_serde::width32")] DenseSeqStorage<f32>) = 13, "f32" => f32(F32);
    F64(#[serde(with = "float_storage_serde::width64")] DenseSeqStorage<f64>) = 14, "f64" => f64(F64);
    Bool(DenseSeqStorage<bool>) = 15, "bool" => bool(Bool);
    Bytes(DenseSeqStorage<u8>) = 16, "bytes";
    Chars(DenseSeqStorage<char>) = 17, "chars" => chars(Char);
    Durations(DenseSeqStorage<LogicalDuration>) = 18, "durations" => durations(Duration);
    Strings(DenseSeqStorage<String>) = 19, "strings" => strings(String);
    EntityRefs(DenseSeqStorage<RuntimeEntityReference>) = 20, "entity_refs" => entity_refs(EntityRef);
}
