//! The owning value boundary between live dense storage and its checked bit image.

use super::{BF16, DenseSeq, F16, F128, FloatBits, RuntimeValue};
use crate::math::{
    DenseMatrixBF16, DenseMatrixF16, DenseMatrixF32, DenseMatrixF64, DenseMatrixF128,
    DenseTensorBF16, DenseTensorF16, DenseTensorF32, DenseTensorF64, DenseTensorF128, FloatFormat,
    MatrixShape, RuntimeDenseNumericElements as Elements, RuntimeDenseNumericPayload,
    RuntimeDenseNumericPayloadError, RuntimeDenseNumericType as Dense, RuntimeMathError,
    TensorShape,
};

/// Live dense storage. Each variant carries a checked container whose
/// dimensions and element width cannot drift apart.
#[derive(Clone, Debug, serde::Deserialize, PartialEq, serde::Serialize)]
pub enum RuntimeDenseNumericValue {
    MatrixF16(DenseMatrixF16),
    MatrixBF16(DenseMatrixBF16),
    MatrixF128(DenseMatrixF128),
    MatrixF32(DenseMatrixF32),
    MatrixF64(DenseMatrixF64),
    TensorF16(DenseTensorF16),
    TensorBF16(DenseTensorBF16),
    TensorF128(DenseTensorF128),
    TensorF32(DenseTensorF32),
    TensorF64(DenseTensorF64),
}

#[derive(Clone, Copy, Debug)]
pub enum RuntimeFloatSlice<'a> {
    F16(&'a [F16]),
    BF16(&'a [BF16]),
    F128(&'a [F128]),
    F32(&'a [f32]),
    F64(&'a [f64]),
}

impl DenseSeq {
    /// Borrow homogeneous numeric storage without widening or copying.
    pub fn float_slice(&self) -> Option<RuntimeFloatSlice<'_>> {
        Some(match self {
            Self::F16(values) => RuntimeFloatSlice::F16(values.as_slice()),
            Self::BF16(values) => RuntimeFloatSlice::BF16(values.as_slice()),
            Self::F32(values) => RuntimeFloatSlice::F32(values.as_slice()),
            Self::F64(values) => RuntimeFloatSlice::F64(values.as_slice()),
            Self::F128(values) => RuntimeFloatSlice::F128(values.as_slice()),
            _ => return None,
        })
    }
}

impl RuntimeFloatSlice<'_> {
    pub const fn format(self) -> FloatFormat {
        match self {
            Self::F16(_) => FloatFormat::F16,
            Self::BF16(_) => FloatFormat::BF16,
            Self::F128(_) => FloatFormat::F128,
            Self::F32(_) => FloatFormat::F32,
            Self::F64(_) => FloatFormat::F64,
        }
    }

    pub const fn len(self) -> usize {
        match self {
            Self::F16(slice) => slice.len(),
            Self::BF16(slice) => slice.len(),
            Self::F128(slice) => slice.len(),
            Self::F32(slice) => slice.len(),
            Self::F64(slice) => slice.len(),
        }
    }

    pub const fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn first_non_finite(self) -> Option<(usize, FloatBits)> {
        macro_rules! locate {
            ($values:ident, $format:ident) => {
                $values.iter().enumerate().find_map(|(index, n)| {
                    (!n.is_finite()).then(|| (index, FloatBits::$format(n.to_bits())))
                })
            };
        }
        match self {
            Self::F16(values) => locate!(values, F16),
            Self::BF16(values) => locate!(values, BF16),
            Self::F32(values) => locate!(values, F32),
            Self::F64(values) => locate!(values, F64),
            Self::F128(values) => locate!(values, F128),
        }
    }

    fn to_bits(self) -> Elements {
        match self {
            Self::F16(slice) => Elements::F16(slice.iter().map(|n| n.to_bits()).collect()),
            Self::BF16(slice) => Elements::BF16(slice.iter().map(|n| n.to_bits()).collect()),
            Self::F128(slice) => Elements::F128(slice.iter().map(|n| n.to_bits()).collect()),
            Self::F32(slice) => Elements::F32(slice.iter().map(|n| n.to_bits()).collect()),
            Self::F64(slice) => Elements::F64(slice.iter().map(|n| n.to_bits()).collect()),
        }
    }
}

pub(super) enum Dimensions<'a> {
    Matrix([usize; 2]),
    Tensor(&'a [usize]),
}

impl Dimensions<'_> {
    pub(super) fn as_slice(&self) -> &[usize] {
        match self {
            Self::Matrix(pair) => pair,
            Self::Tensor(dims) => dims,
        }
    }
}

impl RuntimeDenseNumericValue {
    const fn parts(&self) -> (Dimensions<'_>, RuntimeFloatSlice<'_>) {
        use RuntimeFloatSlice as Slice;
        match self {
            Self::MatrixF16(v) => (
                Dimensions::Matrix([v.rows(), v.cols()]),
                Slice::F16(v.values()),
            ),
            Self::MatrixBF16(v) => (
                Dimensions::Matrix([v.rows(), v.cols()]),
                Slice::BF16(v.values()),
            ),
            Self::MatrixF128(v) => (
                Dimensions::Matrix([v.rows(), v.cols()]),
                Slice::F128(v.values()),
            ),
            Self::MatrixF32(v) => (
                Dimensions::Matrix([v.rows(), v.cols()]),
                Slice::F32(v.values()),
            ),
            Self::MatrixF64(v) => (
                Dimensions::Matrix([v.rows(), v.cols()]),
                Slice::F64(v.values()),
            ),
            Self::TensorF16(v) => (Dimensions::Tensor(v.shape().dims()), Slice::F16(v.values())),
            Self::TensorBF16(v) => (
                Dimensions::Tensor(v.shape().dims()),
                Slice::BF16(v.values()),
            ),
            Self::TensorF128(v) => (
                Dimensions::Tensor(v.shape().dims()),
                Slice::F128(v.values()),
            ),
            Self::TensorF32(v) => (Dimensions::Tensor(v.shape().dims()), Slice::F32(v.values())),
            Self::TensorF64(v) => (Dimensions::Tensor(v.shape().dims()), Slice::F64(v.values())),
        }
    }

    #[must_use]
    pub const fn ty(&self) -> Dense {
        let (shape, slice) = self.parts();
        match shape {
            Dimensions::Matrix(_) => Dense::Matrix(slice.format()),
            Dimensions::Tensor(_) => Dense::Tensor(slice.format()),
        }
    }

    #[must_use]
    pub const fn values(&self) -> RuntimeFloatSlice<'_> {
        self.parts().1
    }

    pub(super) fn dimensions(&self) -> Dimensions<'_> {
        self.parts().0
    }
}

