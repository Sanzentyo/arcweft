#![allow(
    clippy::too_many_lines,
    reason = "AWBC verifier walks complete instruction and terminator families with shared dataflow state"
)]

mod assignment;
pub(super) use assignment::AssignmentAdmission;
mod callable_copy;
mod copy_proof;
mod format;
mod register_proofs;
mod resume;

use register_proofs::RegisterProofs;
pub(super) use resume::FunctionResume;
use resume::ResumeBudget;

use super::structure::{
    Verifier, block_is_in_function, check_index, check_string, checked_range, effect_set_is_subset,
    types_compatible,
};
use super::{AwbcContextIntrinsicError, AwbcVerifyError};
use crate::awbc::schema::{
    AwbcAgentTypeShape, AwbcBinaryOp, AwbcBindMode, AwbcBlockId, AwbcConstant, AwbcDeferOwner,
    AwbcDialogueValueRole, AwbcDropPolicy, AwbcEffectSetId, AwbcFrameLayout, AwbcFrameSlotRole,
    AwbcFunctionFlag, AwbcFunctionKind, AwbcHostTaskPlanKind, AwbcInstruction, AwbcMutablePlace,
    AwbcPattern, AwbcPatternId, AwbcPatternRest, AwbcProgram, AwbcProjectCallAttachedPresence,
    AwbcProjectCallOperandMode, AwbcProjectCallOrdinaryMaterialization, AwbcRegisterId,
    AwbcResumePointId, AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcSafePointKind, AwbcScopeId,
    AwbcSignatureId, AwbcTerminator, AwbcTraitReceiverMode, AwbcTypeId, AwbcUnaryOp,
    AwbcUnsignedIntKind, AwbcVariantIdentity,
};
use crate::pattern::RuntimeBuiltinVariantCaseIdentity;
use crate::plan::{
    RuntimeAgentTypeProjection, RuntimeCallableAttachedContract, RuntimeCallableDefault,
    RuntimeCallableParameterKind, RuntimeCallablePosition, RuntimeCallableRetainedRole,
    RuntimeCallableStateDefinition, RuntimeCallableTransition, RuntimePlanSequenceKind,
    RuntimeSequenceMutation, RuntimeValueOwnershipRequirement,
};
use crate::value::{
    RuntimeAgentField, RuntimeAgentFieldResult, RuntimeAgentFieldValue, RuntimeAgentSignatureError,
    RuntimeAgentTypeContext, RuntimeAgentTypeOperand, RuntimeCapacityFamily,
    RuntimeCapacityOperation, RuntimeCharacterDialogueProducerId, RuntimeDialogueOpaqueRole,
    RuntimeIntrinsic, RuntimePlaceInitialization, RuntimeReductionProducer,
};
use arcweft_interaction_model::dialogue::{
    CharacterDialogueOperation, CharacterDialoguePatchOperation,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[cfg(test)]
mod capacity_tests;
#[cfg(test)]
mod collection_tests;
#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod numeric_tests;
#[cfg(test)]
mod string_tests;

#[derive(Clone, Debug, Eq, PartialEq)]
struct FlowState {
    initialized: Vec<RuntimePlaceInitialization>,
    moved_fields: BTreeMap<
        (AwbcRegisterId, Vec<crate::value::RuntimeRecordFieldId>),
        RuntimePlaceInitialization,
    >,
    copy_proofs: RegisterProofs,
    scopes: Vec<AwbcScopeId>,
    format_attempts: Vec<format::FormatAttemptFlowState>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::awbc) enum CopyProof {
    Copyable,
    Affine,
    Tuple(Vec<CopyProof>),
    Record(Vec<CopyProof>),
    Variant {
        case: u32,
        payload: Option<Box<CopyProof>>,
    },
    Sequence(Vec<CopyProof>),
    UniformSequence(Box<CopyProof>),
    Function(Vec<CopyProof>),
}

impl CopyProof {
    fn permits_copy(&self) -> bool {
        match self {
            Self::Copyable => true,
            Self::Affine => false,
            Self::Tuple(values)
            | Self::Record(values)
            | Self::Sequence(values)
            | Self::Function(values) => values.iter().all(Self::permits_copy),
            Self::UniformSequence(item) => item.permits_copy(),
            Self::Variant { payload, .. } => payload.as_deref().is_none_or(Self::permits_copy),
        }
    }

    fn compact(self) -> Self {
        // Producer shape is needed after mutation, projection and resumption.
        // Static Copy types are compacted at the original output row instead.
        match self {
            Self::UniformSequence(ref item) if item.permits_copy() => Self::Copyable,
            _ => self,
        }
    }

    fn merge(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Copyable, Self::Copyable) => Self::Copyable,
            (Self::Tuple(left), Self::Tuple(right)) if left.len() == right.len() => {
                Self::Tuple(left.iter().zip(right).map(|(a, b)| a.merge(b)).collect()).compact()
            }
            (Self::Record(left), Self::Record(right)) if left.len() == right.len() => {
                Self::Record(left.iter().zip(right).map(|(a, b)| a.merge(b)).collect()).compact()
            }
            (Self::Sequence(left), Self::Sequence(right)) if left.len() == right.len() => {
                Self::Sequence(left.iter().zip(right).map(|(a, b)| a.merge(b)).collect()).compact()
            }
            (Self::Function(left), Self::Function(right)) if left.len() == right.len() => {
                Self::Function(left.iter().zip(right).map(|(a, b)| a.merge(b)).collect()).compact()
            }
            (
                Self::Variant {
                    case: left_case,
                    payload: left,
                },
                Self::Variant {
                    case: right_case,
                    payload: right,
                },
            ) if left_case == right_case => Self::Variant {
                case: *left_case,
                payload: match (left, right) {
                    (Some(left), Some(right)) => Some(Box::new(left.merge(right))),
                    (None, None) => None,
                    _ => return Self::Affine,
                },
            }
            .compact(),
            (
                Self::Sequence(_) | Self::UniformSequence(_),
                Self::Sequence(_) | Self::UniformSequence(_),
            ) => {
                Self::UniformSequence(Box::new(self.sequence_item().merge(&other.sequence_item())))
            }
            _ if self.permits_copy() && other.permits_copy() => Self::Copyable,
            _ => Self::Affine,
        }
    }

    fn element(&self, ordinal: usize) -> Option<Self> {
        match self {
            Self::Tuple(values) | Self::Record(values) | Self::Sequence(values) => {
                values.get(ordinal).cloned()
            }
            Self::Copyable => Some(Self::Copyable),
            Self::UniformSequence(item) => Some((**item).clone()),
            Self::Affine | Self::Function(_) | Self::Variant { .. } => None,
        }
    }

    fn sequence_item(&self) -> Self {
        match self {
            Self::Copyable => Self::Copyable,
            Self::Sequence(values) => values
                .iter()
                .cloned()
                .reduce(|left, right| left.merge(&right))
                .unwrap_or(Self::Copyable),
            Self::UniformSequence(item) => (**item).clone(),
            _ => Self::Affine,
        }
    }
}

fn block_index_to_u32(index: usize) -> u32 {
    u32::try_from(index).expect("AWBC block indices originate from u32 ids")
}

pub(super) fn verify_code(
    verifier: &Verifier<'_, '_>,
    admission: &mut AssignmentAdmission<'_>,
    mut resumes: Option<&mut Vec<FunctionResume>>,
) -> Result<(), AwbcVerifyError> {
    let attempts = format::format_attempt_catalog(verifier.program)?;
    let mut remaining = ResumeBudget(verifier.budget.resume_proof_nodes);
    for function in 0..verifier.program.functions.len() {
        let resume = verify_function(verifier, function, &attempts, admission, &mut remaining)?;
        if let Some(output) = &mut resumes {
            output.push(resume);
        }
    }
    Ok(())
}

/// Standalone frame checks have no immutable Product lease. They run the
/// same transfer and projection once for the selected function.
pub(super) fn standalone_resume_requirements(
    verifier: &Verifier<'_, '_>,
    function: usize,
) -> Result<FunctionResume, AwbcVerifyError> {
    let attempts = format::format_attempt_catalog(verifier.program)?;
    verify_function(
        verifier,
        function,
        &attempts,
        &mut AssignmentAdmission::Sealed,
        &mut ResumeBudget(verifier.budget.resume_proof_nodes),
    )
}

fn verify_dialogue_effect_callable_state<'a>(
    program: &'a AwbcProgram,
    state_id: crate::runtime_id::RuntimeCallableStateId,
    capture_types: &[AwbcTypeId],
    at: &str,
) -> Result<
    &'a crate::plan::RuntimeCallableStateDefinition<
        AwbcTypeId,
        crate::awbc::schema::AwbcFunctionId,
    >,
    AwbcVerifyError,
> {
    let state = program
        .callable_states
        .get(state_id.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback state is absent".to_owned(),
        })?;
    let function_type = program
        .runtime_types
        .get(state.function_type.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback function type is absent".to_owned(),
        })?;
    let AwbcRuntimeTypeShape::Function {
        parameters, result, ..
    } = function_type.shape()
    else {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback state does not have a function type".to_owned(),
        });
    };
    if !parameters.is_empty()
        || !matches!(
            runtime_shape(program, *result),
            Some(AwbcRuntimeTypeShape::Unit)
        )
        || state.result != *result
        || !state.parameters.is_empty()
        || !matches!(state.attached, RuntimeCallableAttachedContract::None)
        || state.position != RuntimeCallablePosition::Unapplied
        || state.retained.len() != capture_types.len()
        || state.retained.iter().zip(capture_types).enumerate().any(
            |(position, (retained, expected))| {
                retained.ty != *expected
                    || retained.role
                        != (RuntimeCallableRetainedRole::Capture {
                            position: u32::try_from(position).unwrap_or(u32::MAX),
                        })
            },
        )
    {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback state does not match its closed capture ABI"
                .to_owned(),
        });
    }
    let RuntimeCallableTransition::Invoke {
        function,
        captures,
        arguments,
    } = &state.transition
    else {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback state does not invoke a body".to_owned(),
        });
    };
    if !arguments.is_empty() || captures.len() != capture_types.len() {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback invocation is not a zero-argument closure"
                .to_owned(),
        });
    }
    let target = program.functions.get(function.index()).ok_or_else(|| {
        AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback body is absent".to_owned(),
        }
    })?;
    if target.kind != AwbcFunctionKind::Ordinary {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback body is not ordinary".to_owned(),
        });
    }
    let signature = program
        .signatures
        .get(target.signature.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback body signature is absent".to_owned(),
        })?;
    if signature.result != Some(state.result) || signature.params.as_slice() != capture_types {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "dialogue effect callback body signature disagrees with its state".to_owned(),
        });
    }
    Ok(state)
}

fn verify_function(
    verifier: &Verifier<'_, '_>,
    function_index: usize,
    attempts: &format::FormatAttemptCatalog<'_>,
    admission: &mut AssignmentAdmission<'_>,
    remaining: &mut ResumeBudget,
) -> Result<FunctionResume, AwbcVerifyError> {
    let program = verifier.program;
    let function = &program.functions[function_index];
    let layout = &program.frame_layouts[function.frame_layout.index()];
    validate_function_input_ownership(verifier, function_index)?;
    let block_range = checked_range(
        function.blocks,
        program.blocks.len(),
        "blocks",
        &format!("function {function_index}"),
    )?;
    let first = block_range.start;
    let mut states = vec![None::<FlowState>; block_range.len()];
    let static_copy = layout
        .slots
        .iter()
        .map(|slot| runtime_type_permits_copy(program, slot.ty, 0))
        .collect::<Vec<_>>();
    let mut initial = FlowState {
        initialized: vec![RuntimePlaceInitialization::Uninitialized; layout.slots.len()],
        moved_fields: BTreeMap::new(),
        copy_proofs: static_copy
            .iter()
            .map(|&permits_copy| {
                if permits_copy {
                    CopyProof::Copyable
                } else {
                    CopyProof::Affine
                }
            })
            .collect(),
        scopes: Vec::new(),
        format_attempts: Vec::new(),
    };
    for (slot, initialized) in layout.slots.iter().zip(&mut initial.initialized) {
        *initialized = if matches!(
            slot.role,
            AwbcFrameSlotRole::Parameter | AwbcFrameSlotRole::RuntimeState
        ) {
            RuntimePlaceInitialization::Initialized
        } else {
            RuntimePlaceInitialization::Uninitialized
        };
    }
    for (row, parameter) in function
        .input_ownership
        .iter()
        .zip(positional_parameter_registers(layout))
    {
        if row.requirement == RuntimeValueOwnershipRequirement::Unrestricted {
            initial.copy_proofs[parameter.index()] = CopyProof::Copyable;
        }
    }
    states[function.entry_block.index() - first] = Some(initial);
    let mut queue = VecDeque::from([function.entry_block.index()]);
    let mut steps = 0_usize;
    let mut edges = 0_usize;

    while let Some(block_index) = queue.pop_front() {
        steps = steps.saturating_add(1);
        if steps > verifier.budget.dataflow_steps {
            return Err(AwbcVerifyError::BudgetExceeded {
                budget: "dataflow_steps",
            });
        }
        let mut state = states[block_index - first]
            .clone()
            .expect("queued AWBC block has an incoming state");
        verify_entry_safe_point(verifier, function_index, block_index)?;
        let block = &program.blocks[block_index];
        let instruction_range = checked_range(
            block.instructions,
            program.instructions.len(),
            "instructions",
            &format!("block {block_index}"),
        )?;
        for instruction_index in instruction_range {
            apply_instruction(
                verifier,
                function_index,
                block_index,
                instruction_index,
                &mut state,
                attempts,
                &mut steps,
            )?;
        }
        let successors = apply_terminator(
            verifier,
            function_index,
            block_index,
            &block.terminator,
            &state,
            &mut steps,
        )?;
        edges = edges.saturating_add(successors.len());
        if edges > verifier.budget.cfg_edges {
            return Err(AwbcVerifyError::BudgetExceeded {
                budget: "cfg_edges",
            });
        }
        for (target, incoming) in successors {
            if target <= block_index {
                let safe_point = program.blocks[target].safe_point;
                if safe_point != AwbcSafePointKind::LoopBackedge {
                    return Err(AwbcVerifyError::BackedgeWithoutSafePoint {
                        block: block_index,
                        target: block_index_to_u32(target),
                    });
                }
            }
            merge_state(
                verifier,
                function_index,
                target,
                incoming,
                &mut states,
                &mut queue,
            )?;
        }
    }

    // Cleanup annotations are checked only after the initialization lattice
    // reaches its fixed point. Early visits may still have a definite fact
    // that becomes conditional when another predecessor/backedge arrives.
    // Only this final walk may publish resume obligations. A loop or a
    // later incoming edge can weaken an early Copy proof.
    let mut resume = FunctionResume::default();
    for (block_index, state) in block_range.zip(states) {
        let mut state = state.ok_or(AwbcVerifyError::UnreachableBlock {
            function: function_index,
            block: block_index,
        })?;
        steps = steps.saturating_add(1);
        if steps > verifier.budget.dataflow_steps {
            return Err(AwbcVerifyError::BudgetExceeded {
                budget: "dataflow_steps",
            });
        }
        let block = &program.blocks[block_index];
        let instruction_range = checked_range(
            block.instructions,
            program.instructions.len(),
            "instructions",
            &format!("block {block_index}"),
        )?;
        resume.observe(block_index, 0, &mut state, &static_copy, remaining)?;
        for (offset, instruction_index) in instruction_range.enumerate() {
            if let AwbcInstruction::Assign {
                place,
                displacement,
                ..
            } = &program.instructions[instruction_index]
            {
                assignment::verify_displacement(
                    verifier,
                    function_index,
                    block_index,
                    instruction_index,
                    place,
                    displacement,
                    &state,
                    admission,
                )?;
            }
            apply_instruction(
                verifier,
                function_index,
                block_index,
                instruction_index,
                &mut state,
                attempts,
                &mut steps,
            )?;
            resume.observe(
                block_index,
                block_index_to_u32(offset + 1),
                &mut state,
                &static_copy,
                remaining,
            )?;
        }
    }
    Ok(resume)
}

fn validate_function_input_ownership(
    verifier: &Verifier<'_, '_>,
    function_index: usize,
) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    let function = &program.functions[function_index];
    let at = format!("function {function_index} input ownership");
    let signature = program
        .signatures
        .get(function.signature.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.clone(),
            message: "function signature is absent".to_owned(),
        })?;
    let layout = program
        .frame_layouts
        .get(function.frame_layout.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.clone(),
            message: "function frame layout is absent".to_owned(),
        })?;
    let parameters = positional_parameter_registers(layout);
    if parameters.len() != signature.params.len()
        || function.input_ownership.len() != signature.params.len()
    {
        return Err(AwbcVerifyError::InvalidInvariant {
            at,
            message: "input ownership rows do not match the positional function ABI".to_owned(),
        });
    }
    let entry = program
        .blocks
        .get(function.entry_block.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.clone(),
            message: "entry block is absent".to_owned(),
        })?;
    let instructions = checked_range(
        entry.instructions,
        program.instructions.len(),
        "instructions",
        &at,
    )?;

    let mut prologue_offset = 0;
    let mut retained = 0u32;
    let mut supplied = 0u32;
    let mut parameter_phase = false;
    for (position, (row, parameter)) in function.input_ownership.iter().zip(parameters).enumerate()
    {
        if !row.source.accepts_transfer(row.transfer) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: format!("input {position} transfer does not match its source role"),
            });
        }
        match row.source {
            crate::plan::RuntimeFunctionInputSource::Capture { position: ordinal }
            | crate::plan::RuntimeFunctionInputSource::CapturedParameter {
                position: ordinal,
                ..
            } if !parameter_phase && ordinal == retained => {
                retained =
                    retained
                        .checked_add(1)
                        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "retained input ordinal overflows".to_owned(),
                        })?;
            }
            crate::plan::RuntimeFunctionInputSource::Parameter {
                position: ordinal, ..
            } if ordinal == supplied => {
                parameter_phase = true;
                supplied =
                    supplied
                        .checked_add(1)
                        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "parameter input ordinal overflows".to_owned(),
                        })?;
            }
            _ => {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: format!("input {position} has a noncanonical source role or ordinal"),
                });
            }
        }
        if !row.source.accepts_local_origin(row.origin) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: format!("input {position} origin does not match its source role"),
            });
        }
        let mut required = BTreeSet::new();
        for target in &row.unrestricted_bindings {
            if !required.insert(*target) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: format!(
                        "input {position} repeats unrestricted binding register {}",
                        target.0
                    ),
                });
            }
        }
        let Some(pattern) = row.pattern else {
            if !required.is_empty() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: format!(
                        "input {position} names unrestricted bindings without a pattern"
                    ),
                });
            }
            continue;
        };
        if program.patterns.get(pattern.index()).is_none() {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: format!("input {position} references absent pattern {}", pattern.0),
            });
        }
        let mut targets = BTreeSet::new();
        validate_unique_pattern_binding_targets(
            program,
            pattern,
            pattern,
            &mut targets,
            0,
            verifier.budget.pattern_depth,
        )?;
        for target in &targets {
            if layout.slots.get(target.index()).map(|slot| slot.role)
                != Some(AwbcFrameSlotRole::Local)
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: format!(
                        "input {position} pattern register {} is not a local binding",
                        target.0
                    ),
                });
            }
        }
        for target in &required {
            if !targets.contains(target) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: format!(
                        "input {position} unrestricted register {} is not produced by its pattern",
                        target.0
                    ),
                });
            }
        }
        let matching_prologue = instructions
            .clone()
            .filter(|instruction| {
                matches!(
                    &program.instructions[*instruction],
                    AwbcInstruction::BindPattern {
                        pattern: actual_pattern,
                        value,
                        mode: AwbcBindMode::Declare,
                    } if *actual_pattern == pattern && *value == parameter
                )
            })
            .count();
        let expected_instruction = instructions
            .clone()
            .nth(prologue_offset)
            .map(|index| &program.instructions[index]);
        if matching_prologue != 1
            || !matches!(
                expected_instruction,
                Some(AwbcInstruction::BindPattern {
                    pattern: actual_pattern,
                    value,
                    mode: AwbcBindMode::Declare,
                }) if *actual_pattern == pattern && *value == parameter
            )
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: format!(
                    "input {position} pattern is not bound exactly once in its ABI prologue"
                ),
            });
        }
        prologue_offset += 1;
    }
    Ok(())
}

fn positional_parameter_registers(layout: &AwbcFrameLayout) -> Vec<AwbcRegisterId> {
    layout
        .slots
        .iter()
        .enumerate()
        .filter_map(|(register, slot)| {
            (slot.role == AwbcFrameSlotRole::Parameter)
                .then(|| u32::try_from(register).ok().map(AwbcRegisterId))
                .flatten()
        })
        .collect()
}

/// Only the designated ABI prologue may mint the selected deep-Copy binding
/// facts. The VM checks these same leaves before admitting the input frame.
fn assign_input_pattern_copy_proofs(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    instruction_index: usize,
    state: &mut FlowState,
) {
    let function_row = &verifier.program.functions[function];
    if block != function_row.entry_block.index() {
        return;
    }
    let start = verifier.program.blocks[block].instructions.start as usize;
    let mut prologue_offset = 0;
    for row in &function_row.input_ownership {
        if row.pattern.is_none() {
            continue;
        }
        if start.checked_add(prologue_offset) == Some(instruction_index) {
            for target in &row.unrestricted_bindings {
                state.copy_proofs[target.index()] = CopyProof::Copyable;
            }
            return;
        }
        prologue_offset += 1;
    }
}

fn verify_entry_safe_point(
    verifier: &Verifier<'_, '_>,
    function_index: usize,
    block_index: usize,
) -> Result<(), AwbcVerifyError> {
    let function = &verifier.program.functions[function_index];
    if block_index != function.entry_block.index() {
        return Ok(());
    }
    let expected = match function.kind {
        AwbcFunctionKind::Flow => AwbcSafePointKind::FlowEntry,
        AwbcFunctionKind::Ordinary
        | AwbcFunctionKind::PureHelper
        | AwbcFunctionKind::TraitMethod
        | AwbcFunctionKind::Synthetic
        | AwbcFunctionKind::GeneratorProducer
        | AwbcFunctionKind::StreamTransform
        | AwbcFunctionKind::LineActivation
        | AwbcFunctionKind::LineTask
        | AwbcFunctionKind::ProgramTask
        | AwbcFunctionKind::LineCancellationHandler => AwbcSafePointKind::CallableBoundary,
    };
    let actual = verifier.program.blocks[block_index].safe_point;
    if actual != expected {
        return Err(AwbcVerifyError::SafePointMismatch {
            block: block_index,
            actual,
            expected,
        });
    }
    Ok(())
}

fn merge_state(
    verifier: &Verifier<'_, '_>,
    function_index: usize,
    target: usize,
    incoming: FlowState,
    states: &mut [Option<FlowState>],
    queue: &mut VecDeque<usize>,
) -> Result<(), AwbcVerifyError> {
    let target_id = block_index_to_u32(target);
    if !block_is_in_function(verifier, function_index, AwbcBlockId(target_id)) {
        return Err(AwbcVerifyError::ControlFlowEscapesFunction {
            function: function_index,
            block: target,
            target: target_id,
        });
    }
    let local = target - verifier.program.functions[function_index].blocks.start as usize;
    match &mut states[local] {
        None => {
            states[local] = Some(incoming);
            queue.push_back(target);
        }
        Some(current) => {
            if current.scopes != incoming.scopes {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function: function_index,
                    block: target,
                    message: "control-flow predecessors have different scope stacks".to_owned(),
                });
            }
            if current.format_attempts != incoming.format_attempts {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: format!("function {function_index} block {target}"),
                    message: "control-flow predecessors have different format attempt states"
                        .to_owned(),
                });
            }
            let mut changed = false;
            let keys = current
                .moved_fields
                .keys()
                .chain(incoming.moved_fields.keys())
                .cloned()
                .collect::<BTreeSet<_>>();
            for key in keys {
                let previous = current
                    .moved_fields
                    .get(&key)
                    .copied()
                    .unwrap_or(RuntimePlaceInitialization::Initialized);
                let other = incoming
                    .moved_fields
                    .get(&key)
                    .copied()
                    .unwrap_or(RuntimePlaceInitialization::Initialized);
                let merged = previous.join(other);
                changed |= merged != previous;
                if merged == RuntimePlaceInitialization::Initialized {
                    current.moved_fields.remove(&key);
                } else {
                    current.moved_fields.insert(key, merged);
                }
            }
            for (current, incoming) in current.initialized.iter_mut().zip(incoming.initialized) {
                let merged = current.join(incoming);
                changed |= merged != *current;
                *current = merged;
            }
            changed |= current.copy_proofs.merge(&incoming.copy_proofs);
            if changed {
                queue.push_back(target);
            }
        }
    }
    Ok(())
}

fn sequence_place_item_type(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    place: &AwbcMutablePlace,
    state: &FlowState,
    at: &str,
    operation: RuntimeSequenceMutation,
) -> Result<(AwbcRegisterId, AwbcTypeId), AwbcVerifyError> {
    let program = verifier.program;
    let (base, sequence_ty) = mutable_place_type(
        verifier,
        function,
        block,
        place,
        state,
        MutablePlaceAccess::Read,
        at,
    )?;
    let Some(AwbcRuntimeTypeShape::Sequence { kind, item }) = runtime_shape(program, sequence_ty)
    else {
        return invalid_type(at, "mutable sequence receiver place");
    };
    if !kind.admits_mutation(operation) {
        return invalid_type(at, "sequence family permitting the selected mutation");
    }
    let item = *item;
    let receiver_role = function_layout(verifier, function)
        .slots
        .get(base.index())
        .map(|slot| slot.role);
    if !matches!(
        receiver_role,
        Some(AwbcFrameSlotRole::Parameter | AwbcFrameSlotRole::Local)
    ) {
        return invalid_type(at, "writable local or parameter receiver place");
    }
    Ok((base, item))
}

