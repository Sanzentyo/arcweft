//! Semantic verifier for canonical AWBC programs.

mod callable_specialization;
mod code;
mod program_task;
mod resumption;
mod structure;

pub(in crate::awbc) use code::CopyProof;
pub(in crate::awbc) use resumption::RegisterChecks;
pub(crate) use resumption::{ResumeValidation, VerifiedResumption};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::awbc) enum RetainedScopeContour {
    Executing,
    Unwinding,
}
pub(crate) use structure::types_compatible;

use super::schema::{
    AWBC_ABI_VERSION, AwbcDigest, AwbcFunctionId, AwbcFunctionRoleError, AwbcProgram,
    AwbcSignatureId, AwbcTypeId,
};
use std::collections::BTreeSet;
use thiserror::Error;

/// Non-codec verifier limits. Decode limits must be enforced first for bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AwbcVerifyBudget {
    pub frame_slots_per_function: usize,
    pub scope_definitions_per_function: usize,
    pub params_per_signature: usize,
    pub args_per_call: usize,
    pub cfg_edges: usize,
    pub callable_specializations: usize,
    pub specialization_validation_work: u64,
    pub pattern_depth: usize,
    pub dataflow_steps: usize,
    /// Aggregate changes to lexical scopes and retained Copy proofs, including nested nodes.
    pub resume_proof_nodes: usize,
    pub source_span_bytes: u32,
}

impl Default for AwbcVerifyBudget {
    fn default() -> Self {
        Self {
            frame_slots_per_function: 65_536,
            scope_definitions_per_function: 65_536,
            params_per_signature: 4_096,
            args_per_call: 4_096,
            cfg_edges: 16_000_000,
            callable_specializations: 262_144,
            specialization_validation_work: 16_000_000,
            pattern_depth: 64,
            dataflow_steps: 32_000_000,
            resume_proof_nodes: 4_194_304,
            source_span_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Host/product policy supplied as data; verification remains Sans I/O.
#[derive(Clone, Copy, Debug)]
pub struct AwbcVerifyContext<'a> {
    pub runtime_abi_version: u32,
    pub supported_feature_bits: u64,
    pub expected_host_abi_digest: Option<AwbcDigest>,
    pub allowed_capabilities: Option<&'a BTreeSet<String>>,
    pub allowed_effects: Option<&'a BTreeSet<String>>,
    pub require_entrypoint: bool,
}

impl Default for AwbcVerifyContext<'_> {
    fn default() -> Self {
        Self {
            runtime_abi_version: AWBC_ABI_VERSION,
            supported_feature_bits: 0,
            expected_host_abi_digest: None,
            allowed_capabilities: None,
            allowed_effects: None,
            require_entrypoint: true,
        }
    }
}

/// Contract violation in an Option/Result context intrinsic or its lazy callback.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum AwbcContextIntrinsicError {
    #[error("missing result destination")]
    MissingDestination,
    #[error("missing signature")]
    MissingSignature,
    #[error("expected receiver and message, found {actual} inputs")]
    Arguments { actual: usize },
    #[error("the intrinsic must be effect-free")]
    Effects,
    #[error("expected a context message or pure zero-argument callback, found {ty:?}")]
    Message { ty: AwbcTypeId },
    #[error("callback body {function:?} does not exist")]
    MissingBody { function: AwbcFunctionId },
    #[error("callback body {function:?} must be effect-free")]
    BodyEffects { function: AwbcFunctionId },
    #[error("callback body {function:?} may suspend")]
    BodyMaySuspend { function: AwbcFunctionId },
    #[error("expected an Option or Result receiver, found {ty:?}")]
    Receiver { ty: AwbcTypeId },
    #[error("expected a Result with the receiver item and an ArcError cause, found {ty:?}")]
    Result { ty: Option<AwbcTypeId> },
}