impl TryFrom<&RuntimeDenseNumericValue> for RuntimeDenseNumericPayload {
    type Error = RuntimeDenseNumericPayloadError;

    fn try_from(value: &RuntimeDenseNumericValue) -> Result<Self, Self::Error> {
        let (shape, values) = value.parts();
        let dimensions = shape
            .as_slice()
            .iter()
            .map(|&dim| u64::try_from(dim).map_err(|_| Self::Error::DimensionOverflow))
            .collect::<Result<Vec<_>, _>>()?;
        Self::try_new(value.ty(), dimensions, values.to_bits())
    }
}

impl TryFrom<&RuntimeValue> for RuntimeDenseNumericPayload {
    type Error = RuntimeDenseNumericPayloadError;

    fn try_from(value: &RuntimeValue) -> Result<Self, Self::Error> {
        match value {
            RuntimeValue::DenseNumeric(value) => value.try_into(),
            _ => Err(Self::Error::NotDense),
        }
    }
}

impl TryFrom<&RuntimeDenseNumericPayload> for RuntimeValue {
    type Error = RuntimeMathError;

    fn try_from(payload: &RuntimeDenseNumericPayload) -> Result<Self, Self::Error> {
        let dimensions = payload
            .dimensions()
            .iter()
            .map(|dim| usize::try_from(*dim).map_err(|_| RuntimeMathError::ElementCountOverflow))
            .collect::<Result<Vec<_>, _>>()?;
        // Admit the platform shape before allocating its floating-point storage.
        match payload.ty() {
            Dense::Matrix(_) => MatrixShape::new(dimensions[0], dimensions[1])?
                .validate_element_count(payload.elements().len())?,
            Dense::Tensor(_) => TensorShape::new(dimensions.clone())?
                .validate_element_count(payload.elements().len())?,
        }
        match (payload.ty(), payload.elements()) {
            (Dense::Matrix(FloatFormat::F16), Elements::F16(bits)) => {
                DenseMatrixF16::new(dimensions[0], dimensions[1], storage(bits, F16::from_bits)?)
                    .map(Self::matrix_f16)
            }
            (Dense::Matrix(FloatFormat::BF16), Elements::BF16(bits)) => DenseMatrixBF16::new(
                dimensions[0],
                dimensions[1],
                storage(bits, BF16::from_bits)?,
            )
            .map(Self::matrix_bf16),
            (Dense::Matrix(FloatFormat::F128), Elements::F128(bits)) => DenseMatrixF128::new(
                dimensions[0],
                dimensions[1],
                storage(bits, F128::from_bits)?,
            )
            .map(Self::matrix_f128),
            (Dense::Matrix(FloatFormat::F32), Elements::F32(bits)) => {
                DenseMatrixF32::new(dimensions[0], dimensions[1], storage(bits, f32::from_bits)?)
                    .map(Self::matrix_f32)
            }
            (Dense::Matrix(FloatFormat::F64), Elements::F64(bits)) => {
                DenseMatrixF64::new(dimensions[0], dimensions[1], storage(bits, f64::from_bits)?)
                    .map(Self::matrix_f64)
            }
            (Dense::Tensor(FloatFormat::F16), Elements::F16(bits)) => {
                DenseTensorF16::new(dimensions, storage(bits, F16::from_bits)?)
                    .map(Self::tensor_f16)
            }
            (Dense::Tensor(FloatFormat::BF16), Elements::BF16(bits)) => {
                DenseTensorBF16::new(dimensions, storage(bits, BF16::from_bits)?)
                    .map(Self::tensor_bf16)
            }
            (Dense::Tensor(FloatFormat::F128), Elements::F128(bits)) => {
                DenseTensorF128::new(dimensions, storage(bits, F128::from_bits)?)
                    .map(Self::tensor_f128)
            }
            (Dense::Tensor(FloatFormat::F32), Elements::F32(bits)) => {
                DenseTensorF32::new(dimensions, storage(bits, f32::from_bits)?)
                    .map(Self::tensor_f32)
            }
            (Dense::Tensor(FloatFormat::F64), Elements::F64(bits)) => {
                DenseTensorF64::new(dimensions, storage(bits, f64::from_bits)?)
                    .map(Self::tensor_f64)
            }
            _ => unreachable!("checked dense payload retains its scalar width"),
        }
    }
}

fn storage<Bits: Copy, Scalar>(
    bits: &[Bits],
    decode: fn(Bits) -> Scalar,
) -> Result<Vec<Scalar>, RuntimeMathError> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(bits.len())
        .map_err(|_| RuntimeMathError::AllocationFailed {
            elements: bits.len(),
        })?;
    values.extend(bits.iter().copied().map(decode));
    Ok(values)
}