fn apply_instruction(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    instruction_index: usize,
    state: &mut FlowState,
    attempts: &format::FormatAttemptCatalog<'_>,
    steps: &mut usize,
) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    let instruction = &program.instructions[instruction_index];
    let at = format!("instruction {instruction_index}");
    match instruction {
        AwbcInstruction::Nop => {}
        AwbcInstruction::LoadConst { dst, constant } => {
            check_index(program.constants.len(), constant.0, "constants", &at)?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            if !constant_matches_type(program, &program.constants[constant.index()], dst_ty, 0) {
                return invalid_type(&at, "constant compatible with destination register");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::ReadRegistry { dst, key, kind } => {
            use crate::effect::RuntimeRegistryReadKind;
            use arcweft_id::LifetimeScopeKind;

            if program.functions[function].kind == AwbcFunctionKind::PureHelper {
                return invalid_type(&at, "execution context for a lifetime registry read");
            }
            if !matches!(
                key.scope(),
                LifetimeScopeKind::Flow | LifetimeScopeKind::Line
            ) {
                return invalid_type(&at, "registry read selecting a Flow or Line activation");
            }
            let result = register_type(verifier, function, block, *dst)?;
            if state.initialized[dst.index()] != RuntimePlaceInitialization::Uninitialized {
                return invalid_type(&at, "vacant destination for a registry read");
            }
            if *kind == RuntimeRegistryReadKind::Optional
                && program
                    .builtin_variant_payload_item(
                        result,
                        RuntimeBuiltinVariantCaseIdentity::OptionSome,
                    )
                    .is_none()
            {
                return invalid_type(
                    &at,
                    "canonical Option destination for an optional registry read",
                );
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::Move { dst, src } => {
            let src_ty = read_register(verifier, function, block, *src, state)?;
            let copy_proof = state.copy_proofs[src.index()].clone();
            let dst_ty = register_type(verifier, function, block, *dst)?;
            // A Never register has no runtime inhabitant. Its coercion
            // records the destination type of a non-resuming expression.
            if !matches!(
                runtime_shape(program, src_ty),
                Some(AwbcRuntimeTypeShape::Never)
            ) {
                require_compatible(program, dst_ty, src_ty, &at)?;
            }
            write_register(verifier, function, block, *dst, state)?;
            state.copy_proofs[dst.index()] = copy_proof;
            if dst != src {
                clear_register(verifier, function, block, *src, state)?;
            }
        }
        AwbcInstruction::CopyValue { dst, src } => {
            let src_ty = read_register(verifier, function, block, *src, state)?;
            let copy_proof = state.copy_proofs[src.index()].clone();
            if !copy_proof.permits_copy() {
                return Err(AwbcVerifyError::CopyWithoutProof {
                    instruction: instruction_index,
                    register: *src,
                });
            }
            let dst_ty = register_type(verifier, function, block, *dst)?;
            require_compatible(program, dst_ty, src_ty, &at)?;
            write_register(verifier, function, block, *dst, state)?;
            state.copy_proofs[dst.index()] = copy_proof;
        }
        AwbcInstruction::RequireUnrestricted { value } => {
            read_register(verifier, function, block, *value, state)?;
            state.copy_proofs[value.index()] = CopyProof::Copyable;
        }
        AwbcInstruction::Clear { register } => {
            let ty = read_register(verifier, function, block, *register, state)?;
            if !runtime_type_permits_copy(program, ty, 0) {
                return invalid_type(&at, "recursively unrestricted Clear source");
            }
            clear_register(verifier, function, block, *register, state)?;
        }
        AwbcInstruction::EnterScope { scope } => {
            let layout = function_layout(verifier, function);
            let definition = layout.scopes.get(scope.index()).ok_or_else(|| {
                AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: format!("scope {} has no frame definition", scope.0),
                }
            })?;
            if definition.parent != state.scopes.last().copied() {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: format!("scope {} has a different lexical parent", scope.0),
                });
            }
            if state.scopes.contains(scope) {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: format!("scope {} is entered twice", scope.0),
                });
            }
            if state.scopes.len() + 1 > layout.max_scope_depth as usize {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: "scope depth exceeds frame layout".to_owned(),
                });
            }
            state.scopes.push(*scope);
        }
        AwbcInstruction::ExitScope { scope } => {
            if state.scopes.last() != Some(scope) {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: format!("scope {} is not the active scope", scope.0),
                });
            }
            state.scopes.pop();
            let depth =
                u32::try_from(state.scopes.len()).map_err(|_| AwbcVerifyError::BudgetExceeded {
                    budget: "scope_depth",
                })?;
            for (index, slot) in function_layout(verifier, function).slots.iter().enumerate() {
                if slot.scope_depth > depth
                    && !matches!(
                        slot.role,
                        AwbcFrameSlotRole::Parameter | AwbcFrameSlotRole::RuntimeState
                    )
                {
                    state.initialized[index] = RuntimePlaceInitialization::Uninitialized;
                    state.copy_proofs[index] = CopyProof::Affine;
                }
            }
        }
        AwbcInstruction::BindPattern {
            pattern,
            value,
            mode,
        } => {
            let value_ty = read_register(verifier, function, block, *value, state)?;
            let value_proof = state.copy_proofs[value.index()].clone();
            let mut binding_targets = BTreeSet::new();
            validate_unique_pattern_binding_targets(
                program,
                *pattern,
                *pattern,
                &mut binding_targets,
                0,
                verifier.budget.pattern_depth,
            )?;
            if binding_targets.contains(value) {
                return invalid_type(&at, "pattern binding targets distinct from consumed source");
            }
            validate_pattern(
                verifier,
                function,
                block,
                *pattern,
                value_ty,
                Some(*mode),
                state,
                0,
                steps,
            )?;
            assign_pattern_copy_proofs(
                verifier,
                function,
                block,
                *pattern,
                value_ty,
                &value_proof,
                state,
                0,
            )?;
            assign_input_pattern_copy_proofs(verifier, function, block, instruction_index, state);
            if *mode == AwbcBindMode::Guard {
                if binding_targets
                    .iter()
                    .any(|target| !state.copy_proofs[target.index()].permits_copy())
                {
                    return invalid_type(
                        &at,
                        "guard bindings require producer-proven unrestricted values",
                    );
                }
            } else {
                clear_register(verifier, function, block, *value, state)?;
            }
        }
        AwbcInstruction::TestPattern {
            dst,
            pattern,
            value,
        } => {
            let value_ty = read_register(verifier, function, block, *value, state)?;
            validate_pattern(
                verifier, function, block, *pattern, value_ty, None, state, 0, steps,
            )?;
            require_type_kind(verifier, function, block, *dst, is_bool, "bool", &at)?;
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::MakeTuple { dst, items } => {
            check_args_budget(verifier, items.len())?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            let traversal;
            let types: &[AwbcTypeId] = match runtime_shape(program, dst_ty) {
                Some(AwbcRuntimeTypeShape::Tuple(types)) => types,
                Some(AwbcRuntimeTypeShape::Traversal { source, mapping }) => {
                    traversal = [*source, *mapping];
                    &traversal
                }
                _ => return invalid_type(&at, "tuple destination"),
            };
            if types.len() != items.len() {
                return argument_count(&at, types.len(), items.len());
            }
            for (item, expected) in items.iter().zip(types) {
                let actual = read_register(verifier, function, block, *item, state)?;
                require_compatible(program, *expected, actual, &at)?;
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::MakeSequence { dst, items } => {
            check_args_budget(verifier, items.len())?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            let (item_ty, expected_len) = match runtime_shape(program, dst_ty) {
                Some(AwbcRuntimeTypeShape::Sequence { item: item_ty, .. }) => (*item_ty, None),
                Some(AwbcRuntimeTypeShape::Array { item, length }) => {
                    let expected = length
                        .constant()
                        .and_then(|length| usize::try_from(length).ok())
                        .ok_or_else(|| AwbcVerifyError::ResultShapeMismatch { at: at.clone() })?;
                    (*item, Some(expected))
                }
                _ => return invalid_type(&at, "sequence destination"),
            };
            if expected_len.is_some_and(|expected| expected != items.len()) {
                return argument_count(&at, expected_len.unwrap_or_default(), items.len());
            }
            for item in items {
                let actual = read_register(verifier, function, block, *item, state)?;
                require_compatible(program, item_ty, actual, &at)?;
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::RepeatSequence { dst, value, len } => {
            let dst_ty = register_type(verifier, function, block, *dst)?;
            let item_ty = match runtime_shape(program, dst_ty) {
                Some(AwbcRuntimeTypeShape::Sequence { item, .. }) => *item,
                Some(AwbcRuntimeTypeShape::Array { item, length })
                    if length.constant().is_some() =>
                {
                    *item
                }
                _ => return invalid_type(&at, "sequence destination"),
            };
            let value_ty = read_register(verifier, function, block, *value, state)?;
            require_compatible(program, item_ty, value_ty, &at)?;
            let len_ty = read_register(verifier, function, block, *len, state)?;
            if !is_integer(runtime_shape(program, len_ty)) {
                return invalid_type(&at, "integer repeat length");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::ArrayFromVec { dst, value } => {
            let dst_ty = register_type(verifier, function, block, *dst)?;
            let Some(AwbcRuntimeTypeShape::Array { item, .. }) = runtime_shape(program, dst_ty)
            else {
                return invalid_type(&at, "Array construction destination");
            };
            let value_ty = read_register(verifier, function, block, *value, state)?;
            if !matches!(runtime_shape(program, value_ty),
                Some(AwbcRuntimeTypeShape::Sequence {
                    kind: crate::plan::RuntimePlanSequenceKind::Vec,
                    item: source_item,
                }) if source_item == item)
            {
                return invalid_type(&at, "Array construction Vec with the same item identity");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::SequenceLen { dst, sequence } => {
            let sequence_ty = read_register(verifier, function, block, *sequence, state)?;
            if !is_sequence_or_dynamic(runtime_shape(program, sequence_ty)) {
                return invalid_type(&at, "sequence input");
            }
            require_type_kind(verifier, function, block, *dst, is_integer, "integer", &at)?;
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::SequenceGet {
            dst,
            sequence,
            index,
        } => {
            let sequence_ty = read_register(verifier, function, block, *sequence, state)?;
            let index_ty = read_register(verifier, function, block, *index, state)?;
            if !is_integer(runtime_shape(program, index_ty)) {
                return invalid_type(&at, "integer sequence index");
            }
            let dst_ty = register_type(verifier, function, block, *dst)?;
            match runtime_shape(program, sequence_ty) {
                Some(AwbcRuntimeTypeShape::Sequence { item: item_ty, .. }) => {
                    require_compatible(program, dst_ty, *item_ty, &at)?;
                }
                Some(AwbcRuntimeTypeShape::Array { item, .. }) => {
                    require_compatible(program, dst_ty, *item, &at)?;
                }
                Some(AwbcRuntimeTypeShape::Dynamic) => {}
                _ => return invalid_type(&at, "sequence input"),
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::SequenceSlice {
            dst,
            sequence,
            start,
        } => {
            let sequence_ty = read_register(verifier, function, block, *sequence, state)?;
            let start_ty = read_register(verifier, function, block, *start, state)?;
            if !is_integer(runtime_shape(program, start_ty)) {
                return invalid_type(&at, "integer sequence slice start");
            }
            let dst_ty = register_type(verifier, function, block, *dst)?;
            require_compatible(program, dst_ty, sequence_ty, &at)?;
            if !is_sequence_or_dynamic(runtime_shape(program, sequence_ty)) {
                return invalid_type(&at, "sequence input");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::SequencePush { sequence, value } => {
            let sequence_ty = read_register(verifier, function, block, *sequence, state)?;
            let value_ty = read_register(verifier, function, block, *value, state)?;
            if let Some(AwbcRuntimeTypeShape::Sequence { item: item_ty, .. }) =
                runtime_shape(program, sequence_ty)
            {
                require_compatible(program, *item_ty, value_ty, &at)?;
            } else if !is_dynamic(runtime_shape(program, sequence_ty)) {
                return invalid_type(&at, "sequence input");
            }
        }
        AwbcInstruction::SequencePopFront { dst, place } => {
            let (base, item) = sequence_place_item_type(
                verifier,
                function,
                block,
                place,
                state,
                &at,
                RuntimeSequenceMutation::PopFront,
            )?;
            if dst == &base {
                return invalid_type(
                    &at,
                    "distinct Vec receiver and Option destination registers",
                );
            }
            let dst_ty = register_type(verifier, function, block, *dst)?;
            if program
                .builtin_variant_payload_item(dst_ty, RuntimeBuiltinVariantCaseIdentity::OptionSome)
                != Some(item)
            {
                return invalid_type(&at, "Option result matching the Vec item type");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::SequenceAppend { place, value } => {
            let (_, item) = sequence_place_item_type(
                verifier,
                function,
                block,
                place,
                state,
                &at,
                RuntimeSequenceMutation::Append,
            )?;
            let value_ty = read_register(verifier, function, block, *value, state)?;
            require_compatible(program, item, value_ty, &at)?;
        }
        AwbcInstruction::VecPop { dst, place } => {
            let (base, item) = sequence_place_item_type(
                verifier,
                function,
                block,
                place,
                state,
                &at,
                RuntimeSequenceMutation::PopBack,
            )?;
            if dst == &base {
                return invalid_type(
                    &at,
                    "distinct Vec receiver and Option destination registers",
                );
            }
            let dst_ty = register_type(verifier, function, block, *dst)?;
            if program
                .builtin_variant_payload_item(dst_ty, RuntimeBuiltinVariantCaseIdentity::OptionSome)
                != Some(item)
            {
                return invalid_type(&at, "Option result matching the Vec item type");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::MakeRecord { dst, ty, fields } => {
            check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            require_compatible(program, dst_ty, *ty, &at)?;
            match runtime_shape(program, *ty) {
                Some(
                    AwbcRuntimeTypeShape::Record {
                        fields: type_fields,
                        ..
                    }
                    | AwbcRuntimeTypeShape::NominalRecord {
                        fields: type_fields,
                        ..
                    },
                ) => {
                    if type_fields.len() != fields.len() {
                        return argument_count(&at, type_fields.len(), fields.len());
                    }
                    for (field, expected) in fields.iter().zip(type_fields) {
                        let actual = read_register(verifier, function, block, *field, state)?;
                        require_compatible(program, expected.ty, actual, &at)?;
                    }
                }
                _ => return invalid_type(&at, "record type"),
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::MakeVariant {
            dst,
            ty,
            case,
            case_name,
            payload,
        } => {
            check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
            check_string(program, *case_name, &at)?;
            match runtime_shape(program, *ty) {
                Some(AwbcRuntimeTypeShape::Variant { cases, .. }) => {
                    let Some(case_layout) = cases.get(*case as usize) else {
                        return Err(AwbcVerifyError::IndexOutOfBounds {
                            table: "variant cases",
                            index: *case,
                            at,
                        });
                    };
                    if case_layout.name != *case_name {
                        return invalid_type(&at, "variant case name");
                    }
                    match (case_layout.payload, payload) {
                        (Some(expected), Some(register)) => {
                            let actual =
                                read_register(verifier, function, block, *register, state)?;
                            require_compatible(program, expected, actual, "variant payload")?;
                        }
                        (None, None) => {}
                        _ => {
                            return Err(AwbcVerifyError::ResultShapeMismatch {
                                at: "variant payload".to_owned(),
                            });
                        }
                    }
                }
                _ => return invalid_type(&at, "variant type"),
            }
            let dst_ty = register_type(verifier, function, block, *dst)?;
            require_compatible(program, dst_ty, *ty, "variant destination")?;
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::MakeAgent {
            dst,
            constructor,
            operands,
        } => {
            let operand_types = operands
                .iter()
                .map(|operand| {
                    read_register(verifier, function, block, *operand, state)
                        .map(RuntimeAgentTypeOperand::Typed)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            constructor
                .validate_types(program, dst_ty, &operand_types)
                .map_err(|error| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: match error {
                        RuntimeAgentSignatureError::OperandCount { actual } => format!(
                            "Agent constructor {constructor:?} rejects {actual} operand(s)"
                        ),
                        RuntimeAgentSignatureError::OperandType { operand } => format!(
                            "Agent constructor {constructor:?} rejects operand {operand} runtime type"
                        ),
                        RuntimeAgentSignatureError::ResultType => {
                            "Agent constructor destination".to_owned()
                        }
                    },
                })?;
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::MakeReductionUnchanged {
            dst,
            ty,
            state: value,
        } => {
            let Some(AwbcRuntimeTypeShape::Opaque {
                admission,
                arguments,
                ..
            }) = runtime_shape(program, *ty)
            else {
                return invalid_type(&at, "Reduction opaque type");
            };
            let Some(owner) = program
                .runtime_types
                .get(ty.index())
                .and_then(|row| row.try_opaque_owner(&program.strings).ok().flatten())
            else {
                return invalid_type(&at, "Reduction opaque owner");
            };
            if *admission != crate::pattern::RuntimeOpaqueTypeAdmission::ExactIdentity
                || !RuntimeReductionProducer::accepts(owner.producer())
                || arguments.len() != 1
            {
                return invalid_type(&at, "exact std.reduction opaque type with one argument");
            }
            let state_ty = read_register(verifier, function, block, *value, state)?;
            // References are erased when represented as RuntimeValue. Match the
            // RuntimePlan and structured-evaluator rule: Reduction.unchanged
            // materializes one referenced layer as its payload value.
            let materialized_state_ty = match runtime_shape(program, state_ty) {
                Some(AwbcRuntimeTypeShape::Reference(inner)) => *inner,
                _ => state_ty,
            };
            require_compatible(program, arguments[0], materialized_state_ty, &at)?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            require_compatible(program, dst_ty, *ty, &at)?;
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::ProjectTuple {
            dst,
            target,
            ordinal,
        } => {
            project_ordinal(
                verifier, function, block, *dst, *target, *ordinal, true, state, &at,
            )?;
        }
        AwbcInstruction::ProjectRecord {
            dst,
            target,
            ordinal,
        } => {
            project_ordinal(
                verifier, function, block, *dst, *target, *ordinal, false, state, &at,
            )?;
        }
        AwbcInstruction::ReadPlace {
            dst, root, fields, ..
        } => {
            if dst == root || fields.is_empty() {
                return invalid_type(
                    &at,
                    "place read requires a distinct destination and selected child",
                );
            }
            let selected = read_place_type(verifier, function, block, *root, fields, state)?;
            let destination = register_type(verifier, function, block, *dst)?;
            require_compatible(program, destination, selected, "place read result")?;
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::ProjectField { dst, target, field } => match field {
            crate::awbc::schema::AwbcFieldProjection::Named(field) => {
                check_string(program, *field, &at)?;
                let target_ty = match target {
                    crate::awbc::schema::AwbcValueTarget::Value(value) => {
                        read_register(verifier, function, block, *value, state)?
                    }
                    crate::awbc::schema::AwbcValueTarget::Inspect(place)
                    | crate::awbc::schema::AwbcValueTarget::Take(place) => read_place_type(
                        verifier,
                        function,
                        block,
                        place.base(),
                        place.fields(),
                        state,
                    )?,
                };
                let dst_ty = register_type(verifier, function, block, *dst)?;
                if matches!(target, crate::awbc::schema::AwbcValueTarget::Inspect(_))
                    && (!runtime_type_permits_copy(program, dst_ty, 0) || target.base() == *dst)
                {
                    return invalid_type(
                        &at,
                        "field inspection requires a distinct Copy destination",
                    );
                }
                match runtime_shape(program, target_ty) {
                    Some(AwbcRuntimeTypeShape::Record { fields, .. }) => {
                        let Some(field_layout) = fields
                            .iter()
                            .find(|candidate| candidate.name == Some(*field))
                        else {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at,
                                message: "projected field does not exist".to_owned(),
                            });
                        };
                        require_compatible(program, dst_ty, field_layout.ty, "field projection")?;
                    }
                    Some(AwbcRuntimeTypeShape::Dynamic) => {}
                    Some(AwbcRuntimeTypeShape::Progress) => {
                        let label = program
                            .strings
                            .get(field.index())
                            .map(String::as_str)
                            .unwrap_or_default();
                        let destination = runtime_shape(program, dst_ty);
                        let destination_matches = match label {
                            "ratio" => matches!(
                                destination,
                                Some(AwbcRuntimeTypeShape::Float(
                                    arcweft_primitives::float::FloatFormat::F32
                                ))
                            ),
                            "label" => program
                                .builtin_variant_payload_item(
                                    dst_ty,
                                    RuntimeBuiltinVariantCaseIdentity::OptionSome,
                                )
                                .is_some_and(|item| {
                                    matches!(
                                        runtime_shape(program, item),
                                        Some(AwbcRuntimeTypeShape::String)
                                    )
                                }),
                            _ => false,
                        };
                        if !destination_matches {
                            return invalid_type(&at, "Progress field projection destination");
                        }
                    }
                    Some(AwbcRuntimeTypeShape::EntityRef(_)) => {
                        let label = program
                            .strings
                            .get(field.index())
                            .map(String::as_str)
                            .unwrap_or_default();
                        if crate::value::RuntimeEntityReferenceField::from_label(label).is_none() {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at,
                                message: "projected entity-reference field does not exist"
                                    .to_owned(),
                            });
                        }
                        if !matches!(
                            runtime_shape(program, dst_ty),
                            Some(AwbcRuntimeTypeShape::String)
                        ) {
                            return invalid_type(
                                &at,
                                "entity-reference field projection destination",
                            );
                        }
                    }
                    Some(AwbcRuntimeTypeShape::Agent(agent)) => {
                        let label = program
                            .strings
                            .get(field.index())
                            .map(String::as_str)
                            .unwrap_or_default();
                        let Some(field) =
                            RuntimeAgentField::from_owner_label(agent.operational_type(), label)
                        else {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at,
                                message: "projected Agent field does not exist".to_owned(),
                            });
                        };
                        let destination = runtime_shape(program, dst_ty);
                        let destination_matches = match field.result() {
                            RuntimeAgentFieldResult::Required(value) => {
                                agent_field_value_destination_matches(program, destination, value)
                            }
                            RuntimeAgentFieldResult::Optional(value) => {
                                is_dynamic(destination)
                                    || program
                                        .builtin_variant_payload_item(
                                            dst_ty,
                                            RuntimeBuiltinVariantCaseIdentity::OptionSome,
                                        )
                                        .is_some_and(|item| {
                                            agent_field_value_destination_matches(
                                                program,
                                                runtime_shape(program, item),
                                                value,
                                            )
                                        })
                            }
                        };
                        if !destination_matches {
                            return invalid_type(&at, "Agent field projection destination");
                        }
                    }
                    _ => return invalid_type(&at, "record projection target"),
                }
                write_register(verifier, function, block, *dst, state)?;
            }
            crate::awbc::schema::AwbcFieldProjection::OpaqueRecord {
                owner,
                field: _,
                field_type,
            } => {
                check_index(program.runtime_types.len(), owner.0, "runtime_types", &at)?;
                check_index(
                    program.runtime_types.len(),
                    field_type.0,
                    "runtime_types",
                    &at,
                )?;
                let target_ty = match target {
                    crate::awbc::schema::AwbcValueTarget::Value(value) => {
                        read_register(verifier, function, block, *value, state)?
                    }
                    crate::awbc::schema::AwbcValueTarget::Inspect(place)
                    | crate::awbc::schema::AwbcValueTarget::Take(place) => read_place_type(
                        verifier,
                        function,
                        block,
                        place.base(),
                        place.fields(),
                        state,
                    )?,
                };
                if target_ty != *owner {
                    return type_mismatch(&at, *owner, target_ty);
                }
                let exact_owner = program
                    .runtime_types
                    .get(owner.index())
                    .and_then(|row| row.try_opaque_owner(&program.strings).ok().flatten())
                    .is_some_and(|owner| {
                        owner.admission()
                            == crate::pattern::RuntimeOpaqueTypeAdmission::ExactIdentity
                    });
                if !exact_owner {
                    return invalid_type(&at, "exact opaque-record projection owner");
                }
                let dst_ty = register_type(verifier, function, block, *dst)?;
                if dst_ty != *field_type {
                    return type_mismatch(&at, *field_type, dst_ty);
                }
                if matches!(target, crate::awbc::schema::AwbcValueTarget::Inspect(_))
                    && (!runtime_type_permits_copy(program, dst_ty, 0) || target.base() == *dst)
                {
                    return invalid_type(
                        &at,
                        "field inspection requires a distinct Copy destination",
                    );
                }
                write_register(verifier, function, block, *dst, state)?;
            }
        },
        AwbcInstruction::PresentationHandleMethod {
            dst,
            target,
            method,
        } => {
            use crate::awbc::schema::AwbcValueTarget;
            let target_ty = match target {
                AwbcValueTarget::Value(value) => {
                    read_register(verifier, function, block, *value, state)?
                }
                AwbcValueTarget::Inspect(place) | AwbcValueTarget::Take(place) => read_place_type(
                    verifier,
                    function,
                    block,
                    place.base(),
                    place.fields(),
                    state,
                )?,
            };
            let resource = program
                .runtime_types
                .get(target_ty.index())
                .and_then(|row| row.try_opaque_owner(&program.strings).ok().flatten())
                .and_then(|owner| owner.presentation_handle_resource());
            let dst_ty = register_type(verifier, function, block, *dst)?;
            let operation = method.operation();
            let result_matches = if operation.promotion_scope().is_some() {
                dst_ty == target_ty
            } else {
                matches!(
                    runtime_shape(program, dst_ty),
                    Some(AwbcRuntimeTypeShape::Unit)
                )
            };
            if resource.is_none()
                || !method.accepts_resource(resource)
                || !result_matches
                || target.base() == *dst
                || (operation.consumes_handle() && matches!(target, AwbcValueTarget::Inspect(_)))
            {
                return invalid_type(&at, "presentation handle method receiver and result");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::Unary { dst, op, src } => {
            let src_ty = read_register(verifier, function, block, *src, state)?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            match op {
                AwbcUnaryOp::Not => {
                    if !is_bool(runtime_shape(program, src_ty))
                        || !is_bool(runtime_shape(program, dst_ty))
                    {
                        return invalid_type(&at, "bool unary operands");
                    }
                }
                AwbcUnaryOp::Neg => {
                    let quantity = matches!(runtime_shape(program, src_ty),
                        Some(AwbcRuntimeTypeShape::Opaque { arguments, .. }) if arguments.is_empty())
                        && program
                            .opaque_owner(src_ty)
                            .ok()
                            .flatten()
                            .and_then(|owner| crate::value::RuntimeQuantityKind::from_owner(&owner))
                            .is_some_and(crate::value::RuntimeQuantityKind::supports_negation);
                    if !is_numeric(runtime_shape(program, src_ty)) && !quantity {
                        return invalid_type(&at, "numeric unary operand");
                    }
                    require_compatible(program, dst_ty, src_ty, &at)?;
                }
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::Binary { dst, op, lhs, rhs } => {
            let lhs_ty = read_register(verifier, function, block, *lhs, state)?;
            let rhs_ty = read_register(verifier, function, block, *rhs, state)?;
            require_compatible(program, lhs_ty, rhs_ty, &at)?;
            let dst_ty = register_type(verifier, function, block, *dst)?;
            match op {
                AwbcBinaryOp::Eq
                | AwbcBinaryOp::Ne
                | AwbcBinaryOp::Lt
                | AwbcBinaryOp::Le
                | AwbcBinaryOp::Gt
                | AwbcBinaryOp::Ge => {
                    if !is_bool(runtime_shape(program, dst_ty)) {
                        return invalid_type(&at, "bool comparison destination");
                    }
                }
                AwbcBinaryOp::Add
                | AwbcBinaryOp::Sub
                | AwbcBinaryOp::Mul
                | AwbcBinaryOp::Div
                | AwbcBinaryOp::Rem => {
                    if !is_numeric(runtime_shape(program, lhs_ty)) {
                        return invalid_type(&at, "numeric binary operands");
                    }
                    require_compatible(program, dst_ty, lhs_ty, &at)?;
                }
                AwbcBinaryOp::And | AwbcBinaryOp::Or => {
                    if !is_bool(runtime_shape(program, lhs_ty))
                        || !is_bool(runtime_shape(program, dst_ty))
                    {
                        return invalid_type(&at, "bool logical operands");
                    }
                }
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::CallPureHelper { dst, helper, args } => {
            check_index(program.pure_helpers.len(), helper.0, "pure_helpers", &at)?;
            let helper = &program.pure_helpers[helper.index()];
            verify_callable(
                verifier,
                function,
                block,
                helper.signature,
                args,
                Some(*dst),
                state,
                &at,
                &format!("pure helper {}", helper.public_id.0),
            )?;
        }
        AwbcInstruction::Assign { place, value, .. } => {
            let value_ty = read_register(verifier, function, block, *value, state)?;
            let (_, expected) = mutable_place_type(
                verifier,
                function,
                block,
                place,
                state,
                MutablePlaceAccess::Replace,
                &at,
            )?;
            require_compatible(program, expected, value_ty, "place assignment")?;
        }
        AwbcInstruction::CallTraitMethod {
            dst,
            method,
            receiver,
            args,
            receiver_out,
        } => {
            check_index(program.trait_methods.len(), method.0, "trait_methods", &at)?;
            let method = &program.trait_methods[method.index()];
            verify_trait_method_call(
                verifier,
                function,
                block,
                method.signature,
                method.receiver,
                *receiver,
                args,
                *dst,
                *receiver_out,
                state,
                &at,
            )?;
        }
        AwbcInstruction::CallIntrinsic {
            dst,
            intrinsic,
            args,
        } => {
            check_index(program.intrinsics.len(), intrinsic.0, "intrinsics", &at)?;
            let intrinsic = &program.intrinsics[intrinsic.index()];
            if let crate::value::RuntimeCallTarget::PresentationSlot(call) = &intrinsic.identity {
                let Some(signature) = program.signatures.get(intrinsic.signature.index()) else {
                    return invalid_type(&at, "slot reference has no signature");
                };
                if signature.params.len() != call.inputs().len()
                    || !signature.params.iter().all(|ty| {
                        matches!(
                            runtime_shape(program, *ty),
                            Some(AwbcRuntimeTypeShape::EntityRef(_))
                        )
                    })
                    || !signature
                        .result
                        .is_some_and(|ty| call.accepts_awbc_result(program, ty))
                    || !program
                        .effect_sets
                        .get(signature.effects.index())
                        .is_some_and(|effects| effects.effects.is_empty())
                {
                    return invalid_type(&at, "slot reference has an invalid typed signature");
                }
            }
            if let crate::value::RuntimeCallTarget::Intrinsic(identity) = &intrinsic.identity {
                verify_ownership_intrinsic_signature(program, *identity, intrinsic.signature, &at)?;
                verify_capacity_intrinsic_signature(program, *identity, intrinsic.signature, &at)?;
                verify_index_intrinsic_signature(program, *identity, intrinsic.signature, &at)?;
                verify_numeric_intrinsic_signature(program, *identity, intrinsic.signature, &at)?;
                verify_string_intrinsic_signature(program, *identity, intrinsic.signature, &at)?;
                verify_collection_intrinsic_signature(
                    program,
                    *identity,
                    intrinsic.signature,
                    &at,
                )?;
                if (identity.is_ownership_guard() || identity.is_core_collection_intrinsic())
                    && dst.is_none()
                {
                    return invalid_type(&at, "typed intrinsic requires a result destination");
                }
                if matches!(
                    identity,
                    RuntimeIntrinsic::StdOptionContext
                        | RuntimeIntrinsic::StdOptionWithContext
                        | RuntimeIntrinsic::StdResultContext
                        | RuntimeIntrinsic::StdResultWithContext
                ) {
                    verify_context_intrinsic_signature(
                        program,
                        *identity,
                        intrinsic.signature,
                        dst.is_some(),
                    )
                    .map_err(|source| AwbcVerifyError::ContextIntrinsic {
                        instruction: instruction_index,
                        signature: intrinsic.signature,
                        source,
                    })?;
                }
            }
            verify_callable(
                verifier,
                function,
                block,
                intrinsic.signature,
                args,
                *dst,
                state,
                &at,
                &format!("intrinsic {}", intrinsic.identity),
            )?;
        }
        AwbcInstruction::EnsureContent { content } => {
            check_index(program.content_units.len(), content.0, "content_units", &at)?;
        }
        AwbcInstruction::MakeDialogueContent {
            destination,
            template,
            values,
            effects,
        } => {
            let capture_registers = effects.iter().try_fold(0_usize, |total, effect| {
                total
                    .checked_add(effect.captures.len())
                    .ok_or(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "MakeDialogueContent capture register count overflows usize"
                            .to_owned(),
                    })
            })?;
            check_args_budget(verifier, values.len().saturating_add(capture_registers))?;
            let Some(template) = program
                .content_templates
                .iter()
                .find(|candidate| candidate.id == *template)
            else {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "MakeDialogueContent references a missing template manifest"
                        .to_owned(),
                });
            };
            if template.slots.len() != values.len() {
                return argument_count(&at, template.slots.len(), values.len());
            }
            for (index, (binding, slot)) in values.iter().zip(&template.slots).enumerate() {
                let Some(expected_slot) =
                    crate::runtime_id::RuntimeDialogueValueSlotId::from_zero_based(index)
                else {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message:
                            "MakeDialogueContent value slot count exceeds the slot identity domain"
                                .to_owned(),
                    });
                };
                if binding.slot != expected_slot || binding.role != slot.role {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "MakeDialogueContent value binding does not match its canonical template slot"
                            .to_owned(),
                    });
                }
                let actual = read_register(verifier, function, block, binding.value, state)?;
                require_compatible(
                    program,
                    slot.semantic_type,
                    actual,
                    "dialogue content binding",
                )?;
            }
            if template.effects.len() != effects.len() {
                return argument_count(&at, template.effects.len(), effects.len());
            }
            for (index, (binding, slot)) in effects.iter().zip(&template.effects).enumerate() {
                let expected_site =
                    crate::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(index)
                        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message:
                                "MakeDialogueContent effect count exceeds the effect-site identity domain"
                                    .to_owned(),
                        })?;
                if binding.site != expected_site || binding.site != slot.site {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "MakeDialogueContent effect binding does not match its canonical template effect slot"
                            .to_owned(),
                    });
                }
                verify_dialogue_effect_callable_state(
                    program,
                    binding.state,
                    &slot.capture_types,
                    &at,
                )?;
                if binding.captures.len() != slot.capture_types.len() {
                    return argument_count(&at, slot.capture_types.len(), binding.captures.len());
                }
                for (capture, expected) in binding.captures.iter().zip(&slot.capture_types) {
                    let actual = read_register(verifier, function, block, *capture, state)?;
                    require_compatible(
                        program,
                        *expected,
                        actual,
                        "dialogue content effect capture",
                    )?;
                }
            }
            let destination_type = register_type(verifier, function, block, *destination)?;
            if !is_exact_dialogue_content_type(program, destination_type) {
                return invalid_type(&at, "MakeDialogueContent destination");
            }
            write_register(verifier, function, block, *destination, state)?;
        }
        AwbcInstruction::FormatOperandAttempt { .. }
        | AwbcInstruction::CompleteFormatOperand { .. }
        | AwbcInstruction::AbandonFormatAttempt { .. }
        | AwbcInstruction::FormatContent { .. } => {
            format::apply_instruction(
                verifier,
                function,
                block,
                instruction_index,
                state,
                attempts,
            )?;
        }
        AwbcInstruction::CharacterDialogue {
            destination,
            operation,
            target,
            fields,
        } => {
            check_args_budget(verifier, fields.len().saturating_add(1))?;
            let target_type = read_register(verifier, function, block, *target, state)?;
            match operation {
                CharacterDialogueOperation::Factory => {
                    if !matches!(
                        runtime_shape(program, target_type),
                        Some(AwbcRuntimeTypeShape::EntityRef(_))
                    ) {
                        return invalid_type(&at, "CharacterDialogue factory target");
                    }
                }
                CharacterDialogueOperation::Reconfigure => {
                    if !is_character_dialogue_type(program, target_type) {
                        return invalid_type(&at, "CharacterDialogue reconfigure target");
                    }
                }
            }
            let destination_type = register_type(verifier, function, block, *destination)?;
            if !is_character_dialogue_type(program, destination_type) {
                return invalid_type(&at, "CharacterDialogue destination");
            }
            for field in fields {
                if let CharacterDialoguePatchOperation::Set(value) = &field.operation {
                    read_register(verifier, function, block, *value, state)?;
                }
            }
            write_register(verifier, function, block, *destination, state)?;
        }
        AwbcInstruction::EmitEffect { effect, args } => {
            check_index(program.effect_plans.len(), effect.0, "effect_plans", &at)?;
            let effect = &program.effect_plans[effect.index()];
            verify_callable(
                verifier,
                function,
                block,
                effect.signature,
                args,
                None,
                state,
                &at,
                &format!("effect plan {}", effect.kind().encoded()),
            )?;
        }
        AwbcInstruction::ReceiveAction { dst, channel } => {
            read_register(verifier, function, block, *channel, state)?;
            let source = register_type(verifier, function, block, *channel)?;
            let destination = register_type(verifier, function, block, *dst)?;
            let AwbcRuntimeTypeShape::EntityRef(reference) =
                program.runtime_types[source.index()].shape()
            else {
                return invalid_type(&at, "Action receive channel");
            };
            if reference.family() != Some(arcweft_id::ProjectEntityReferenceFamily::Action)
                || reference.payload() != Some(&destination)
            {
                return invalid_type(&at, "Action receive payload destination");
            }
            let effects = &program.effect_sets[program.signatures
                [program.functions[function].signature.index()]
            .effects
            .index()];
            if !effects.effects.iter().any(|id| {
                arcweft_id::EffectId::parse(&program.strings[id.index()])
                    .is_ok_and(|effect| effect.covers(&arcweft_id::EffectId::action_receive()))
            }) {
                return invalid_type(&at, "Action receive engine effect");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::RegisterCleanup { key, effect, args } => {
            check_string(program, *key, &at)?;
            check_index(program.effect_plans.len(), effect.0, "effect_plans", &at)?;
            let effect = &program.effect_plans[effect.index()];
            verify_callable(
                verifier,
                function,
                block,
                effect.signature,
                args,
                None,
                state,
                &at,
                &format!("cleanup effect plan {}", effect.kind().encoded()),
            )?;
        }
        AwbcInstruction::CancelCleanup { key } => {
            check_string(program, *key, &at)?;
        }
        AwbcInstruction::RegisterDefer {
            site,
            owner,
            captures,
            ..
        } => {
            if *owner == AwbcDeferOwner::LineRoot
                && program.functions[function].kind != AwbcFunctionKind::LineActivation
            {
                return invalid_type(&at, "line-root defer inside a LineActivation function");
            }
            check_args_budget(verifier, captures.len())?;
            let function_id = program
                .defer_sites
                .get(site.index())
                .copied()
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: format!("defer site {site} is absent"),
                })?;
            let defer_function = program.functions.get(function_id.index()).ok_or_else(|| {
                AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "defer site target function is absent".to_owned(),
                }
            })?;
            let signature = program
                .signatures
                .get(defer_function.signature.index())
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "defer site target signature is absent".to_owned(),
                })?;
            if signature.params.len() != captures.len()
                || !signature.result.is_some_and(|result| {
                    matches!(
                        runtime_shape(program, result),
                        Some(AwbcRuntimeTypeShape::Unit)
                    )
                })
            {
                return invalid_type(&at, "defer target capture ABI with Unit result");
            }
            let mut seen = BTreeSet::new();
            for (capture, expected) in captures.iter().zip(&signature.params) {
                let actual = read_register(verifier, function, block, *capture, state)?;
                if !seen.insert(*capture) && !runtime_type_permits_copy(program, actual, 0) {
                    return invalid_type(&at, "defer capture registers unique for affine values");
                }
                require_compatible(program, *expected, actual, &at)?;
            }
        }
        AwbcInstruction::MakeCallable {
            dst,
            state: state_id,
            captures,
        } => {
            check_args_budget(verifier, captures.len())?;
            let definition = program
                .callable_states
                .get(state_id.index())
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "callable construction references an absent state".to_owned(),
                })?;
            if definition.position != RuntimeCallablePosition::Unapplied
                || definition.retained.len() != captures.len()
            {
                return invalid_type(
                    &at,
                    "callable construction requires its unapplied state layout",
                );
            }
            for (position, (capture, retained)) in
                captures.iter().zip(&definition.retained).enumerate()
            {
                let Some(expected_position) = u32::try_from(position).ok() else {
                    return invalid_type(&at, "callable capture count exceeds u32");
                };
                if !matches!(
                    retained.role,
                    RuntimeCallableRetainedRole::Capture { position } if position == expected_position
                ) {
                    return invalid_type(
                        &at,
                        "callable construction retained layout is not captures",
                    );
                }
                let actual = read_register(verifier, function, block, *capture, state)?;
                require_compatible(program, retained.ty, actual, &at).map_err(|_| {
                    AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: format!("callable capture {position} has an incompatible type"),
                    }
                })?;
            }
            let actual = register_type(verifier, function, block, *dst)?;
            require_compatible(program, definition.function_type, actual, &at)?;
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::SpecializeCallable {
            dst,
            src,
            specialization,
        } => {
            let source_type = read_register(verifier, function, block, *src, state)?;
            let definition = program
                .callable_specializations
                .get(specialization.index())
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "callable specialization references an absent table row".to_owned(),
                })?;
            let target_type = register_type(verifier, function, block, *dst)?;
            if source_type != definition.source_type || target_type != definition.target_type {
                return invalid_type(
                    &at,
                    "callable specialization instruction types do not match its admitted relation",
                );
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::ApplyGroup { dst, callee, args } => {
            check_args_budget(verifier, args.len())?;
            read_register(verifier, function, block, *callee, state)?;
            for arg in args {
                read_register(verifier, function, block, *arg, state)?;
            }
            let (source, result) =
                verify_apply_group(verifier, function, block, (*dst, *callee), args, &at, steps)?;
            callable_copy::charge_work(steps, args.len(), verifier.budget.dataflow_steps)?;
            let arguments = args
                .iter()
                .map(|arg| state.copy_proofs[arg.index()].clone())
                .collect::<Vec<_>>();
            let proof = callable_copy::applied_group(
                verifier,
                function_type_owner(program, function),
                (source, result),
                &state.copy_proofs[callee.index()],
                &arguments,
                steps,
            )?;
            write_register(verifier, function, block, *dst, state)?;
            state.copy_proofs[dst.index()] = proof;
        }
        AwbcInstruction::StartNeed { dst, plan, args } => {
            check_index(program.task_plans.len(), plan.0, "task_plans", &at)?;
            let task = &program.task_plans[plan.index()];
            let host = task
                .host()
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "StartNeed requires a Host task".into(),
                })?;
            if !matches!(&host.kind, AwbcHostTaskPlanKind::NeedProducer { .. }) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "StartNeed requires a NeedProducer task plan".to_owned(),
                });
            }
            verify_call_args(
                verifier,
                function,
                block,
                host.signature,
                args,
                state,
                &at,
                &format!("Need producer plan {}", plan.0),
            )?;
            let Some(AwbcRuntimeTypeShape::Need(item)) =
                runtime_shape(program, register_type(verifier, function, block, *dst)?)
            else {
                return invalid_type(&at, "Need<T> producer destination");
            };
            if *item != task.payload_type() {
                return invalid_type(&at, "Need<T> matching producer payload type");
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::NeedTimeout {
            dst, source, after, ..
        } => {
            read_register(verifier, function, block, *source, state)?;
            read_register(verifier, function, block, *after, state)?;
            if !program.has_timeout_types(
                register_type(verifier, function, block, *source)?,
                register_type(verifier, function, block, *after)?,
                register_type(verifier, function, block, *dst)?,
            ) {
                return invalid_type(
                    &at,
                    "timeout requires Need<T>, Duration and Need<Result<T, Timeout>>",
                );
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::StartProgram { dst, plan, args } => {
            check_index(program.task_plans.len(), plan.0, "task_plans", &at)?;
            let task = &program.task_plans[plan.index()];
            let crate::awbc::schema::AwbcTaskPlanExecution::Program(task_body) = &task.execution
            else {
                return invalid_type(&at, "original Program task execution contract");
            };
            let signature = program.functions[task_body.kernel.index()].signature;
            verify_args(verifier, function, block, signature, args, state, &at)?;
            match task.handle_type {
                crate::task::TaskHandleType::ThreadHandle { .. } => {
                    let caller = &program.signatures[program.functions[function].signature.index()];
                    let spawn =
                        arcweft_id::EffectId::parse("control.spawn").expect("engine effect");
                    if !program.effect_sets[caller.effects.index()]
                        .effects
                        .iter()
                        .any(|effect| {
                            arcweft_id::EffectId::parse(&program.strings[effect.index()])
                                .is_ok_and(|permission| permission.covers(&spawn))
                        })
                    {
                        return Err(AwbcVerifyError::EffectSetMismatch {
                            caller: function,
                            callee: format!("Thread launch {}", plan.0),
                        });
                    }
                }
                crate::task::TaskHandleType::Need { .. } => require_effects(
                    verifier,
                    function,
                    program.signatures[signature.index()].effects,
                    &format!("Program task {}", plan.0),
                )?,
            }
            let destination = register_type(verifier, function, block, *dst)?;
            let matches = match (
                task.handle_type,
                program.runtime_types[destination.index()].shape(),
            ) {
                (
                    crate::task::TaskHandleType::Need { payload },
                    AwbcRuntimeTypeShape::Need(item),
                )
                | (
                    crate::task::TaskHandleType::ThreadHandle { payload },
                    AwbcRuntimeTypeShape::Task(item),
                ) => payload == *item,
                _ => false,
            };
            if !matches {
                return invalid_type(&at, "Program destination matching task carrier and payload");
            }
            if args.len() != task_body.capture_modes.len() {
                return argument_count(&at, task_body.capture_modes.len(), args.len());
            }
            write_register(verifier, function, block, *dst, state)?;
        }
        AwbcInstruction::StreamYield { stream, value } => {
            check_index(program.stream_plans.len(), stream.0, "stream_plans", &at)?;
            let actual = read_register(verifier, function, block, *value, state)?;
            require_compatible(
                program,
                program.stream_plans[stream.index()].item_type,
                actual,
                &at,
            )?;
        }
        AwbcInstruction::StreamClose { stream } => {
            check_index(program.stream_plans.len(), stream.0, "stream_plans", &at)?;
        }
        AwbcInstruction::ExecuteLineOperation {
            dst,
            operation,
            args,
        } => {
            check_index(
                program.line_operations.len(),
                operation.0,
                "line_operations",
                &at,
            )?;
            let group = program.line_task_group_for_function(
                crate::awbc::schema::AwbcFunctionId(u32::try_from(function).map_err(|_| {
                    AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "line function index exceeds the AWBC identity domain".to_owned(),
                    }
                })?),
                &at,
            )?;
            let operation = &program.line_operations[operation.index()];
            if program
                .line_task_groups
                .get(operation.group().index())
                .is_none_or(|owner| !std::ptr::eq(owner, group))
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line operation is referenced outside its owning group".to_owned(),
                });
            }
            let site = group
                .handle_sites
                .get(operation.site().index())
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line operation references a site outside its owning group".to_owned(),
                })?;
            if site.result_type != operation.result_type() {
                return type_mismatch(&at, site.result_type, operation.result_type());
            }
            if let Some(dst) = dst {
                let dst_ty = register_type(verifier, function, block, *dst)?;
                require_compatible(program, operation.result_type(), dst_ty, &at)?;
            }
            let mut consumed = BTreeSet::new();
            if args.iter().any(|register| !consumed.insert(*register)) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line-operation operands must use distinct registers".to_owned(),
                });
            }
            match operation {
                crate::awbc::schema::AwbcLineOperation::AcquireActor {
                    character,
                    scope: crate::line_task::RuntimeLineHandleScope::Line,
                    ..
                } => {
                    if !args.is_empty()
                        || site.kind != crate::value::RuntimeHandleKind::StageActor
                        || site.character.as_ref() != Some(character)
                        || site.scheduled_child.is_some()
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "AcquireActor ABI does not match its handle site".to_owned(),
                        });
                    }
                }
                crate::awbc::schema::AwbcLineOperation::Schedule {
                    child, captures, ..
                } => {
                    if args.len() != captures.len().saturating_add(1)
                        || site.kind != crate::value::RuntimeHandleKind::Cue
                        || site.character.is_some()
                        || site.scheduled_child != Some(*child)
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "Schedule ABI does not match its handle site".to_owned(),
                        });
                    }
                    let delay = read_register(verifier, function, block, args[0], state)?;
                    if !matches!(
                        runtime_shape(program, delay),
                        Some(AwbcRuntimeTypeShape::Duration)
                    ) {
                        return invalid_type(&at, "Schedule Duration argument");
                    }
                    let mut capture_locals = BTreeSet::new();
                    for (argument, capture) in args[1..].iter().zip(captures) {
                        if !capture_locals.insert(capture.local) {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at: at.clone(),
                                message: "Schedule capture destination local is duplicated"
                                    .to_owned(),
                            });
                        }
                        let actual = read_register(verifier, function, block, *argument, state)?;
                        require_compatible(program, capture.ty, actual, &at)?;
                    }
                }
                crate::awbc::schema::AwbcLineOperation::ActorLook {
                    character,
                    actor_type,
                    look_type,
                    ..
                } => {
                    if args.len() != 3
                        || Some(args[0]) == *dst
                        || site.kind != crate::value::RuntimeHandleKind::Cue
                        || site.character.as_ref() != Some(character)
                        || site.scheduled_child.is_some()
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "ActorLook ABI does not match its handle site".to_owned(),
                        });
                    }
                    let actor = read_register(verifier, function, block, args[0], state)?;
                    let look = read_register(verifier, function, block, args[1], state)?;
                    let crossfade = read_register(verifier, function, block, args[2], state)?;
                    require_compatible(program, *actor_type, actor, &at)?;
                    require_compatible(program, *look_type, look, &at)?;
                    let look_identity = crate::character_nominal::RuntimeCharacterLookSourceAuthority::look_identity(character);
                    let look_nominal = crate::entry::RuntimeNominalTypeId::from_checked_digest(
                        *look_identity.as_bytes(),
                    );
                    if !program.runtime_types.get(look_type.index()).is_some_and(|row| {
                        row.semantic_identity() == look_identity && matches!(row.shape(),
                            AwbcRuntimeTypeShape::Variant {
                                owner: crate::awbc::schema::AwbcVariantIdentity::Nominal { public_id, .. },
                                arguments, cases,
                            } if arguments.is_empty() && cases.iter().all(|case| case.payload.is_none())
                                && program.strings.get(public_id.index()).is_some_and(|name| name == look_nominal.as_str())
                        )
                    }) {
                        return invalid_type(&at, "ActorLook manifest-owned Look<Character>");
                    }
                    if !matches!(
                        runtime_shape(program, crossfade),
                        Some(AwbcRuntimeTypeShape::Duration)
                    ) {
                        return invalid_type(&at, "ActorLook crossfade Duration");
                    }
                }
                crate::awbc::schema::AwbcLineOperation::VoiceHandle { .. } => {
                    if !args.is_empty()
                        || site.kind != crate::value::RuntimeHandleKind::Voice
                        || site.character.is_some()
                        || site.scheduled_child.is_some()
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "VoiceHandle ABI does not match its handle site".to_owned(),
                        });
                    }
                }
            }
            if let Some(dst) = dst {
                if !state.initialized[dst.index()].is_uninitialized() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "line-operation destination must be vacant after operand transfer"
                            .to_owned(),
                    });
                }
                write_register(verifier, function, block, *dst, state)?;
            }
        }
        AwbcInstruction::CommitDialogueResult { source } => {
            let group = program.line_task_group_for_function(
                crate::awbc::schema::AwbcFunctionId(u32::try_from(function).map_err(|_| {
                    AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "line function index exceeds the AWBC identity domain".to_owned(),
                    }
                })?),
                &at,
            )?;
            if program.functions[function].kind != AwbcFunctionKind::LineActivation
                || group.activation.index() != function
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "CommitDialogueResult is outside its owning activation function"
                        .to_owned(),
                });
            }
            let source_ty = read_register(verifier, function, block, *source, state)?;
            require_compatible(program, group.result_type, source_ty, &at)?;
        }
        AwbcInstruction::Drop { register, policy } => {
            read_register(verifier, function, block, *register, state)?;
            if let AwbcDropPolicy::Stop { fade } = policy {
                let fade_ty = read_register(verifier, function, block, *fade, state)?;
                if !matches!(
                    runtime_shape(program, fade_ty),
                    Some(AwbcRuntimeTypeShape::Duration)
                ) {
                    return invalid_type(&at, "Duration Drop Stop fade register");
                }
            }
            clear_register(verifier, function, block, *register, state)?;
        }
    }
    apply_instruction_copy_and_move_effects(verifier, function, block, instruction, state, &at)?;
    Ok(())
}

