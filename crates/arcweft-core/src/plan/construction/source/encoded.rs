//! Owned bytes and the retained resource counts passed between source grammars.
use super::SourceFramingError;
use std::marker::PhantomData;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::plan) struct SourceFootprint {
    pub nodes: usize,
    pub elements: usize,
    pub storage: usize,
}

/// The owning error type keeps different source grammars distinct. Counts
/// describe the admitted objects, independently of the encoded byte length.
pub(in crate::plan) struct EncodedSource<E> {
    bytes: Vec<u8>,
    footprint: SourceFootprint,
    grammar: PhantomData<fn() -> E>,
}

impl<E: From<SourceFramingError>> EncodedSource<E> {
    pub(super) fn new(bytes: Vec<u8>, footprint: SourceFootprint) -> Self {
        Self {
            bytes,
            footprint,
            grammar: PhantomData,
        }
    }

    pub(in crate::plan) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[cfg(test)]
    pub(in crate::plan) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub(in crate::plan) const fn storage_bytes(&self) -> usize {
        self.footprint.storage
    }
    pub(in crate::plan) const fn elements(&self) -> usize {
        self.footprint.elements
    }
    pub(in crate::plan) const fn node_count(&self) -> usize {
        self.footprint.nodes
    }

    pub(in crate::plan) fn append_to(self, output: &mut Vec<u8>) -> Result<(), E> {
        let remaining = output.capacity() - output.len();
        if self.bytes.len() > remaining {
            return Err(SourceFramingError::OutputCapacity {
                required: self.bytes.len(),
                remaining,
            }
            .into());
        }
        output.extend_from_slice(&self.bytes);
        Ok(())
    }
}
