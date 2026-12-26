//! Closed scalar format and container roles for dense numeric values.

use serde::{Deserialize, Serialize};

pub use arcweft_primitives::float::FloatFormat;

/// One complete source and runtime type. Shapes belong to the actual value.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum RuntimeDenseNumericType {
    Matrix(FloatFormat),
    Tensor(FloatFormat),
}

impl RuntimeDenseNumericType {
    pub const ALL: [Self; 2 * FloatFormat::ALL.len()] = [
        Self::Matrix(FloatFormat::F16),
        Self::Matrix(FloatFormat::BF16),
        Self::Matrix(FloatFormat::F128),
        Self::Matrix(FloatFormat::F32),
        Self::Matrix(FloatFormat::F64),
        Self::Tensor(FloatFormat::F16),
        Self::Tensor(FloatFormat::BF16),
        Self::Tensor(FloatFormat::F128),
        Self::Tensor(FloatFormat::F32),
        Self::Tensor(FloatFormat::F64),
    ];
    pub const fn scalar_format(self) -> FloatFormat {
        match self {
            Self::Matrix(format) | Self::Tensor(format) => format,
        }
    }

    pub const fn accepts_rank(self, rank: usize) -> bool {
        match self {
            Self::Matrix(_) => rank == 2,
            Self::Tensor(_) => rank > 0,
        }
    }

    pub const fn source_label(self) -> &'static str {
        match self {
            Self::Matrix(FloatFormat::F16) => "MatrixF16",
            Self::Matrix(FloatFormat::BF16) => "MatrixBF16",
            Self::Matrix(FloatFormat::F128) => "MatrixF128",
            Self::Matrix(FloatFormat::F32) => "MatrixF32",
            Self::Matrix(FloatFormat::F64) => "MatrixF64",
            Self::Tensor(FloatFormat::F16) => "TensorF16",
            Self::Tensor(FloatFormat::BF16) => "TensorBF16",
            Self::Tensor(FloatFormat::F128) => "TensorF128",
            Self::Tensor(FloatFormat::F32) => "TensorF32",
            Self::Tensor(FloatFormat::F64) => "TensorF64",
        }
    }

    pub fn from_source_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|ty| ty.source_label() == label)
    }

    /// Canonical ordered container and scalar roles in semantic transcripts.
    pub const fn semantic_parts(self) -> [u8; 2] {
        let (container, format) = match self {
            Self::Matrix(format) => (0, format),
            Self::Tensor(format) => (1, format),
        };
        [container, format.semantic_tag()]
    }

    pub const fn from_semantic_parts(parts: [u8; 2]) -> Option<Self> {
        let Some(format) = FloatFormat::from_semantic_tag(parts[1]) else {
            return None;
        };
        match parts[0] {
            0 => Some(Self::Matrix(format)),
            1 => Some(Self::Tensor(format)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_roles_labels_and_rank_are_one_complete_contract() {
        let mut labels = std::collections::BTreeSet::new();
        let mut roles = std::collections::BTreeSet::new();
        for ty in RuntimeDenseNumericType::ALL {
            assert!(labels.insert(ty.source_label()));
            assert!(roles.insert(ty.semantic_parts()));
            assert_eq!(
                RuntimeDenseNumericType::from_source_label(ty.source_label()),
                Some(ty)
            );
            assert_eq!(
                RuntimeDenseNumericType::from_semantic_parts(ty.semantic_parts()),
                Some(ty)
            );
            assert!(!ty.accepts_rank(0));
            assert!(ty.accepts_rank(2));
            assert_eq!(
                ty.accepts_rank(1),
                matches!(ty, RuntimeDenseNumericType::Tensor(_))
            );
        }
        assert_eq!(RuntimeDenseNumericType::from_semantic_parts([2, 0]), None);
        assert_eq!(RuntimeDenseNumericType::from_semantic_parts([0, 5]), None);
        assert_eq!(
            RuntimeDenseNumericType::from_source_label("TensorF80"),
            None
        );
    }
}
