//! Pure helper scalar ABI and the operations shared by the VM and AOT paths.

use crate::{
    plan::RuntimePureOutputType,
    value::{
        RuntimeBinaryOp, RuntimeDeterministicNumeric, RuntimeEvalError, RuntimeInt, RuntimeUInt,
        RuntimeUnaryOp, RuntimeValue, evaluate_numeric_op, runtime_value_label,
    },
};

/// Scalar preserving the helper ABI during pure evaluation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RuntimePureScalar {
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    I128(i128),
    ISize(i64),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    U128(u128),
    USize(u64),
    F16(arcweft_primitives::float::F16),
    BF16(arcweft_primitives::float::BF16),
    F128(arcweft_primitives::float::F128),
    F32(f32),
    F64(f64),
}

impl RuntimePureScalar {
    pub(super) fn default_for_output(
        output_type: RuntimePureOutputType,
    ) -> Result<Self, RuntimeEvalError> {
        match output_type {
            RuntimePureOutputType::Bool => Ok(Self::Bool(false)),
            RuntimePureOutputType::I8 => Ok(Self::I8(0)),
            RuntimePureOutputType::I16 => Ok(Self::I16(0)),
            RuntimePureOutputType::I32 => Ok(Self::I32(0)),
            RuntimePureOutputType::I64 => Ok(Self::I64(0)),
            RuntimePureOutputType::I128 => Ok(Self::I128(0)),
            RuntimePureOutputType::ISize => Ok(Self::ISize(0)),
            RuntimePureOutputType::U8 => Ok(Self::U8(0)),
            RuntimePureOutputType::U16 => Ok(Self::U16(0)),
            RuntimePureOutputType::U32 => Ok(Self::U32(0)),
            RuntimePureOutputType::U64 => Ok(Self::U64(0)),
            RuntimePureOutputType::U128 => Ok(Self::U128(0)),
            RuntimePureOutputType::USize => Ok(Self::USize(0)),
            RuntimePureOutputType::Float(arcweft_primitives::float::FloatFormat::F16) => {
                Ok(Self::F16(crate::value::F16::ZERO))
            }
            RuntimePureOutputType::Float(arcweft_primitives::float::FloatFormat::BF16) => {
                Ok(Self::BF16(crate::value::BF16::ZERO))
            }
            RuntimePureOutputType::Float(arcweft_primitives::float::FloatFormat::F128) => {
                Ok(Self::F128(crate::value::F128::ZERO))
            }
            RuntimePureOutputType::Float(arcweft_primitives::float::FloatFormat::F32) => {
                Ok(Self::F32(0.0))
            }
            RuntimePureOutputType::Float(arcweft_primitives::float::FloatFormat::F64) => {
                Ok(Self::F64(0.0))
            }
            RuntimePureOutputType::Value => Err(RuntimeEvalError::UnsupportedPure {
                name: "pure".to_owned(),
                reason: "AOT scalar slots require a concrete scalar output type".to_owned(),
            }),
        }
    }

    /// Speculative projections can decline a batch or AOT plan without formatting a diagnostic.
    pub(super) fn project(value: &RuntimeValue) -> Option<Self> {
        match value {
            RuntimeValue::Bool(value) => Some(Self::Bool(*value)),
            RuntimeValue::Int(value) => Some((*value).into()),
            RuntimeValue::UInt(value) => Some((*value).into()),
            RuntimeValue::F16(value) => Some(Self::F16(*value)),
            RuntimeValue::BF16(value) => Some(Self::BF16(*value)),
            RuntimeValue::F128(value) => Some(Self::F128(*value)),
            RuntimeValue::F32(value) => Some(Self::F32(*value)),
            RuntimeValue::F64(value) => Some(Self::F64(*value)),
            _ => None,
        }
    }

    pub(super) fn label(self) -> String {
        runtime_value_label(&RuntimeValue::from(self))
    }