fn consume_value_target(
    target: &crate::awbc::schema::AwbcValueTarget,
    state: &mut FlowState,
    consumed: &mut Vec<crate::awbc::schema::AwbcRegisterId>,
) {
    use crate::awbc::schema::AwbcValueTarget;
    match target {
        AwbcValueTarget::Value(value) => consumed.push(*value),
        AwbcValueTarget::Take(place) if place.fields().is_empty() => consumed.push(place.base()),
        AwbcValueTarget::Take(place) => {
            state.moved_fields.retain(|(register, fields), _| {
                *register != place.base() || !fields.starts_with(place.fields())
            });
            state.moved_fields.insert(
                (place.base(), place.fields().to_vec()),
                RuntimePlaceInitialization::Uninitialized,
            );
        }
        AwbcValueTarget::Inspect(_) => {}
    }
}

fn apply_instruction_copy_and_move_effects(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    instruction: &AwbcInstruction,
    state: &mut FlowState,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    let mut consumed = Vec::new();
    let mut outputs = Vec::new();
    let mut output_proof = None;
    let mut mutated = Vec::new();
    let mut mutated_proof = None;
    let mut extra_output_proofs = Vec::new();
    match instruction {
        AwbcInstruction::Move { .. }
        | AwbcInstruction::CopyValue { .. }
        | AwbcInstruction::RequireUnrestricted { .. }
        | AwbcInstruction::Clear { .. }
        | AwbcInstruction::BindPattern { .. }
        | AwbcInstruction::TestPattern { .. }
        | AwbcInstruction::EnterScope { .. }
        | AwbcInstruction::ExitScope { .. }
        | AwbcInstruction::Nop
        | AwbcInstruction::EnsureContent { .. }
        | AwbcInstruction::FormatOperandAttempt { .. }
        | AwbcInstruction::AbandonFormatAttempt { .. }
        | AwbcInstruction::CancelCleanup { .. }
        | AwbcInstruction::Drop { .. }
        | AwbcInstruction::StreamClose { .. } => return Ok(()),
        AwbcInstruction::LoadConst { .. } | AwbcInstruction::SequenceLen { .. } => {}
        AwbcInstruction::ReadRegistry { dst, .. } => {
            outputs.push(*dst);
            output_proof = Some(CopyProof::Copyable);
        }
        AwbcInstruction::MakeTuple { dst, items } => {
            consumed.extend(items.iter().copied());
            outputs.push(*dst);
            output_proof = Some(
                CopyProof::Tuple(
                    items
                        .iter()
                        .map(|item| state.copy_proofs[item.index()].clone())
                        .collect(),
                )
                .compact(),
            );
        }
        AwbcInstruction::MakeSequence { dst, items } => {
            consumed.extend(items.iter().copied());
            outputs.push(*dst);
            output_proof = Some(
                CopyProof::Sequence(
                    items
                        .iter()
                        .map(|item| state.copy_proofs[item.index()].clone())
                        .collect(),
                )
                .compact(),
            );
        }
        AwbcInstruction::RepeatSequence { dst, value, len } => {
            consumed.extend([*value, *len]);
            outputs.push(*dst);
            let source_proof = state.copy_proofs[value.index()].clone();
            let dst_ty = register_type(verifier, function, block, *dst)?;
            let repeat_count = match runtime_shape(program, dst_ty) {
                Some(AwbcRuntimeTypeShape::Array { length, .. }) => length
                    .constant()
                    .and_then(|value| usize::try_from(value).ok()),
                _ => None,
            };
            if !source_proof.permits_copy() && repeat_count.is_none_or(|count| count > 1) {
                return invalid_type(at, "repeat sequence source is producer-proven copyable");
            }
            output_proof = Some(if source_proof.permits_copy() {
                CopyProof::Copyable
            } else {
                CopyProof::Sequence(vec![source_proof; repeat_count.unwrap_or(1)]).compact()
            });
        }
        AwbcInstruction::ArrayFromVec { dst, value } => {
            consumed.push(*value);
            outputs.push(*dst);
            output_proof = Some(state.copy_proofs[value.index()].clone());
        }
        AwbcInstruction::SequenceGet {
            dst,
            sequence,
            index,
        } => {
            consumed.extend([*sequence, *index]);
            outputs.push(*dst);
            let item_ty = match runtime_shape(
                program,
                register_type(verifier, function, block, *sequence)?,
            ) {
                Some(
                    AwbcRuntimeTypeShape::Sequence { item, .. }
                    | AwbcRuntimeTypeShape::Array { item, .. },
                ) => *item,
                _ => register_type(verifier, function, block, *dst)?,
            };
            output_proof = Some(sequence_element_proof(
                &state.copy_proofs[sequence.index()],
                program,
                item_ty,
            ));
        }
        AwbcInstruction::SequenceSlice {
            dst,
            sequence,
            start,
        } => {
            consumed.extend([*sequence, *start]);
            outputs.push(*dst);
            output_proof = Some(match &state.copy_proofs[sequence.index()] {
                CopyProof::Copyable => CopyProof::Copyable,
                proof @ (CopyProof::Sequence(_) | CopyProof::UniformSequence(_)) => {
                    CopyProof::UniformSequence(Box::new(proof.sequence_item())).compact()
                }
                _ => base_copy_proof(program, dst_type(verifier, function, block, *dst)?),
            });
        }
        AwbcInstruction::SequencePush { sequence, value } => {
            consumed.push(*value);
            mutated.push(*sequence);
            if sequence == value {
                return invalid_type(
                    at,
                    "sequence push value distinct from mutable sequence place",
                );
            }
            let mut proof = state.copy_proofs[sequence.index()].clone();
            proof = append_sequence_proof(proof, state.copy_proofs[value.index()].clone());
            mutated_proof = Some(proof);
        }
        AwbcInstruction::SequenceAppend { place, value } => {
            consumed.push(*value);
            let base = place.base();
            mutated.push(base);
            if base == *value {
                return invalid_type(at, "Vec push value distinct from mutable receiver");
            }
            let item_proof = state.copy_proofs[value.index()].clone();
            mutated_proof = Some(update_record_proof_path(
                &state.copy_proofs[base.index()],
                program,
                register_type(verifier, function, block, base)?,
                place.fields(),
                at,
                |proof| append_sequence_proof(proof, item_proof),
            )?);
        }
        AwbcInstruction::SequencePopFront { dst, place }
        | AwbcInstruction::VecPop { dst, place } => {
            let base = place.base();
            outputs.push(*dst);
            let base_ty = register_type(verifier, function, block, base)?;
            let mut sequence_ty = base_ty;
            for field in place.fields() {
                sequence_ty = record_child_type(program, sequence_ty, *field, at)?;
            }
            let Some(AwbcRuntimeTypeShape::Sequence { item, .. }) =
                runtime_shape(program, sequence_ty)
            else {
                return invalid_type(at, "sequence place type");
            };
            let item_ty = *item;
            let sequence_proof = place
                .fields()
                .iter()
                .try_fold(state.copy_proofs[base.index()].clone(), |proof, field| {
                    proof.element(field.zero_based() as usize)
                })
                .unwrap_or(CopyProof::Affine);
            let item_proof = sequence_element_proof(&sequence_proof, program, item_ty);
            let option_ty = register_type(verifier, function, block, *dst)?;
            output_proof = Some(if item_proof.permits_copy() {
                CopyProof::Copyable
            } else {
                base_copy_proof(program, option_ty)
            });
            let popped_proof = pop_sequence_proof(
                sequence_proof,
                if matches!(instruction, AwbcInstruction::VecPop { .. }) {
                    SequenceEnd::Last
                } else {
                    SequenceEnd::First
                },
            );
            mutated_proof = Some(update_record_proof_path(
                &state.copy_proofs[base.index()],
                program,
                base_ty,
                place.fields(),
                at,
                |_| popped_proof,
            )?);
            mutated.push(base);
        }
        AwbcInstruction::MakeRecord { dst, fields, .. } => {
            consumed.extend(fields.iter().copied());
            outputs.push(*dst);
            output_proof = Some(
                CopyProof::Record(
                    fields
                        .iter()
                        .map(|field| state.copy_proofs[field.index()].clone())
                        .collect(),
                )
                .compact(),
            );
        }
        AwbcInstruction::MakeVariant {
            dst, case, payload, ..
        } => {
            consumed.extend(payload.iter().copied());
            outputs.push(*dst);
            output_proof = Some(
                CopyProof::Variant {
                    case: *case,
                    payload: payload
                        .map(|value| Box::new(state.copy_proofs[value.index()].clone())),
                }
                .compact(),
            );
        }
        AwbcInstruction::ProjectTuple {
            dst,
            target,
            ordinal,
        }
        | AwbcInstruction::ProjectRecord {
            dst,
            target,
            ordinal,
        } => {
            consumed.push(*target);
            outputs.push(*dst);
            let dst_ty = register_type(verifier, function, block, *dst)?;
            output_proof = Some(
                state.copy_proofs[target.index()]
                    .element(*ordinal as usize)
                    .unwrap_or_else(|| base_copy_proof(program, dst_ty)),
            );
        }
        AwbcInstruction::ReadPlace {
            dst,
            root,
            fields,
            mode,
        } => {
            let mut proof = state.copy_proofs[root.index()].clone();
            let mut selected = register_type(verifier, function, block, *root)?;
            for field in fields {
                selected = record_child_type(program, selected, *field, at)?;
                proof = proof
                    .element(field.zero_based() as usize)
                    .unwrap_or_else(|| base_copy_proof(program, selected));
            }
            match mode {
                crate::awbc::schema::AwbcPlaceReadMode::Copy => {
                    if !proof.permits_copy() {
                        return invalid_type(at, "copied place has no unrestricted proof");
                    }
                }
                crate::awbc::schema::AwbcPlaceReadMode::Move => {
                    state.moved_fields.retain(|(register, child), _| {
                        *register != *root || !child.starts_with(fields)
                    });
                    state.moved_fields.insert(
                        (*root, fields.clone()),
                        RuntimePlaceInitialization::Uninitialized,
                    );
                }
            }
            outputs.push(*dst);
            output_proof = Some(proof);
        }
        AwbcInstruction::ProjectField { dst, target, field } => {
            let target_register = target.base();
            let mut target_ty = register_type(verifier, function, block, target_register)?;
            let mut target_proof = state.copy_proofs[target_register.index()].clone();
            if let crate::awbc::schema::AwbcValueTarget::Take(place) = target {
                for field in place.fields() {
                    target_ty = record_child_type(program, target_ty, *field, at)?;
                    target_proof = target_proof
                        .element(field.zero_based() as usize)
                        .unwrap_or_else(|| base_copy_proof(program, target_ty));
                }
            }
            outputs.push(*dst);
            let dst_ty = register_type(verifier, function, block, *dst)?;
            output_proof = Some(
                if matches!(target, crate::awbc::schema::AwbcValueTarget::Inspect(_)) {
                    base_copy_proof(program, dst_ty)
                } else {
                    match field {
                        crate::awbc::schema::AwbcFieldProjection::Named(field) => {
                            let named_index = match runtime_shape(program, target_ty) {
                                Some(AwbcRuntimeTypeShape::Record { fields, .. }) => fields
                                    .iter()
                                    .position(|candidate| candidate.name == Some(*field)),
                                _ => None,
                            };
                            named_index
                                .and_then(|ordinal| target_proof.element(ordinal))
                                .unwrap_or_else(|| base_copy_proof(program, dst_ty))
                        }
                        crate::awbc::schema::AwbcFieldProjection::OpaqueRecord {
                            field_type,
                            ..
                        } => base_copy_proof(program, *field_type),
                    }
                },
            );
            consume_value_target(target, state, &mut consumed);
        }
        AwbcInstruction::PresentationHandleMethod { dst, target, .. } => {
            consume_value_target(target, state, &mut consumed);
            outputs.push(*dst);
        }
        AwbcInstruction::Unary { dst, src, .. } => {
            consumed.push(*src);
            outputs.push(*dst);
        }
        AwbcInstruction::Binary { dst, lhs, rhs, .. } => {
            consumed.extend([*lhs, *rhs]);
            outputs.push(*dst);
        }
        AwbcInstruction::CallPureHelper { dst, args, .. } => {
            consumed.extend(args.iter().copied());
            outputs.push(*dst);
        }
        AwbcInstruction::CallIntrinsic {
            dst,
            intrinsic,
            args,
        } => {
            consumed.extend(args.iter().copied());
            outputs.extend(dst.iter().copied());
            match program.intrinsics[intrinsic.index()]
                .identity
                .as_intrinsic()
            {
                Some(identity) if identity.is_ownership_guard() => {
                    output_proof = Some(CopyProof::Copyable)
                }
                Some(RuntimeIntrinsic::CoreFanoutInputs) => {
                    output_proof = Some(CopyProof::Tuple(vec![
                        state.copy_proofs[args[0].index()].clone(),
                        CopyProof::Copyable,
                        CopyProof::Copyable,
                    ]));
                }
                _ => {}
            }
        }
        AwbcInstruction::MakeDialogueContent {
            destination,
            values,
            effects,
            ..
        } => {
            consumed.extend(values.iter().map(|binding| binding.value));
            consumed.extend(
                effects
                    .iter()
                    .flat_map(|effect| effect.captures.iter().copied()),
            );
            outputs.push(*destination);
        }
        AwbcInstruction::FormatContent {
            destination,
            operands,
            ..
        } => {
            consumed.extend(
                operands
                    .iter()
                    .flat_map(|operand| operand.captures.iter().copied()),
            );
            outputs.push(*destination);
        }
        AwbcInstruction::CompleteFormatOperand { value, .. } => consumed.push(*value),
        AwbcInstruction::CharacterDialogue {
            destination,
            target,
            fields,
            ..
        } => {
            consumed.push(*target);
            consumed.extend(fields.iter().filter_map(|field| match field.operation {
                CharacterDialoguePatchOperation::Set(value) => Some(value),
                CharacterDialoguePatchOperation::Clear => None,
            }));
            outputs.push(*destination);
        }
        AwbcInstruction::ExecuteLineOperation {
            dst,
            operation,
            args,
        } => {
            let borrowed_actor = matches!(
                program.line_operations.get(operation.index()),
                Some(crate::awbc::schema::AwbcLineOperation::ActorLook { .. })
            );
            if borrowed_actor {
                consumed.extend(args.iter().skip(1).copied());
            } else {
                consumed.extend(args.iter().copied());
            }
            outputs.extend(*dst);
        }
        AwbcInstruction::EmitEffect { args, .. }
        | AwbcInstruction::RegisterCleanup { args, .. }
        | AwbcInstruction::StartNeed { args, .. } => {
            consumed.extend(args.iter().copied());
            match instruction {
                AwbcInstruction::StartNeed { dst, .. } => outputs.push(*dst),
                _ => {}
            }
        }
        AwbcInstruction::ReceiveAction { dst, .. } => {
            outputs.push(*dst);
        }
        AwbcInstruction::NeedTimeout {
            dst, source, after, ..
        } => {
            consumed.extend([*source, *after]);
            outputs.push(*dst);
        }
        AwbcInstruction::StartProgram { dst, plan, args } => {
            let crate::awbc::schema::AwbcTaskPlanExecution::Program(body) =
                &program.task_plans[plan.index()].execution
            else {
                return invalid_type(at, "Program task row");
            };
            for (capture, mode) in args.iter().zip(&body.capture_modes) {
                match mode {
                    crate::value::RuntimeLocalReadMode::Copy => {
                        if !state.copy_proofs[capture.index()].permits_copy() {
                            return invalid_type(
                                at,
                                "original Program capture with unrestricted Copy custody",
                            );
                        }
                    }
                    crate::value::RuntimeLocalReadMode::Move => consumed.push(*capture),
                }
            }
            outputs.push(*dst);
        }
        AwbcInstruction::StreamYield { value, .. } => {
            if !state.copy_proofs[value.index()].permits_copy() {
                return invalid_type(at, "stream item is producer-proven copyable");
            }
            consumed.push(*value);
        }
        AwbcInstruction::RegisterDefer { captures, .. } => {
            consumed.extend(captures.iter().copied())
        }
        AwbcInstruction::MakeCallable { dst, captures, .. } => {
            consumed.extend(captures.iter().copied());
            outputs.push(*dst);
            output_proof = Some(
                CopyProof::Function(
                    captures
                        .iter()
                        .map(|capture| state.copy_proofs[capture.index()].clone())
                        .collect(),
                )
                .compact(),
            );
        }
        AwbcInstruction::SpecializeCallable { dst, src, .. } => {
            consumed.push(*src);
            outputs.push(*dst);
            output_proof = Some(state.copy_proofs[src.index()].clone());
        }
        AwbcInstruction::ApplyGroup { dst, callee, args } => {
            consumed.push(*callee);
            consumed.extend(args.iter().copied());
            outputs.push(*dst);
        }
        AwbcInstruction::MakeAgent { dst, operands, .. } => {
            consumed.extend(operands.iter().copied());
            outputs.push(*dst);
            // Constructor operands are not record fields in the opaque Agent
            // result. They establish whole-graph custody, not positional shape.
            output_proof = Some(
                if operands
                    .iter()
                    .all(|operand| state.copy_proofs[operand.index()].permits_copy())
                {
                    CopyProof::Copyable
                } else {
                    CopyProof::Affine
                },
            );
        }
        AwbcInstruction::MakeReductionUnchanged {
            dst, state: value, ..
        } => {
            consumed.push(*value);
            outputs.push(*dst);
        }
        AwbcInstruction::CallTraitMethod {
            dst,
            receiver,
            args,
            receiver_out,
            ..
        } => {
            consumed.push(*receiver);
            consumed.extend(args.iter().copied());
            outputs.push(*dst);
            outputs.extend(receiver_out.iter().copied());
            if let Some(receiver_out) = receiver_out {
                extra_output_proofs
                    .push((*receiver_out, state.copy_proofs[receiver.index()].clone()));
            }
        }
        AwbcInstruction::CommitDialogueResult { source } => consumed.push(*source),
        AwbcInstruction::Assign { place, value, .. } => {
            consumed.push(*value);
            let value_proof = state.copy_proofs[value.index()].clone();
            match place {
                AwbcMutablePlace::Local(target) => {
                    outputs.push(*target);
                    output_proof = Some(value_proof);
                }
                AwbcMutablePlace::Fields {
                    base: target,
                    fields,
                } => {
                    state.moved_fields.retain(|(register, path), _| {
                        *register != *target || !path.starts_with(fields)
                    });
                    mutated.push(*target);
                    mutated_proof = Some(update_record_proof_path(
                        &state.copy_proofs[target.index()],
                        program,
                        register_type(verifier, function, block, *target)?,
                        fields,
                        at,
                        |_| value_proof,
                    )?);
                }
            }
        }
    }

    let mut unique = BTreeSet::new();
    let mut unique_outputs = BTreeSet::new();
    for output in &outputs {
        if !unique_outputs.insert(*output) {
            return invalid_type(at, "instruction destinations are distinct");
        }
    }
    for source in &consumed {
        if !unique.insert(*source) {
            return invalid_type(at, "by-value operand registers are unique");
        }
        read_register(verifier, function, block, *source, state)?;
    }
    for source in &consumed {
        if outputs.contains(source) && !mutated.contains(source) {
            // Binary and Program start consume inputs before writing their
            // results, so a destination may reuse a vacated input register. The
            // uniqueness check above still rejects reading one owner twice.
            if !matches!(instruction, AwbcInstruction::Binary { dst, .. } if dst == source)
                && !matches!(instruction, AwbcInstruction::StartProgram { dst, .. } if dst == source)
                && !matches!(instruction, AwbcInstruction::CallTraitMethod { receiver_out: Some(out), receiver, .. } if out == source && receiver == source)
            {
                return invalid_type(at, "consumed source distinct from instruction destination");
            }
        }
        if mutated.contains(source) {
            return invalid_type(at, "by-value source distinct from mutable receiver");
        }
    }
    for source in consumed {
        clear_register(verifier, function, block, source, state)?;
    }
    for target in mutated {
        if let Some(proof) = mutated_proof.clone() {
            state.copy_proofs[target.index()] = proof;
        }
    }
    if let Some(proof) = output_proof
        && let Some(output) = outputs.first()
    {
        let ty = register_type(verifier, function, block, *output)?;
        state.copy_proofs[output.index()] = if runtime_type_permits_copy(program, ty, 0) {
            CopyProof::Copyable
        } else {
            proof
        };
    }
    for output in outputs {
        state.initialized[output.index()] = RuntimePlaceInitialization::Initialized;
        state
            .moved_fields
            .retain(|(register, _), _| *register != output);
    }
    for (output, proof) in extra_output_proofs {
        state.copy_proofs[output.index()] = proof;
    }
    Ok(())
}

