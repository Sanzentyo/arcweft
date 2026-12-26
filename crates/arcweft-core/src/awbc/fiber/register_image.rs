//! Physical register storage for admitted inert frames.
//!
//! A save has one slot for every declared register. A private instruction
//! rollback retains the same width and only the non-vacant places. Admission
//! of the live frame, including all slot and work limits, precedes either
//! representation. Neither grants a new allowance or Copy authority.

use super::{
    AwbcRuntimeValueSnapshot, AwbcSaveResult, RuntimePlaceStorage, RuntimeProgramOwner,
    RuntimeValue,
};
use crate::value::RuntimeValueRestoreContext;

type LivePlace = RuntimePlaceStorage<RuntimeValue>;
type SavedPlace = RuntimePlaceStorage<AwbcRuntimeValueSnapshot>;

pub(crate) trait RegisterImage: Sized {
    fn capture(registers: &[LivePlace], owner: &RuntimeProgramOwner) -> AwbcSaveResult<Self>;
    fn restore(self, owner: RuntimeValueRestoreContext<'_>) -> AwbcSaveResult<Vec<LivePlace>>;
}

impl RegisterImage for Vec<SavedPlace> {
    fn capture(registers: &[LivePlace], owner: &RuntimeProgramOwner) -> AwbcSaveResult<Self> {
        let mut slots = Vec::with_capacity(registers.len());
        for place in registers {
            slots.push(place.snapshot_admitted_for_program(owner)?);
        }
        Ok(slots)
    }

    fn restore(self, owner: RuntimeValueRestoreContext<'_>) -> AwbcSaveResult<Vec<LivePlace>> {
        let mut slots = Vec::with_capacity(self.len());
        for place in self {
            slots.push(place.into_admitted_live_for_program(owner)?);
        }
        Ok(slots)
    }
}

/// Only capture can construct this image. There is no wire reader or clone.
/// A partial record is occupied even if all of its children have moved.
pub(in crate::awbc) struct RollbackRegisters {
    width: usize,
    occupied: Vec<(usize, SavedPlace)>,
}

impl RegisterImage for RollbackRegisters {
    fn capture(registers: &[LivePlace], owner: &RuntimeProgramOwner) -> AwbcSaveResult<Self> {
        let occupied = registers
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.is_vacant());
        let mut slots = Vec::with_capacity(occupied.clone().count());
        for (index, place) in occupied {
            slots.push((index, place.snapshot_admitted_for_program(owner)?));
        }
        Ok(Self {
            width: registers.len(),
            occupied: slots,
        })
    }

    fn restore(self, owner: RuntimeValueRestoreContext<'_>) -> AwbcSaveResult<Vec<LivePlace>> {
        let mut slots = Vec::with_capacity(self.width);
        // Enumeration at capture guarantees strictly increasing in-range
        // coordinates. Recreate gaps only if this transaction rolls back.
        for (index, place) in self.occupied {
            slots.resize_with(index, LivePlace::default);
            slots.push(place.into_admitted_live_for_program(owner)?);
        }
        slots.resize_with(self.width, LivePlace::default);
        Ok(slots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::awbc::tests::minimal_program;
    use std::sync::Arc;

    #[test]
    fn rollback_keeps_exact_positions_and_does_not_store_vacant_slots() {
        let owner = RuntimeProgramOwner::Awbc(Arc::new(minimal_program()));
        let cases: [(usize, &[usize]); 4] = [
            (0, &[]),
            (4096, &[]),
            (4096, &[1, 2048, 4094]),
            (4, &[0, 1, 2, 3]),
        ];
        for (width, occupied) in cases {
            let mut registers = Vec::new();
            registers.resize_with(width, LivePlace::default);
            for &index in occupied {
                registers[index] = LivePlace::from(RuntimeValue::String(index.to_string()));
            }
            let rollback = RollbackRegisters::capture(&registers, &owner).unwrap();
            assert_eq!(rollback.width, width);
            assert_eq!(rollback.occupied.len(), occupied.len());
            let dense = Vec::<SavedPlace>::capture(&registers, &owner).unwrap();
            assert_eq!(dense.len(), width);
            assert_eq!(rollback.restore((&owner).into()).unwrap(), registers);
            assert_eq!(dense.restore((&owner).into()).unwrap(), registers);
        }
    }
}
