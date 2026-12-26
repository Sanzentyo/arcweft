//! Deterministic const execution on the ordinary verified AWBC machine.
//! A const slice has a single closed, input-free root and no host authority.

use std::{collections::BTreeSet, sync::Arc};

use super::{
    fiber::{AwbcFiberRoot, FiberState, instruction_at_site},
    product_step::AwbcProductProgram,
    schema::{
        AwbcEffectKind, AwbcFunctionId, AwbcInstruction, AwbcIntrinsicId, AwbcProgram,
        AwbcPureHelperId, AwbcRuntimeTypeShape, AwbcTerminator, AwbcTypeId,
    },
    vm::{
        VmError, VmExecutionContext, VmExit, VmHost, VmObservation, VmStepOptions,
        step_with_host_context,
    },
};
use crate::{
    entry::{RuntimeSchemaLimits, schema::value_encoding::ValueResourceAdmission},
    value::{RuntimeInputOrder, RuntimeIntrinsic, RuntimeValue},
};

pub const CONST_EVAL_REVISION: u32 = 1;
const INSTRUCTION_FUEL: u64 = 10_000_000;
const CALL_DEPTH: usize = 128;
const LIMITS: RuntimeSchemaLimits = RuntimeSchemaLimits {
    max_depth: 64,
    max_nodes: 1_000_000,
    max_sequence_items: 1_000_000,
    max_string_bytes: 64 * 1024 * 1024,
    max_encoded_bytes: 64 * 1024 * 1024,
    max_metadata_bytes: 64 * 1024 * 1024,
    max_validation_work: 8_000_000,
};

/// All production limits are part of the build input, independent of the machine.
pub fn limits_digest() -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("arcweft.const-eval.limits.v1");
    hash.update(&CONST_EVAL_REVISION.to_le_bytes());
    for amount in [
        INSTRUCTION_FUEL,
        CALL_DEPTH as u64,
        u64::from(LIMITS.max_depth),
        u64::from(LIMITS.max_nodes),
        u64::from(LIMITS.max_sequence_items),
        LIMITS.max_string_bytes,
        LIMITS.max_encoded_bytes,
        LIMITS.max_metadata_bytes,
        LIMITS.max_validation_work,
    ] {
        hash.update(&amount.to_le_bytes());
    }
    *hash.finalize().as_bytes()
}

#[derive(Debug, thiserror::Error)]
pub enum ConstEvalError {
    #[error("invalid const bytecode ({0})")]
    Verify(String),
    #[error("const cannot use {0}")]
    Operation(String),
    #[error("const result has no closed durable layout")]
    Type,
    #[error("const exceeded its {0} limit")]
    Limit(&'static str),
    #[error("const result admission failed ({0})")]
    Value(String),
    #[error("const evaluation failed ({message}), AWBC stack {stack:?}")]
    Fault {
        message: String,
        stack: Vec<AwbcFunctionId>,
    },
}

impl ConstEvalError {
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Verify(_) => "compiler.const.verify",
            Self::Operation(_) => "compiler.const.operation",
            Self::Type => "compiler.const.type",
            Self::Limit(_) => "compiler.const.limit",
            Self::Value(_) => "compiler.const.value",
            Self::Fault { .. } => "compiler.const.fault",
        }
    }

    fn fault(fiber: &FiberState, message: impl Into<String>) -> Self {
        Self::Fault {
            message: message.into(),
            stack: fiber
                .frames
                .iter()
                .rev()
                .take(8)
                .map(|frame| frame.function)
                .collect(),
        }
    }
}

type Error = ConstEvalError;

impl AwbcProductProgram {
    /// Recheck the exact slice before operating on its input-free function.
    pub fn evaluate_const(
        &self,
        root: AwbcFunctionId,
    ) -> Result<(RuntimeValue, crate::entry::RuntimeValueDigest), Error> {
        self.evaluate_const_with_fuel(root, INSTRUCTION_FUEL)
    }

    /// Recheck a value from the in-process build cache against this exact
    /// function layout and the same limits used by the evaluator.
    pub fn const_result_digest(
        &self,
        ty: AwbcTypeId,
        value: &RuntimeValue,
    ) -> Result<crate::entry::RuntimeValueDigest, Error> {
        self.verify_const_type(ty)?;
        if !value.ownership().permits_copy() {
            return Err(Error::Type);
        }
        self.const_value_digest(ty, value, LIMITS)
            .map_err(|error| Error::Value(error.to_string()))
    }