fn dst_type(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    register: AwbcRegisterId,
) -> Result<AwbcTypeId, AwbcVerifyError> {
    register_type(verifier, function, block, register)
}

fn sequence_element_proof(
    proof: &CopyProof,
    program: &AwbcProgram,
    item_ty: AwbcTypeId,
) -> CopyProof {
    match proof {
        CopyProof::Copyable => CopyProof::Copyable,
        CopyProof::Sequence(values) => values
            .iter()
            .cloned()
            .reduce(|left, right| left.merge(&right))
            .unwrap_or_else(|| base_copy_proof(program, item_ty)),
        CopyProof::UniformSequence(item) => (**item).clone(),
        _ => base_copy_proof(program, item_ty),
    }
}

fn append_sequence_proof(sequence: CopyProof, value: CopyProof) -> CopyProof {
    match sequence {
        CopyProof::Copyable => {
            CopyProof::UniformSequence(Box::new(CopyProof::Copyable.merge(&value))).compact()
        }
        CopyProof::Sequence(mut values) => {
            values.push(value);
            CopyProof::Sequence(values).compact()
        }
        CopyProof::UniformSequence(item) => {
            CopyProof::UniformSequence(Box::new(item.merge(&value))).compact()
        }
        _ => CopyProof::Affine,
    }
}

#[derive(Clone, Copy)]
enum SequenceEnd {
    First,
    Last,
}

fn pop_sequence_proof(sequence: CopyProof, end: SequenceEnd) -> CopyProof {
    match sequence {
        CopyProof::Copyable => CopyProof::Copyable,
        CopyProof::Sequence(mut values) => {
            if !values.is_empty() {
                match end {
                    SequenceEnd::First => {
                        values.remove(0);
                    }
                    SequenceEnd::Last => {
                        values.pop();
                    }
                }
            }
            CopyProof::Sequence(values).compact()
        }
        CopyProof::UniformSequence(item) => CopyProof::UniformSequence(item),
        _ => CopyProof::Affine,
    }
}

fn update_record_proof_path(
    proof: &CopyProof,
    program: &AwbcProgram,
    mut ty: AwbcTypeId,
    path: &[crate::value::RuntimeRecordFieldId],
    at: &str,
    update: impl FnOnce(CopyProof) -> CopyProof,
) -> Result<CopyProof, AwbcVerifyError> {
    let mut proof = proof.clone();
    let mut parents = Vec::with_capacity(path.len());
    for field in path {
        let index = field.zero_based() as usize;
        let Some(AwbcRuntimeTypeShape::NominalRecord { fields, .. }) = runtime_shape(program, ty)
        else {
            return invalid_type(at, "mutable record proof path");
        };
        let mut values = match proof {
            CopyProof::Copyable => vec![CopyProof::Copyable; fields.len()],
            CopyProof::Record(values) => values,
            _ => return Ok(CopyProof::Affine),
        };
        if index >= values.len() {
            return invalid_type(at, "existing mutable proof field");
        }
        proof = std::mem::replace(&mut values[index], CopyProof::Affine);
        parents.push((values, index));
        ty = record_child_type(program, ty, *field, at)?;
    }
    proof = update(proof);
    for (mut values, index) in parents.into_iter().rev() {
        values[index] = proof;
        proof = CopyProof::Record(values).compact();
    }
    Ok(proof)
}

#[derive(Clone, Copy)]
enum MutablePlaceAccess {
    Read,
    Replace,
}

fn mutable_place_type(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    place: &AwbcMutablePlace,
    state: &FlowState,
    access: MutablePlaceAccess,
    at: &str,
) -> Result<(AwbcRegisterId, AwbcTypeId), AwbcVerifyError> {
    let base = place.base();
    let fields = place.fields();
    if matches!(place, AwbcMutablePlace::Local(_)) {
        let ty = match access {
            MutablePlaceAccess::Read => read_register(verifier, function, block, base, state)?,
            MutablePlaceAccess::Replace => register_type(verifier, function, block, base)?,
        };
        return Ok((base, ty));
    }
    if fields.is_empty() {
        return invalid_type(at, "nonempty projected mutable place");
    }
    let mut ty = read_aggregate_root(verifier, function, block, base, state)?;
    if state.moved_fields.keys().any(|(root, moved)| {
        *root == base
            && match access {
                MutablePlaceAccess::Read => fields.starts_with(moved) || moved.starts_with(fields),
                MutablePlaceAccess::Replace => {
                    fields.starts_with(moved) && fields.len() > moved.len()
                }
            }
    }) {
        return Err(AwbcVerifyError::UninitializedRegister {
            function,
            block,
            register: base.0,
        });
    }
    for field in fields {
        if !matches!(
            runtime_shape(verifier.program, ty),
            Some(AwbcRuntimeTypeShape::NominalRecord { .. })
        ) {
            return invalid_type(at, "nominal stored record place");
        }
        if verifier.program.runtime_types[ty.index()]
            .length_invariants()
            .iter()
            .any(|invariant| invariant.field() == *field)
        {
            return invalid_type(at, "record field protected by a length invariant");
        }
        ty = record_child_type(verifier.program, ty, *field, at)?;
    }
    Ok((base, ty))
}

impl RuntimeAgentTypeContext for AwbcProgram {
    type Type = AwbcTypeId;

    fn is_string(&self, ty: Self::Type) -> bool {
        matches!(runtime_shape(self, ty), Some(AwbcRuntimeTypeShape::String))
    }

    fn is_entity_reference(&self, ty: Self::Type) -> bool {
        matches!(
            runtime_shape(self, ty),
            Some(AwbcRuntimeTypeShape::EntityRef(_))
        )
    }

    fn is_u32(&self, ty: Self::Type) -> bool {
        matches!(
            runtime_shape(self, ty),
            Some(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::U32))
        )
    }

    fn agent_type(&self, ty: Self::Type) -> Option<RuntimeAgentTypeProjection<Self::Type>> {
        match runtime_shape(self, ty)? {
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::Probe(item)) => {
                Some(RuntimeAgentTypeProjection::Probe(*item))
            }
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::DataShape(item)) => {
                Some(RuntimeAgentTypeProjection::DataShape(*item))
            }
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::Leaf(kind)) => {
                RuntimeAgentTypeProjection::try_leaf(*kind)
            }
            _ => None,
        }
    }

    fn sequence_type(&self, ty: Self::Type) -> Option<(Self::Type, Option<u64>)> {
        match runtime_shape(self, ty)? {
            AwbcRuntimeTypeShape::Sequence { item, .. } => Some((*item, None)),
            AwbcRuntimeTypeShape::Array { item, length } => Some((*item, length.constant())),
            _ => None,
        }
    }

    fn tuple_type(&self, ty: Self::Type) -> Option<&[Self::Type]> {
        match runtime_shape(self, ty)? {
            AwbcRuntimeTypeShape::Tuple(items) => Some(items),
            _ => None,
        }
    }
}

