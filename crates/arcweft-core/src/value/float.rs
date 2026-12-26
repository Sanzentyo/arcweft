//! Native and AWBC share these operations. The elementary functions
//! on the two 16-bit formats use binary64 working precision. Fused
//! multiply-add and conversions round directly to the requested format.

use super::{RuntimeEvalError, RuntimeUInt, RuntimeValue as Value, runtime_value_label};
use arcweft_primitives::float::{
    BF16, F16, F128, FloatBits, FloatFormat, FloatOperand, StdFloatCallableId,
    StdFloatOperation as Op, mul_add_bf16, mul_add_f16, narrow_f64_to_f16,
};

impl Value {
    pub const fn float_bits(&self) -> Option<FloatBits> {
        Some(match self {
            Self::F16(value) => FloatBits::F16(value.to_bits()),
            Self::BF16(value) => FloatBits::BF16(value.to_bits()),
            Self::F32(value) => FloatBits::F32(value.to_bits()),
            Self::F64(value) => FloatBits::F64(value.to_bits()),
            Self::F128(value) => FloatBits::F128(value.to_bits()),
            _ => return None,
        })
    }
}

impl From<FloatBits> for Value {
    fn from(bits: FloatBits) -> Self {
        match bits {
            FloatBits::F16(raw) => Self::F16(F16::from_bits(raw)),
            FloatBits::BF16(raw) => Self::BF16(BF16::from_bits(raw)),
            FloatBits::F128(raw) => Self::F128(F128::from_bits(raw)),
            FloatBits::F32(raw) => Self::F32(f32::from_bits(raw)),
            FloatBits::F64(raw) => Self::F64(f64::from_bits(raw)),
        }
    }
}

