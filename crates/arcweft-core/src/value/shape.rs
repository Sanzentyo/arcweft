use super::RuntimeValue;

/// Physical outer shape of one runtime value.
///
/// This reports the stored runtime family without inferring a semantic checked
/// type. In particular, byte sequences have the physical [`Self::Sequence`]
/// shape because there is no distinct `RuntimeValue::Bytes` carrier.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeValueShape {
    Unit,
    Bool,
    Signed,
    Unsigned,
    Float(arcweft_primitives::float::FloatFormat),
    DenseNumeric(crate::math::RuntimeDenseNumericType),
    String,
    Color,
    Need,
    Char,
    Duration,
    Progress,
    Range,
    Iterator,
    EntityReference,
    Tuple,
    Sequence,
    Record,
    NominalRecord,
    Opaque,
    PresentationResource,
    Reduction,
    Agent,
    Function,
    Variant,
}

impl RuntimeValue {
    /// Returns this value's exact physical outer shape.
    #[must_use]
    pub const fn shape(&self) -> RuntimeValueShape {
        match self {
            Self::Unit => RuntimeValueShape::Unit,
            Self::Bool(_) => RuntimeValueShape::Bool,
            Self::Int(_) => RuntimeValueShape::Signed,
            Self::UInt(_) => RuntimeValueShape::Unsigned,
            Self::F16(_) => RuntimeValueShape::Float(arcweft_primitives::float::FloatFormat::F16),
            Self::BF16(_) => RuntimeValueShape::Float(arcweft_primitives::float::FloatFormat::BF16),
            Self::F128(_) => RuntimeValueShape::Float(arcweft_primitives::float::FloatFormat::F128),
            Self::F32(_) => RuntimeValueShape::Float(arcweft_primitives::float::FloatFormat::F32),
            Self::F64(_) => RuntimeValueShape::Float(arcweft_primitives::float::FloatFormat::F64),
            Self::DenseNumeric(value) => RuntimeValueShape::DenseNumeric(value.ty()),
            Self::String(_) => RuntimeValueShape::String,
            Self::Color(_) => RuntimeValueShape::Color,
            Self::NeedHandle(_) => RuntimeValueShape::Need,
            Self::Char(_) => RuntimeValueShape::Char,
            Self::Duration(_) => RuntimeValueShape::Duration,
            Self::Progress(_) => RuntimeValueShape::Progress,
            Self::Range(_) => RuntimeValueShape::Range,
            Self::Iterator(_) => RuntimeValueShape::Iterator,
            Self::EntityRef(_) => RuntimeValueShape::EntityReference,
            Self::Tuple(_) => RuntimeValueShape::Tuple,
            Self::Seq(_) => RuntimeValueShape::Sequence,
            Self::Record(_) => RuntimeValueShape::Record,
            Self::NominalRecord(_) => RuntimeValueShape::NominalRecord,
            Self::Opaque(_) => RuntimeValueShape::Opaque,
            Self::PresentationResource(_) => RuntimeValueShape::PresentationResource,
            Self::Reduction(_) => RuntimeValueShape::Reduction,
            Self::Agent(_) => RuntimeValueShape::Agent,
            Self::Callable(_) => RuntimeValueShape::Function,
            Self::Variant(_) => RuntimeValueShape::Variant,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{RuntimeUInt, RuntimeUnsignedIntWidth, runtime_sequence_dense_bytes};

    #[test]
    fn scalar_and_aggregate_values_report_physical_shapes() {
        assert_eq!(RuntimeValue::Unit.shape(), RuntimeValueShape::Unit);
        assert_eq!(RuntimeValue::Bool(true).shape(), RuntimeValueShape::Bool);
        assert_eq!(
            RuntimeValue::String(String::new()).shape(),
            RuntimeValueShape::String
        );
        assert_eq!(
            RuntimeValue::NeedHandle(crate::tests::reusable_need("need.profile")).shape(),
            RuntimeValueShape::Need
        );
        assert_eq!(
            RuntimeValue::Tuple(Vec::new()).shape(),
            RuntimeValueShape::Tuple
        );
        assert_eq!(
            RuntimeValue::Variant(crate::value::RuntimeVariantValue {
                owner: crate::pattern::RuntimeVariantIdentity::Builtin(
                    crate::pattern::RuntimeBuiltinVariantIdentity::Option,
                ),
                ordinal: 1,
                name: "None".to_owned(),
                payload: None,
                type_instantiation: None,
            })
            .shape(),
            RuntimeValueShape::Variant
        );

        let byte = RuntimeUInt::from_u128(RuntimeUnsignedIntWidth::U8, 7)
            .expect("u8 value is representable");
        assert_eq!(
            RuntimeValue::UInt(byte).shape(),
            RuntimeValueShape::Unsigned
        );
        assert_eq!(
            runtime_sequence_dense_bytes(vec![7]).shape(),
            RuntimeValueShape::Sequence
        );
    }
}
