//! Framing shared by construction-source grammars. Counts and reference
//! admission stay with the grammar that owns their limits.
use std::marker::PhantomData;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(in crate::plan) enum SourceFramingError {
    #[error("is truncated at {offset}")]
    Truncated { offset: usize },
    #[error("has trailing bytes at {offset}")]
    Trailing { offset: usize },
    #[error("needs {required} output bytes, only {remaining} are reserved")]
    OutputCapacity { required: usize, remaining: usize },
    #[error("length arithmetic overflow")]
    Arithmetic,
}

/// The error type selects the owning grammar, including for formats with
/// no additional limits. A failed read never advances the cursor.
pub(super) struct SourceCursor<'a, E, L = ()> {
    pub(super) bytes: &'a [u8],
    pub(super) offset: usize,
    pub(super) limits: L,
    grammar: PhantomData<fn() -> E>,
}

impl<'a, E: From<SourceFramingError>> SourceCursor<'a, E> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self::with_limits(bytes, ())
    }
    pub(super) fn resume(bytes: &'a [u8], offset: usize) -> Self {
        Self {
            offset,
            ..Self::new(bytes)
        }
    }
}

impl<'a, E: From<SourceFramingError>, L> SourceCursor<'a, E, L> {
    pub(super) fn with_limits(bytes: &'a [u8], limits: L) -> Self {
        Self {
            bytes,
            offset: 0,
            limits,
            grammar: PhantomData,
        }
    }

    pub(super) fn raw(&mut self, count: usize) -> Result<&'a [u8], E> {
        let end = self
            .offset
            .checked_add(count)
            .ok_or(SourceFramingError::Arithmetic)?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or(SourceFramingError::Truncated {
                offset: self.offset,
            })?;
        self.offset = end;
        Ok(bytes)
    }

    pub(super) fn fixed<const N: usize>(&mut self) -> Result<[u8; N], E> {
        let Some(bytes) = self
            .bytes
            .get(self.offset..)
            .and_then(<[u8]>::first_chunk::<N>)
        else {
            return Err(SourceFramingError::Truncated {
                offset: self.offset,
            }
            .into());
        };
        self.offset += N;
        Ok(*bytes)
    }

    pub(super) fn byte(&mut self) -> Result<u8, E> {
        Ok(u8::from_le_bytes(self.fixed()?))
    }

    pub(super) fn u16(&mut self) -> Result<u16, E> {
        Ok(u16::from_le_bytes(self.fixed()?))
    }

    pub(super) fn u32(&mut self) -> Result<u32, E> {
        Ok(u32::from_le_bytes(self.fixed()?))
    }

    pub(super) fn u64(&mut self) -> Result<u64, E> {
        Ok(u64::from_le_bytes(self.fixed()?))
    }

    pub(super) fn words(&mut self, count: usize) -> Result<&'a [[u8; 4]], E> {
        let len = count
            .checked_mul(size_of::<u32>())
            .ok_or(SourceFramingError::Arithmetic)?;
        Ok(self.raw(len)?.as_chunks::<4>().0)
    }

    pub(super) fn frame(&mut self) -> Result<&'a [u8], E> {
        let start = self.offset;
        let size = self.u32()? as usize;
        self.raw(size).inspect_err(|_| self.offset = start)
    }

    pub(super) fn finish(&self) -> Result<(), E> {
        if self.offset != self.bytes.len() {
            return Err(SourceFramingError::Trailing {
                offset: self.offset,
            }
            .into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceCursor, SourceFramingError};

    #[test]
    fn incomplete_fixed_and_overflowing_vector_reads_preserve_position() {
        let mut reader = SourceCursor::<SourceFramingError>::new(&[1, 2, 3, 4, 5]);
        assert_eq!(reader.byte(), Ok(1));
        assert_eq!(
            reader.u64(),
            Err(SourceFramingError::Truncated { offset: 1 })
        );
        assert_eq!(
            reader.words(usize::MAX),
            Err(SourceFramingError::Arithmetic)
        );
        assert_eq!(
            reader.words(2),
            Err(SourceFramingError::Truncated { offset: 1 })
        );
        assert_eq!(
            reader.finish(),
            Err(SourceFramingError::Trailing { offset: 1 })
        );
        assert_eq!(
            reader.frame(),
            Err(SourceFramingError::Truncated { offset: 5 })
        );
        assert_eq!(reader.words(1).unwrap(), &[[2, 3, 4, 5]]);
        reader.finish().unwrap();
    }
}
