//! The actual register replacement of one authored CopyValue instruction.

use super::{
    AwbcInstruction, AwbcProgram, AwbcRegisterId, FiberCursor, FiberState, FiberStateError,
};
use crate::runtime_id::{RuntimeFiberInstanceId, RuntimeFrameInstanceId};

#[derive(Clone, Copy)]
pub(in crate::awbc) struct RegisterCopy {
    fiber: RuntimeFiberInstanceId,
    frame: RuntimeFrameInstanceId,
    before: FiberCursor,
    pub(super) source: AwbcRegisterId,
    pub(super) destination: AwbcRegisterId,
}

impl RegisterCopy {
    pub(in crate::awbc) fn at_instruction(
        program: &AwbcProgram,
        fiber: &FiberState,
    ) -> Option<Result<Self, FiberStateError>> {
        let AwbcInstruction::CopyValue { src, dst } =
            super::instruction_at_site(program, fiber.cursor).ok()?
        else {
            return None;
        };
        Some((|| {
            let frame = fiber.active_frame()?;
            frame.register(*src)?;
            frame
                .registers
                .get(dst.index())
                .ok_or(FiberStateError::RegisterOutOfBounds {
                    register: dst.0,
                    layout: frame.layout.0,
                })?;
            Ok(Self {
                fiber: fiber.instance,
                frame: frame.instance,
                before: fiber.cursor,
                source: *src,
                destination: *dst,
            })
        })())
    }

    pub(super) fn selects(
        self,
        fiber: RuntimeFiberInstanceId,
        frame: RuntimeFrameInstanceId,
        cursor: FiberCursor,
    ) -> bool {
        self.fiber == fiber && self.frame == frame && self.before == cursor
    }

    pub(in crate::awbc) fn matches(
        self,
        fiber: &FiberState,
        source: AwbcRegisterId,
        destination: AwbcRegisterId,
    ) -> bool {
        self.source == source
            && self.destination == destination
            && fiber
                .active_frame()
                .is_ok_and(|frame| self.selects(fiber.instance, frame.instance, fiber.cursor))
    }

    pub(super) fn after(self) -> FiberCursor {
        // The original offset is strictly below its admitted u32 block length.
        FiberCursor {
            instruction_offset: self.before.instruction_offset + 1,
            ..self.before
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::awbc::fiber::FrameValueContext;
    use crate::awbc::schema::{
        AwbcFrameLayout, AwbcFrameSlot, AwbcFrameSlotRole, AwbcFunctionId, AwbcRuntimeType,
        AwbcRuntimeTypeShape, AwbcTypeId,
    };
    use crate::entry::{RuntimeSchemaLimits, schema::value_encoding::ValueResourceAdmission};
    use crate::pattern::RuntimeCheckedType;
    use crate::value::{RuntimePlaceStorage, RuntimeValue};

    #[test]
    fn register_copy_admits_the_replacement_without_counting_the_displaced_value() {
        let program = AwbcProgram {
            runtime_types: vec![AwbcRuntimeType::new(
                RuntimeCheckedType::String.semantic_identity_digest(),
                AwbcRuntimeTypeShape::String,
            )],
            ..AwbcProgram::default()
        };
        let layout = AwbcFrameLayout {
            slots: (0..2)
                .map(|_| AwbcFrameSlot {
                    name: None,
                    ty: AwbcTypeId(0),
                    role: AwbcFrameSlotRole::Temporary,
                    scope_depth: 0,
                })
                .collect(),
            max_scope_depth: 0,
            scopes: Vec::new(),
        };
        let registers = [
            RuntimePlaceStorage::from(RuntimeValue::String("s".repeat(32))),
            RuntimePlaceStorage::from(RuntimeValue::String("d".repeat(256))),
        ];
        let frame = FrameValueContext {
            program: &program,
            function: AwbcFunctionId(0),
            layout: &layout,
            binding: None,
            registers: &registers,
            scope_count: 0,
        };
        let copy = RegisterCopy {
            fiber: RuntimeFiberInstanceId::from_allocated(std::num::NonZeroU64::MIN),
            frame: RuntimeFrameInstanceId::from_allocated(std::num::NonZeroU64::MIN),
            before: FiberCursor {
                function: AwbcFunctionId(0),
                block: crate::awbc::schema::AwbcBlockId(0),
                instruction_offset: 0,
            },
            source: AwbcRegisterId(0),
            destination: AwbcRegisterId(1),
        };
        let limits = RuntimeSchemaLimits {
            max_encoded_bytes: 96,
            ..RuntimeSchemaLimits::engine_default()
        };
        let mut original = ValueResourceAdmission::live(limits);
        let rejected = frame
            .validate_registers(&[], &mut original, RuntimeValue::view, "$", None)
            .unwrap_err();
        assert!(rejected.to_string().contains("encoded_bytes"));
        let mut replaced = ValueResourceAdmission::live(limits);
        frame
            .validate_registers(&[], &mut replaced, RuntimeValue::view, "$", Some(copy))
            .unwrap();
        assert!(
            matches!(registers[1].as_ref(), Some(RuntimeValue::String(value)) if value.len() == 256)
        );
    }
}