    fn evaluate_const_with_fuel(
        &self,
        root: AwbcFunctionId,
        mut fuel: u64,
    ) -> Result<(RuntimeValue, crate::entry::RuntimeValueDigest), Error> {
        let context = VmExecutionContext::for_program(self.artifact_fingerprint(), self.clone());
        let function = self.functions.get(root.index()).ok_or(Error::Type)?;
        let signature = &self.signatures[function.signature.index()];
        if !signature.params.is_empty() {
            return Err(Error::Type);
        }
        let ty = signature.result.ok_or(Error::Type)?;
        self.verify_const_type(ty)?;
        self.verify_const_code()?;
        let mut fiber =
            FiberState::for_function(self, AwbcFiberRoot::Function(root), root, 1, fuel)
                .map_err(|error| Error::Verify(error.to_string()))?;
        let mut host = ConstIntrinsics;
        loop {
            fuel = fuel
                .checked_sub(1)
                .ok_or(Error::Limit("instruction fuel"))?;
            if fiber.frames.len() > CALL_DEPTH {
                return Err(Error::Limit("call depth"));
            }
            self.check_const_allocation(&fiber)?;
            let output = step_with_host_context(
                self,
                &mut fiber,
                VmStepOptions {
                    max_instructions: 1,
                },
                &context,
                &mut host,
            )
            .map_err(|error| Error::fault(&fiber, error.to_string()))?;
            for observation in output.observations {
                if let VmObservation::Effect { args, .. } = observation
                    && !matches!(args.as_slice(), [RuntimeValue::Bool(true)])
                {
                    return Err(Error::fault(&fiber, "assertion failed"));
                }
            }
            match output.exit {
                VmExit::Running => {}
                VmExit::Returned(Some(value)) => {
                    let digest = self.const_result_digest(ty, &value)?;
                    return Ok((value, digest));
                }
                VmExit::BudgetYield(_) => return Err(Error::Limit("instruction fuel")),
                VmExit::Trapped(trap) => {
                    return Err(Error::fault(
                        &fiber,
                        trap.message.unwrap_or_else(|| format!("{:?}", trap.code)),
                    ));
                }
                _ => {
                    return Err(Error::fault(
                        &fiber,
                        "expected a value from a closed const function",
                    ));
                }
            }
        }
    }

    fn verify_const_type(&self, root: AwbcTypeId) -> Result<(), Error> {
        use AwbcRuntimeTypeShape as T;
        let mut visited = BTreeSet::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            let shape = self
                .runtime_types
                .get(id.index())
                .ok_or(Error::Type)?
                .shape();
            match shape {
                T::Unit
                | T::Bool
                | T::Int(_)
                | T::UInt(_)
                | T::Float(_)
                | T::String
                | T::Color
                | T::Char
                | T::Duration
                | T::EntityRef(_)
                | T::Bytes
                | T::DenseNumeric(_) => {}
                T::Tuple(items) => pending.extend(items),
                T::Sequence { item, .. } | T::Array { item, .. } | T::Range(item) => {
                    pending.push(*item);
                }
                T::Record { fields, .. } => pending.extend(fields.iter().map(|field| field.ty)),
                T::NominalRecord {
                    arguments, fields, ..
                } => {
                    pending.extend(arguments);
                    pending.extend(fields.iter().map(|field| field.ty));
                }
                T::Variant {
                    arguments, cases, ..
                } => {
                    pending.extend(arguments);
                    pending.extend(cases.iter().filter_map(|case| case.payload));
                }
                _ => return Err(Error::Type),
            }
        }
        Ok(())
    }

    fn verify_const_code(&self) -> Result<(), Error> {
        use AwbcInstruction as I;
        use AwbcTerminator as T;
        for instruction in &self.instructions {
            match instruction {
                I::Nop
                | I::LoadConst { .. }
                | I::Move { .. }
                | I::CopyValue { .. }
                | I::RequireUnrestricted { .. }
                | I::Clear { .. }
                | I::EnterScope { .. }
                | I::ExitScope { .. }
                | I::BindPattern { .. }
                | I::TestPattern { .. }
                | I::MakeTuple { .. }
                | I::MakeSequence { .. }
                | I::RepeatSequence { .. }
                | I::ArrayFromVec { .. }
                | I::SequenceLen { .. }
                | I::SequenceGet { .. }
                | I::SequenceSlice { .. }
                | I::SequencePush { .. }
                | I::SequencePopFront { .. }
                | I::SequenceAppend { .. }
                | I::VecPop { .. }
                | I::MakeRecord { .. }
                | I::MakeVariant { .. }
                | I::ProjectTuple { .. }
                | I::ProjectRecord { .. }
                | I::ProjectField { .. }
                | I::ReadPlace { .. }
                | I::Unary { .. }
                | I::Binary { .. }
                | I::CallPureHelper { .. }
                | I::Assign { .. }
                | I::MakeCallable { .. }
                | I::SpecializeCallable { .. } => {}
                I::CallIntrinsic { intrinsic, .. }
                    if admitted_intrinsic(self, *intrinsic).is_some() => {}
                I::EmitEffect { effect, .. }
                    if self
                        .effect_plans
                        .get(effect.index())
                        .is_some_and(|plan| plan.kind() == AwbcEffectKind::Assert) => {}
                _ => return Err(Error::Operation(format!("{:?}", instruction.opcode()))),
            }
        }
        for block in &self.blocks {
            match &block.terminator {
                T::Jump { .. }
                | T::Branch { .. }
                | T::SequenceNext { .. }
                | T::Match { .. }
                | T::CallFunction { .. }
                | T::Return { .. }
                | T::ProjectCall { .. }
                | T::Trap { .. }
                | T::Unreachable
                | T::Complete => {}
                other => return Err(Error::Operation(format!("{:?}", other.opcode()))),
            }
        }
        Ok(())
    }

    /// Preflight repetition before the normal VM allocates the output buffer.
    fn check_const_allocation(&self, fiber: &FiberState) -> Result<(), Error> {
        let Ok(AwbcInstruction::RepeatSequence { value, len, .. }) =
            instruction_at_site(self, fiber.cursor)
        else {
            return Ok(());
        };
        let frame = fiber
            .active_frame()
            .map_err(|error| Error::fault(fiber, error.to_string()))?;
        let count = frame
            .register(*len)
            .map_err(|error| Error::fault(fiber, error.to_string()))?
            .try_u64()
            .ok_or(Error::Type)?;
        if count > u64::from(LIMITS.max_sequence_items) {
            return Err(Error::Limit("sequence size"));
        }
        if count > 0 {
            let element = frame
                .register(*value)
                .map_err(|error| Error::fault(fiber, error.to_string()))?;
            let mut admission = ValueResourceAdmission::live(RuntimeSchemaLimits {
                max_nodes: (LIMITS.max_nodes - 1)
                    / u32::try_from(count).map_err(|_| Error::Limit("sequence size"))?,
                max_encoded_bytes: LIMITS.max_encoded_bytes / count,
                ..LIMITS
            });
            admission
                .validate_view(element.view(), 1, None)
                .map_err(|_| Error::Limit("repeated value"))?;
        }
        Ok(())
    }
}