    pub(super) fn apply_unary(self, op: RuntimeUnaryOp) -> Result<Self, RuntimeEvalError> {
        match (op, self) {
            (RuntimeUnaryOp::Not, Self::Bool(value)) => Ok(Self::Bool(!value)),
            (RuntimeUnaryOp::Neg, Self::I8(value)) => Ok(Self::I8(value.wrapping_neg())),
            (RuntimeUnaryOp::Neg, Self::I16(value)) => Ok(Self::I16(value.wrapping_neg())),
            (RuntimeUnaryOp::Neg, Self::I32(value)) => Ok(Self::I32(value.wrapping_neg())),
            (RuntimeUnaryOp::Neg, Self::I64(value)) => Ok(Self::I64(value.wrapping_neg())),
            (RuntimeUnaryOp::Neg, Self::I128(value)) => Ok(Self::I128(value.wrapping_neg())),
            (RuntimeUnaryOp::Neg, Self::ISize(value)) => Ok(Self::ISize(value.wrapping_neg())),
            (RuntimeUnaryOp::Neg, Self::F16(value)) => Ok(Self::F16(-value)),
            (RuntimeUnaryOp::Neg, Self::BF16(value)) => Ok(Self::BF16(-value)),
            (RuntimeUnaryOp::Neg, Self::F128(value)) => Ok(Self::F128(-value)),
            (RuntimeUnaryOp::Neg, Self::F32(value)) => Ok(Self::F32(-value)),
            (RuntimeUnaryOp::Neg, Self::F64(value)) => Ok(Self::F64(-value)),
            (op, value) => Err(RuntimeEvalError::UnsupportedUnary {
                op,
                value: value.label(),
            }),
        }
    }

    pub(super) fn apply_binary(
        self,
        op: RuntimeBinaryOp,
        rhs: Self,
    ) -> Result<Self, RuntimeEvalError> {
        match op {
            RuntimeBinaryOp::Eq => Ok(Self::Bool(self == rhs)),
            RuntimeBinaryOp::Ne => Ok(Self::Bool(self != rhs)),
            RuntimeBinaryOp::And | RuntimeBinaryOp::Or => match (self, rhs) {
                (Self::Bool(lhs), Self::Bool(rhs)) => {
                    Ok(Self::Bool(if op == RuntimeBinaryOp::And {
                        lhs && rhs
                    } else {
                        lhs || rhs
                    }))
                }
                _ => Err(op.unsupported_error(&self.into(), &rhs.into())),
            },
            RuntimeBinaryOp::Lt
            | RuntimeBinaryOp::Le
            | RuntimeBinaryOp::Gt
            | RuntimeBinaryOp::Ge
            | RuntimeBinaryOp::Add
            | RuntimeBinaryOp::Sub
            | RuntimeBinaryOp::Mul
            | RuntimeBinaryOp::Div
            | RuntimeBinaryOp::Rem => match (self, rhs) {
                (Self::I8(lhs), Self::I8(rhs)) => Self::numeric(lhs, op, rhs, Self::I8),
                (Self::I16(lhs), Self::I16(rhs)) => Self::numeric(lhs, op, rhs, Self::I16),
                (Self::I32(lhs), Self::I32(rhs)) => Self::numeric(lhs, op, rhs, Self::I32),
                (Self::I64(lhs), Self::I64(rhs)) => Self::numeric(lhs, op, rhs, Self::I64),
                (Self::I128(lhs), Self::I128(rhs)) => Self::numeric(lhs, op, rhs, Self::I128),
                (Self::ISize(lhs), Self::ISize(rhs)) => Self::numeric(lhs, op, rhs, Self::ISize),
                (Self::U8(lhs), Self::U8(rhs)) => Self::numeric(lhs, op, rhs, Self::U8),
                (Self::U16(lhs), Self::U16(rhs)) => Self::numeric(lhs, op, rhs, Self::U16),
                (Self::U32(lhs), Self::U32(rhs)) => Self::numeric(lhs, op, rhs, Self::U32),
                (Self::U64(lhs), Self::U64(rhs)) => Self::numeric(lhs, op, rhs, Self::U64),
                (Self::U128(lhs), Self::U128(rhs)) => Self::numeric(lhs, op, rhs, Self::U128),
                (Self::USize(lhs), Self::USize(rhs)) => Self::numeric(lhs, op, rhs, Self::USize),
                (Self::F16(lhs), Self::F16(rhs)) => Self::numeric(lhs, op, rhs, Self::F16),
                (Self::BF16(lhs), Self::BF16(rhs)) => Self::numeric(lhs, op, rhs, Self::BF16),
                (Self::F128(lhs), Self::F128(rhs)) => Self::numeric(lhs, op, rhs, Self::F128),
                (Self::F32(lhs), Self::F32(rhs)) => Self::numeric(lhs, op, rhs, Self::F32),
                (Self::F64(lhs), Self::F64(rhs)) => Self::numeric(lhs, op, rhs, Self::F64),
                _ => Err(op.unsupported_error(&self.into(), &rhs.into())),
            },
        }
    }

