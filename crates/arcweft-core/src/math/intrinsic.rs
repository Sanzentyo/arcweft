//! Format-preserving matrix and tensor intrinsics. The operand type also
//! describes the result. Shape compatibility is checked by the containers.
use super::{
    DenseMatrixBF16, DenseMatrixF16, DenseMatrixF32, DenseMatrixF64, DenseMatrixF128,
    DenseTensorBF16, DenseTensorF16, DenseTensorF32, DenseTensorF64, DenseTensorF128, FloatFormat,
    RuntimeDenseNumericType as Dense,
};
use crate::value::{RuntimeDenseNumericValue as Storage, RuntimeEvalError, RuntimeValue};

#[derive(
    Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Serialize, serde::Deserialize,
)]
pub enum MathCallableId {
    MatMul(FloatFormat),
    MatrixAdd(FloatFormat),
    TensorAdd(FloatFormat),
}

impl MathCallableId {
    pub fn from_member(member: &str) -> Option<Self> {
        let (operation, width) = member.rsplit_once('_')?;
        let width = FloatFormat::parse(width)?;
        match operation {
            "matmul" => Some(Self::MatMul(width)),
            "matrix_add" => Some(Self::MatrixAdd(width)),
            "tensor_add" => Some(Self::TensorAdd(width)),
            _ => None,
        }
    }

    pub const fn ty(self) -> Dense {
        match self {
            Self::MatMul(width) | Self::MatrixAdd(width) => Dense::Matrix(width),
            Self::TensorAdd(width) => Dense::Tensor(width),
        }
    }

    pub const fn semantic_tag(self) -> u8 {
        match self {
            Self::MatMul(width) => width.semantic_tag(),
            Self::MatrixAdd(width) => 8 | width.semantic_tag(),
            Self::TensorAdd(width) => 16 | width.semantic_tag(),
        }
    }

    pub(crate) const fn from_semantic_tag(tag: u8) -> Option<Self> {
        let Some(width) = FloatFormat::from_semantic_tag(tag & 7) else {
            return None;
        };
        match tag >> 3 {
            0 => Some(Self::MatMul(width)),
            1 => Some(Self::MatrixAdd(width)),
            2 => Some(Self::TensorAdd(width)),
            _ => None,
        }
    }

    fn error(self, reason: impl Into<String>) -> RuntimeEvalError {
        RuntimeEvalError::UnsupportedPure {
            name: self.as_label().to_owned(),
            reason: reason.into(),
        }
    }
}

macro_rules! scalar_method {
    ($name:ident, $ty:ty, $method:ident, $id:expr) => {
        fn $name(&mut self, lhs: &$ty, rhs: &$ty) -> Result<$ty, RuntimeEvalError> {
            let result = lhs.$method(rhs);
            self.record_scalar_math(
                std::mem::size_of_val(lhs.values())
                    .saturating_add(std::mem::size_of_val(rhs.values())),
                result
                    .as_ref()
                    .map_or(0, |v| std::mem::size_of_val(v.values())),
            );
            result.map_err(|error| $id.error(error.to_string()))
        }
    };
}

// The same width table binds physical storage to backend method signatures.
// A backend overrides only the kernels it can accelerate.
macro_rules! math_widths {
    ($($width:ident, $suffix:literal,
       $matrix:ident($matrix_ty:ty), $tensor:ident($tensor_ty:ty),
       $product:ident, $matrix_add:ident, $tensor_add:ident;)+) => {
        pub trait RuntimeMathCallBackend {
            fn record_scalar_math(&mut self, _inputs: usize, _result: usize) {}
            $(
                scalar_method!($product, $matrix_ty, matmul_scalar, MathCallableId::MatMul(FloatFormat::$width));
                scalar_method!($matrix_add, $matrix_ty, add_scalar, MathCallableId::MatrixAdd(FloatFormat::$width));
                scalar_method!($tensor_add, $tensor_ty, add_scalar, MathCallableId::TensorAdd(FloatFormat::$width));
            )+
        }

        impl MathCallableId {
            pub const fn as_label(self) -> &'static str {
                match self {
                    $(
                        Self::MatMul(FloatFormat::$width) => concat!("math.matmul_", $suffix),
                        Self::MatrixAdd(FloatFormat::$width) => concat!("math.matrix_add_", $suffix),
                        Self::TensorAdd(FloatFormat::$width) => concat!("math.tensor_add_", $suffix),
                    )+
                }
            }

            pub(crate) fn evaluate(
                self,
                args: &[RuntimeValue],
                backend: &mut impl RuntimeMathCallBackend,
            ) -> Result<RuntimeValue, RuntimeEvalError> {
                let [RuntimeValue::DenseNumeric(left), RuntimeValue::DenseNumeric(right)] = args else {
                    return Err(self.error("expected two dense operands"));
                };
                let result = match (self, left, right) {
                    $(
                        (Self::MatMul(FloatFormat::$width), Storage::$matrix(a), Storage::$matrix(b)) =>
                            Storage::$matrix(backend.$product(a, b)?),
                        (Self::MatrixAdd(FloatFormat::$width), Storage::$matrix(a), Storage::$matrix(b)) =>
                            Storage::$matrix(backend.$matrix_add(a, b)?),
                        (Self::TensorAdd(FloatFormat::$width), Storage::$tensor(a), Storage::$tensor(b)) =>
                            Storage::$tensor(backend.$tensor_add(a, b)?),
                    )+
                    _ => return Err(self.error(format!("expected two {} operands", self.ty().source_label()))),
                };
                Ok(RuntimeValue::DenseNumeric(result))
            }
        }
    }
}