/// Stable semantic verification diagnostics.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum AwbcVerifyError {
    #[error(
        "instruction {instruction} cannot copy register {register:?} without proof that its value is unrestricted"
    )]
    CopyWithoutProof {
        instruction: usize,
        register: crate::awbc::schema::AwbcRegisterId,
    },
    #[error(
        "external intrinsic {intrinsic} expands to {width:?} operands, but signature {signature:?} expects {expected}"
    )]
    ExternalOperandLayout {
        intrinsic: usize,
        signature: AwbcSignatureId,
        expected: usize,
        width: Option<usize>,
    },
    #[error(
        "invalid AWBC context intrinsic at instruction {instruction}, signature {signature:?}: {source}"
    )]
    ContextIntrinsic {
        instruction: usize,
        signature: AwbcSignatureId,
        #[source]
        source: AwbcContextIntrinsicError,
    },
    #[error("unsupported AWBC ABI version {actual}; expected {expected}")]
    UnsupportedAbi { actual: u32, expected: u32 },
    #[error("AWBC requires runtime ABI {required}, but runtime provides {actual}")]
    RuntimeAbiTooOld { required: u32, actual: u32 },
    #[error("AWBC uses unsupported feature bits 0x{unsupported:016x}")]
    UnsupportedFeatureBits { unsupported: u64 },
    #[error("AWBC host ABI digest does not match the runtime catalog")]
    HostAbiDigestMismatch,
    #[error("AWBC string table is not strictly sorted at index {index}")]
    NonCanonicalStringTable { index: usize },
    #[error("AWBC is missing a required public entrypoint")]
    MissingEntrypoint,
    #[error("AWBC `{table}` index {index} is out of bounds while checking {at}")]
    IndexOutOfBounds {
        table: &'static str,
        index: u32,
        at: String,
    },
    #[error("AWBC `{table}` range {start}..+{len} is out of bounds while checking {at}")]
    RangeOutOfBounds {
        table: &'static str,
        start: u32,
        len: u32,
        at: String,
    },
    #[error("AWBC table `{table}` item {index} is not owned exactly once")]
    InvalidTableOwnership { table: &'static str, index: usize },
    #[error("AWBC function {function} entry block {block} is outside its block range")]
    EntryBlockOutsideFunction { function: usize, block: u32 },
    #[error("AWBC block {block} owner {actual} does not match function {expected}")]
    BlockOwnerMismatch {
        block: usize,
        actual: u32,
        expected: usize,
    },
    #[error("AWBC function {function} parameter frame does not match signature")]
    ParameterLayoutMismatch { function: usize },
    #[error("AWBC function {function} has invalid kind/flag producer roles: {source}")]
    InvalidFunctionRoles {
        function: usize,
        #[source]
        source: AwbcFunctionRoleError,
    },
    #[error("AWBC frame layout {layout} exceeds `{budget}` budget")]
    FrameBudgetExceeded { layout: usize, budget: &'static str },
    #[error("AWBC signature {signature} exceeds `{budget}` budget")]
    SignatureBudgetExceeded {
        signature: usize,
        budget: &'static str,
    },
    #[error("AWBC effect set {effect_set} is not strictly sorted and unique")]
    NonCanonicalEffectSet { effect_set: usize },
    #[error("AWBC capability `{capability}` is not allowed")]
    CapabilityDenied { capability: String },
    #[error("AWBC effect `{effect}` is not allowed")]
    EffectDenied { effect: String },
    #[error("AWBC effect identifier {effect} is invalid: {source}")]
    InvalidEffectIdentity {
        effect: u32,
        source: arcweft_id::EffectIdError,
    },
    #[error("AWBC pattern graph contains a cycle at pattern {pattern}")]
    PatternCycle { pattern: usize },
    #[error("AWBC pattern graph exceeds depth {limit} at pattern {pattern}")]
    PatternDepthExceeded { pattern: usize, limit: usize },
    #[error("AWBC pattern {pattern} binds register {register} more than once")]
    DuplicatePatternBindingTarget { pattern: usize, register: u32 },
    #[error("AWBC register {register} is out of bounds in function {function}, block {block}")]
    RegisterOutOfBounds {
        function: usize,
        block: usize,
        register: u32,
    },
    #[error("AWBC register {register} may be uninitialized in function {function}, block {block}")]
    UninitializedRegister {
        function: usize,
        block: usize,
        register: u32,
    },
    #[error("AWBC scope operation is invalid in function {function}, block {block}: {message}")]
    ScopeDiscipline {
        function: usize,
        block: usize,
        message: String,
    },
    #[error(
        "AWBC control-flow target block {target} escapes function {function} from block {block}"
    )]
    ControlFlowEscapesFunction {
        function: usize,
        block: usize,
        target: u32,
    },
    #[error("AWBC block {block} in function {function} is unreachable")]
    UnreachableBlock { function: usize, block: usize },
    #[error("AWBC loop backedge {block}->{target} is missing a loop safe point")]
    BackedgeWithoutSafePoint { block: usize, target: u32 },
    #[error("AWBC resume point {resume} does not match {at}")]
    ResumePointMismatch { resume: u32, at: String },
    #[error("AWBC safe point for block {block} is {actual:?}, expected {expected:?}")]
    SafePointMismatch {
        block: usize,
        actual: super::schema::AwbcSafePointKind,
        expected: super::schema::AwbcSafePointKind,
    },
    #[error("AWBC type mismatch at {at}: expected type {expected}, found {actual}")]
    TypeMismatch {
        at: String,
        expected: u32,
        actual: u32,
    },
    #[error("AWBC callable argument count mismatch at {at}: expected {expected}, found {actual}")]
    ArgumentCountMismatch {
        at: String,
        expected: usize,
        actual: usize,
    },
    #[error("AWBC callable result shape does not match destination at {at}")]
    ResultShapeMismatch { at: String },
    #[error("AWBC function {caller} does not declare all effects required by {callee}")]
    EffectSetMismatch { caller: usize, callee: String },
    #[error("AWBC entry {entry} signature does not match target function {function}")]
    EntrypointSignatureMismatch { entry: usize, function: u32 },
    #[error("AWBC source-map entry {entry} has invalid span {start}..{end}")]
    InvalidSourceSpan { entry: usize, start: u32, end: u32 },
    #[error("AWBC source/display map has duplicate identity at entry {entry}")]
    DuplicateMapIdentity { entry: usize },
    #[error("AWBC audio payload for effect plan {effect} is malformed: {message}")]
    MalformedAudioPayload { effect: usize, message: String },
    #[error("AWBC payload for effect plan {effect} is malformed: {message}")]
    MalformedEffectPayload { effect: usize, message: String },
    #[error("AWBC verifier exceeds `{budget}` budget")]
    BudgetExceeded { budget: &'static str },
    #[error("AWBC semantic invariant failed at {at}: {message}")]
    InvalidInvariant { at: String, message: String },
}

