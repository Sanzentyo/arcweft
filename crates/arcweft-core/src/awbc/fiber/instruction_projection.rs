//! Borrowed effects of one authored instruction on the retained fiber.

use super::{
    AwbcFiberLexicalScopeId, AwbcInstruction, AwbcProgram, AwbcRegisterId, AwbcScopeId,
    FiberCursor, FiberDeferredInFlight, FiberState, FiberStateError,
};
use crate::awbc::schema::AwbcDeferOwner;
use crate::line_task::RuntimeDeferOutcomeFilter;
use crate::runtime_id::{
    RuntimeDeferRegistrationId, RuntimeDeferSiteId, RuntimeFiberInstanceId, RuntimeFrameInstanceId,
};
use crate::scope::RuntimeDeferRegistrationFrontier;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::awbc) enum FiberProjectedInstructionKind {
    RegisterCopy,
    ScopedDeferRegistration,
}

#[derive(Clone, Copy)]
pub(in crate::awbc) struct FiberInstructionProjection<'program> {
    site: FiberInstructionSite,
    pub(super) transition: FiberRetainedTransition<'program>,
}

#[derive(Clone, Copy)]
pub(in crate::awbc) struct FiberInstructionSite {
    fiber: RuntimeFiberInstanceId,
    frame: RuntimeFrameInstanceId,
    before: FiberCursor,
    kind: FiberProjectedInstructionKind,
}

#[derive(Clone, Copy)]
pub(super) enum FiberRetainedTransition<'program> {
    RegisterCopy(RegisterCopy),
    ScopedDeferRegistration(ScopedDeferRegistration<'program>),
}

/// The selected packet moves to a new child and leaves only this in-flight row.
#[derive(Clone, Copy)]
pub(in crate::awbc) struct FiberDeferStart {
    pub(in crate::awbc) owner: AwbcFiberLexicalScopeId,
    pub(in crate::awbc) inflight: FiberDeferredInFlight,
    pub(in crate::awbc) exit: crate::scope::ScopeExit,
}

#[derive(Clone, Copy)]
pub(in crate::awbc) enum FiberRetainedProjection<'program> {
    Instruction(FiberInstructionProjection<'program>),
    DeferStart(FiberDeferStart),
}

