//! Borrowed numeric headers and scalar storage for live and inert admission.

use crate::{
    entry::RuntimeSchemaError,
    math::{RuntimeDenseNumericElements, RuntimeDenseNumericPayload, RuntimeDenseNumericType},
    value::{RuntimeDenseNumericValue, RuntimeFloatSlice, RuntimeScalarView},
};

#[derive(Clone, Copy, Debug)]
enum NumericStorage<'a> {
    Live(&'a RuntimeDenseNumericValue),
    Snapshot(&'a RuntimeDenseNumericPayload),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RuntimeDenseNumericView<'a> {
    storage: NumericStorage<'a>,
}

impl<'a> RuntimeDenseNumericView<'a> {
    pub(super) const fn live(value: &'a RuntimeDenseNumericValue) -> Self {
        Self {
            storage: NumericStorage::Live(value),
        }
    }

    pub(in crate::value) const fn snapshot(value: &'a RuntimeDenseNumericPayload) -> Self {
        Self {
            storage: NumericStorage::Snapshot(value),
        }
    }

    pub(crate) fn ty(self) -> RuntimeDenseNumericType {
        match self.storage {
            NumericStorage::Live(value) => value.ty(),
            NumericStorage::Snapshot(value) => value.ty(),
        }
    }

    pub(in crate::value) const fn live_value(self) -> Option<&'a RuntimeDenseNumericValue> {
        match self.storage {
            NumericStorage::Live(value) => Some(value),
            NumericStorage::Snapshot(_) => None,
        }
    }

    pub(crate) fn rank(self) -> usize {
        match self.storage {
            NumericStorage::Live(value) => value.dimensions().as_slice().len(),
            NumericStorage::Snapshot(value) => value.dimensions().len(),
        }
    }

    pub(crate) fn dimension(self, index: usize) -> Result<usize, RuntimeSchemaError> {
        usize::try_from(self.dimension_u64(index)?).map_err(|_| RuntimeSchemaError::Encoding {
            message: "dense numeric dimension exceeds the selected target width".to_owned(),
        })
    }

    /// Borrows the fixed-width source header before any target-sized live
    /// materialization. Zero-element snapshots can retain very large dimensions.
    pub(in crate::value) fn dimension_u64(self, index: usize) -> Result<u64, RuntimeSchemaError> {
        let dimension = match self.storage {
            NumericStorage::Live(value) => value
                .dimensions()
                .as_slice()
                .get(index)
                .copied()
                .map(u64::try_from)
                .transpose(),
            NumericStorage::Snapshot(value) => Ok(value.dimensions().get(index).copied()),
        }
        .map_err(|_| RuntimeSchemaError::Encoding {
            message: "dense numeric dimension exceeds its fixed-width source domain".to_owned(),
        })?;
        dimension.ok_or_else(|| RuntimeSchemaError::Encoding {
            message: "dense numeric header is missing a dimension".to_owned(),
        })
    }

    pub(crate) fn len(self) -> usize {
        match self.storage {
            NumericStorage::Live(value) => value.values().len(),
            NumericStorage::Snapshot(value) => value.elements().len(),
        }
    }

    pub(crate) fn values(self) -> impl ExactSizeIterator<Item = RuntimeScalarView<'static>> {
        (0..self.len()).map(move |index| match self.storage {
            NumericStorage::Live(value) => match value.values() {
                RuntimeFloatSlice::F16(s) => RuntimeScalarView::F16(s[index]),
                RuntimeFloatSlice::BF16(s) => RuntimeScalarView::BF16(s[index]),
                RuntimeFloatSlice::F128(s) => RuntimeScalarView::F128(s[index]),
                RuntimeFloatSlice::F32(s) => RuntimeScalarView::F32(s[index]),
                RuntimeFloatSlice::F64(s) => RuntimeScalarView::F64(s[index]),
            },
            NumericStorage::Snapshot(value) => match value.elements() {
                RuntimeDenseNumericElements::F16(values) => {
                    RuntimeScalarView::F16(crate::value::F16::from_bits(values[index]))
                }
                RuntimeDenseNumericElements::BF16(values) => {
                    RuntimeScalarView::BF16(crate::value::BF16::from_bits(values[index]))
                }
                RuntimeDenseNumericElements::F128(values) => {
                    RuntimeScalarView::F128(crate::value::F128::from_bits(values[index]))
                }
                RuntimeDenseNumericElements::F32(values) => {
                    RuntimeScalarView::F32(f32::from_bits(values[index]))
                }
                RuntimeDenseNumericElements::F64(values) => {
                    RuntimeScalarView::F64(f64::from_bits(values[index]))
                }
            },
        })
    }
}