math_widths! {
    F16, "f16", MatrixF16(DenseMatrixF16), TensorF16(DenseTensorF16),
        call_math_matmul_f16, call_math_matrix_add_f16, call_math_tensor_add_f16;
    BF16, "bf16", MatrixBF16(DenseMatrixBF16), TensorBF16(DenseTensorBF16),
        call_math_matmul_bf16, call_math_matrix_add_bf16, call_math_tensor_add_bf16;
    F128, "f128", MatrixF128(DenseMatrixF128), TensorF128(DenseTensorF128),
        call_math_matmul_f128, call_math_matrix_add_f128, call_math_tensor_add_f128;
    F32, "f32", MatrixF32(DenseMatrixF32), TensorF32(DenseTensorF32),
        call_math_matmul_f32, call_math_matrix_add_f32, call_math_tensor_add_f32;
    F64, "f64", MatrixF64(DenseMatrixF64), TensorF64(DenseTensorF64),
        call_math_matmul_f64, call_math_matrix_add_f64, call_math_tensor_add_f64;
}

pub(crate) struct ScalarMath;
impl RuntimeMathCallBackend for ScalarMath {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{F16, RuntimeIntrinsic};

    #[test]
    fn dense_math_identities_round_trip_without_aliases() {
        let mut tags = std::collections::BTreeSet::new();
        for width in FloatFormat::ALL {
            for id in [
                MathCallableId::MatMul(width),
                MathCallableId::MatrixAdd(width),
                MathCallableId::TensorAdd(width),
            ] {
                let intrinsic = RuntimeIntrinsic::Math(id);
                assert_eq!(RuntimeIntrinsic::from_label(id.as_label()), Some(intrinsic));
                assert_eq!(id.ty().scalar_format(), width);
                assert!(tags.insert(intrinsic.semantic_tag()));
                assert_eq!(
                    RuntimeIntrinsic::from_source_tag(intrinsic.semantic_tag()),
                    Some(intrinsic)
                );
            }
        }
        assert_eq!(tags.len(), 3 * FloatFormat::ALL.len());
        for tag in [5, 7, 13, 15, 21, 23, 24, 255] {
            assert_eq!(MathCallableId::from_semantic_tag(tag), None);
        }
    }

    #[test]
    fn binary16_math_preserves_storage_and_rejects_mixed_operands() {
        let v = F16::from_f32_const;
        let a = RuntimeValue::matrix_f16(DenseMatrixF16::new(1, 2, vec![v(2.0), v(3.0)]).unwrap());
        let b = RuntimeValue::matrix_f16(DenseMatrixF16::new(2, 1, vec![v(4.0), v(5.0)]).unwrap());
        let t =
            RuntimeValue::tensor_f16(DenseTensorF16::new(vec![2], vec![v(0.5), v(1.5)]).unwrap());
        let mul = MathCallableId::MatMul(FloatFormat::F16);
        let add = MathCallableId::MatrixAdd(FloatFormat::F16);
        assert_eq!(
            mul.evaluate(&[a.clone(), b.clone()], &mut ScalarMath)
                .unwrap(),
            RuntimeValue::matrix_f16(DenseMatrixF16::new(1, 1, vec![v(23.0)]).unwrap())
        );
        assert_eq!(
            add.evaluate(&[a.clone(), a.clone()], &mut ScalarMath)
                .unwrap(),
            RuntimeValue::matrix_f16(DenseMatrixF16::new(1, 2, vec![v(4.0), v(6.0)]).unwrap())
        );
        assert_eq!(
            MathCallableId::TensorAdd(FloatFormat::F16)
                .evaluate(&[t.clone(), t.clone()], &mut ScalarMath)
                .unwrap(),
            RuntimeValue::tensor_f16(DenseTensorF16::new(vec![2], vec![v(1.0), v(3.0)]).unwrap())
        );
        assert!(add.evaluate(&[a.clone(), t], &mut ScalarMath).is_err());
        assert!(add.evaluate(&[a.clone(), b], &mut ScalarMath).is_err());
        let other = RuntimeValue::matrix_f32(DenseMatrixF32::new(1, 2, vec![2.0, 3.0]).unwrap());
        assert!(add.evaluate(&[a, other], &mut ScalarMath).is_err());
    }
}