    fn numeric<T: RuntimeDeterministicNumeric + PartialOrd>(
        lhs: T,
        op: RuntimeBinaryOp,
        rhs: T,
        wrap: impl FnOnce(T) -> Self,
    ) -> Result<Self, RuntimeEvalError> {
        match op {
            RuntimeBinaryOp::Lt
            | RuntimeBinaryOp::Le
            | RuntimeBinaryOp::Gt
            | RuntimeBinaryOp::Ge => Ok(Self::Bool(op.compare(lhs, rhs))),
            _ => evaluate_numeric_op(lhs, op, rhs).map(wrap),
        }
    }
}

impl TryFrom<&RuntimeValue> for RuntimePureScalar {
    type Error = RuntimeEvalError;

    fn try_from(value: &RuntimeValue) -> Result<Self, Self::Error> {
        Self::project(value)
            .ok_or_else(|| RuntimeEvalError::ExpectedPureScalar(runtime_value_label(value)))
    }
}

impl From<RuntimePureScalar> for RuntimeValue {
    fn from(value: RuntimePureScalar) -> Self {
        match value {
            RuntimePureScalar::Bool(value) => Self::Bool(value),
            RuntimePureScalar::I8(value) => Self::i8(value),
            RuntimePureScalar::I16(value) => Self::i16(value),
            RuntimePureScalar::I32(value) => Self::i32(value),
            RuntimePureScalar::I64(value) => Self::i64(value),
            RuntimePureScalar::I128(value) => Self::i128(value),
            RuntimePureScalar::ISize(value) => Self::isize(value),
            RuntimePureScalar::U8(value) => Self::u8(value),
            RuntimePureScalar::U16(value) => Self::u16(value),
            RuntimePureScalar::U32(value) => Self::u32(value),
            RuntimePureScalar::U64(value) => Self::u64(value),
            RuntimePureScalar::U128(value) => Self::u128(value),
            RuntimePureScalar::USize(value) => Self::usize(value),
            RuntimePureScalar::F16(value) => Self::F16(value),
            RuntimePureScalar::BF16(value) => Self::BF16(value),
            RuntimePureScalar::F128(value) => Self::F128(value),
            RuntimePureScalar::F32(value) => Self::F32(value),
            RuntimePureScalar::F64(value) => Self::F64(value),
        }
    }
}

impl From<RuntimeInt> for RuntimePureScalar {
    fn from(value: RuntimeInt) -> Self {
        match value {
            RuntimeInt::I8(value) => Self::I8(value),
            RuntimeInt::I16(value) => Self::I16(value),
            RuntimeInt::I32(value) => Self::I32(value),
            RuntimeInt::I64(value) => Self::I64(value),
            RuntimeInt::I128(value) => Self::I128(value),
            RuntimeInt::ISize(value) => Self::ISize(value),
        }
    }
}

