//! Width-preserving primitive and numeric source fields.

use super::{Reader, RuntimeLiteralSourceError as Error, Writer};
use crate::math::{
    FloatFormat, RuntimeDenseNumericElements, RuntimeDenseNumericPayload, RuntimeDenseNumericType,
};
use crate::value::{
    RuntimeDenseNumericView, RuntimeInt, RuntimeRange, RuntimeRangeIterator, RuntimeScalarView,
    RuntimeSignedIntWidth, RuntimeUInt, RuntimeUnsignedIntWidth,
};

impl Writer<'_> {
    pub(super) fn signed(&mut self, value: RuntimeInt) -> Result<(), Error> {
        self.tag(value.width().semantic_tag())?;
        self.bytes(&value.as_i128().to_le_bytes())
    }

    pub(super) fn unsigned(&mut self, value: RuntimeUInt) -> Result<(), Error> {
        self.tag(value.width().semantic_tag())?;
        self.bytes(&value.as_u128().to_le_bytes())
    }

    pub(super) fn range(&mut self, value: &RuntimeRange) -> Result<(), Error> {
        if value.signed_width().is_none() && value.unsigned_width().is_none() {
            return Err(Error::Invalid {
                kind: "range bound widths",
                offset: self.length,
            });
        }
        match value {
            RuntimeRange::Int {
                start,
                end,
                inclusive,
            } => {
                self.tag(0)?;
                for value in [start, end] {
                    self.boolean(value.is_some())?;
                    if let Some(value) = value {
                        self.signed(*value)?;
                    }
                }
                self.boolean(*inclusive)
            }
            RuntimeRange::UInt {
                start,
                end,
                inclusive,
            } => {
                self.tag(1)?;
                for value in [start, end] {
                    self.boolean(value.is_some())?;
                    if let Some(value) = value {
                        self.unsigned(*value)?;
                    }
                }
                self.boolean(*inclusive)
            }
        }
    }

    pub(super) fn cursor(&mut self, value: &RuntimeRangeIterator) -> Result<(), Error> {
        if value.validated_end().is_none() {
            return Err(Error::Invalid {
                kind: "range iterator cursor",
                offset: self.length,
            });
        }
        match value {
            RuntimeRangeIterator::Int {
                width,
                current,
                end,
                inclusive,
                done,
            } => {
                self.tag(0)?;
                self.tag(width.semantic_tag())?;
                self.bytes(&current.to_le_bytes())?;
                self.bytes(&end.to_le_bytes())?;
                self.boolean(*inclusive)?;
                self.boolean(*done)
            }
            RuntimeRangeIterator::UInt {
                width,
                current,
                end,
                inclusive,
                done,
            } => {
                self.tag(1)?;
                self.tag(width.semantic_tag())?;
                self.bytes(&current.to_le_bytes())?;
                self.bytes(&end.to_le_bytes())?;
                self.boolean(*inclusive)?;
                self.boolean(*done)
            }
        }
    }

    pub(super) fn numeric(&mut self, value: RuntimeDenseNumericView<'_>) -> Result<(), Error> {
        self.bytes(&value.ty().semantic_parts())?;
        self.counts.array::<u64>(value.rank())?;
        self.count(value.rank())?;
        for index in 0..value.rank() {
            self.u64(value.dimension_u64(index).map_err(|_| Error::Arithmetic)?)?;
        }
        self.count(value.len())?;
        match value.ty().scalar_format() {
            FloatFormat::F16 | FloatFormat::BF16 => self.counts.array::<u16>(value.len())?,
            FloatFormat::F128 => self.counts.array::<u128>(value.len())?,
            FloatFormat::F32 => self.counts.array::<u32>(value.len())?,
            FloatFormat::F64 => self.counts.array::<u64>(value.len())?,
        }
        for scalar in value.values() {
            match scalar {
                RuntimeScalarView::F16(value) => self.u16(value.to_bits())?,
                RuntimeScalarView::BF16(value) => self.u16(value.to_bits())?,
                RuntimeScalarView::F128(value) => self.bytes(&value.to_bits().to_le_bytes())?,
                RuntimeScalarView::F32(value) => self.u32(value.to_bits())?,
                RuntimeScalarView::F64(value) => self.u64(value.to_bits())?,
                _ => unreachable!("numeric view retains its declared scalar storage"),
            }
        }
        Ok(())
    }
}