fn apply_terminator(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    terminator: &AwbcTerminator,
    state: &FlowState,
    steps: &mut usize,
) -> Result<Vec<(usize, FlowState)>, AwbcVerifyError> {
    let program = verifier.program;
    let at = format!("terminator of block {block}");
    if !state.format_attempts.is_empty()
        && matches!(
            terminator,
            AwbcTerminator::GotoStatic { .. }
                | AwbcTerminator::GotoDynamic { .. }
                | AwbcTerminator::Dialogue { .. }
                | AwbcTerminator::Choice { .. }
                | AwbcTerminator::Await { .. }
                | AwbcTerminator::AwaitMany { .. }
                | AwbcTerminator::HostCall { .. }
                | AwbcTerminator::Complete
                | AwbcTerminator::Return { .. }
                | AwbcTerminator::SelectDialogueResult { .. }
        )
    {
        return invalid_type(&at, "nonlocal transfer leaves a format attempt open");
    }
    if program.functions[function].kind == AwbcFunctionKind::LineActivation
        && matches!(
            terminator,
            AwbcTerminator::Return { .. } | AwbcTerminator::Complete
        )
    {
        for group in program
            .line_task_groups
            .iter()
            .filter(|group| group.activation.index() == function)
        {
            for input in &group.shared_inputs {
                let actual = read_register(verifier, function, block, input.register, state)?;
                require_compatible(program, input.ty, actual, &at)?;
                if !state.copy_proofs[input.register.index()].permits_copy() {
                    return invalid_type(&at, "producer-proven unrestricted shared Line input");
                }
            }
        }
    }
    let mut successors = Vec::new();
    match terminator {
        AwbcTerminator::Jump { target } => {
            push_target(verifier, function, block, *target, state, &mut successors)?;
        }
        AwbcTerminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            let condition_ty = read_register(verifier, function, block, *condition, state)?;
            if !is_bool(runtime_shape(program, condition_ty)) {
                return invalid_type(&at, "bool branch condition");
            }
            push_target(
                verifier,
                function,
                block,
                *then_block,
                state,
                &mut successors,
            )?;
            push_target(
                verifier,
                function,
                block,
                *else_block,
                state,
                &mut successors,
            )?;
        }
        AwbcTerminator::SequenceNext {
            sequence,
            item,
            some_block,
            none_block,
        } => {
            if sequence == item {
                return invalid_type(&at, "sequence next item distinct from owned source");
            }
            let sequence_ty = read_register(verifier, function, block, *sequence, state)?;
            let Some(AwbcRuntimeTypeShape::Sequence {
                kind,
                item: item_ty,
            }) = runtime_shape(program, sequence_ty)
            else {
                return invalid_type(&at, "sequence next requires a variable-length sequence");
            };
            if !matches!(
                kind,
                RuntimePlanSequenceKind::Vec
                    | RuntimePlanSequenceKind::Seq
                    | RuntimePlanSequenceKind::Slice
            ) {
                return invalid_type(&at, "sequence next requires a variable-length sequence");
            }
            let dst_ty = register_type(verifier, function, block, *item)?;
            require_compatible(program, dst_ty, *item_ty, &at)?;
            if !state.initialized[item.index()].is_uninitialized() {
                return invalid_type(&at, "sequence next item destination is vacant");
            }
            let mut nonempty = state.clone();
            let source_proof = state.copy_proofs[sequence.index()].clone();
            nonempty.copy_proofs[sequence.index()] =
                pop_sequence_proof(source_proof.clone(), SequenceEnd::First);
            write_register(verifier, function, block, *item, &mut nonempty)?;
            nonempty.copy_proofs[item.index()] = source_proof
                .element(0)
                .unwrap_or_else(|| base_copy_proof(program, *item_ty));
            push_target(
                verifier,
                function,
                block,
                *some_block,
                &nonempty,
                &mut successors,
            )?;
            let mut empty = state.clone();
            empty.copy_proofs[sequence.index()] = CopyProof::Copyable;
            push_target(
                verifier,
                function,
                block,
                *none_block,
                &empty,
                &mut successors,
            )?;
        }
        AwbcTerminator::Match {
            scrutinee,
            arms,
            default,
        } => {
            let scrutinee_ty = read_register(verifier, function, block, *scrutinee, state)?;
            let range = checked_range(*arms, program.match_arms.len(), "match_arms", &at)?;
            for arm_index in range {
                let arm = &program.match_arms[arm_index];
                validate_pattern(
                    verifier,
                    function,
                    block,
                    arm.pattern,
                    scrutinee_ty,
                    None,
                    &mut state.clone(),
                    0,
                    steps,
                )?;
                if let Some(guard) = arm.guard {
                    check_index(program.functions.len(), guard.0, "functions", &at)?;
                    let signature =
                        &program.signatures[program.functions[guard.index()].signature.index()];
                    if signature.params.len() != 1
                        || !types_compatible(program, signature.params[0], scrutinee_ty)
                        || signature
                            .result
                            .is_none_or(|ty| !is_bool(runtime_shape(program, ty)))
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: format!("match arm {arm_index}"),
                            message: "guard must have signature (scrutinee) -> bool".to_owned(),
                        });
                    }
                    require_effects(
                        verifier,
                        function,
                        signature.effects,
                        &format!("match guard {}", guard.0),
                    )?;
                }
                push_target(
                    verifier,
                    function,
                    block,
                    arm.target,
                    state,
                    &mut successors,
                )?;
            }
            push_target(verifier, function, block, *default, state, &mut successors)?;
        }
        AwbcTerminator::CallFunction {
            function: callee,
            args,
            dst,
            resume,
        } => {
            check_index(program.functions.len(), callee.0, "functions", &at)?;
            if program.functions[callee.index()].kind == AwbcFunctionKind::ProgramTask {
                return invalid_type(&at, "Program task kernel entered through task admission");
            }
            let mut next = state.clone();
            verify_callable(
                verifier,
                function,
                block,
                program.functions[callee.index()].signature,
                args,
                *dst,
                &mut next,
                &at,
                &format!("function {}", callee.0),
            )?;
            let target = verify_resume(
                verifier,
                function,
                *resume,
                AwbcSafePointKind::CallableBoundary,
                &at,
            )?;
            successors.push((target, next));
        }
        AwbcTerminator::ProjectCall { call } => {
            let mut next = state.clone();
            verify_project_call(verifier, function, block, call, &mut next, &at, steps)?;
            successors.push((
                verify_resume(
                    verifier,
                    function,
                    call.resume,
                    AwbcSafePointKind::CallableBoundary,
                    &at,
                )?,
                next,
            ));
        }
        AwbcTerminator::GotoStatic {
            function: target,
            args,
        } => {
            check_index(program.functions.len(), target.0, "functions", &at)?;
            if program.flow_identity(*target).is_none() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "static goto target has no exact semantic Flow binding".to_owned(),
                });
            }
            // A terminal Flow transfer changes the active effect scope. It
            // shares the argument ABI with calls, but has no returning caller.
            verify_args(
                verifier,
                function,
                block,
                program.functions[target.index()].signature,
                args,
                state,
                &at,
            )?;
        }
        AwbcTerminator::GotoDynamic { target, args } => {
            let target_ty = read_register(verifier, function, block, *target, state)?;
            let shape = runtime_shape(program, target_ty);
            if !matches!(shape, Some(AwbcRuntimeTypeShape::Never))
                && !matches!(
                    shape,
                    Some(AwbcRuntimeTypeShape::EntityRef(reference))
                        if reference.family() == Some(arcweft_id::ProjectEntityReferenceFamily::Flow)
                )
            {
                return invalid_type(&at, "dynamic goto requires Ref<Flow>");
            }
            check_args_budget(verifier, args.len())?;
            for arg in args {
                read_register(verifier, function, block, *arg, state)?;
            }
            if !program.functions[function]
                .flags
                .contains(AwbcFunctionFlag::HasDynamicTarget)
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "dynamic goto requires HAS_DYNAMIC_TARGET function flag".to_owned(),
                });
            }
        }
        AwbcTerminator::Dialogue {
            target,
            content,
            values,
            effects,
            line_task_captures,
            result,
            resume,
        } => {
            let target_type = read_register(verifier, function, block, *target, state)?;
            if !is_character_dialogue_type(program, target_type) {
                return invalid_type(&at, "CharacterDialogue opaque target");
            }
            check_index(program.content_units.len(), content.0, "content_units", &at)?;
            let group = program.content_units[content.index()]
                .line_task_group
                .and_then(|group| program.line_task_groups.get(group.index()));
            if group.is_some_and(|group| {
                program
                    .functions
                    .get(group.activation.index())
                    .and_then(|function| program.signatures.get(function.signature.index()))
                    .is_none_or(|signature| signature.params.len() != line_task_captures.len())
            }) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "dialogue line-task capture arity disagrees with its content group"
                        .to_owned(),
                });
            }
            if group.is_none() && !line_task_captures.is_empty() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "dialogue without a content-owned line-task group carries captures"
                        .to_owned(),
                });
            }
            let Some(group) = group else {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "typed dialogue result requires a content-owned line-task group"
                        .to_owned(),
                });
            };
            if result.ty != group.result_type {
                return type_mismatch(&at, group.result_type, result.ty);
            }
            let destination_ty = register_type(verifier, function, block, result.destination)?;
            require_compatible(program, result.ty, destination_ty, &at)?;
            let mut next = state.clone();
            validate_pattern(
                verifier,
                function,
                block,
                result.pattern,
                result.ty,
                Some(AwbcBindMode::Declare),
                &mut next,
                0,
                steps,
            )?;
            let capture_types = program
                .functions
                .get(group.activation.index())
                .and_then(|function| program.signatures.get(function.signature.index()))
                .map(|signature| signature.params.as_slice())
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line activation capture signature is absent".to_owned(),
                })?;
            let capture_ownership = &program.functions[group.activation.index()].input_ownership;
            for ((capture, expected), ownership) in line_task_captures
                .iter()
                .zip(capture_types)
                .zip(capture_ownership)
            {
                let actual = read_register(verifier, function, block, *capture, state)?;
                require_compatible(program, *expected, actual, &at)?;
                if (ownership.requirement == RuntimeValueOwnershipRequirement::Unrestricted
                    || matches!(
                        ownership.transfer,
                        crate::plan::RuntimeFunctionInputTransfer::Transferred(
                            crate::plan::RuntimeFunctionCaptureMode::Copy
                                | crate::plan::RuntimeFunctionCaptureMode::SnapshotClone
                        )
                    ))
                    && !state.copy_proofs[capture.index()].permits_copy()
                {
                    return invalid_type(&at, "producer-proven unrestricted initial Line copy");
                }
            }
            let content_unit = &program.content_units[content.index()];
            let template = program
                .content_templates
                .iter()
                .find(|template| template.id == content_unit.template)
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "dialogue content unit references a missing template manifest"
                        .to_owned(),
                })?;
            if values.len() != template.slots.len() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "dialogue terminator bindings do not match the content slot manifest"
                        .to_owned(),
                });
            }
            for (index, binding) in values.iter().enumerate() {
                let expected =
                    crate::runtime_id::RuntimeDialogueValueSlotId::from_zero_based(index)
                        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "dialogue value slot count exceeds u32".to_owned(),
                        })?;
                if binding.slot != expected {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "dialogue value slots are not canonical and contiguous".to_owned(),
                    });
                }
                let manifest = &template.slots[index];
                if binding.role != manifest.role {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "dialogue terminator binding role disagrees with the content slot manifest"
                            .to_owned(),
                    });
                }
                let ty = read_register(verifier, function, block, binding.value, state)?;
                if ty != manifest.semantic_type {
                    return type_mismatch(&at, manifest.semantic_type, ty);
                }
                match binding.role {
                    AwbcDialogueValueRole::Interpolation => {}
                    AwbcDialogueValueRole::Content | AwbcDialogueValueRole::Formatted => {
                        if !is_exact_dialogue_content_type(program, ty) {
                            return invalid_type(&at, "exact DialogueContent opaque value");
                        }
                    }
                }
            }
            if effects.len() != template.effects.len() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message:
                        "dialogue terminator effect bindings do not match the content effect manifest"
                            .to_owned(),
                });
            }
            for (index, binding) in effects.iter().enumerate() {
                let expected =
                    crate::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(index)
                        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "dialogue effect site count exceeds u32".to_owned(),
                        })?;
                let manifest = &template.effects[index];
                if binding.site != expected || binding.site != manifest.site {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message:
                            "dialogue terminator effect sites are not canonical and contiguous"
                                .to_owned(),
                    });
                }
                verify_dialogue_effect_callable_state(
                    program,
                    binding.state,
                    &manifest.capture_types,
                    &at,
                )?;
                if binding.captures.len() != manifest.capture_types.len() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message:
                            "dialogue effect callback capture count disagrees with its manifest"
                                .to_owned(),
                    });
                }
                for (capture, expected) in binding.captures.iter().zip(&manifest.capture_types) {
                    let actual = read_register(verifier, function, block, *capture, state)?;
                    require_compatible(program, *expected, actual, &at)?;
                }
            }
            successors.push((
                verify_resume(
                    verifier,
                    function,
                    *resume,
                    AwbcSafePointKind::Dialogue,
                    &at,
                )?,
                next,
            ));
        }
        AwbcTerminator::Choice {
            choice,
            dst,
            resume,
        } => {
            check_index(program.choices.len(), choice.0, "choices", &at)?;
            let range = checked_range(
                program.choices[choice.index()].options,
                program.choice_options.len(),
                "choice_options",
                &at,
            )?;
            for operand in program.choice_options[range]
                .iter()
                .flat_map(|option| option.conditions.operands())
            {
                read_register(verifier, function, block, *operand, state)?;
                require_type_kind(verifier, function, block, *operand, is_bool, "bool", &at)?;
            }
            require_type_kind(
                verifier,
                function,
                block,
                *dst,
                is_choice_value,
                "choice result",
                &at,
            )?;
            let mut next = state.clone();
            write_register(verifier, function, block, *dst, &mut next)?;
            successors.push((
                verify_resume(verifier, function, *resume, AwbcSafePointKind::Choice, &at)?,
                next,
            ));
        }
        AwbcTerminator::Await {
            handle,
            binding,
            observer,
            resume,
        } => {
            let handle_ty = read_register(verifier, function, block, *handle, state)?;
            let Some(handle_shape) = runtime_shape(program, handle_ty) else {
                return invalid_type(&at, "task or need handle");
            };
            let result_ty = match handle_shape {
                AwbcRuntimeTypeShape::Need(item) | AwbcRuntimeTypeShape::Task(item) => *item,
                _ => return invalid_type(&at, "task or need handle"),
            };
            if !is_await_handle(Some(handle_shape)) {
                return invalid_type(&at, "task or need handle");
            }
            let mut next = state.clone();
            if let Some(pattern) = binding {
                validate_pattern(
                    verifier,
                    function,
                    block,
                    *pattern,
                    result_ty,
                    Some(AwbcBindMode::Declare),
                    &mut next,
                    0,
                    steps,
                )?;
            }
            let ready_block =
                verify_resume(verifier, function, *resume, AwbcSafePointKind::Await, &at)?;
            successors.push((ready_block, next));
            if let Some(observer) = observer {
                require_type_kind(
                    verifier,
                    function,
                    block,
                    observer.destination,
                    is_progress,
                    "await Progress observer",
                    &at,
                )?;
                let mut pending = state.clone();
                write_register(
                    verifier,
                    function,
                    block,
                    observer.destination,
                    &mut pending,
                )?;
                let observer_block = verify_resume(
                    verifier,
                    function,
                    observer.resume,
                    AwbcSafePointKind::Await,
                    &at,
                )?;
                if observer_block == ready_block {
                    return invalid_type(&at, "await ready and observer resumes are distinct");
                }
                successors.push((observer_block, pending));
            }
        }
        AwbcTerminator::AwaitMany {
            plan,
            source,
            binding,
            resume,
        } => {
            check_index(program.task_plans.len(), plan.0, "task_plans", &at)?;
            let task = &program.task_plans[plan.index()];
            match &task.execution {
                crate::awbc::schema::AwbcTaskPlanExecution::Program(body) => {
                    let crate::awbc::schema::AwbcProgramTaskKernel::Fanout {
                        source: position,
                        limit,
                        inputs,
                        ..
                    } = &body.body
                    else {
                        return invalid_type(&at, "AwaitMany original Program Fanout kernel");
                    };
                    if body.kernel.index() != function {
                        return invalid_type(
                            &at,
                            "Fanout entered only through its own admitted Program kernel",
                        );
                    }
                    let layout =
                        &program.frame_layouts[program.functions[function].frame_layout.index()];
                    let parameters = positional_parameter_registers(layout);
                    if parameters.get(*position as usize) != Some(source) {
                        return invalid_type(
                            &at,
                            "Fanout source is its original capture parameter",
                        );
                    }
                    read_register(verifier, function, block, *source, state)?;
                    read_register(
                        verifier,
                        function,
                        block,
                        parameters[*limit as usize],
                        state,
                    )?;
                    for input in inputs {
                        if let crate::awbc::schema::AwbcProgramFanoutInput::Capture { position } =
                            input
                        {
                            read_register(
                                verifier,
                                function,
                                block,
                                parameters[*position as usize],
                                state,
                            )?;
                        }
                    }
                    let mut next = state.clone();
                    clear_register(verifier, function, block, *source, &mut next)?;
                    for input in inputs {
                        if let crate::awbc::schema::AwbcProgramFanoutInput::Capture { position } =
                            input
                        {
                            clear_register(
                                verifier,
                                function,
                                block,
                                parameters[*position as usize],
                                &mut next,
                            )?;
                        }
                    }
                    if let Some(pattern) = binding {
                        validate_pattern(
                            verifier,
                            function,
                            block,
                            *pattern,
                            task.payload_type(),
                            Some(AwbcBindMode::Declare),
                            &mut next,
                            0,
                            steps,
                        )?;
                    }
                    successors.push((
                        verify_resume(
                            verifier,
                            function,
                            *resume,
                            AwbcSafePointKind::AwaitMany,
                            &at,
                        )?,
                        next,
                    ));
                }
                crate::awbc::schema::AwbcTaskPlanExecution::Host(host) => {
                    if !matches!(&host.kind, AwbcHostTaskPlanKind::AwaitMany { .. }) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "await-many references a single-task plan".to_owned(),
                        });
                    }
                    let source_ty = read_register(verifier, function, block, *source, state)?;
                    let item_type = match runtime_shape(program, source_ty) {
                        Some(
                            AwbcRuntimeTypeShape::Sequence { item, .. }
                            | AwbcRuntimeTypeShape::Array { item, .. },
                        ) => *item,
                        _ => return invalid_type(&at, "await-many exact sequence source"),
                    };
                    if !state.copy_proofs[source.index()].permits_copy() {
                        return invalid_type(
                            &at,
                            "await-many source with admitted deep Copy ownership",
                        );
                    }
                    if let AwbcHostTaskPlanKind::AwaitMany {
                        captures,
                        request_function,
                        child,
                        ..
                    } = &host.kind
                    {
                        let capture_types = &program.signatures[program.functions
                            [request_function.index()]
                        .signature
                        .index()]
                        .params;
                        for (capture, expected) in captures.iter().zip(capture_types) {
                            let actual = read_register(verifier, function, block, *capture, state)?;
                            require_compatible(program, *expected, actual, &at)?;
                            if !state.copy_proofs[capture.index()].permits_copy() {
                                return invalid_type(
                                    &at,
                                    "await-many capture with admitted deep Copy ownership",
                                );
                            }
                        }
                        let child_host =
                            program.task_plans[child.index()].host().ok_or_else(|| {
                                AwbcVerifyError::InvalidInvariant {
                                    at: at.clone(),
                                    message: "AwaitMany child requires a Host template".into(),
                                }
                            })?;
                        let AwbcHostTaskPlanKind::Template {
                            request_function, ..
                        } = child_host.kind
                        else {
                            unreachable!("structurally verified child template");
                        };
                        let inputs = &program.signatures[program.functions
                            [request_function.index()]
                        .signature
                        .index()]
                        .params;
                        require_compatible(
                            program,
                            *inputs.last().expect("structurally verified child item ABI"),
                            item_type,
                            &at,
                        )?;
                    }
                    let mut next = state.clone();
                    clear_register(verifier, function, block, *source, &mut next)?;
                    if let Some(pattern) = binding {
                        validate_pattern(
                            verifier,
                            function,
                            block,
                            *pattern,
                            task.payload_type(),
                            Some(AwbcBindMode::Declare),
                            &mut next,
                            0,
                            steps,
                        )?;
                    }
                    successors.push((
                        verify_resume(
                            verifier,
                            function,
                            *resume,
                            AwbcSafePointKind::AwaitMany,
                            &at,
                        )?,
                        next,
                    ));
                }
            }
        }
        AwbcTerminator::HostCall {
            call,
            args,
            dst,
            resume,
        } => {
            check_index(program.host_calls.len(), call.0, "host_calls", &at)?;
            let call = &program.host_calls[call.index()];
            let mut next = state.clone();
            verify_callable(
                verifier,
                function,
                block,
                call.signature,
                args,
                *dst,
                &mut next,
                &at,
                &format!("host call {}", call.public_id.0),
            )?;
            successors.push((
                verify_resume(
                    verifier,
                    function,
                    *resume,
                    AwbcSafePointKind::HostCall,
                    &at,
                )?,
                next,
            ));
        }
        AwbcTerminator::Complete => {
            let row = &program.functions[function];
            let signature = &program.signatures[row.signature.index()];
            if row.kind != AwbcFunctionKind::Flow
                || !row.semantic_role.allows_implicit_unit_completion()
                || !signature.result.is_some_and(|ty| {
                    matches!(runtime_shape(program, ty), Some(AwbcRuntimeTypeShape::Unit))
                })
            {
                return Err(AwbcVerifyError::ResultShapeMismatch { at });
            }
            if !state.scopes.is_empty() {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: "completion leaves lexical scopes open".to_owned(),
                });
            }
        }
        AwbcTerminator::Return { value } => {
            let signature = &program.signatures[program.functions[function].signature.index()];
            match (signature.result, value) {
                (None, None) => {}
                (Some(expected), Some(register)) => {
                    let actual = read_register(verifier, function, block, *register, state)?;
                    if program.functions[function].kind == AwbcFunctionKind::LineCancellationHandler
                    {
                        if expected != actual {
                            return Err(AwbcVerifyError::TypeMismatch {
                                at: at.clone(),
                                expected: expected.0,
                                actual: actual.0,
                            });
                        }
                    } else {
                        require_compatible(program, expected, actual, &at)?;
                    }
                }
                _ => {
                    return Err(AwbcVerifyError::ResultShapeMismatch { at });
                }
            }
            if !state.scopes.is_empty() {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: "return leaves lexical scopes open".to_owned(),
                });
            }
        }
        AwbcTerminator::SelectDialogueResult { value } => {
            if !matches!(
                program.functions[function].kind,
                AwbcFunctionKind::LineTask | AwbcFunctionKind::LineCancellationHandler
            ) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message:
                        "SelectDialogueResult is outside an owning line task action or cancellation handler"
                            .to_owned(),
                });
            }
            let group = program.line_task_group_for_function(
                crate::awbc::schema::AwbcFunctionId(u32::try_from(function).map_err(|_| {
                    AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "line function index exceeds the AWBC identity domain".to_owned(),
                    }
                })?),
                &at,
            )?;
            let actual = read_register(verifier, function, block, *value, state)?;
            require_compatible(program, group.result_type, actual, &at)?;
            if !state.scopes.is_empty() {
                return Err(AwbcVerifyError::ScopeDiscipline {
                    function,
                    block,
                    message: "dialogue result selection leaves lexical scopes open".to_owned(),
                });
            }
        }
        AwbcTerminator::Trap { message, .. } => {
            if let Some(message) = message {
                check_string(program, *message, &at)?;
            }
        }
        AwbcTerminator::BudgetYield { resume } => {
            successors.push((
                verify_resume(
                    verifier,
                    function,
                    *resume,
                    AwbcSafePointKind::BudgetYield,
                    &at,
                )?,
                state.clone(),
            ));
        }
        AwbcTerminator::Unreachable => {}
    }
    apply_terminator_copy_and_move_effects(
        verifier,
        function,
        block,
        terminator,
        state,
        &mut successors,
        &at,
    )?;
    if let AwbcTerminator::Await {
        handle,
        observer: Some(observer),
        ..
    } = terminator
    {
        // A progress continuation transfers the suspended Need identity back
        // to its original register. The ready continuation consumes it.
        let observer_block = program.resume_points[observer.resume.index()].block.index();
        let (_, pending) = successors
            .iter_mut()
            .find(|(block, _)| *block == observer_block)
            .expect("verified observer resume has a successor");
        write_register(verifier, function, block, *handle, pending)?;
    }
    Ok(successors)
}

fn apply_terminator_copy_and_move_effects(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    terminator: &AwbcTerminator,
    state: &FlowState,
    successors: &mut [(usize, FlowState)],
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let mut consumed = Vec::new();
    let mut outputs = BTreeSet::new();
    match terminator {
        AwbcTerminator::Match { scrutinee, .. } => consumed.push(*scrutinee),
        AwbcTerminator::CallFunction { args, dst, .. } => {
            consumed.extend(args.iter().copied());
            outputs.extend(dst.iter().copied());
        }
        AwbcTerminator::GotoStatic { args, .. } => consumed.extend(args.iter().copied()),
        AwbcTerminator::HostCall { args, dst, .. } => {
            consumed.extend(args.iter().copied());
            outputs.extend(dst.iter().copied());
        }
        AwbcTerminator::ProjectCall { call } => {
            consumed.push(call.callee);
            consumed.extend(call.operands.iter().map(|operand| operand.value));
            extend_pattern_targets(verifier.program, call.result_pattern, &mut outputs)?;
        }
        AwbcTerminator::GotoDynamic { target, args } => {
            consumed.push(*target);
            consumed.extend(args.iter().copied());
        }
        AwbcTerminator::Dialogue {
            target,
            content,
            values,
            effects,
            line_task_captures,
            result,
            ..
        } => {
            consumed.push(*target);
            consumed.extend(values.iter().map(|binding| binding.value));
            consumed.extend(
                effects
                    .iter()
                    .flat_map(|effect| effect.captures.iter().copied()),
            );
            let activation = verifier.program.content_units[content.index()]
                .line_task_group
                .and_then(|group| verifier.program.line_task_groups.get(group.index()))
                .and_then(|group| verifier.program.functions.get(group.activation.index()))
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.to_owned(),
                    message: "Dialogue activation input ABI is absent".to_owned(),
                })?;
            consumed.extend(
                line_task_captures
                    .iter()
                    .zip(&activation.input_ownership)
                    .filter_map(|(register, input)| {
                        matches!(
                            input.transfer,
                            crate::plan::RuntimeFunctionInputTransfer::Transferred(
                                crate::plan::RuntimeFunctionCaptureMode::Move
                            )
                        )
                        .then_some(*register)
                    }),
            );
            outputs.insert(result.destination);
            extend_pattern_targets(verifier.program, result.pattern, &mut outputs)?;
        }
        AwbcTerminator::Await {
            handle,
            binding,
            observer,
            ..
        } => {
            consumed.push(*handle);
            if let Some(pattern) = binding {
                extend_pattern_targets(verifier.program, *pattern, &mut outputs)?;
            }
            outputs.extend(observer.iter().map(|observer| observer.destination));
        }
        AwbcTerminator::AwaitMany {
            plan,
            source,
            binding,
            ..
        } => {
            consumed.push(*source);
            if let crate::awbc::schema::AwbcTaskPlanExecution::Program(body) =
                &verifier.program.task_plans[plan.index()].execution
                && let crate::awbc::schema::AwbcProgramTaskKernel::Fanout { inputs, .. } =
                    &body.body
            {
                let owner = &verifier.program.functions[function];
                let parameters = positional_parameter_registers(
                    &verifier.program.frame_layouts[owner.frame_layout.index()],
                );
                for input in inputs {
                    if let crate::awbc::schema::AwbcProgramFanoutInput::Capture { position } = input
                    {
                        consumed.push(parameters[*position as usize]);
                    }
                }
            }
            if let Some(pattern) = binding {
                extend_pattern_targets(verifier.program, *pattern, &mut outputs)?;
            }
        }
        AwbcTerminator::Choice { dst, .. } => {
            outputs.insert(*dst);
        }
        AwbcTerminator::Jump { .. }
        | AwbcTerminator::Branch { .. }
        | AwbcTerminator::SequenceNext { .. }
        | AwbcTerminator::Complete
        | AwbcTerminator::Return { .. }
        | AwbcTerminator::SelectDialogueResult { .. }
        | AwbcTerminator::Trap { .. }
        | AwbcTerminator::BudgetYield { .. }
        | AwbcTerminator::Unreachable => {}
    }
    let mut unique = BTreeSet::new();
    for source in &consumed {
        if !unique.insert(*source) {
            return invalid_type(at, "terminator by-value operand registers are unique");
        }
        read_register(verifier, function, block, *source, state)?;
    }
    for (_, state) in successors {
        let restored_outputs = consumed
            .iter()
            .filter(|register| {
                outputs.contains(register)
                    && state
                        .initialized
                        .get(register.index())
                        .is_some_and(|state| state.is_initialized())
            })
            .copied()
            .collect::<BTreeSet<_>>();
        for source in &consumed {
            if !outputs.contains(source)
                && state
                    .initialized
                    .get(source.index())
                    .is_some_and(|state| state.is_initialized())
            {
                clear_register(verifier, function, block, *source, state)?;
            }
        }
        for output in restored_outputs {
            let ty = register_type(verifier, function, block, output)?;
            state.initialized[output.index()] = RuntimePlaceInitialization::Initialized;
            state.copy_proofs[output.index()] = base_copy_proof(verifier.program, ty);
        }
    }
    Ok(())
}

fn extend_pattern_targets(
    program: &AwbcProgram,
    pattern: AwbcPatternId,
    outputs: &mut BTreeSet<AwbcRegisterId>,
) -> Result<(), AwbcVerifyError> {
    let mut targets = BTreeSet::new();
    validate_unique_pattern_binding_targets(program, pattern, pattern, &mut targets, 0, 1024)?;
    outputs.extend(targets);
    Ok(())
}