impl From<RuntimeUInt> for RuntimePureScalar {
    fn from(value: RuntimeUInt) -> Self {
        match value {
            RuntimeUInt::U8(value) => Self::U8(value),
            RuntimeUInt::U16(value) => Self::U16(value),
            RuntimeUInt::U32(value) => Self::U32(value),
            RuntimeUInt::U64(value) => Self::U64(value),
            RuntimeUInt::U128(value) => Self::U128(value),
            RuntimeUInt::USize(value) => Self::USize(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{BF16, F16, F128, evaluate_binary, evaluate_unary};
    use RuntimePureScalar as Scalar;

    #[test]
    fn scalar_projection_declines_composites_without_misreporting_an_integer_requirement() {
        let composite = RuntimeValue::Tuple(vec![RuntimeValue::Bool(true)]);
        assert!(Scalar::project(&composite).is_none());
        assert!(matches!(
            Scalar::try_from(&composite),
            Err(RuntimeEvalError::ExpectedPureScalar(_))
        ));
        for scalar in [
            Scalar::Bool(false),
            Scalar::I128(i128::MIN),
            Scalar::U128(u128::MAX),
            Scalar::ISize(i64::MIN),
            Scalar::USize(u64::MAX),
            Scalar::F16(F16::ONE),
            Scalar::BF16(BF16::ONE),
            Scalar::F128(F128::ONE),
            Scalar::F32(f32::MIN_POSITIVE),
            Scalar::F64(f64::MAX),
        ] {
            assert_eq!(
                Scalar::try_from(&RuntimeValue::from(scalar)).unwrap(),
                scalar
            );
        }
    }

    #[test]
    fn unsupported_operations_preserve_operator_identity_in_both_evaluators() {
        for (op, value) in [
            (RuntimeUnaryOp::Neg, Scalar::U128(1)),
            (RuntimeUnaryOp::Not, Scalar::F16(F16::ONE)),
        ] {
            for result in [
                value.apply_unary(op).map(RuntimeValue::from),
                evaluate_unary(op, value.into()),
            ] {
                assert!(
                    matches!(result, Err(RuntimeEvalError::UnsupportedUnary { op: cause, .. }) if cause == op)
                );
            }
        }
        for (lhs, op, rhs) in [
            (Scalar::I64(2), RuntimeBinaryOp::Add, Scalar::ISize(3)),
            (Scalar::USize(2), RuntimeBinaryOp::Lt, Scalar::U64(3)),
            (
                Scalar::F16(F16::ONE),
                RuntimeBinaryOp::Div,
                Scalar::BF16(BF16::ONE),
            ),
            (
                Scalar::Bool(true),
                RuntimeBinaryOp::And,
                Scalar::F128(F128::ZERO),
            ),
            (Scalar::F32(1.0), RuntimeBinaryOp::Or, Scalar::F32(2.0)),
        ] {
            for result in [
                lhs.apply_binary(op, rhs).map(RuntimeValue::from),
                evaluate_binary(lhs.into(), op, rhs.into()),
            ] {
                assert!(
                    matches!(result, Err(RuntimeEvalError::UnsupportedBinary { op: cause, .. }) if cause == op)
                );
            }
        }
    }

    #[test]
    fn unordered_numeric_comparisons_agree_in_both_evaluators() {
        use RuntimeBinaryOp::{Eq, Ge, Gt, Le, Lt, Ne};
        for value in [
            Scalar::F16(F16::NAN),
            Scalar::BF16(BF16::NAN),
            Scalar::F128(F128::NAN),
            Scalar::F32(f32::NAN),
            Scalar::F64(f64::NAN),
        ] {
            for op in [Eq, Ne, Lt, Le, Gt, Ge] {
                let expected = RuntimeValue::Bool(op == Ne);
                assert_eq!(
                    value.apply_binary(op, value).map(RuntimeValue::from),
                    Ok(expected)
                );
                assert_eq!(
                    evaluate_binary(value.into(), op, value.into()),
                    Ok(RuntimeValue::Bool(op == Ne))
                );
            }
        }
    }
}