fn admitted_intrinsic(program: &AwbcProgram, id: AwbcIntrinsicId) -> Option<RuntimeIntrinsic> {
    use RuntimeIntrinsic as I;

    let record = program.intrinsics.get(id.index())?;
    let intrinsic = record.identity.as_intrinsic()?;
    if record.revision != 1 {
        return None;
    }
    // A new runtime operation needs an explicit decision about compile-time
    // effects and resource bounds before it can execute here.
    match intrinsic {
        I::Add
        | I::CoreRange
        | I::CoreSeqLen
        | I::CoreSeqSum(_)
        | I::CoreRequireUnrestricted
        | I::CoreRequireReplaySafe
        | I::CoreRangeIntoIter
        | I::CoreSeqIntoIter
        | I::CoreVecIntoIter
        | I::CoreArrayIntoIter
        | I::CoreSliceIntoIter
        | I::CoreTupleIntoIter
        | I::CoreIterNext
        | I::CoreOptionIsSome
        | I::CoreOptionUnwrap
        | I::CoreIndex
        | I::String(_)
        | I::StdFloat(_)
        | I::VecShrinkTo
        | I::StringShrinkTo
        | I::BytesShrinkTo
        | I::VecShrink
        | I::StringShrink
        | I::BytesShrink => Some(intrinsic),
        I::CoreFanoutInputs
        | I::CoreStreamIntoIter
        | I::CoreIterCollect
        | I::StdOptionContext
        | I::StdOptionWithContext
        | I::StdResultContext
        | I::StdResultWithContext
        | I::VecWithCapacity
        | I::StringWithCapacity
        | I::BytesWithCapacity
        | I::VecReserve
        | I::StringReserve
        | I::BytesReserve
        | I::Math(_) => None,
    }
}

struct ConstIntrinsics;

impl VmHost for ConstIntrinsics {
    fn call_intrinsic(
        &mut self,
        program: &AwbcProgram,
        id: AwbcIntrinsicId,
        mut args: Vec<RuntimeValue>,
        _: &Arc<RuntimeInputOrder>,
    ) -> Result<Option<RuntimeValue>, VmError> {
        let intrinsic = admitted_intrinsic(program, id).ok_or(VmError::MissingIntrinsic(id))?;
        let result = intrinsic
            .evaluate_values(&mut args)
            .map_err(|error| VmError::Runtime(error.to_string()))?
            .ok_or(VmError::MissingIntrinsic(id))?;
        Ok(Some(result))
    }

    fn try_call_pure_helper(
        &mut self,
        _: &AwbcProgram,
        _: AwbcPureHelperId,
        _: &[RuntimeValue],
    ) -> Result<Option<RuntimeValue>, VmError> {
        Ok(None)
    }
}