fn verify_project_call(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    call: &crate::awbc::schema::AwbcProjectCall,
    state: &mut FlowState,
    at: &str,
    steps: &mut usize,
) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    check_args_budget(verifier, call.operands.len())?;
    check_args_budget(verifier, call.ordinary.len())?;
    let definition = program
        .callable_states
        .get(call.state.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "project-call input state is absent".to_owned(),
        })?;
    if Some(call.completed_group) != definition.active_group() {
        return invalid_type(
            at,
            "project-call group disagrees with its checked state position",
        );
    }
    let declared = call.binding == crate::plan::RuntimeCallableGroupBinding::Declared;
    if !declared && call.ordinary.len() != definition.parameters.len() {
        return argument_count(at, definition.parameters.len(), call.ordinary.len());
    }
    let actual_callee = read_register(verifier, function, block, call.callee, state)?;
    if declared {
        if call.attached.is_some()
            || matches!(
                definition.position,
                RuntimeCallablePosition::WithinGroup { .. }
            )
        {
            return invalid_type(
                at,
                "declared call disagrees with its remaining callable inputs",
            );
        }
    } else {
        require_project_call_compatible(program, definition.function_type, actual_callee, at)?;
    }

    let mut sources = BTreeSet::new();
    let mut previous = None;
    for (ordinary_index, row) in call.ordinary.iter().enumerate() {
        let parameter = match row {
            AwbcProjectCallOrdinaryMaterialization::Fixed { parameter, .. }
            | AwbcProjectCallOrdinaryMaterialization::Rest { parameter, .. } => *parameter,
        };
        if !call
            .binding
            .admits_parameter(ordinary_index, previous, parameter)
        {
            return invalid_type(at, "project-call logical parameter rows are not dense");
        }
        previous = Some(parameter);
        let Some(input) = definition
            .parameters
            .iter()
            .find(|input| input.coordinate.parameter == parameter)
        else {
            return invalid_type(at, "project-call formal coordinate is absent");
        };
        match row {
            AwbcProjectCallOrdinaryMaterialization::Fixed { source_index, .. } => {
                if !matches!(
                    input.kind,
                    RuntimeCallableParameterKind::Fixed | RuntimeCallableParameterKind::Optional
                ) {
                    return invalid_type(at, "fixed call materialization targets a rest parameter");
                }
                let operand = project_call_operand(call, *source_index, at)?;
                if operand.mode != AwbcProjectCallOperandMode::Value {
                    return invalid_type(at, "fixed project-call source must be a value operand");
                }
                let actual = read_register(verifier, function, block, operand.value, state)?;
                require_project_call_operand_type(
                    verifier,
                    function,
                    if declared {
                        input.abi_ty
                    } else {
                        input.binding_ty
                    },
                    actual,
                    at,
                    steps,
                )?;
                insert_project_call_source(&mut sources, *source_index, call.operands.len(), at)?;
            }
            AwbcProjectCallOrdinaryMaterialization::Rest { source_indices, .. } => {
                if input.kind != RuntimeCallableParameterKind::Rest
                    || source_indices.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return invalid_type(
                        at,
                        "rest call materialization disagrees with its parameter",
                    );
                }
                let Some(AwbcRuntimeTypeShape::Sequence {
                    kind: RuntimePlanSequenceKind::Vec,
                    item,
                }) = runtime_shape(program, input.binding_ty)
                else {
                    return invalid_type(at, "rest binding type must be a sequence");
                };
                require_project_call_compatible(program, input.abi_ty, *item, at)?;
                for source_index in source_indices {
                    let operand = project_call_operand(call, *source_index, at)?;
                    let actual = read_register(verifier, function, block, operand.value, state)?;
                    match operand.mode {
                        AwbcProjectCallOperandMode::Value => {
                            require_project_call_operand_type(
                                verifier,
                                function,
                                input.abi_ty,
                                actual,
                                at,
                                steps,
                            )?;
                        }
                        AwbcProjectCallOperandMode::Spread => {
                            verify_project_call_spread(
                                verifier,
                                function,
                                input.abi_ty,
                                actual,
                                at,
                                steps,
                            )?;
                        }
                    }
                    insert_project_call_source(
                        &mut sources,
                        *source_index,
                        call.operands.len(),
                        at,
                    )?;
                }
            }
        }
    }
    if let Some(attached) = &call.attached {
        verify_project_call_attached(
            verifier,
            function,
            block,
            call,
            attached,
            &definition.attached,
            &mut sources,
            state,
            at,
            steps,
        )?;
    } else if !matches!(definition.attached, RuntimeCallableAttachedContract::None) {
        return invalid_type(
            at,
            "project-call omits its attached materialization evidence",
        );
    }
    for index in 0..call.operands.len() {
        let index = u32::try_from(index).map_err(|_| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "project-call source count exceeds u32".to_owned(),
        })?;
        if !sources.contains(&index) {
            return invalid_type(at, "project-call source operand is not consumed");
        }
    }

    let mut consumed_registers = BTreeSet::new();
    if !consumed_registers.insert(call.callee)
        || call
            .operands
            .iter()
            .any(|operand| !consumed_registers.insert(operand.value))
    {
        return invalid_type(
            at,
            "project-call callee and physical operands must use distinct registers",
        );
    }

    if let RuntimeCallableAttachedContract::Defaulted { default, .. } = &definition.attached {
        let crate::plan::RuntimeCallableDefault::Body {
            function: default_function,
            ..
        } = default
        else {
            return invalid_type(at, "project-call cannot execute an unbound generic default");
        };
        let target = program
            .functions
            .get(default_function.index())
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.to_owned(),
                message: "callable default target is absent".to_owned(),
            })?;
        require_effects(
            verifier,
            function,
            program.signatures[target.signature.index()].effects,
            "callable default",
        )?;
    }
    if let RuntimeCallableTransition::Invoke {
        function: target, ..
    } = &definition.transition
    {
        let function_row = program.functions.get(target.index()).ok_or_else(|| {
            AwbcVerifyError::InvalidInvariant {
                at: at.to_owned(),
                message: "callable invocation target is absent".to_owned(),
            }
        })?;
        require_effects(
            verifier,
            function,
            program.signatures[function_row.signature.index()].effects,
            "callable invocation",
        )?;
    }
    let result_proof = if declared {
        callable_copy::declared_group(verifier, call, definition, state, actual_callee, steps)?
    } else {
        project_call_result_copy_proof(program, call, definition, state)
    };
    for register in consumed_registers {
        clear_register(verifier, function, block, register, state)?;
    }
    validate_pattern(
        verifier,
        function,
        block,
        call.result_pattern,
        definition.result,
        Some(AwbcBindMode::Declare),
        state,
        0,
        steps,
    )?;
    assign_pattern_copy_proofs(
        verifier,
        function,
        block,
        call.result_pattern,
        definition.result,
        &result_proof,
        state,
        0,
    )
}

/// A retained ProjectCall result is a new callable whose slots are projected
/// from the exact input state and materialized group. Invocation results have
/// no interprocedural Copy summary, so only the sealed Retain transition can
/// carry a producer proof into the result pattern.
fn project_call_result_copy_proof(
    program: &AwbcProgram,
    call: &crate::awbc::schema::AwbcProjectCall,
    definition: &RuntimeCallableStateDefinition<AwbcTypeId, crate::awbc::schema::AwbcFunctionId>,
    state: &FlowState,
) -> CopyProof {
    let RuntimeCallableTransition::Retain { values, .. } = &definition.transition else {
        return base_copy_proof(program, definition.result);
    };
    let callee = &state.copy_proofs[call.callee.index()];
    let arguments = project_call_argument_copy_proofs(call, state);
    let attached = match (&definition.attached, &call.attached) {
        (
            RuntimeCallableAttachedContract::Optional { .. },
            Some(crate::awbc::schema::AwbcProjectCallAttachedMaterialization {
                presence: AwbcProjectCallAttachedPresence::OptionalOmitted,
                ..
            }),
        ) => CopyProof::Copyable,
        (
            RuntimeCallableAttachedContract::Defaulted { ty, .. },
            Some(crate::awbc::schema::AwbcProjectCallAttachedMaterialization {
                presence: AwbcProjectCallAttachedPresence::DefaultedOmitted,
                ..
            }),
        ) => base_copy_proof(program, *ty),
        (_, Some(attached)) => attached
            .source_index
            .and_then(|index| call.operands.get(index as usize))
            .map_or(CopyProof::Affine, |operand| {
                state.copy_proofs[operand.value.index()].clone()
            }),
        _ => CopyProof::Affine,
    };
    callee.retaining(values, &arguments, &attached)
}

fn project_call_argument_copy_proofs(
    call: &crate::awbc::schema::AwbcProjectCall,
    state: &FlowState,
) -> Vec<CopyProof> {
    call.ordinary
        .iter()
        .map(|row| match row {
            AwbcProjectCallOrdinaryMaterialization::Fixed { source_index, .. } => call
                .operands
                .get(*source_index as usize)
                .map_or(CopyProof::Affine, |operand| {
                    state.copy_proofs[operand.value.index()].clone()
                }),
            AwbcProjectCallOrdinaryMaterialization::Rest { source_indices, .. } => {
                if source_indices.iter().all(|index| {
                    call.operands.get(*index as usize).is_some_and(|operand| {
                        state.copy_proofs[operand.value.index()].permits_copy()
                    })
                }) {
                    CopyProof::Copyable
                } else {
                    CopyProof::Affine
                }
            }
        })
        .collect()
}

fn verify_apply_group(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    (destination, callee): (AwbcRegisterId, AwbcRegisterId),
    arguments: &[AwbcRegisterId],
    at: &str,
    steps: &mut usize,
) -> Result<(AwbcTypeId, AwbcTypeId), AwbcVerifyError> {
    let program = verifier.program;
    let callee_type = register_type(verifier, function, block, callee)?;
    let Some(AwbcRuntimeTypeShape::Function {
        parameters,
        result: arrow_result,
        ..
    }) = runtime_shape(program, callee_type)
    else {
        return invalid_type(at, "group application callee must have a function type");
    };
    if arguments.len() > parameters.len() {
        return invalid_type(
            at,
            "group application supplies more values than its function arrow",
        );
    }
    for (argument, expected) in arguments.iter().zip(parameters) {
        let actual = register_type(verifier, function, block, *argument)?;
        require_project_call_operand_type(verifier, function, *expected, actual, at, steps)?;
    }
    let destination_type = register_type(verifier, function, block, destination)?;
    let owner = function_type_owner(program, function);
    let budget = verifier.budget.dataflow_steps;
    let complete = arguments.len() == parameters.len();
    if complete
        && !project_call_types_compatible(program, destination_type, *arrow_result)
        && !callable_type_admitted(
            program,
            owner,
            destination_type,
            *arrow_result,
            steps,
            budget,
        )?
    {
        return type_mismatch(at, destination_type, *arrow_result);
    }
    let mut admitted_partial = false;
    for definition in &program.callable_states {
        callable_copy::charge_work(steps, 1, budget)?;
        if !callable_type_admitted(
            program,
            owner,
            callee_type,
            definition.function_type,
            steps,
            budget,
        )? {
            continue;
        }
        let result_type = if complete {
            Some(definition.result)
        } else if arguments.is_empty() {
            Some(definition.function_type)
        } else {
            definition
                .positional_partial(arguments.len())
                .and_then(|partial| program.callable_states.get(partial.state.index()))
                .map(|target| target.function_type)
        };
        if let Some(actual) = result_type
            && (project_call_types_compatible(program, destination_type, actual)
                || callable_type_admitted(program, owner, destination_type, actual, steps, budget)?)
        {
            if complete {
                return Ok((callee_type, destination_type));
            }
            admitted_partial = true;
            continue;
        }
        if !complete {
            return invalid_type(
                at,
                "admitted callee has no sealed positional partial for this result type",
            );
        }
    }
    if admitted_partial {
        return Ok((callee_type, destination_type));
    }
    invalid_type(
        at,
        "group application has no sealed callable state with this result type",
    )
}

fn project_call_operand<'a>(
    call: &'a crate::awbc::schema::AwbcProjectCall,
    index: u32,
    at: &str,
) -> Result<&'a crate::awbc::schema::AwbcProjectCallOperand, AwbcVerifyError> {
    let index = usize::try_from(index).map_err(|_| AwbcVerifyError::IndexOutOfBounds {
        table: "project-call operands",
        index,
        at: at.to_owned(),
    })?;
    call.operands
        .get(index)
        .ok_or_else(|| AwbcVerifyError::IndexOutOfBounds {
            table: "project-call operands",
            index: u32::try_from(index).unwrap_or(u32::MAX),
            at: at.to_owned(),
        })
}

fn insert_project_call_source(
    sources: &mut BTreeSet<u32>,
    index: u32,
    operand_count: usize,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let index_usize = usize::try_from(index).map_err(|_| AwbcVerifyError::IndexOutOfBounds {
        table: "project-call operands",
        index,
        at: at.to_owned(),
    })?;
    if index_usize >= operand_count || !sources.insert(index) {
        return invalid_type(at, "project-call source operand is repeated");
    }
    Ok(())
}

fn verify_project_call_spread(
    verifier: &Verifier<'_, '_>,
    function: usize,
    expected: AwbcTypeId,
    source: AwbcTypeId,
    at: &str,
    steps: &mut usize,
) -> Result<(), AwbcVerifyError> {
    let invalid_item = || invalid_type(at, "rest spread source has the wrong item type");
    let items = match runtime_shape(verifier.program, source) {
        Some(
            AwbcRuntimeTypeShape::Sequence { item, .. } | AwbcRuntimeTypeShape::Array { item, .. },
        ) => std::slice::from_ref(item),
        Some(AwbcRuntimeTypeShape::Tuple(items)) => items,
        _ => return invalid_item(),
    };
    for &item in items {
        match require_project_call_operand_type(verifier, function, expected, item, at, steps) {
            Err(
                AwbcVerifyError::TypeMismatch { .. } | AwbcVerifyError::InvalidInvariant { .. },
            ) => {
                return invalid_item();
            }
            result => result?,
        }
    }
    Ok(())
}

fn verify_project_call_attached(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    call: &crate::awbc::schema::AwbcProjectCall,
    attached: &crate::awbc::schema::AwbcProjectCallAttachedMaterialization,
    contract: &RuntimeCallableAttachedContract<AwbcTypeId, crate::awbc::schema::AwbcFunctionId>,
    sources: &mut BTreeSet<u32>,
    state: &FlowState,
    at: &str,
    steps: &mut usize,
) -> Result<(), AwbcVerifyError> {
    let present = matches!(
        &attached.presence,
        AwbcProjectCallAttachedPresence::RequiredPresent
            | AwbcProjectCallAttachedPresence::OptionalPresent
            | AwbcProjectCallAttachedPresence::DefaultedPresent
    );
    if present != attached.source_index.is_some() {
        return invalid_type(at, "project-call attached source parity is invalid");
    }
    let expected_value = match (contract, &attached.presence) {
        (
            RuntimeCallableAttachedContract::Required { ty },
            AwbcProjectCallAttachedPresence::RequiredPresent,
        )
        | (
            RuntimeCallableAttachedContract::Defaulted { ty, .. },
            AwbcProjectCallAttachedPresence::DefaultedPresent,
        ) => Some(*ty),
        (
            RuntimeCallableAttachedContract::Optional { value, .. },
            AwbcProjectCallAttachedPresence::OptionalPresent,
        ) => Some(*value),
        (
            RuntimeCallableAttachedContract::Optional { .. },
            AwbcProjectCallAttachedPresence::OptionalOmitted,
        )
        | (
            RuntimeCallableAttachedContract::Defaulted { .. },
            AwbcProjectCallAttachedPresence::DefaultedOmitted,
        ) => None,
        _ => {
            return invalid_type(
                at,
                "project-call attached evidence disagrees with its state",
            );
        }
    };
    if let Some(expected) = expected_value {
        let index = attached
            .source_index
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.to_owned(),
                message: "present attached source is absent".to_owned(),
            })?;
        let operand = project_call_operand(call, index, at)?;
        if operand.mode != AwbcProjectCallOperandMode::Value {
            return invalid_type(at, "attached source must be a value operand");
        }
        let actual = read_register(verifier, function, block, operand.value, state)?;
        require_project_call_operand_type(verifier, function, expected, actual, at, steps)?;
        insert_project_call_source(sources, index, call.operands.len(), at)?;
    }
    Ok(())
}

fn push_target(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    target: AwbcBlockId,
    state: &FlowState,
    successors: &mut Vec<(usize, FlowState)>,
) -> Result<(), AwbcVerifyError> {
    if !block_is_in_function(verifier, function, target) {
        return Err(AwbcVerifyError::ControlFlowEscapesFunction {
            function,
            block,
            target: target.0,
        });
    }
    successors.push((target.index(), state.clone()));
    Ok(())
}

fn verify_resume(
    verifier: &Verifier<'_, '_>,
    function: usize,
    resume: AwbcResumePointId,
    expected: AwbcSafePointKind,
    at: &str,
) -> Result<usize, AwbcVerifyError> {
    check_index(
        verifier.program.resume_points.len(),
        resume.0,
        "resume_points",
        at,
    )?;
    let point = &verifier.program.resume_points[resume.index()];
    let function_layout = verifier.program.functions[function].frame_layout;
    if point.function.index() != function
        || point.frame_layout != function_layout
        || point.kind != expected
        || !block_is_in_function(verifier, function, point.block)
    {
        return Err(AwbcVerifyError::ResumePointMismatch {
            resume: resume.0,
            at: at.to_owned(),
        });
    }
    Ok(point.block.index())
}

#[allow(
    clippy::too_many_arguments,
    reason = "trait-call verification keeps receiver, arguments, and write-back state explicit"
)]
fn verify_trait_method_call(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    signature_id: AwbcSignatureId,
    receiver_mode: AwbcTraitReceiverMode,
    receiver: AwbcRegisterId,
    args: &[AwbcRegisterId],
    dst: AwbcRegisterId,
    receiver_out: Option<AwbcRegisterId>,
    state: &mut FlowState,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    check_index(
        verifier.program.signatures.len(),
        signature_id.0,
        "signatures",
        at,
    )?;
    check_args_budget(verifier, args.len())?;
    let program = verifier.program;
    let signature = &program.signatures[signature_id.index()];
    let Some(receiver_ty) = signature.params.first().copied() else {
        return invalid_type(at, "trait method receiver parameter");
    };
    let actual_receiver = read_register(verifier, function, block, receiver, state)?;
    require_compatible(program, receiver_ty, actual_receiver, at)?;

    let expected_args = signature.params.len().saturating_sub(1);
    if expected_args != args.len() {
        return argument_count(at, expected_args, args.len());
    }
    for (expected, arg) in signature.params.iter().skip(1).zip(args) {
        let actual = read_register(verifier, function, block, *arg, state)?;
        require_compatible(program, *expected, actual, at)?;
    }
    require_effects(verifier, function, signature.effects, "trait method")?;

    let Some(result) = signature.result else {
        return Err(AwbcVerifyError::ResultShapeMismatch { at: at.to_owned() });
    };
    let dst_ty = register_type(verifier, function, block, dst)?;
    require_compatible(program, result, dst_ty, at)?;
    write_register(verifier, function, block, dst, state)?;

    match receiver_mode {
        AwbcTraitReceiverMode::MutRef => {
            let Some(receiver_out) = receiver_out else {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.to_owned(),
                    message: "mut trait call must write receiver_out".to_owned(),
                });
            };
            let out_ty = register_type(verifier, function, block, receiver_out)?;
            require_compatible(program, receiver_ty, out_ty, at)?;
            write_register(verifier, function, block, receiver_out, state)?;
        }
        AwbcTraitReceiverMode::Owned | AwbcTraitReceiverMode::SharedRef => {
            if receiver_out.is_some() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.to_owned(),
                    message: "non-mut trait call cannot write receiver_out".to_owned(),
                });
            }
        }
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "call verification keeps the function/block/state operands visible at the ABI boundary"
)]
fn verify_callable(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    signature: AwbcSignatureId,
    args: &[AwbcRegisterId],
    dst: Option<AwbcRegisterId>,
    state: &mut FlowState,
    at: &str,
    callee: &str,
) -> Result<(), AwbcVerifyError> {
    verify_call_args(
        verifier, function, block, signature, args, state, at, callee,
    )?;
    let signature = &verifier.program.signatures[signature.index()];
    match (signature.result, dst) {
        (None, None) => {}
        (Some(expected), Some(dst)) => {
            let actual = register_type(verifier, function, block, dst)?;
            require_compatible(verifier.program, expected, actual, at)?;
            write_register(verifier, function, block, dst, state)?;
        }
        _ => {
            return Err(AwbcVerifyError::ResultShapeMismatch { at: at.to_owned() });
        }
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "call verification keeps the function/block/state operands visible at the ABI boundary"
)]
fn verify_call_args(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    signature: AwbcSignatureId,
    args: &[AwbcRegisterId],
    state: &FlowState,
    at: &str,
    callee: &str,
) -> Result<(), AwbcVerifyError> {
    verify_args(verifier, function, block, signature, args, state, at)?;
    let effects = verifier.program.signatures[signature.index()].effects;
    require_effects(verifier, function, effects, callee)
}

fn verify_args(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    signature: AwbcSignatureId,
    args: &[AwbcRegisterId],
    state: &FlowState,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    check_index(
        verifier.program.signatures.len(),
        signature.0,
        "signatures",
        at,
    )?;
    check_args_budget(verifier, args.len())?;
    let signature = &verifier.program.signatures[signature.index()];
    if signature.params.len() != args.len() {
        return argument_count(at, signature.params.len(), args.len());
    }
    for (arg, expected) in args.iter().zip(&signature.params) {
        let actual = read_register(verifier, function, block, *arg, state)?;
        require_compatible(verifier.program, *expected, actual, at)?;
    }
    Ok(())
}

fn require_effects(
    verifier: &Verifier<'_, '_>,
    calling_function: usize,
    required: AwbcEffectSetId,
    callee: &str,
) -> Result<(), AwbcVerifyError> {
    let caller_effects = verifier.program.signatures[verifier.program.functions[calling_function]
        .signature
        .index()]
    .effects;
    if !effect_set_is_subset(verifier.program, required, caller_effects) {
        return Err(AwbcVerifyError::EffectSetMismatch {
            caller: calling_function,
            callee: callee.to_owned(),
        });
    }
    Ok(())
}

fn check_args_budget(verifier: &Verifier<'_, '_>, actual: usize) -> Result<(), AwbcVerifyError> {
    if actual > verifier.budget.args_per_call {
        Err(AwbcVerifyError::BudgetExceeded {
            budget: "args_per_call",
        })
    } else {
        Ok(())
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "recursive pattern verification carries explicit function, block, type, mode, state, and depth invariants"
)]
fn validate_pattern(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    pattern: AwbcPatternId,
    value_ty: AwbcTypeId,
    mode: Option<AwbcBindMode>,
    state: &mut FlowState,
    depth: usize,
    steps: &mut usize,
) -> Result<(), AwbcVerifyError> {
    if depth > verifier.budget.pattern_depth {
        return Err(AwbcVerifyError::PatternDepthExceeded {
            pattern: pattern.index(),
            limit: verifier.budget.pattern_depth,
        });
    }
    check_index(
        verifier.program.patterns.len(),
        pattern.0,
        "patterns",
        &format!("pattern use in block {block}"),
    )?;
    if depth == 0 {
        validate_unique_pattern_binding_targets(
            verifier.program,
            pattern,
            pattern,
            &mut BTreeSet::new(),
            0,
            verifier.budget.pattern_depth,
        )?;
    }
    let program = verifier.program;
    match &program.patterns[pattern.index()] {
        AwbcPattern::Or(alternatives) => {
            let initial = state.clone();
            let mut shared = None;
            for alternative in alternatives {
                let mut current = initial.clone();
                validate_pattern(
                    verifier,
                    function,
                    block,
                    *alternative,
                    value_ty,
                    mode,
                    &mut current,
                    depth + 1,
                    steps,
                )?;
                if let Some(expected) = &shared {
                    if expected != &current {
                        return invalid_type("Or binding state", "identical alternative bindings");
                    }
                } else {
                    shared = Some(current);
                }
            }
            *state = shared.ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: "Or pattern".to_owned(),
                message: "empty alternatives".to_owned(),
            })?;
        }
        AwbcPattern::Bind {
            target, expected, ..
        } => {
            let target_ty = register_type(verifier, function, block, *target)?;
            require_value_assignable(
                verifier,
                function,
                target_ty,
                value_ty,
                "pattern binding",
                steps,
            )?;
            if let Some(expected) = expected {
                require_value_assignable(
                    verifier,
                    function,
                    *expected,
                    value_ty,
                    "typed pattern",
                    steps,
                )?;
            }
            match mode {
                Some(AwbcBindMode::Declare | AwbcBindMode::Guard) => {
                    write_register(verifier, function, block, *target, state)?;
                }
                Some(AwbcBindMode::Assign) => {
                    read_register(verifier, function, block, *target, state)?;
                }
                None => {}
            }
        }
        AwbcPattern::Discard => {}
        AwbcPattern::Literal(constant) => {
            check_index(
                program.constants.len(),
                constant.0,
                "constants",
                "literal pattern",
            )?;
            if !constant_matches_type(program, &program.constants[constant.index()], value_ty, 0) {
                return invalid_type("literal pattern", "constant compatible with scrutinee");
            }
        }
        AwbcPattern::Entity(value) => {
            if !matches!(
                runtime_shape(program, value_ty),
                Some(AwbcRuntimeTypeShape::EntityRef(expected)) if expected.accepts(value)
            ) && !matches!(
                runtime_shape(program, value_ty),
                Some(AwbcRuntimeTypeShape::Dynamic)
            ) {
                return invalid_type("entity pattern", "entity reference");
            }
        }
        AwbcPattern::Tuple(items) => match runtime_shape(program, value_ty) {
            Some(
                shape @ (AwbcRuntimeTypeShape::Tuple(_) | AwbcRuntimeTypeShape::Traversal { .. }),
            ) => {
                let arity = shape.tuple_arity().expect("positional product shape");
                if items.len() != arity {
                    return argument_count("tuple pattern", arity, items.len());
                }
                for (ordinal, child) in items.iter().enumerate() {
                    let ty = shape
                        .tuple_element(ordinal)
                        .expect("admitted product arity");
                    validate_pattern(
                        verifier,
                        function,
                        block,
                        *child,
                        *ty,
                        mode,
                        state,
                        depth + 1,
                        steps,
                    )?;
                }
            }
            Some(AwbcRuntimeTypeShape::Dynamic) => {
                for child in items {
                    validate_pattern(
                        verifier,
                        function,
                        block,
                        *child,
                        value_ty,
                        mode,
                        state,
                        depth + 1,
                        steps,
                    )?;
                }
            }
            _ => return invalid_type("tuple pattern", "tuple scrutinee"),
        },
        AwbcPattern::Record { ty, fields, rest } => {
            if let Some(expected) = ty {
                require_compatible(program, *expected, value_ty, "record pattern")?;
            }
            let record_ty = ty.unwrap_or(value_ty);
            match runtime_shape(program, record_ty) {
                Some(
                    AwbcRuntimeTypeShape::Record {
                        fields: type_fields,
                        ..
                    }
                    | AwbcRuntimeTypeShape::NominalRecord {
                        fields: type_fields,
                        ..
                    },
                ) => {
                    for field in fields {
                        let Some(field_ty) = type_fields.get(field.field as usize) else {
                            return Err(AwbcVerifyError::IndexOutOfBounds {
                                table: "record fields",
                                index: field.field,
                                at: "record pattern".to_owned(),
                            });
                        };
                        validate_pattern(
                            verifier,
                            function,
                            block,
                            field.pattern,
                            field_ty.ty,
                            mode,
                            state,
                            depth + 1,
                            steps,
                        )?;
                    }
                }
                Some(AwbcRuntimeTypeShape::Dynamic) if ty.is_none() => {
                    for field in fields {
                        validate_pattern(
                            verifier,
                            function,
                            block,
                            field.pattern,
                            value_ty,
                            mode,
                            state,
                            depth + 1,
                            steps,
                        )?;
                    }
                }
                _ => return invalid_type("record pattern", "typed record scrutinee"),
            }
            if let AwbcPatternRest::Bind(rest) = rest {
                let rest_ty = register_type(verifier, function, block, *rest)?;
                require_compatible(program, rest_ty, value_ty, "record rest binding")?;
                match mode {
                    Some(AwbcBindMode::Declare | AwbcBindMode::Guard) => {
                        write_register(verifier, function, block, *rest, state)?;
                    }
                    Some(AwbcBindMode::Assign) => {
                        read_register(verifier, function, block, *rest, state)?;
                    }
                    None => {}
                }
            }
        }
        AwbcPattern::Sequence { items, rest } => {
            let item_ty = match runtime_shape(program, value_ty) {
                Some(AwbcRuntimeTypeShape::Sequence { item: item_ty, .. }) => *item_ty,
                Some(AwbcRuntimeTypeShape::Array { item, length }) => {
                    let actual = length
                        .constant()
                        .and_then(|length| usize::try_from(length).ok())
                        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                            at: "sequence pattern".to_owned(),
                            message: "Array pattern requires a closed length".to_owned(),
                        })?;
                    if !rest.accepts_len(items.len(), actual) {
                        return argument_count("Array pattern", actual, items.len());
                    }
                    *item
                }
                Some(AwbcRuntimeTypeShape::Dynamic) => {
                    dynamic_type(program).ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                        at: "sequence pattern".to_owned(),
                        message: "dynamic sequence pattern has no Dynamic runtime type".to_owned(),
                    })?
                }
                _ => {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: "sequence pattern".to_owned(),
                        message: "sequence pattern requires sequence, Array, or Dynamic type"
                            .to_owned(),
                    });
                }
            };
            for child in items {
                validate_pattern(
                    verifier,
                    function,
                    block,
                    *child,
                    item_ty,
                    mode,
                    state,
                    depth + 1,
                    steps,
                )?;
            }
            if let AwbcPatternRest::Bind(rest) = rest {
                let rest_ty = register_type(verifier, function, block, *rest)?;
                require_compatible(program, rest_ty, value_ty, "sequence rest binding")?;
                match mode {
                    Some(AwbcBindMode::Declare | AwbcBindMode::Guard) => {
                        write_register(verifier, function, block, *rest, state)?;
                    }
                    Some(AwbcBindMode::Assign) => {
                        read_register(verifier, function, block, *rest, state)?;
                    }
                    None => {}
                }
            }
        }
        AwbcPattern::Variant {
            ty,
            case,
            case_name,
            payload,
        } => {
            check_string(program, *case_name, "variant pattern")?;
            require_compatible(program, *ty, value_ty, "variant pattern")?;
            match runtime_shape(program, *ty) {
                Some(AwbcRuntimeTypeShape::Variant { cases, .. }) => {
                    let Some(case_layout) = cases.get(*case as usize) else {
                        return Err(AwbcVerifyError::IndexOutOfBounds {
                            table: "variant cases",
                            index: *case,
                            at: "variant pattern".to_owned(),
                        });
                    };
                    if case_layout.name != *case_name {
                        return invalid_type("variant pattern", "variant case name");
                    }
                    match (case_layout.payload, payload) {
                        (Some(payload_ty), Some(pattern)) => validate_pattern(
                            verifier,
                            function,
                            block,
                            *pattern,
                            payload_ty,
                            mode,
                            state,
                            depth + 1,
                            steps,
                        )?,
                        (None, None) => {}
                        _ => {
                            return Err(AwbcVerifyError::ResultShapeMismatch {
                                at: "variant pattern payload".to_owned(),
                            });
                        }
                    }
                }
                _ => return invalid_type("variant pattern", "typed variant scrutinee"),
            }
        }
        AwbcPattern::Whole { target, inner } => {
            let target_ty = register_type(verifier, function, block, *target)?;
            require_compatible(program, target_ty, value_ty, "whole pattern")?;
            validate_pattern(
                verifier,
                function,
                block,
                *inner,
                value_ty,
                mode,
                state,
                depth + 1,
                steps,
            )?;
            match mode {
                Some(AwbcBindMode::Declare | AwbcBindMode::Guard) => {
                    write_register(verifier, function, block, *target, state)?;
                }
                Some(AwbcBindMode::Assign) => {
                    read_register(verifier, function, block, *target, state)?;
                }
                None => {}
            }
        }
    }
    Ok(())
}