pub(super) fn evaluate(id: StdFloatCallableId, args: &[Value]) -> Result<Value, RuntimeEvalError> {
    let bad = || RuntimeEvalError::UnsupportedPure {
        name: id.as_label().to_owned(),
        reason: format!(
            "expected {:?}, got ({})",
            id.signature(),
            args.iter()
                .map(runtime_value_label)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let signature = id.signature();
    if args.len() != usize::from(signature.arity) {
        return Err(bad());
    }
    let width = id.format();
    if id.operation() == Op::FromBits {
        return match (width, args) {
            (FloatFormat::F16, [Value::UInt(RuntimeUInt::U16(bits))]) => {
                Ok(FloatBits::F16(*bits).into())
            }
            (FloatFormat::BF16, [Value::UInt(RuntimeUInt::U16(bits))]) => {
                Ok(FloatBits::BF16(*bits).into())
            }
            (FloatFormat::F128, [Value::UInt(RuntimeUInt::U128(bits))]) => {
                Ok(FloatBits::F128(*bits).into())
            }
            (FloatFormat::F32, [Value::UInt(RuntimeUInt::U32(bits))]) => {
                Ok(FloatBits::F32(*bits).into())
            }
            (FloatFormat::F64, [Value::UInt(RuntimeUInt::U64(bits))]) => {
                Ok(FloatBits::F64(*bits).into())
            }
            _ => Err(bad()),
        };
    }

    // Keep the source precision for binary32 and binary64 math, including
    // their fused multiply-add, and share one operation inventory.
    macro_rules! apply {
        ($variant:ident,$widen:expr,$pack:expr,$fma:expr,$bits:ident) => {{
            let load = |index: usize| match args.get(index) {
                Some(Value::$variant(value)) => Ok(*value),
                _ => Err(bad()),
            };
            let source = load(0)?;
            let x = ($widen)(source);
            let value = match id.operation() {
                Op::Abs => x.abs(),
                Op::Floor => x.floor(),
                Op::Ceil => x.ceil(),
                Op::Round => x.round(),
                Op::Trunc => x.trunc(),
                Op::Fract => x.fract(),
                Op::Sqrt => x.sqrt(),
                Op::Sin => x.sin(),
                Op::Cos => x.cos(),
                Op::Tan => x.tan(),
                Op::Exp => x.exp(),
                Op::Exp2 => x.exp2(),
                Op::Ln => x.ln(),
                Op::Log2 => x.log2(),
                Op::Log10 => x.log10(),
                Op::Powf => x.powf(($widen)(load(1)?)),
                Op::Atan2 => x.atan2(($widen)(load(1)?)),
                Op::MulAdd => return Ok(Value::$variant(($fma)(source, load(1)?, load(2)?))),
                Op::IsNan => return Ok(Value::Bool(source.is_nan())),
                Op::IsInfinite => return Ok(Value::Bool(source.is_infinite())),
                Op::IsFinite => return Ok(Value::Bool(source.is_finite())),
                Op::IsSignPositive => return Ok(Value::Bool(source.is_sign_positive())),
                Op::IsSignNegative => return Ok(Value::Bool(source.is_sign_negative())),
                Op::ToBits => return Ok(Value::$bits(source.to_bits())),
                Op::FromBits => return Err(bad()),
                Op::ToF16 | Op::ToBF16 | Op::ToF32 | Op::ToF64 | Op::ToF128 => {
                    let FloatOperand::Number(target) = signature.output else {
                        return Err(bad());
                    };
                    return args[0]
                        .float_bits()
                        .map(|bits| bits.converted(target).into())
                        .ok_or_else(bad);
                }
            };
            Ok(Value::$variant(($pack)(value)))
        }};
    }
    match width {
        FloatFormat::F16 => apply!(F16, F16::to_f64, narrow_f64_to_f16, mul_add_f16, u16),
        FloatFormat::BF16 => apply!(
            BF16,
            BF16::to_f64,
            |value: f64| F128::from(value).to_bf16(),
            mul_add_bf16,
            u16
        ),
        FloatFormat::F128 => apply!(
            F128,
            std::convert::identity,
            std::convert::identity,
            F128::mul_add,
            u128
        ),
        FloatFormat::F32 => apply!(
            F32,
            std::convert::identity,
            std::convert::identity,
            f32::mul_add,
            u32
        ),
        FloatFormat::F64 => apply!(
            F64,
            std::convert::identity,
            std::convert::identity,
            f64::mul_add,
            u64
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::RuntimeIntrinsic;

    #[test]
    fn float_catalog_round_trips_labels_tags_and_width_exact_arguments() {
        for width in FloatFormat::ALL {
            for &operation in Op::ALL {
                let Some(id) = StdFloatCallableId::new(width, operation) else {
                    continue;
                };
                let intrinsic = RuntimeIntrinsic::StdFloat(id);
                assert_eq!(
                    RuntimeIntrinsic::from_label(intrinsic.as_label()),
                    Some(intrinsic)
                );
                assert_eq!(
                    RuntimeIntrinsic::from_source_tag(intrinsic.semantic_tag()),
                    Some(intrinsic)
                );
                let input = match (width, operation) {
                    (FloatFormat::F16, Op::FromBits) => Value::u16(F16::ONE.to_bits()),
                    (FloatFormat::BF16, Op::FromBits) => Value::u16(BF16::ONE.to_bits()),
                    (FloatFormat::F128, Op::FromBits) => Value::u128(F128::ONE.to_bits()),
                    (FloatFormat::F32, Op::FromBits) => Value::u32(1.0_f32.to_bits()),
                    (FloatFormat::F64, Op::FromBits) => Value::u64(1.0_f64.to_bits()),
                    (FloatFormat::F16, _) => Value::F16(F16::ONE),
                    (FloatFormat::BF16, _) => Value::BF16(BF16::ONE),
                    (FloatFormat::F128, _) => Value::F128(F128::ONE),
                    (FloatFormat::F32, _) => Value::F32(1.0),
                    (FloatFormat::F64, _) => Value::F64(1.0),
                };
                let args = vec![input; usize::from(id.signature().arity)];
                assert!(evaluate(id, &args).is_ok(), "{id:?}");
                assert!(evaluate(id, &[]).is_err());
                assert!(evaluate(id, &[Value::Bool(true)]).is_err());
            }
        }
    }
    #[test]
    fn every_half_bit_pattern_survives_a_bit_cast_including_nan_payloads() {
        for format in [FloatFormat::F16, FloatFormat::BF16] {
            let decode = StdFloatCallableId::new(format, Op::FromBits).unwrap();
            let encode = StdFloatCallableId::new(format, Op::ToBits).unwrap();
            for bits in 0..=u16::MAX {
                let number = evaluate(decode, &[Value::u16(bits)]).unwrap();
                assert_eq!(evaluate(encode, &[number]).unwrap(), Value::u16(bits));
            }
            assert!(evaluate(decode, &[Value::u32(0)]).is_err());
        }
        let decode = StdFloatCallableId::new(FloatFormat::F128, Op::FromBits).unwrap();
        let encode = StdFloatCallableId::new(FloatFormat::F128, Op::ToBits).unwrap();
        for bits in [
            0,
            1,
            1 << 127,
            0x7fff_0000_0000_0000_0000_0000_0000_00ff,
            u128::MAX,
        ] {
            let number = evaluate(decode, &[Value::u128(bits)]).unwrap();
            assert_eq!(evaluate(encode, &[number]).unwrap(), Value::u128(bits));
        }
    }
}