impl<'a> Reader<'a, '_> {
    fn signed_width(&mut self) -> Result<RuntimeSignedIntWidth, Error> {
        let offset = self.offset;
        let tag = self.tag()?;
        RuntimeSignedIntWidth::from_semantic_tag(tag).ok_or(Error::Tag {
            kind: "signed width",
            tag,
            offset,
        })
    }

    fn unsigned_width(&mut self) -> Result<RuntimeUnsignedIntWidth, Error> {
        let offset = self.offset;
        let tag = self.tag()?;
        RuntimeUnsignedIntWidth::from_semantic_tag(tag).ok_or(Error::Tag {
            kind: "unsigned width",
            tag,
            offset,
        })
    }

    pub(super) fn signed(&mut self) -> Result<RuntimeInt, Error> {
        let width = self.signed_width()?;
        let offset = self.offset;
        let value = i128::from_le_bytes(
            self.take(16)?
                .try_into()
                .expect("sixteen signed source bytes"),
        );
        RuntimeInt::from_i128(width, value).ok_or(Error::Invalid {
            kind: "signed integer width",
            offset,
        })
    }

    pub(super) fn unsigned(&mut self) -> Result<RuntimeUInt, Error> {
        let width = self.unsigned_width()?;
        let offset = self.offset;
        let value = self.u128()?;
        RuntimeUInt::from_u128(width, value).ok_or(Error::Invalid {
            kind: "unsigned integer width",
            offset,
        })
    }

    pub(super) fn range(&mut self) -> Result<RuntimeRange, Error> {
        let offset = self.offset;
        let value = match self.tag()? {
            0 => RuntimeRange::Int {
                start: if self.boolean()? {
                    Some(self.signed()?)
                } else {
                    None
                },
                end: if self.boolean()? {
                    Some(self.signed()?)
                } else {
                    None
                },
                inclusive: self.boolean()?,
            },
            1 => RuntimeRange::UInt {
                start: if self.boolean()? {
                    Some(self.unsigned()?)
                } else {
                    None
                },
                end: if self.boolean()? {
                    Some(self.unsigned()?)
                } else {
                    None
                },
                inclusive: self.boolean()?,
            },
            tag => {
                return Err(Error::Tag {
                    kind: "range",
                    tag,
                    offset,
                });
            }
        };
        if value.signed_width().is_none() && value.unsigned_width().is_none() {
            return Err(Error::Invalid {
                kind: "range bound widths",
                offset,
            });
        }
        Ok(value)
    }

    pub(super) fn cursor(&mut self) -> Result<RuntimeRangeIterator, Error> {
        let offset = self.offset;
        let value = match self.tag()? {
            0 => RuntimeRangeIterator::Int {
                width: self.signed_width()?,
                current: i128::from_le_bytes(
                    self.take(16)?.try_into().expect("sixteen cursor bytes"),
                ),
                end: i128::from_le_bytes(self.take(16)?.try_into().expect("sixteen bound bytes")),
                inclusive: self.boolean()?,
                done: self.boolean()?,
            },
            1 => RuntimeRangeIterator::UInt {
                width: self.unsigned_width()?,
                current: self.u128()?,
                end: self.u128()?,
                inclusive: self.boolean()?,
                done: self.boolean()?,
            },
            tag => {
                return Err(Error::Tag {
                    kind: "range iterator",
                    tag,
                    offset,
                });
            }
        };
        if value.validated_end().is_none() {
            return Err(Error::Invalid {
                kind: "range iterator cursor",
                offset,
            });
        }
        Ok(value)
    }

    pub(super) fn numeric(
        &mut self,
        materialize: bool,
    ) -> Result<Option<RuntimeDenseNumericPayload>, Error> {
        let offset = self.offset;
        let parts = [self.tag()?, self.tag()?];
        let ty = RuntimeDenseNumericType::from_semantic_parts(parts).ok_or(Error::Invalid {
            kind: "dense numeric container/width",
            offset,
        })?;
        let rank = self.count()?;
        let start = self.offset;
        let dimensions = self.primitives(rank, 8, materialize, |_, chunk| {
            Ok(u64::from_le_bytes(
                chunk.try_into().expect("eight dimension bytes"),
            ))
        })?;
        let dimensions_source: &'a [u8] = &self.bytes[start..self.offset];
        let count = self.count()?;
        let elements = match ty.scalar_format() {
            FloatFormat::F16 => self
                .primitives(count, 2, materialize, |_, chunk| {
                    Ok(u16::from_le_bytes(
                        chunk.try_into().expect("two numeric bytes"),
                    ))
                })?
                .map(RuntimeDenseNumericElements::F16),
            FloatFormat::BF16 => self
                .primitives(count, 2, materialize, |_, chunk| {
                    Ok(u16::from_le_bytes(
                        chunk.try_into().expect("two numeric bytes"),
                    ))
                })?
                .map(RuntimeDenseNumericElements::BF16),
            FloatFormat::F128 => self
                .primitives(count, 16, materialize, |_, chunk| {
                    Ok(u128::from_le_bytes(
                        chunk.try_into().expect("sixteen numeric bytes"),
                    ))
                })?
                .map(RuntimeDenseNumericElements::F128),
            FloatFormat::F32 => self
                .primitives(count, 4, materialize, |_, chunk| {
                    Ok(u32::from_le_bytes(
                        chunk.try_into().expect("four numeric bytes"),
                    ))
                })?
                .map(RuntimeDenseNumericElements::F32),
            FloatFormat::F64 => self
                .primitives(count, 8, materialize, |_, chunk| {
                    Ok(u64::from_le_bytes(
                        chunk.try_into().expect("eight numeric bytes"),
                    ))
                })?
                .map(RuntimeDenseNumericElements::F64),
        };
        RuntimeDenseNumericPayload::validate_shape_values(
            ty,
            dimensions_source
                .as_chunks::<8>()
                .0
                .iter()
                .copied()
                .map(u64::from_le_bytes),
            count,
        )
        .map_err(|source| Error::Dense { offset, source })?;
        if materialize {
            RuntimeDenseNumericPayload::try_new(
                ty,
                dimensions.expect("retained dimensions"),
                elements.expect("retained numeric elements"),
            )
            .map(Some)
            .map_err(|source| Error::Dense { offset, source })
        } else {
            Ok(None)
        }
    }
}