fn assign_pattern_copy_proofs(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    pattern: AwbcPatternId,
    value_ty: AwbcTypeId,
    proof: &CopyProof,
    state: &mut FlowState,
    depth: usize,
) -> Result<(), AwbcVerifyError> {
    if depth > verifier.budget.pattern_depth {
        return Err(AwbcVerifyError::PatternDepthExceeded {
            pattern: pattern.index(),
            limit: verifier.budget.pattern_depth,
        });
    }
    let program = verifier.program;
    match program
        .patterns
        .get(pattern.index())
        .ok_or(AwbcVerifyError::IndexOutOfBounds {
            table: "patterns",
            index: pattern.0,
            at: format!("pattern proof in block {block}"),
        })? {
        AwbcPattern::Or(alternatives) => {
            let initial = state.clone();
            let mut shared: Option<FlowState> = None;
            for alternative in alternatives {
                let mut current = initial.clone();
                assign_pattern_copy_proofs(
                    verifier,
                    function,
                    block,
                    *alternative,
                    value_ty,
                    proof,
                    &mut current,
                    depth + 1,
                )?;
                if let Some(expected) = &mut shared {
                    expected.copy_proofs.merge(&current.copy_proofs);
                } else {
                    shared = Some(current);
                }
            }
            *state = shared.ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: "Or pattern proof".to_owned(),
                message: "empty alternatives".to_owned(),
            })?;
        }
        AwbcPattern::Bind { target, .. } => {
            state.copy_proofs[target.index()] = proof.clone();
        }
        AwbcPattern::Tuple(items) => {
            let shape = runtime_shape(program, value_ty);
            for (ordinal, child) in items.iter().enumerate() {
                let child_ty = shape
                    .and_then(|shape| shape.tuple_element(ordinal).copied())
                    .unwrap_or(value_ty);
                let child_proof = proof
                    .element(ordinal)
                    .unwrap_or_else(|| base_copy_proof(program, child_ty));
                assign_pattern_copy_proofs(
                    verifier,
                    function,
                    block,
                    *child,
                    child_ty,
                    &child_proof,
                    state,
                    depth + 1,
                )?;
            }
        }
        AwbcPattern::Sequence { items, rest } => {
            let item_ty = match runtime_shape(program, value_ty) {
                Some(
                    AwbcRuntimeTypeShape::Sequence { item, .. }
                    | AwbcRuntimeTypeShape::Array { item, .. },
                ) => *item,
                Some(AwbcRuntimeTypeShape::Dynamic) => dynamic_type(program).unwrap_or(value_ty),
                _ => value_ty,
            };
            for (ordinal, child) in items.iter().enumerate() {
                let child_proof = proof
                    .element(ordinal)
                    .unwrap_or_else(|| base_copy_proof(program, item_ty));
                assign_pattern_copy_proofs(
                    verifier,
                    function,
                    block,
                    *child,
                    item_ty,
                    &child_proof,
                    state,
                    depth + 1,
                )?;
            }
            if let AwbcPatternRest::Bind(target) = rest {
                let rest_ty = register_type(verifier, function, block, *target)?;
                state.copy_proofs[target.index()] = match proof {
                    CopyProof::Sequence(values) => {
                        CopyProof::Sequence(values.iter().skip(items.len()).cloned().collect())
                    }
                    CopyProof::UniformSequence(item) => CopyProof::UniformSequence(item.clone()),
                    CopyProof::Copyable => CopyProof::Copyable,
                    _ => base_copy_proof(program, rest_ty),
                };
            }
        }
        AwbcPattern::Record { ty, fields, rest } => {
            let record_ty = ty.unwrap_or(value_ty);
            let field_layouts = match runtime_shape(program, record_ty) {
                Some(
                    AwbcRuntimeTypeShape::Record { fields, .. }
                    | AwbcRuntimeTypeShape::NominalRecord { fields, .. },
                ) => Some(fields.as_slice()),
                _ => None,
            };
            for field in fields {
                let child_ty = field_layouts
                    .and_then(|fields| fields.get(field.field as usize).map(|field| field.ty))
                    .unwrap_or(value_ty);
                let child_proof = proof
                    .element(field.field as usize)
                    .unwrap_or_else(|| base_copy_proof(program, child_ty));
                assign_pattern_copy_proofs(
                    verifier,
                    function,
                    block,
                    field.pattern,
                    child_ty,
                    &child_proof,
                    state,
                    depth + 1,
                )?;
            }
            if let AwbcPatternRest::Bind(target) = rest {
                let field_bindings = fields.iter().try_fold(false, |found, field| {
                    Ok::<_, AwbcVerifyError>(
                        found || pattern_has_binding(program, field.pattern, depth + 1)?,
                    )
                })?;
                if field_bindings && !proof.permits_copy() {
                    return invalid_type(
                        "record pattern",
                        "affine record cannot be retained alongside field bindings",
                    );
                }
                state.copy_proofs[target.index()] = proof.clone();
            }
        }
        AwbcPattern::Variant {
            ty, case, payload, ..
        } => {
            if let Some(payload) = payload {
                let payload_ty = match runtime_shape(program, *ty) {
                    Some(AwbcRuntimeTypeShape::Variant { cases, .. }) => {
                        cases.get(*case as usize).and_then(|case| case.payload)
                    }
                    _ => None,
                }
                .unwrap_or(value_ty);
                let payload_proof = match proof {
                    CopyProof::Variant {
                        case: proof_case,
                        payload: Some(payload_proof),
                    } if proof_case == case => (**payload_proof).clone(),
                    CopyProof::Copyable => CopyProof::Copyable,
                    _ => base_copy_proof(program, payload_ty),
                };
                assign_pattern_copy_proofs(
                    verifier,
                    function,
                    block,
                    *payload,
                    payload_ty,
                    &payload_proof,
                    state,
                    depth + 1,
                )?;
            }
        }
        AwbcPattern::Whole { target, inner } => {
            if pattern_has_binding(program, *inner, depth + 1)? && !proof.permits_copy() {
                return invalid_type(
                    "whole pattern",
                    "affine whole value cannot be retained alongside inner bindings",
                );
            }
            state.copy_proofs[target.index()] = proof.clone();
            assign_pattern_copy_proofs(
                verifier,
                function,
                block,
                *inner,
                value_ty,
                proof,
                state,
                depth + 1,
            )?;
        }
        AwbcPattern::Discard | AwbcPattern::Literal(_) | AwbcPattern::Entity(_) => {}
    }
    Ok(())
}

fn pattern_has_binding(
    program: &AwbcProgram,
    pattern: AwbcPatternId,
    depth: usize,
) -> Result<bool, AwbcVerifyError> {
    if depth > 1024 {
        return Err(AwbcVerifyError::PatternDepthExceeded {
            pattern: pattern.index(),
            limit: 1024,
        });
    }
    let pattern =
        program
            .patterns
            .get(pattern.index())
            .ok_or(AwbcVerifyError::IndexOutOfBounds {
                table: "patterns",
                index: pattern.0,
                at: "pattern binding query".to_owned(),
            })?;
    match pattern {
        AwbcPattern::Or(alternatives) => alternatives.iter().try_fold(false, |found, pattern| {
            Ok(found || pattern_has_binding(program, *pattern, depth + 1)?)
        }),
        AwbcPattern::Bind { .. } | AwbcPattern::Whole { .. } => Ok(true),
        AwbcPattern::Tuple(items)
        | AwbcPattern::Sequence {
            items,
            rest: AwbcPatternRest::Exact | AwbcPatternRest::Ignore,
        } => items.iter().try_fold(false, |found, item| {
            Ok::<_, AwbcVerifyError>(found || pattern_has_binding(program, *item, depth + 1)?)
        }),
        AwbcPattern::Sequence { items, rest } => {
            if matches!(rest, AwbcPatternRest::Bind(_)) {
                Ok(true)
            } else {
                items.iter().try_fold(false, |found, item| {
                    Ok::<_, AwbcVerifyError>(
                        found || pattern_has_binding(program, *item, depth + 1)?,
                    )
                })
            }
        }
        AwbcPattern::Record { fields, rest, .. } => {
            if matches!(rest, AwbcPatternRest::Bind(_)) {
                Ok(true)
            } else {
                fields.iter().try_fold(false, |found, field| {
                    Ok::<_, AwbcVerifyError>(
                        found || pattern_has_binding(program, field.pattern, depth + 1)?,
                    )
                })
            }
        }
        AwbcPattern::Variant {
            payload: Some(payload),
            ..
        } => pattern_has_binding(program, *payload, depth + 1),
        AwbcPattern::Discard
        | AwbcPattern::Literal(_)
        | AwbcPattern::Entity(_)
        | AwbcPattern::Variant { payload: None, .. } => Ok(false),
    }
}

fn validate_unique_pattern_binding_targets(
    program: &AwbcProgram,
    root: AwbcPatternId,
    pattern: AwbcPatternId,
    targets: &mut BTreeSet<AwbcRegisterId>,
    depth: usize,
    limit: usize,
) -> Result<(), AwbcVerifyError> {
    if depth > limit {
        return Err(AwbcVerifyError::PatternDepthExceeded {
            pattern: pattern.index(),
            limit,
        });
    }
    let record = &program.patterns[pattern.index()];
    match record {
        AwbcPattern::Or(alternatives) => {
            if alternatives.len() < 2 {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: "Or pattern bindings".to_owned(),
                    message: "at least two alternatives required".to_owned(),
                });
            }
            let initial = targets.clone();
            let mut shared = None;
            for alternative in alternatives {
                let mut current = initial.clone();
                validate_unique_pattern_binding_targets(
                    program,
                    root,
                    *alternative,
                    &mut current,
                    depth + 1,
                    limit,
                )?;
                if let Some(expected) = &shared {
                    if expected != &current {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: "Or pattern bindings".to_owned(),
                            message: "alternative binding inventories differ".to_owned(),
                        });
                    }
                } else {
                    shared = Some(current);
                }
            }
            *targets = shared.expect("at least two alternatives");
            Ok(())
        }
        AwbcPattern::Bind { target, .. } => insert_pattern_binding(root, *target, targets),
        AwbcPattern::Tuple(children)
        | AwbcPattern::Sequence {
            items: children,
            rest: AwbcPatternRest::Exact | AwbcPatternRest::Ignore,
        } => {
            for child in children {
                validate_unique_pattern_binding_targets(
                    program,
                    root,
                    *child,
                    targets,
                    depth + 1,
                    limit,
                )?;
            }
            Ok(())
        }
        AwbcPattern::Sequence {
            items,
            rest: AwbcPatternRest::Bind(target),
        } => {
            for child in items {
                validate_unique_pattern_binding_targets(
                    program,
                    root,
                    *child,
                    targets,
                    depth + 1,
                    limit,
                )?;
            }
            insert_pattern_binding(root, *target, targets)
        }
        AwbcPattern::Record { fields, rest, .. } => {
            for field in fields {
                validate_unique_pattern_binding_targets(
                    program,
                    root,
                    field.pattern,
                    targets,
                    depth + 1,
                    limit,
                )?;
            }
            if let AwbcPatternRest::Bind(target) = rest {
                insert_pattern_binding(root, *target, targets)?;
            }
            Ok(())
        }
        AwbcPattern::Variant {
            payload: Some(payload),
            ..
        } => validate_unique_pattern_binding_targets(
            program,
            root,
            *payload,
            targets,
            depth + 1,
            limit,
        ),
        AwbcPattern::Whole { target, inner } => {
            validate_unique_pattern_binding_targets(
                program,
                root,
                *inner,
                targets,
                depth + 1,
                limit,
            )?;
            insert_pattern_binding(root, *target, targets)
        }
        AwbcPattern::Discard
        | AwbcPattern::Literal(_)
        | AwbcPattern::Entity(_)
        | AwbcPattern::Variant { payload: None, .. } => Ok(()),
    }
}

fn insert_pattern_binding(
    root: AwbcPatternId,
    target: AwbcRegisterId,
    targets: &mut BTreeSet<AwbcRegisterId>,
) -> Result<(), AwbcVerifyError> {
    if targets.insert(target) {
        Ok(())
    } else {
        Err(AwbcVerifyError::DuplicatePatternBindingTarget {
            pattern: root.index(),
            register: target.0,
        })
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "projection verification mirrors the typed opcode operands plus dataflow state"
)]
fn project_ordinal(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    dst: AwbcRegisterId,
    target: AwbcRegisterId,
    ordinal: u32,
    tuple: bool,
    state: &mut FlowState,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    let target_ty = read_register(verifier, function, block, target, state)?;
    let dst_ty = register_type(verifier, function, block, dst)?;
    let projected = match runtime_shape(program, target_ty) {
        Some(shape) if tuple && shape.tuple_arity().is_some() => {
            shape.tuple_element(ordinal as usize).copied()
        }
        Some(
            AwbcRuntimeTypeShape::Record { fields, .. }
            | AwbcRuntimeTypeShape::NominalRecord { fields, .. },
        ) if !tuple => fields.get(ordinal as usize).map(|field| field.ty),
        Some(AwbcRuntimeTypeShape::Dynamic) => Some(target_ty),
        _ => None,
    }
    .ok_or_else(|| AwbcVerifyError::IndexOutOfBounds {
        table: if tuple {
            "tuple fields"
        } else {
            "record fields"
        },
        index: ordinal,
        at: at.to_owned(),
    })?;
    require_compatible(program, dst_ty, projected, at)?;
    write_register(verifier, function, block, dst, state)
}

fn record_child_type(
    program: &AwbcProgram,
    owner: AwbcTypeId,
    field: crate::value::RuntimeRecordFieldId,
    at: &str,
) -> Result<AwbcTypeId, AwbcVerifyError> {
    match runtime_shape(program, owner) {
        Some(
            AwbcRuntimeTypeShape::Record { fields, .. }
            | AwbcRuntimeTypeShape::NominalRecord { fields, .. },
        ) => fields
            .get(field.zero_based() as usize)
            .filter(|entry| entry.field == field)
            .map(|entry| entry.ty)
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.into(),
                message: "selected record child does not exist".into(),
            }),
        _ => Err(AwbcVerifyError::InvalidInvariant {
            at: at.into(),
            message: "place projection requires a separable record schema".into(),
        }),
    }
}

fn read_aggregate_root(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    root: AwbcRegisterId,
    state: &FlowState,
) -> Result<AwbcTypeId, AwbcVerifyError> {
    let ty = register_type(verifier, function, block, root)?;
    if !state.initialized[root.index()].is_initialized() {
        return Err(AwbcVerifyError::UninitializedRegister {
            function,
            block,
            register: root.0,
        });
    }
    Ok(ty)
}

fn read_place_type(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    root: AwbcRegisterId,
    fields: &[crate::value::RuntimeRecordFieldId],
    state: &FlowState,
) -> Result<AwbcTypeId, AwbcVerifyError> {
    let mut ty = read_aggregate_root(verifier, function, block, root, state)?;
    if state.moved_fields.keys().any(|(register, path)| {
        *register == root && (path.starts_with(fields) || fields.starts_with(path))
    }) {
        return Err(AwbcVerifyError::UninitializedRegister {
            function,
            block,
            register: root.0,
        });
    }
    for field in fields {
        ty = record_child_type(verifier.program, ty, *field, "local place")?;
    }
    Ok(ty)
}

fn read_register(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    register: AwbcRegisterId,
    state: &FlowState,
) -> Result<AwbcTypeId, AwbcVerifyError> {
    let ty = register_type(verifier, function, block, register)?;
    if !state.initialized[register.index()].is_initialized()
        || state.moved_fields.keys().any(|(root, _)| *root == register)
    {
        return Err(AwbcVerifyError::UninitializedRegister {
            function,
            block,
            register: register.0,
        });
    }
    Ok(ty)
}

fn write_register(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    register: AwbcRegisterId,
    state: &mut FlowState,
) -> Result<(), AwbcVerifyError> {
    let ty = register_type(verifier, function, block, register)?;
    state.initialized[register.index()] = RuntimePlaceInitialization::Initialized;
    state.moved_fields.retain(|(root, _), _| *root != register);
    state.copy_proofs[register.index()] = base_copy_proof(verifier.program, ty);
    Ok(())
}

fn clear_register(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    register: AwbcRegisterId,
    state: &mut FlowState,
) -> Result<(), AwbcVerifyError> {
    register_type(verifier, function, block, register)?;
    state.initialized[register.index()] = RuntimePlaceInitialization::Uninitialized;
    state.moved_fields.retain(|(root, _), _| *root != register);
    state.copy_proofs[register.index()] = CopyProof::Affine;
    Ok(())
}

fn base_copy_proof(program: &AwbcProgram, ty: AwbcTypeId) -> CopyProof {
    if runtime_type_permits_copy(program, ty, 0) {
        CopyProof::Copyable
    } else {
        CopyProof::Affine
    }
}

fn register_type(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    register: AwbcRegisterId,
) -> Result<AwbcTypeId, AwbcVerifyError> {
    let layout = function_layout(verifier, function);
    layout
        .slots
        .get(register.index())
        .map(|slot| slot.ty)
        .ok_or(AwbcVerifyError::RegisterOutOfBounds {
            function,
            block,
            register: register.0,
        })
}

fn function_layout<'a>(verifier: &'a Verifier<'_, '_>, function: usize) -> &'a AwbcFrameLayout {
    &verifier.program.frame_layouts[verifier.program.functions[function].frame_layout.index()]
}

fn require_type_kind(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: usize,
    register: AwbcRegisterId,
    predicate: fn(Option<&AwbcRuntimeTypeShape>) -> bool,
    label: &str,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let ty = register_type(verifier, function, block, register)?;
    if predicate(runtime_shape(verifier.program, ty)) {
        Ok(())
    } else {
        invalid_type(at, label)
    }
}

fn require_compatible(
    program: &AwbcProgram,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    if types_compatible(program, expected, actual) {
        Ok(())
    } else {
        type_mismatch(at, expected, actual)
    }
}

fn require_project_call_compatible(
    program: &AwbcProgram,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    if matches!(
        runtime_shape(program, expected),
        Some(AwbcRuntimeTypeShape::Dynamic)
    ) || matches!(
        runtime_shape(program, actual),
        Some(AwbcRuntimeTypeShape::Dynamic)
    ) {
        return invalid_type(at, "project-call ABI cannot use Dynamic types");
    }
    if project_call_types_compatible(program, expected, actual) {
        Ok(())
    } else {
        type_mismatch(at, expected, actual)
    }
}

fn require_project_call_operand_type(
    verifier: &Verifier<'_, '_>,
    function: usize,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
    at: &str,
    steps: &mut usize,
) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    if matches!(
        runtime_shape(program, expected),
        Some(AwbcRuntimeTypeShape::Dynamic)
    ) || matches!(
        runtime_shape(program, actual),
        Some(AwbcRuntimeTypeShape::Dynamic)
    ) {
        return invalid_type(at, "project-call ABI cannot use Dynamic types");
    }
    require_value_assignable(verifier, function, expected, actual, at, steps)
}

fn require_value_assignable(
    verifier: &Verifier<'_, '_>,
    function: usize,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
    at: &str,
    steps: &mut usize,
) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    if !matches!(
        runtime_shape(program, expected),
        Some(AwbcRuntimeTypeShape::Function { .. })
    ) || !matches!(
        runtime_shape(program, actual),
        Some(AwbcRuntimeTypeShape::Function { .. })
    ) || expected == actual
    {
        return require_compatible(program, expected, actual, at);
    }
    if callable_type_admitted(
        program,
        function_type_owner(program, function),
        expected,
        actual,
        steps,
        verifier.budget.dataflow_steps,
    )? {
        Ok(())
    } else {
        type_mismatch(at, expected, actual)
    }
}

fn function_type_owner(program: &AwbcProgram, function: usize) -> Option<AwbcTypeId> {
    program.functions[function]
        .type_context
        .map(|context| context.owner_type())
}

fn callable_type_admitted(
    program: &AwbcProgram,
    owner: Option<AwbcTypeId>,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
    steps: &mut usize,
    budget: usize,
) -> Result<bool, AwbcVerifyError> {
    let Some(AwbcRuntimeTypeShape::Function {
        parameters: expected_parameters,
        ..
    }) = runtime_shape(program, expected)
    else {
        return Ok(false);
    };
    let Some(AwbcRuntimeTypeShape::Function {
        parameters: actual_parameters,
        ..
    }) = runtime_shape(program, actual)
    else {
        return Ok(false);
    };
    if expected_parameters.len() != actual_parameters.len() {
        return Ok(false);
    }
    if expected == actual {
        return Ok(true);
    }
    let remaining = budget.saturating_sub(*steps);
    let mut limits = crate::entry::RuntimeSchemaLimits::engine_default();
    limits.max_validation_work = limits.max_validation_work.min(remaining as u64);
    let work = crate::entry::schema::value_budget::ValidationWork::new(limits);
    let accepted =
        crate::program_types::callable_operand_accepts(program, owner, expected, actual, &work)
            .map_err(|_| AwbcVerifyError::BudgetExceeded {
                budget: "callable operand type",
            })?;
    callable_copy::charge_work(steps, work.consumed() as usize, budget)?;
    Ok(accepted)
}

fn project_call_types_compatible(
    program: &AwbcProgram,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
) -> bool {
    !matches!(
        runtime_shape(program, expected),
        Some(AwbcRuntimeTypeShape::Dynamic)
    ) && !matches!(
        runtime_shape(program, actual),
        Some(AwbcRuntimeTypeShape::Dynamic)
    ) && types_compatible(program, expected, actual)
}

fn type_mismatch<T>(
    at: &str,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
) -> Result<T, AwbcVerifyError> {
    Err(AwbcVerifyError::TypeMismatch {
        at: at.to_owned(),
        expected: expected.0,
        actual: actual.0,
    })
}

fn argument_count<T>(at: &str, expected: usize, actual: usize) -> Result<T, AwbcVerifyError> {
    Err(AwbcVerifyError::ArgumentCountMismatch {
        at: at.to_owned(),
        expected,
        actual,
    })
}

fn invalid_type<T>(at: &str, message: &str) -> Result<T, AwbcVerifyError> {
    Err(AwbcVerifyError::InvalidInvariant {
        at: at.to_owned(),
        message: message.to_owned(),
    })
}

fn constant_matches_type(
    program: &AwbcProgram,
    constant: &AwbcConstant,
    ty: AwbcTypeId,
    depth: usize,
) -> bool {
    if depth > 64 {
        return false;
    }
    let Some(ty_layout) = runtime_shape(program, ty) else {
        return false;
    };
    if matches!(ty_layout, AwbcRuntimeTypeShape::Dynamic) {
        return true;
    }
    match (constant, ty_layout) {
        (AwbcConstant::Unit, AwbcRuntimeTypeShape::Unit)
        | (AwbcConstant::Bool(_), AwbcRuntimeTypeShape::Bool)
        | (
            AwbcConstant::F16Bits(_),
            AwbcRuntimeTypeShape::Float(arcweft_primitives::float::FloatFormat::F16),
        )
        | (
            AwbcConstant::BF16Bits(_),
            AwbcRuntimeTypeShape::Float(arcweft_primitives::float::FloatFormat::BF16),
        )
        | (
            AwbcConstant::F128Bits(_),
            AwbcRuntimeTypeShape::Float(arcweft_primitives::float::FloatFormat::F128),
        )
        | (
            AwbcConstant::F32Bits(_),
            AwbcRuntimeTypeShape::Float(arcweft_primitives::float::FloatFormat::F32),
        )
        | (
            AwbcConstant::F64Bits(_),
            AwbcRuntimeTypeShape::Float(arcweft_primitives::float::FloatFormat::F64),
        )
        | (AwbcConstant::String(_), AwbcRuntimeTypeShape::String)
        | (AwbcConstant::Color(_), AwbcRuntimeTypeShape::Color)
        | (AwbcConstant::Char(_), AwbcRuntimeTypeShape::Char)
        | (AwbcConstant::DurationNanos(_), AwbcRuntimeTypeShape::Duration)
        | (AwbcConstant::Bytes(_), AwbcRuntimeTypeShape::Bytes) => true,
        (AwbcConstant::EntityRef(value), AwbcRuntimeTypeShape::EntityRef(expected)) => {
            expected.accepts(value)
        }
        (AwbcConstant::DenseNumeric(dense), AwbcRuntimeTypeShape::DenseNumeric(expected)) => {
            *expected == dense.ty()
        }
        (AwbcConstant::Int { kind, .. }, AwbcRuntimeTypeShape::Int(expected)) => *kind == *expected,
        (AwbcConstant::UInt { kind, .. }, AwbcRuntimeTypeShape::UInt(expected)) => {
            *kind == *expected
        }
        (AwbcConstant::Tuple(values), AwbcRuntimeTypeShape::Tuple(types)) => {
            values.len() == types.len()
                && values.iter().zip(types).all(|(value, ty)| {
                    program
                        .constants
                        .get(value.index())
                        .is_some_and(|value| constant_matches_type(program, value, *ty, depth + 1))
                })
        }
        (AwbcConstant::Sequence(values), AwbcRuntimeTypeShape::Sequence { item: item_ty, .. }) => {
            values.iter().all(|value| {
                program
                    .constants
                    .get(value.index())
                    .is_some_and(|value| constant_matches_type(program, value, *item_ty, depth + 1))
            })
        }
        (AwbcConstant::Sequence(values), AwbcRuntimeTypeShape::Array { item, length }) => {
            length
                .constant()
                .and_then(|length| usize::try_from(length).ok())
                == Some(values.len())
                && values.iter().all(|value| {
                    program.constants.get(value.index()).is_some_and(|value| {
                        constant_matches_type(program, value, *item, depth + 1)
                    })
                })
        }
        (
            AwbcConstant::Record { ty: actual, .. },
            AwbcRuntimeTypeShape::Record { .. } | AwbcRuntimeTypeShape::NominalRecord { .. },
        ) => actual == &ty,
        (AwbcConstant::Variant { ty: actual, .. }, AwbcRuntimeTypeShape::Variant { .. }) => {
            actual == &ty
        }
        (AwbcConstant::Opaque { ty: actual, .. }, AwbcRuntimeTypeShape::Opaque { .. }) => {
            types_compatible(program, ty, *actual)
        }
        _ => false,
    }
}