impl AwbcProgram {
    /// Seals post-lowering cleanup contours with this program's own fixed-point
    /// CFG facts. Conditional source facts may narrow after continuation
    /// distribution; definite facts cannot change. Structural/code validation
    /// completes before any annotation is changed. Full product admission uses
    /// `verify` after construction.
    pub fn seal_assignment_displacements(
        &mut self,
        budget: AwbcVerifyBudget,
        context: AwbcVerifyContext<'_>,
    ) -> Result<(), AwbcVerifyError> {
        let updates = structure::assignment_displacement_updates(self, budget, context)?;
        for (instruction, displacement) in updates {
            let super::schema::AwbcInstruction::Assign {
                displacement: target,
                ..
            } = &mut self.instructions[instruction]
            else {
                unreachable!("validated assignment instruction retains its identity");
            };
            *target = displacement;
        }
        Ok(())
    }

    pub fn verify(
        &self,
        budget: AwbcVerifyBudget,
        context: AwbcVerifyContext<'_>,
    ) -> Result<(), AwbcVerifyError> {
        structure::verify_program(self, budget, context, None)
    }

    /// Reports whether every value admitted by an AWBC runtime type can be copied.
    ///
    /// This uses the same type-graph ownership rule enforced by `CopyValue`, so
    /// AWBC producers can preserve unrestricted local values without
    /// duplicating verifier policy.
    #[must_use]
    pub fn runtime_type_permits_copy(&self, ty: AwbcTypeId) -> bool {
        code::runtime_type_permits_copy(self, ty, 0)
    }
}