impl FiberRetainedProjection<'_> {
    pub(super) fn selects(
        self,
        fiber: RuntimeFiberInstanceId,
        frame: RuntimeFrameInstanceId,
        cursor: FiberCursor,
    ) -> bool {
        match self {
            Self::Instruction(instruction) => instruction.selects(fiber, frame, cursor),
            Self::DeferStart(start) => start.owner.fiber == fiber && start.owner.frame == frame,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum DeferredScopeProjection<'program> {
    Register(ScopedDeferRegistration<'program>),
    Start(FiberDeferStart),
}

impl DeferredScopeProjection<'_> {
    pub(super) fn scope(self) -> Option<AwbcScopeId> {
        match self {
            Self::Register(row) => row.scope,
            Self::Start(start) => start.owner.scope,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct RegisterCopy {
    pub(super) source: AwbcRegisterId,
    pub(super) destination: AwbcRegisterId,
}

#[derive(Clone, Copy)]
pub(super) struct ScopedDeferRegistration<'program> {
    pub(super) scope: Option<AwbcScopeId>,
    pub(super) source: FiberCursor,
    pub(super) id: RuntimeDeferRegistrationId,
    pub(super) site: RuntimeDeferSiteId,
    pub(super) outcome: RuntimeDeferOutcomeFilter,
    pub(super) captures: &'program [AwbcRegisterId],
}

impl<'program> FiberInstructionProjection<'program> {
    pub(in crate::awbc) fn at_instruction(
        program: &'program AwbcProgram,
        fiber: &FiberState,
        defer_frontier: Option<RuntimeDeferRegistrationFrontier>,
    ) -> Option<Result<Self, FiberStateError>> {
        let instruction = super::instruction_at_site(program, fiber.cursor).ok()?;
        let kind = match instruction {
            AwbcInstruction::CopyValue { .. } => FiberProjectedInstructionKind::RegisterCopy,
            AwbcInstruction::RegisterDefer {
                owner: AwbcDeferOwner::CurrentScope,
                ..
            } if defer_frontier.is_some() => FiberProjectedInstructionKind::ScopedDeferRegistration,
            _ => return None,
        };
        Some((|| {
            let frame = fiber.active_frame()?;
            let transition = match instruction {
                AwbcInstruction::CopyValue { src, dst } => {
                    frame.register(*src)?;
                    frame.registers.get(dst.index()).ok_or(
                        FiberStateError::RegisterOutOfBounds {
                            register: dst.0,
                            layout: frame.layout.0,
                        },
                    )?;
                    FiberRetainedTransition::RegisterCopy(RegisterCopy {
                        source: *src,
                        destination: *dst,
                    })
                }
                AwbcInstruction::RegisterDefer {
                    site,
                    outcome,
                    captures,
                    ..
                } => {
                    let scope = frame.scopes.last().map(|scope| scope.id);
                    let deferred = frame
                        .scopes
                        .last()
                        .map_or(&frame.root_deferred, |scope| &scope.deferred);
                    if deferred.defer_exit.is_some() {
                        return Err(FiberStateError::InvalidFrame);
                    }
                    let registration = defer_frontier
                        .and_then(RuntimeDeferRegistrationFrontier::prepare)
                        .ok_or(FiberStateError::InvalidFrame)?;
                    FiberRetainedTransition::ScopedDeferRegistration(ScopedDeferRegistration {
                        scope,
                        source: fiber.cursor,
                        id: registration.id(),
                        site: *site,
                        outcome: *outcome,
                        captures,
                    })
                }
                _ => unreachable!(),
            };
            Ok(Self {
                site: FiberInstructionSite {
                    fiber: fiber.instance,
                    frame: frame.instance,
                    before: fiber.cursor,
                    kind,
                },
                transition,
            })
        })())
    }

    pub(super) fn selects(
        self,
        fiber: RuntimeFiberInstanceId,
        frame: RuntimeFrameInstanceId,
        cursor: FiberCursor,
    ) -> bool {
        self.site.selects(fiber, frame, cursor)
    }

    pub(in crate::awbc) fn site(self) -> FiberInstructionSite {
        self.site
    }

    pub(super) fn after(self) -> FiberCursor {
        // The original offset is strictly below its admitted u32 block length.
        FiberCursor {
            instruction_offset: self.site.before.instruction_offset + 1,
            ..self.site.before
        }
    }
}

impl FiberInstructionSite {
    fn selects(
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
        kind: FiberProjectedInstructionKind,
    ) -> bool {
        self.kind == kind
            && fiber
                .active_frame()
                .is_ok_and(|frame| self.selects(fiber.instance, frame.instance, fiber.cursor))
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
            code: program.resume_validation(),
            function: AwbcFunctionId(0),
            layout: &layout,
            binding: None,
            registers: &registers,
            scope_count: 0,
        };
        let copy = FiberRetainedTransition::RegisterCopy(RegisterCopy {
            source: AwbcRegisterId(0),
            destination: AwbcRegisterId(1),
        });
        let limits = RuntimeSchemaLimits {
            max_encoded_bytes: 96,
            ..RuntimeSchemaLimits::engine_default()
        };
        let checks = crate::awbc::verify::RegisterChecks::static_only();
        let mut original = ValueResourceAdmission::live(limits);
        let rejected = frame
            .validate_registers(&checks, &mut original, RuntimeValue::view, "$", None)
            .unwrap_err();
        assert_eq!(
            rejected,
            crate::program_types::RuntimeProgramTypeError::Resource(Box::new(
                crate::entry::RuntimeSchemaError::BudgetExceeded {
                    budget: "encoded_bytes"
                }
            ))
        );
        let mut replaced = ValueResourceAdmission::live(limits);
        frame
            .validate_registers(&checks, &mut replaced, RuntimeValue::view, "$", Some(copy))
            .unwrap();
        assert!(
            matches!(registers[1].as_ref(), Some(RuntimeValue::String(value)) if value.len() == 256)
        );
    }
}