fn dynamic_type(program: &AwbcProgram) -> Option<AwbcTypeId> {
    program
        .runtime_types
        .iter()
        .position(|ty| matches!(ty.shape(), AwbcRuntimeTypeShape::Dynamic))
        .and_then(|index| u32::try_from(index).ok())
        .map(AwbcTypeId)
}

fn verify_capacity_intrinsic_signature(
    program: &AwbcProgram,
    intrinsic: RuntimeIntrinsic,
    signature_id: AwbcSignatureId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let Some((family, operation)) = intrinsic.capacity_contract() else {
        return Ok(());
    };
    let signature = program
        .signatures
        .get(signature_id.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "capacity intrinsic has no signature".to_owned(),
        })?;
    let collection = |ty| match (family, runtime_shape(program, ty)) {
        (
            RuntimeCapacityFamily::Vec,
            Some(AwbcRuntimeTypeShape::Sequence {
                kind: RuntimePlanSequenceKind::Vec,
                ..
            }),
        )
        | (RuntimeCapacityFamily::String, Some(AwbcRuntimeTypeShape::String))
        | (RuntimeCapacityFamily::Bytes, Some(AwbcRuntimeTypeShape::Bytes)) => true,
        _ => false,
    };
    let usize_type = |ty| {
        matches!(
            runtime_shape(program, ty),
            Some(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::USize))
        )
    };
    let unit_result = signature
        .result
        .is_some_and(|ty| matches!(runtime_shape(program, ty), Some(AwbcRuntimeTypeShape::Unit)));
    let valid = match (operation, signature.params.as_slice()) {
        (RuntimeCapacityOperation::Construct, [hint]) => {
            usize_type(*hint) && signature.result.is_some_and(collection)
        }
        (RuntimeCapacityOperation::Hint, [receiver, hint]) => {
            collection(*receiver) && usize_type(*hint) && unit_result
        }
        (RuntimeCapacityOperation::Shrink, [receiver]) => collection(*receiver) && unit_result,
        _ => false,
    };
    let pure = program
        .effect_sets
        .get(signature.effects.index())
        .is_some_and(|effects| effects.effects.is_empty());
    if !valid || !pure {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: format!(
                "capacity intrinsic `{}` has an invalid typed signature",
                intrinsic.as_label()
            ),
        });
    }
    Ok(())
}

fn verify_index_intrinsic_signature(
    program: &AwbcProgram,
    intrinsic: RuntimeIntrinsic,
    signature_id: AwbcSignatureId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    if intrinsic != RuntimeIntrinsic::CoreIndex {
        return Ok(());
    }
    let signature = program
        .signatures
        .get(signature_id.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "index intrinsic has no signature".to_owned(),
        })?;
    let [target, index] = signature.params.as_slice() else {
        return invalid_type(
            at,
            "core.index requires target and integer index parameters",
        );
    };
    let Some(result) = signature.result else {
        return invalid_type(at, "core.index requires an item result");
    };
    let integer_index = matches!(
        runtime_shape(program, *index),
        Some(AwbcRuntimeTypeShape::Int(_) | AwbcRuntimeTypeShape::UInt(_))
    );
    let result_matches_target = match runtime_shape(program, *target) {
        Some(
            AwbcRuntimeTypeShape::Sequence { item, .. } | AwbcRuntimeTypeShape::Array { item, .. },
        ) => {
            runtime_type_permits_copy(program, *item, 0)
                && runtime_type_permits_copy(program, result, 0)
                && types_compatible(program, *item, result)
        }
        Some(AwbcRuntimeTypeShape::String) => {
            matches!(
                runtime_shape(program, result),
                Some(AwbcRuntimeTypeShape::Char)
            ) && runtime_type_permits_copy(program, result, 0)
        }
        _ => false,
    };
    let pure = program
        .effect_sets
        .get(signature.effects.index())
        .is_some_and(|effects| effects.effects.is_empty());
    if !integer_index || !result_matches_target || !pure {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "CoreIndex has an invalid typed signature".to_owned(),
        });
    }
    Ok(())
}

fn verify_ownership_intrinsic_signature(
    program: &AwbcProgram,
    intrinsic: RuntimeIntrinsic,
    signature_id: AwbcSignatureId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    if !intrinsic.is_ownership_guard() {
        return Ok(());
    }
    let signature = program
        .signatures
        .get(signature_id.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "ownership guard has no signature".to_owned(),
        })?;
    let [input] = signature.params.as_slice() else {
        return invalid_type(at, "ownership guard requires one owned value");
    };
    if signature.result != Some(*input)
        || !program
            .effect_sets
            .get(signature.effects.index())
            .is_some_and(|effects| effects.effects.is_empty())
    {
        return invalid_type(at, "ownership guard requires a pure identity signature");
    }
    Ok(())
}

fn verify_numeric_intrinsic_signature(
    program: &AwbcProgram,
    intrinsic: RuntimeIntrinsic,
    signature_id: AwbcSignatureId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let Some((arity, input, output)) = intrinsic.numeric_signature::<AwbcRuntimeTypeShape>() else {
        return Ok(());
    };
    let Some(signature) = program.signatures.get(signature_id.index()) else {
        return invalid_type(at, "numeric intrinsic has no signature");
    };
    if signature.params.len() != arity
        || signature
            .params
            .iter()
            .any(|&ty| runtime_shape(program, ty) != Some(&input))
        || signature.result.and_then(|ty| runtime_shape(program, ty)) != Some(&output)
        || program
            .effect_sets
            .get(signature.effects.index())
            .is_none_or(|effects| !effects.effects.is_empty())
    {
        return invalid_type(at, "numeric intrinsic has an invalid typed signature");
    }
    Ok(())
}

fn verify_string_intrinsic_signature(
    program: &AwbcProgram,
    intrinsic: RuntimeIntrinsic,
    signature_id: AwbcSignatureId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let RuntimeIntrinsic::String(operation) = intrinsic else {
        return Ok(());
    };
    let signature = program
        .signatures
        .get(signature_id.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "String intrinsic has no signature".to_owned(),
        })?;
    let [receiver] = signature.params.as_slice() else {
        return invalid_type(at, "String intrinsic requires one receiver");
    };
    let Some(result) = signature.result else {
        return invalid_type(at, "String intrinsic requires a result type");
    };
    if !matches!(
        runtime_shape(program, *receiver),
        Some(AwbcRuntimeTypeShape::String)
    ) {
        return invalid_type(at, "String intrinsic requires a String receiver");
    }
    let result_matches = match operation.result_kind() {
        crate::value::RuntimeStringResultKind::String => matches!(
            runtime_shape(program, result),
            Some(AwbcRuntimeTypeShape::String)
        ),
        crate::value::RuntimeStringResultKind::USize => matches!(
            runtime_shape(program, result),
            Some(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::USize))
        ),
    };
    let pure = program
        .effect_sets
        .get(signature.effects.index())
        .is_some_and(|effects| effects.effects.is_empty());
    if !result_matches || !pure {
        return invalid_type(at, "String intrinsic has an invalid typed signature");
    }
    Ok(())
}

fn verify_collection_intrinsic_signature(
    program: &AwbcProgram,
    intrinsic: RuntimeIntrinsic,
    signature_id: AwbcSignatureId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    if !intrinsic.is_core_collection_intrinsic() {
        return Ok(());
    }
    let signature = program
        .signatures
        .get(signature_id.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "collection intrinsic has no signature".to_owned(),
        })?;
    if intrinsic == RuntimeIntrinsic::CoreFanoutInputs {
        let [source, limit] = signature.params.as_slice() else {
            return invalid_type(at, "fanout inputs require collection and limit");
        };
        let source_matches = matches!(
            runtime_shape(program, *source),
            Some(AwbcRuntimeTypeShape::Sequence { .. } | AwbcRuntimeTypeShape::Array { .. })
        );
        let limit_matches = matches!(
            runtime_shape(program, *limit),
            Some(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::U32))
        );
        let result_matches = match signature
            .result
            .and_then(|result| runtime_shape(program, result))
        {
            Some(AwbcRuntimeTypeShape::Tuple(fields)) => match fields.as_slice() {
                [returned_source, count, returned_limit] => {
                    returned_source == source
                        && [count, returned_limit].into_iter().all(|ty| {
                            matches!(
                                runtime_shape(program, *ty),
                                Some(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::USize))
                            )
                        })
                }
                _ => false,
            },
            _ => false,
        };
        let pure = program
            .effect_sets
            .get(signature.effects.index())
            .is_some_and(|effects| effects.effects.is_empty());
        if !source_matches || !limit_matches || !result_matches || !pure {
            return invalid_type(at, "fanout inputs have an invalid typed signature");
        }
        return Ok(());
    }
    let [receiver] = signature.params.as_slice() else {
        return invalid_type(at, "collection intrinsic requires exactly one receiver");
    };
    let Some(result) = signature.result else {
        return invalid_type(at, "collection intrinsic requires a result");
    };
    let item = match runtime_shape(program, *receiver) {
        Some(
            AwbcRuntimeTypeShape::Sequence { item, .. } | AwbcRuntimeTypeShape::Array { item, .. },
        ) => *item,
        _ => return invalid_type(at, "collection intrinsic requires a sequence receiver"),
    };
    let typed_result = match intrinsic {
        RuntimeIntrinsic::CoreSeqLen => matches!(
            runtime_shape(program, result),
            Some(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::USize))
        ),
        RuntimeIntrinsic::CoreSeqSum(crate::value::SumAccumulator::Float(format)) => {
            [item, result].into_iter().all(|ty| {
                matches!(
                    runtime_shape(program, ty),
                    Some(AwbcRuntimeTypeShape::Float(actual)) if *actual == format
                )
            })
        }
        RuntimeIntrinsic::CoreSeqSum(crate::value::SumAccumulator::I64) => {
            matches!(
                runtime_shape(program, result),
                Some(AwbcRuntimeTypeShape::Int(
                    crate::awbc::schema::AwbcSignedIntKind::I64
                ))
            ) && matches!(
                runtime_shape(program, item),
                Some(AwbcRuntimeTypeShape::Int(_) | AwbcRuntimeTypeShape::UInt(_))
            )
        }
        _ => unreachable!("the closed collection intrinsic family was checked above"),
    };
    let pure = program
        .effect_sets
        .get(signature.effects.index())
        .is_some_and(|effects| effects.effects.is_empty());
    if !typed_result || !pure {
        return invalid_type(at, "collection intrinsic has an invalid typed signature");
    }
    Ok(())
}

fn verify_context_intrinsic_signature(
    program: &AwbcProgram,
    intrinsic: RuntimeIntrinsic,
    signature_id: AwbcSignatureId,
    has_destination: bool,
) -> Result<(), AwbcContextIntrinsicError> {
    if !has_destination {
        return Err(AwbcContextIntrinsicError::MissingDestination);
    }
    let signature = program
        .signatures
        .get(signature_id.index())
        .ok_or(AwbcContextIntrinsicError::MissingSignature)?;
    let [receiver, message] = signature.params.as_slice() else {
        return Err(AwbcContextIntrinsicError::Arguments {
            actual: signature.params.len(),
        });
    };
    let intrinsic_pure = program
        .effect_sets
        .get(signature.effects.index())
        .is_some_and(|effects| effects.effects.is_empty());
    if !intrinsic_pure {
        return Err(AwbcContextIntrinsicError::Effects);
    }
    let lazy = matches!(
        intrinsic,
        RuntimeIntrinsic::StdOptionWithContext | RuntimeIntrinsic::StdResultWithContext
    );
    let message_valid = if lazy {
        matches!(
            runtime_shape(program, *message),
            Some(AwbcRuntimeTypeShape::Function { contract, parameters, result })
                if contract.binder().is_empty()
                    && contract.predicate().is_unconstrained()
                    && contract.invocation() == &crate::effect_row::EffectFormula::empty()
                    && parameters.is_empty()
                    && is_context_message_type(program, *result, 0)
        )
    } else {
        is_context_message_type(program, *message, 0)
    };
    if !message_valid {
        return Err(AwbcContextIntrinsicError::Message { ty: *message });
    }
    if lazy {
        verify_context_callback_bodies(program, *message)?;
    }
    let receiver_case = if matches!(
        intrinsic,
        RuntimeIntrinsic::StdOptionContext | RuntimeIntrinsic::StdOptionWithContext
    ) {
        RuntimeBuiltinVariantCaseIdentity::OptionSome
    } else {
        RuntimeBuiltinVariantCaseIdentity::ResultOk
    };
    let Some(item) = program.builtin_variant_payload_item(*receiver, receiver_case) else {
        return Err(AwbcContextIntrinsicError::Receiver { ty: *receiver });
    };
    let Some(result) = signature.result else {
        return Err(AwbcContextIntrinsicError::Result {
            ty: signature.result,
        });
    };
    let Some(result_item) =
        program.builtin_variant_payload_item(result, RuntimeBuiltinVariantCaseIdentity::ResultOk)
    else {
        return Err(AwbcContextIntrinsicError::Result {
            ty: signature.result,
        });
    };
    let Some(error_item) =
        program.builtin_variant_payload_item(result, RuntimeBuiltinVariantCaseIdentity::ResultErr)
    else {
        return Err(AwbcContextIntrinsicError::Result {
            ty: signature.result,
        });
    };
    let arc_error = crate::pattern::runtime_standard_opaque_type(&["ArcError"])
        .and_then(|spec| spec.monomorphic_owner())
        .expect("standard ArcError has a monomorphic owner");
    if result_item != item || program.opaque_owner(error_item).ok().flatten() != Some(arc_error) {
        return Err(AwbcContextIntrinsicError::Result {
            ty: signature.result,
        });
    }
    Ok(())
}

fn verify_context_callback_bodies(
    program: &AwbcProgram,
    callback_type: AwbcTypeId,
) -> Result<(), AwbcContextIntrinsicError> {
    for state in program
        .callable_states
        .iter()
        .filter(|state| state.function_type == callback_type)
    {
        if let RuntimeCallableAttachedContract::Defaulted {
            default: RuntimeCallableDefault::Body { function, .. },
            ..
        } = &state.attached
        {
            verify_context_callback_body(program, *function)?;
        }
        if let RuntimeCallableTransition::Invoke { function, .. } = &state.transition {
            verify_context_callback_body(program, *function)?;
        }
    }
    Ok(())
}

fn verify_context_callback_body(
    program: &AwbcProgram,
    function: crate::awbc::schema::AwbcFunctionId,
) -> Result<(), AwbcContextIntrinsicError> {
    let Some(body) = program.functions.get(function.index()) else {
        return Err(AwbcContextIntrinsicError::MissingBody { function });
    };
    let pure = program
        .signatures
        .get(body.signature.index())
        .and_then(|signature| program.effect_sets.get(signature.effects.index()))
        .is_some_and(|effects| effects.effects.is_empty());
    if !pure {
        return Err(AwbcContextIntrinsicError::BodyEffects { function });
    }
    if body.flags.contains(AwbcFunctionFlag::MaySuspend) {
        return Err(AwbcContextIntrinsicError::BodyMaySuspend { function });
    }
    Ok(())
}

fn is_context_message_type(program: &AwbcProgram, ty: AwbcTypeId, depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    match runtime_shape(program, ty) {
        Some(AwbcRuntimeTypeShape::String) => true,
        Some(AwbcRuntimeTypeShape::Choice(alternatives)) => {
            !alternatives.is_empty()
                && alternatives
                    .iter()
                    .all(|alternative| is_context_message_type(program, *alternative, depth + 1))
        }
        _ => is_exact_dialogue_content_type(program, ty),
    }
}

fn runtime_shape(program: &AwbcProgram, ty: AwbcTypeId) -> Option<&AwbcRuntimeTypeShape> {
    program
        .runtime_types
        .get(ty.index())
        .map(AwbcRuntimeType::shape)
}

fn is_exact_dialogue_content_type(program: &AwbcProgram, ty: AwbcTypeId) -> bool {
    let Some(AwbcRuntimeTypeShape::Opaque { arguments, .. }) = runtime_shape(program, ty) else {
        return false;
    };
    arguments.is_empty()
        && program
            .opaque_owner(ty)
            .ok()
            .flatten()
            .is_some_and(|owner| RuntimeDialogueOpaqueRole::Content.accepts_exact_owner(&owner))
}

fn is_character_dialogue_type(program: &AwbcProgram, ty: AwbcTypeId) -> bool {
    let Some(AwbcRuntimeTypeShape::Opaque {
        arguments,
        value_class: crate::value::RuntimeOpaqueValueClass::Plain,
        persistence: crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
        ..
    }) = runtime_shape(program, ty)
    else {
        return false;
    };
    arguments.is_empty()
        && program
            .opaque_owner(ty)
            .ok()
            .flatten()
            .is_some_and(|owner| owner.producer() == &RuntimeCharacterDialogueProducerId::get())
}

pub(super) fn runtime_type_permits_copy(
    program: &AwbcProgram,
    ty: AwbcTypeId,
    depth: usize,
) -> bool {
    enum Visit {
        Active,
        CheckedAt(usize),
    }

    fn visit(
        program: &AwbcProgram,
        ty: AwbcTypeId,
        depth: usize,
        visited: &mut BTreeMap<AwbcTypeId, Visit>,
    ) -> bool {
        if depth > 64 {
            return false;
        }
        match visited.get(&ty) {
            // The outer visit still checks every other field and case for an
            // affine component. Runtime values are finite.
            Some(Visit::Active) => return true,
            // The previous check had at most as much depth remaining.
            Some(Visit::CheckedAt(checked)) if *checked >= depth => return true,
            _ => (),
        }
        visited.insert(ty, Visit::Active);
        let mut visit_child = |ty| visit(program, ty, depth + 1, visited);
        let permits = match runtime_shape(program, ty) {
            Some(
                AwbcRuntimeTypeShape::Unit
                | AwbcRuntimeTypeShape::Bool
                | AwbcRuntimeTypeShape::Int(_)
                | AwbcRuntimeTypeShape::UInt(_)
                | AwbcRuntimeTypeShape::Float(_)
                | AwbcRuntimeTypeShape::String
                | AwbcRuntimeTypeShape::Color
                | AwbcRuntimeTypeShape::Char
                | AwbcRuntimeTypeShape::Duration
                | AwbcRuntimeTypeShape::Progress
                | AwbcRuntimeTypeShape::EntityRef(_)
                | AwbcRuntimeTypeShape::Bytes
                | AwbcRuntimeTypeShape::Never
                | AwbcRuntimeTypeShape::DenseNumeric(_),
            ) => true,
            Some(AwbcRuntimeTypeShape::Tuple(items) | AwbcRuntimeTypeShape::Choice(items)) => {
                items.iter().copied().all(&mut visit_child)
            }
            Some(
                AwbcRuntimeTypeShape::Sequence { item, .. }
                | AwbcRuntimeTypeShape::Range(item)
                | AwbcRuntimeTypeShape::Iterator(item)
                | AwbcRuntimeTypeShape::Array { item, .. },
            ) => visit_child(*item),
            Some(
                AwbcRuntimeTypeShape::Record { fields, .. }
                | AwbcRuntimeTypeShape::NominalRecord { fields, .. },
            ) => fields.iter().all(|field| visit_child(field.ty)),
            Some(AwbcRuntimeTypeShape::Variant { cases, .. }) => cases
                .iter()
                .all(|case| case.payload.is_none_or(&mut visit_child)),
            Some(AwbcRuntimeTypeShape::Opaque {
                value_class: crate::value::RuntimeOpaqueValueClass::Plain,
                arguments,
                ..
            }) => arguments.iter().copied().all(&mut visit_child),
            Some(AwbcRuntimeTypeShape::Map { key, value, .. }) => {
                visit_child(*key) && visit_child(*value)
            }
            Some(
                AwbcRuntimeTypeShape::Nominal { .. }
                | AwbcRuntimeTypeShape::PresentationResource(_)
                | AwbcRuntimeTypeShape::Opaque {
                    value_class:
                        crate::value::RuntimeOpaqueValueClass::AffineHandle(_)
                        | crate::value::RuntimeOpaqueValueClass::PresentationHandle,
                    ..
                }
                | AwbcRuntimeTypeShape::AgentValue
                | AwbcRuntimeTypeShape::Agent(_)
                | AwbcRuntimeTypeShape::Need(_)
                | AwbcRuntimeTypeShape::Task(_)
                | AwbcRuntimeTypeShape::Traversal { .. }
                | AwbcRuntimeTypeShape::Stream { .. }
                | AwbcRuntimeTypeShape::Shared(_)
                | AwbcRuntimeTypeShape::Reference(_)
                | AwbcRuntimeTypeShape::BoundType(_)
                | AwbcRuntimeTypeShape::Function { .. }
                | AwbcRuntimeTypeShape::Dynamic,
            )
            | None => false,
        };
        if permits {
            visited.insert(ty, Visit::CheckedAt(depth));
        }
        permits
    }

    visit(program, ty, depth, &mut BTreeMap::new())
}

fn agent_field_value_destination_matches(
    program: &AwbcProgram,
    destination: Option<&AwbcRuntimeTypeShape>,
    expected: RuntimeAgentFieldValue,
) -> bool {
    match expected {
        RuntimeAgentFieldValue::String => matches!(
            destination,
            Some(AwbcRuntimeTypeShape::String | AwbcRuntimeTypeShape::Dynamic)
        ),
        RuntimeAgentFieldValue::Bool => is_bool(destination),
        RuntimeAgentFieldValue::U32 => matches!(
            destination,
            Some(
                AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::U32)
                    | AwbcRuntimeTypeShape::Dynamic
            )
        ),
        RuntimeAgentFieldValue::U64 => matches!(
            destination,
            Some(
                AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::U64)
                    | AwbcRuntimeTypeShape::Dynamic
            )
        ),
        RuntimeAgentFieldValue::Agent(expected) => {
            matches!(
                destination,
                Some(AwbcRuntimeTypeShape::Agent(actual))
                    if actual.operational_type() == expected
            ) || is_dynamic(destination)
        }
        RuntimeAgentFieldValue::BuiltinVariant(expected) => {
            matches!(
                destination,
                Some(AwbcRuntimeTypeShape::Variant {
                    owner: AwbcVariantIdentity::Builtin(actual),
                    ..
                }) if *actual == expected
            ) || is_dynamic(destination)
        }
        RuntimeAgentFieldValue::VecAgent(expected) => match destination {
            Some(AwbcRuntimeTypeShape::Sequence { item, .. }) => matches!(
                runtime_shape(program, *item),
                Some(AwbcRuntimeTypeShape::Agent(actual))
                    if actual.operational_type() == expected
            ),
            Some(AwbcRuntimeTypeShape::Dynamic) => true,
            _ => false,
        },
        RuntimeAgentFieldValue::BTreeStringU32Map => match destination {
            Some(AwbcRuntimeTypeShape::Map {
                kind: crate::entry::RuntimeMapKind::BTree,
                key,
                value,
            }) => {
                matches!(
                    runtime_shape(program, *key),
                    Some(AwbcRuntimeTypeShape::String)
                ) && matches!(
                    runtime_shape(program, *value),
                    Some(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::U32))
                )
            }
            Some(AwbcRuntimeTypeShape::Dynamic) => true,
            _ => false,
        },
        RuntimeAgentFieldValue::AgentValueMap => match destination {
            Some(AwbcRuntimeTypeShape::Map { key, value, .. }) => {
                matches!(
                    runtime_shape(program, *key),
                    Some(AwbcRuntimeTypeShape::AgentValue)
                ) && matches!(
                    runtime_shape(program, *value),
                    Some(AwbcRuntimeTypeShape::AgentValue)
                )
            }
            Some(AwbcRuntimeTypeShape::Dynamic) => true,
            _ => false,
        },
    }
}

fn is_bool(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(
        ty,
        Some(AwbcRuntimeTypeShape::Bool | AwbcRuntimeTypeShape::Dynamic)
    )
}

fn is_integer(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(
        ty,
        Some(
            AwbcRuntimeTypeShape::Int(_)
                | AwbcRuntimeTypeShape::UInt(_)
                | AwbcRuntimeTypeShape::Dynamic
        )
    )
}

fn is_numeric(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(
        ty,
        Some(
            AwbcRuntimeTypeShape::Int(_)
                | AwbcRuntimeTypeShape::UInt(_)
                | AwbcRuntimeTypeShape::Float(_)
                | AwbcRuntimeTypeShape::Dynamic
        )
    )
}

fn is_sequence_or_dynamic(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(
        ty,
        Some(
            AwbcRuntimeTypeShape::Sequence { .. }
                | AwbcRuntimeTypeShape::Array { .. }
                | AwbcRuntimeTypeShape::Dynamic
        )
    )
}

fn is_dynamic(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(ty, Some(AwbcRuntimeTypeShape::Dynamic))
}

fn is_await_handle(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(
        ty,
        Some(AwbcRuntimeTypeShape::Need(_) | AwbcRuntimeTypeShape::Task(_))
    )
}

fn is_progress(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(ty, Some(AwbcRuntimeTypeShape::Progress))
}

fn is_choice_value(ty: Option<&AwbcRuntimeTypeShape>) -> bool {
    matches!(ty, Some(AwbcRuntimeTypeShape::String))
}

impl AwbcProgram {
    pub(crate) fn line_task_group_for_function(
        &self,
        function: crate::awbc::schema::AwbcFunctionId,
        at: &str,
    ) -> Result<&crate::awbc::schema::AwbcLineTaskGroup, AwbcVerifyError> {
        let mut matches = self.line_task_groups.iter().filter(|group| {
            group.activation == function
                || group.cleanup_completed == Some(function)
                || group.cleanup_cancelled == Some(function)
                || group.cleanup_failed == Some(function)
                || group
                    .cancel_handlers
                    .iter()
                    .any(|handler| handler.function == function)
                || group.nodes.checked_end().is_some_and(|end| {
                    (group.nodes.start..end).any(|node| {
                        matches!(
                            self.line_task_nodes.get(node as usize),
                            Some(crate::awbc::schema::AwbcLineTaskNode::Action(owner))
                                if *owner == function
                        )
                    })
                })
        });
        let group = matches
            .next()
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.to_owned(),
                message: "line instruction function has no owning line-task group".to_owned(),
            })?;
        if matches.next().is_some() {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.to_owned(),
                message: "line instruction function belongs to multiple line-task groups"
                    .to_owned(),
            });
        }
        Ok(group)
    }
}
