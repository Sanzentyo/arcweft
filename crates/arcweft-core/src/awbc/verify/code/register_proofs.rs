//! The Copy lattice has one mutating register access path. During the final
//! fixed-point walk it also reports the registers touched by each instruction.

use super::CopyProof;
use std::ops::{Index, IndexMut};

#[derive(Clone, Debug)]
pub(super) struct RegisterProofs {
    slots: Box<[CopyProof]>,
    writes: Option<Vec<usize>>,
}

impl PartialEq for RegisterProofs {
    fn eq(&self, other: &Self) -> bool {
        // Alternative patterns can visit the same bindings in different orders.
        self.slots == other.slots
    }
}

impl Eq for RegisterProofs {}

impl FromIterator<CopyProof> for RegisterProofs {
    fn from_iter<T: IntoIterator<Item = CopyProof>>(iter: T) -> Self {
        Self {
            slots: iter.into_iter().collect(),
            writes: None,
        }
    }
}

impl Index<usize> for RegisterProofs {
    type Output = CopyProof;

    fn index(&self, index: usize) -> &Self::Output {
        &self.slots[index]
    }
}

impl IndexMut<usize> for RegisterProofs {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        if let Some(writes) = &mut self.writes {
            writes.push(index);
        }
        &mut self.slots[index]
    }
}

impl RegisterProofs {
    pub(super) fn merge(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (index, proof) in other.slots.iter().enumerate() {
            let merged = self[index].merge(proof);
            if merged != self[index] {
                self[index] = merged;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn visit_writes<E>(
        &mut self,
        mut visit: impl FnMut(usize, &CopyProof) -> Result<(), E>,
    ) -> Result<(), E> {
        if let Some(writes) = &mut self.writes {
            for index in writes.drain(..) {
                visit(index, &self.slots[index])?;
            }
        } else {
            // On the first visit the block holds the meet of its predecessors,
            // which need not include the previous block in table order.
            for (index, proof) in self.slots.iter().enumerate() {
                visit(index, proof)?;
            }
            self.writes = Some(Vec::new());
        }
        Ok(())
    }
}
