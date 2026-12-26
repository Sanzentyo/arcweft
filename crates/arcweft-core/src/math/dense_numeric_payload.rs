//! Checked portable dense images shared by AWBC constants and value snapshots.

use crate::math::{FloatFormat, RuntimeDenseNumericType};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeDenseNumericElements {
    F16(Vec<u16>),
    BF16(Vec<u16>),
    F128(#[serde(with = "crate::value::float_storage_serde::quad_bits::elements")] Vec<u128>),
    F32(Vec<u32>),
    F64(Vec<u64>),
}

impl RuntimeDenseNumericElements {
    pub const fn scalar_format(&self) -> FloatFormat {
        match self {
            Self::F16(_) => FloatFormat::F16,
            Self::BF16(_) => FloatFormat::BF16,
            Self::F128(_) => FloatFormat::F128,
            Self::F32(_) => FloatFormat::F32,
            Self::F64(_) => FloatFormat::F64,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::F16(values) | Self::BF16(values) => values.len(),
            Self::F128(values) => values.len(),
            Self::F32(values) => values.len(),
            Self::F64(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An immutable admitted shape/storage image; no matrix is erased to a tensor.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "DenseNumericPayloadWire")]
pub struct RuntimeDenseNumericPayload {
    ty: RuntimeDenseNumericType,
    dimensions: Vec<u64>,
    elements: RuntimeDenseNumericElements,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum RuntimeDenseNumericPayloadError {
    #[error("runtime value is not dense numeric storage")]
    NotDense,
    #[error("dense dimension exceeds the portable u64 image")]
    DimensionOverflow,
    #[error("dense payload scalar width {actual:?} does not match {expected:?}")]
    ScalarWidth {
        expected: FloatFormat,
        actual: FloatFormat,
    },
    #[error("dense payload {ty:?} does not admit rank {rank}")]
    Rank {
        ty: RuntimeDenseNumericType,
        rank: usize,
    },
    #[error("dense payload element count exceeds u64")]
    ElementCountOverflow,
    #[error("dense payload expected {expected} elements, found {actual}")]
    ElementCount { expected: u64, actual: u64 },
}

impl RuntimeDenseNumericPayload {
    pub fn try_new(
        ty: RuntimeDenseNumericType,
        dimensions: Vec<u64>,
        elements: RuntimeDenseNumericElements,
    ) -> Result<Self, RuntimeDenseNumericPayloadError> {
        if ty.scalar_format() != elements.scalar_format() {
            return Err(RuntimeDenseNumericPayloadError::ScalarWidth {
                expected: ty.scalar_format(),
                actual: elements.scalar_format(),
            });
        }
        Self::validate_shape(ty, &dimensions, elements.len())?;
        Ok(Self {
            ty,
            dimensions,
            elements,
        })
    }

    pub(crate) fn validate_shape(
        ty: RuntimeDenseNumericType,
        dimensions: &[u64],
        element_count: usize,
    ) -> Result<(), RuntimeDenseNumericPayloadError> {
        Self::validate_shape_values(ty, dimensions.iter().copied(), element_count)
    }

    /// The same shape rule over retained dimensions or a borrowed source frame.
    /// Source admission need not first allocate a dimensions Vec to validate it.
    pub(crate) fn validate_shape_values(
        ty: RuntimeDenseNumericType,
        dimensions: impl ExactSizeIterator<Item = u64> + Clone,
        element_count: usize,
    ) -> Result<(), RuntimeDenseNumericPayloadError> {
        let rank = dimensions.len();
        if !ty.accepts_rank(rank) {
            return Err(RuntimeDenseNumericPayloadError::Rank { ty, rank });
        }
        let expected = if dimensions.clone().any(|dimension| dimension == 0) {
            0
        } else {
            dimensions
                .clone()
                .try_fold(1_u64, u64::checked_mul)
                .ok_or(RuntimeDenseNumericPayloadError::ElementCountOverflow)?
        };
        let actual = u64::try_from(element_count)
            .map_err(|_| RuntimeDenseNumericPayloadError::ElementCountOverflow)?;
        if expected != actual {
            return Err(RuntimeDenseNumericPayloadError::ElementCount { expected, actual });
        }
        Ok(())
    }

    pub const fn ty(&self) -> RuntimeDenseNumericType {
        self.ty
    }
    pub fn dimensions(&self) -> &[u64] {
        &self.dimensions
    }
    pub const fn elements(&self) -> &RuntimeDenseNumericElements {
        &self.elements
    }
}

#[derive(Deserialize)]
#[serde(rename = "RuntimeDenseNumericPayload", deny_unknown_fields)]
struct DenseNumericPayloadWire {
    ty: RuntimeDenseNumericType,
    dimensions: Vec<u64>,
    elements: RuntimeDenseNumericElements,
}

impl TryFrom<DenseNumericPayloadWire> for RuntimeDenseNumericPayload {
    type Error = RuntimeDenseNumericPayloadError;

    fn try_from(wire: DenseNumericPayloadWire) -> Result<Self, Self::Error> {
        Self::try_new(wire.ty, wire.dimensions, wire.elements)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_constant_admission_retains_rank_width_and_storage() {
        let matrix = RuntimeDenseNumericType::Matrix(FloatFormat::F32);
        let tensor = RuntimeDenseNumericType::Tensor(FloatFormat::F64);
        assert!(
            RuntimeDenseNumericPayload::try_new(
                matrix,
                vec![1],
                RuntimeDenseNumericElements::F32(vec![0])
            )
            .is_err()
        );
        assert!(
            RuntimeDenseNumericPayload::try_new(
                matrix,
                vec![1, 1],
                RuntimeDenseNumericElements::F64(vec![0])
            )
            .is_err()
        );
        assert!(
            RuntimeDenseNumericPayload::try_new(
                matrix,
                vec![1, 2],
                RuntimeDenseNumericElements::F32(vec![0])
            )
            .is_err()
        );
        assert!(
            RuntimeDenseNumericPayload::try_new(
                tensor,
                vec![],
                RuntimeDenseNumericElements::F64(vec![0])
            )
            .is_err()
        );
        assert!(
            RuntimeDenseNumericPayload::try_new(
                tensor,
                vec![u64::MAX, 2],
                RuntimeDenseNumericElements::F64(vec![])
            )
            .is_err()
        );
        assert!(
            RuntimeDenseNumericPayload::try_new(
                tensor,
                vec![u64::MAX, 2, 0],
                RuntimeDenseNumericElements::F64(vec![])
            )
            .is_ok()
        );
        let valid = RuntimeDenseNumericPayload::try_new(
            matrix,
            vec![1, 2],
            RuntimeDenseNumericElements::F32(vec![1, 2]),
        )
        .unwrap();
        let restored: RuntimeDenseNumericPayload =
            serde_json::from_value(serde_json::to_value(&valid).unwrap()).unwrap();
        assert_eq!(restored, valid);
        let mut invalid = serde_json::to_value(&valid).unwrap();
        invalid["dimensions"] = serde_json::json!([1, 3]);
        assert!(serde_json::from_value::<RuntimeDenseNumericPayload>(invalid).is_err());
    }
}
