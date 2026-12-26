#![allow(
    clippy::too_many_lines,
    reason = "AWBC structural verification checks many stable table families in one pass"
)]

use super::{AwbcVerifyBudget, AwbcVerifyContext, AwbcVerifyError};
use crate::awbc::schema::{
    AWBC_ABI_VERSION, AwbcAgentTypeShape, AwbcAudioCommandId, AwbcAudioValueRef, AwbcBlockId,
    AwbcCodeLocation, AwbcConstant, AwbcConstantId, AwbcEffectKind, AwbcEffectPayload,
    AwbcEffectPlan, AwbcEffectSetId, AwbcEntryKind, AwbcEntryTarget, AwbcFrameSlotRole,
    AwbcFunctionId, AwbcFunctionKind, AwbcHostTaskPlanKind, AwbcLineOperation, AwbcLineTaskNode,
    AwbcPattern, AwbcPatternId, AwbcProgram, AwbcRoute, AwbcRouteBindingSource, AwbcRouteSegment,
    AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcSignatureId, AwbcStringId, AwbcTableRange,
    AwbcTaskRequestProjection, AwbcTraitMethod, AwbcTraitReceiverMode, AwbcTypeId,
};
use crate::effect::RuntimeAssertionGuardId;
use crate::entry::{
    RuntimeCallableRole, RuntimeEntryRoles, RuntimeNominalRecordShape, RuntimeSchemaLimits,
};
use crate::pattern::RuntimeOpaqueTypeAdmission;
use crate::plan::{
    RuntimeAgentTypeProjection, RuntimeCallableAttachedContract, RuntimeCallableDefault,
    RuntimeCallableInputSource, RuntimeCallableParameterKind, RuntimeCallablePosition,
    RuntimeCallableRetainedRole, RuntimeCallableStateDefinition, RuntimeCallableTransition,
    RuntimePlanSequenceKind,
};
use crate::program_types::{RuntimeProgramDataShapes, RuntimeProgramTypes};
use crate::value::RuntimeDialogueOpaqueRole;
use arcweft_id::EffectId;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Verifier<'program, 'context> {
    pub(super) program: &'program AwbcProgram,
    pub(super) budget: AwbcVerifyBudget,
    pub(super) context: AwbcVerifyContext<'context>,
    pub(super) block_owner: Vec<usize>,
}

pub(super) fn verify_program(
    program: &AwbcProgram,
    budget: AwbcVerifyBudget,
    context: AwbcVerifyContext<'_>,
    resumes: Option<&mut Vec<super::code::FunctionResume>>,
) -> Result<(), AwbcVerifyError> {
    let verifier = prepare_verifier(program, budget, context)?;
    super::code::verify_code(
        &verifier,
        &mut super::code::AssignmentAdmission::Sealed,
        resumes,
    )?;
    verify_entry_runtime_contracts(&verifier)?;
    verify_entries(&verifier)?;
    verify_maps_and_resources(&verifier)?;
    Ok(())
}

pub(super) fn assignment_displacement_updates(
    program: &AwbcProgram,
    budget: AwbcVerifyBudget,
    context: AwbcVerifyContext<'_>,
) -> Result<
    Vec<(
        usize,
        crate::value::RuntimePlaceDisplacement<crate::value::RuntimeRecordFieldId>,
    )>,
    AwbcVerifyError,
> {
    let verifier = prepare_verifier(program, budget, context)?;
    let mut updates = Vec::new();
    super::code::verify_code(
        &verifier,
        &mut super::code::AssignmentAdmission::Prepared(&mut updates),
        None,
    )?;
    Ok(updates)
}

pub(super) fn prepare_verifier<'program, 'context>(
    program: &'program AwbcProgram,
    budget: AwbcVerifyBudget,
    context: AwbcVerifyContext<'context>,
) -> Result<Verifier<'program, 'context>, AwbcVerifyError> {
    verify_header(program, context)?;
    verify_strings(program)?;
    if context.require_entrypoint && program.entries.is_empty() {
        return Err(AwbcVerifyError::MissingEntrypoint);
    }
    verify_runtime_types(program)?;
    verify_constants(program)?;
    verify_effect_sets(program, context)?;
    verify_signatures(program, budget)?;
    verify_frame_layouts(program, budget)?;
    let block_owner = verify_function_blocks(program)?;
    verify_block_instructions(program)?;
    let verifier = Verifier {
        program,
        budget,
        context,
        block_owner,
    };
    verify_resume_points(&verifier)?;
    verify_patterns(&verifier)?;
    verify_runtime_tables(&verifier)?;
    Ok(verifier)
}

fn verify_header(
    program: &AwbcProgram,
    context: AwbcVerifyContext<'_>,
) -> Result<(), AwbcVerifyError> {
    if program.header.abi_version != AWBC_ABI_VERSION {
        return Err(AwbcVerifyError::UnsupportedAbi {
            actual: program.header.abi_version,
            expected: AWBC_ABI_VERSION,
        });
    }
    if program.header.minimum_runtime_abi > context.runtime_abi_version {
        return Err(AwbcVerifyError::RuntimeAbiTooOld {
            required: program.header.minimum_runtime_abi,
            actual: context.runtime_abi_version,
        });
    }
    let unsupported = program.header.feature_bits & !context.supported_feature_bits;
    if unsupported != 0 {
        return Err(AwbcVerifyError::UnsupportedFeatureBits { unsupported });
    }
    if context
        .expected_host_abi_digest
        .is_some_and(|expected| expected != program.header.host_abi_digest)
    {
        return Err(AwbcVerifyError::HostAbiDigestMismatch);
    }
    Ok(())
}

fn verify_strings(program: &AwbcProgram) -> Result<(), AwbcVerifyError> {
    for (index, pair) in program.strings.windows(2).enumerate() {
        if pair[0] >= pair[1] {
            return Err(AwbcVerifyError::NonCanonicalStringTable { index: index + 1 });
        }
    }
    Ok(())
}

fn verify_runtime_types(program: &AwbcProgram) -> Result<(), AwbcVerifyError> {
    let mut nominal_records = BTreeMap::new();
    let mut action_declarations = BTreeSet::new();
    let mut semantic_identities = BTreeSet::new();
    for (index, ty) in program.runtime_types.iter().enumerate() {
        let at = format!("runtime type {index}");
        let type_id =
            AwbcTypeId(
                u32::try_from(index).map_err(|_| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "runtime type index exceeds u32".to_owned(),
                })?,
            );
        if !semantic_identities.insert(ty.semantic_identity()) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "runtime semantic type identity is duplicated".to_owned(),
            });
        }
        if !ty.length_invariants().is_empty()
            && !matches!(ty.shape(), AwbcRuntimeTypeShape::NominalRecord { .. })
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "length invariants require a nominal record".to_owned(),
            });
        }
        if let Some(declaration) = ty.nominal_declaration() {
            if !matches!(
                ty.shape(),
                AwbcRuntimeTypeShape::Nominal { .. }
                    | AwbcRuntimeTypeShape::NominalRecord { .. }
                    | AwbcRuntimeTypeShape::Variant {
                        owner: crate::awbc::schema::AwbcVariantIdentity::Nominal { .. },
                        ..
                    }
            ) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "nominal declaration belongs to a non-nominal type".to_owned(),
                });
            }
            if let Some(action) = declaration.action()
                && (!matches!(ty.shape(), AwbcRuntimeTypeShape::NominalRecord {
                    shape: RuntimeNominalRecordShape::Record, arguments, ..
                } if arguments.is_empty())
                    || !action_declarations.insert(action))
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "Action declaration must own one non-generic record payload"
                        .to_owned(),
                });
            }
        }
        match ty.shape() {
            AwbcRuntimeTypeShape::EntityRef(reference) => {
                if let Some(payload) = reference.payload() {
                    check_index(program.runtime_types.len(), payload.0, "runtime_types", &at)?;
                }
            }
            AwbcRuntimeTypeShape::PresentationResource(_) => {}
            AwbcRuntimeTypeShape::Tuple(items) => {
                for item in items {
                    check_index(program.runtime_types.len(), item.0, "runtime_types", &at)?;
                }
            }
            AwbcRuntimeTypeShape::Sequence { item, .. }
            | AwbcRuntimeTypeShape::Range(item)
            | AwbcRuntimeTypeShape::Iterator(item)
            | AwbcRuntimeTypeShape::Need(item)
            | AwbcRuntimeTypeShape::Task(item)
            | AwbcRuntimeTypeShape::Shared(item)
            | AwbcRuntimeTypeShape::Reference(item)
            | AwbcRuntimeTypeShape::Array { item, .. }
            | AwbcRuntimeTypeShape::Agent(
                AwbcAgentTypeShape::Probe(item) | AwbcAgentTypeShape::DataShape(item),
            ) => {
                check_index(program.runtime_types.len(), item.0, "runtime_types", &at)?;
            }
            AwbcRuntimeTypeShape::Traversal { source, mapping } => {
                check_index(program.runtime_types.len(), source.0, "runtime_types", &at)?;
                check_index(program.runtime_types.len(), mapping.0, "runtime_types", &at)?;
                let projection = crate::plan::RuntimePlanTypeProjection::Traversal {
                    source: *source,
                    mapping: *mapping,
                };
                let shape = |id: AwbcTypeId| {
                    program
                        .runtime_types
                        .get(id.index())
                        .map(AwbcRuntimeType::shape)
                };
                if !projection.valid_traversal_contract(
                    |id| match shape(id)? {
                        AwbcRuntimeTypeShape::Sequence { item, .. }
                        | AwbcRuntimeTypeShape::Array { item, .. } => Some(*item),
                        _ => None,
                    },
                    |id| match shape(id)? {
                        AwbcRuntimeTypeShape::Function {
                            parameters, result, ..
                        } => Some((parameters.as_slice(), *result)),
                        _ => None,
                    },
                    |id| match shape(id)? {
                        AwbcRuntimeTypeShape::Need(payload) => Some(*payload),
                        _ => None,
                    },
                    |id| {
                        matches!(
                            shape(id),
                            Some(AwbcRuntimeTypeShape::Variant {
                                owner: crate::awbc::schema::AwbcVariantIdentity::Builtin(
                                    crate::pattern::RuntimeBuiltinVariantIdentity::Result
                                ),
                                ..
                            })
                        )
                    },
                ) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "invalid traversal collection or callback contract".to_owned(),
                    });
                }
            }
            AwbcRuntimeTypeShape::Map { key, value, .. }
            | AwbcRuntimeTypeShape::Stream {
                item: key,
                error: value,
            } => {
                check_index(program.runtime_types.len(), key.0, "runtime_types", &at)?;
                check_index(program.runtime_types.len(), value.0, "runtime_types", &at)?;
            }
            AwbcRuntimeTypeShape::Function {
                parameters, result, ..
            } => {
                for parameter in parameters {
                    check_index(
                        program.runtime_types.len(),
                        parameter.0,
                        "runtime_types",
                        &at,
                    )?;
                }
                check_index(program.runtime_types.len(), result.0, "runtime_types", &at)?;
            }
            AwbcRuntimeTypeShape::Record { public_id, fields } => {
                check_optional_string(program, *public_id, &at)?;
                program
                    .validate_record_fields(type_id, RuntimeNominalRecordShape::Record, fields)
                    .map_err(|error| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: error.to_string(),
                    })?;
            }
            AwbcRuntimeTypeShape::Variant {
                owner,
                arguments,
                cases,
            } => {
                program
                    .validate_variant_fields(type_id, owner, arguments, cases)
                    .map_err(|error| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: error.to_string(),
                    })?;
            }
            AwbcRuntimeTypeShape::Choice(alternatives) => {
                for alternative in alternatives {
                    check_index(
                        program.runtime_types.len(),
                        alternative.0,
                        "runtime_types",
                        &at,
                    )?;
                }
            }
            AwbcRuntimeTypeShape::Nominal {
                public_id,
                arguments,
                ..
            } => {
                check_string(program, *public_id, &at)?;
                for argument in arguments {
                    check_index(
                        program.runtime_types.len(),
                        argument.0,
                        "runtime_types",
                        &at,
                    )?;
                }
            }
            AwbcRuntimeTypeShape::NominalRecord {
                public_id,
                layout,
                arguments,
                shape,
                fields,
            } => {
                check_string(program, *public_id, &at)?;
                for argument in arguments {
                    check_index(
                        program.runtime_types.len(),
                        argument.0,
                        "runtime_types",
                        &at,
                    )?;
                }
                let key = (*public_id, ty.semantic_identity(), *layout);
                if nominal_records.insert(key, index).is_some() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "nominal record identity has more than one executable descriptor"
                            .to_owned(),
                    });
                }
                program
                    .validate_record_fields(type_id, *shape, fields)
                    .map_err(|error| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: error.to_string(),
                    })?;
                if !RuntimeSchemaLimits::engine_default()
                    .permits_sequence_items(ty.length_invariants().len())
                {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "too many record length invariants".to_owned(),
                    });
                }
                for invariant in ty.length_invariants() {
                    let field = fields.get(invariant.field().zero_based() as usize);
                    let field_type =
                        field.and_then(|field| program.runtime_types.get(field.ty.index()));
                    if !field_type.is_some_and(|field_type| {
                        matches!(
                            field_type.shape(),
                            AwbcRuntimeTypeShape::Sequence { .. }
                                | AwbcRuntimeTypeShape::Array { .. }
                        )
                    }) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at,
                            message: format!(
                                "length invariant field {} is not a sequence",
                                invariant.field()
                            ),
                        });
                    }
                }
            }
            AwbcRuntimeTypeShape::Opaque {
                producer,
                arguments,
                ..
            } => {
                check_string(program, *producer, &at)?;
                for argument in arguments {
                    check_index(
                        program.runtime_types.len(),
                        argument.0,
                        "runtime_types",
                        &at,
                    )?;
                }
                ty.try_opaque_owner(&program.strings).map_err(|error| {
                    AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: error.to_string(),
                    }
                })?;
            }
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::Leaf(kind)) => {
                if RuntimeAgentTypeProjection::<()>::try_leaf(*kind).is_none() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "Agent leaf type requires a result child".to_owned(),
                    });
                }
            }
            AwbcRuntimeTypeShape::BoundType(_)
            | AwbcRuntimeTypeShape::Unit
            | AwbcRuntimeTypeShape::Bool
            | AwbcRuntimeTypeShape::Int(_)
            | AwbcRuntimeTypeShape::UInt(_)
            | AwbcRuntimeTypeShape::Bytes
            | AwbcRuntimeTypeShape::Never
            | AwbcRuntimeTypeShape::Float(_)
            | AwbcRuntimeTypeShape::String
            | AwbcRuntimeTypeShape::Color
            | AwbcRuntimeTypeShape::Char
            | AwbcRuntimeTypeShape::Duration
            | AwbcRuntimeTypeShape::Progress
            | AwbcRuntimeTypeShape::AgentValue
            | AwbcRuntimeTypeShape::DenseNumeric(_)
            | AwbcRuntimeTypeShape::Dynamic => {}
        }
    }
    verify_runtime_type_scopes(program)?;
    program
        .validate_type_graph()
        .map_err(|error| AwbcVerifyError::InvalidInvariant {
            at: "runtime type graph".to_owned(),
            message: error.to_string(),
        })?;
    RuntimeProgramDataShapes::new(RuntimeProgramTypes::Awbc(program))
        .validate_codec_uses(RuntimeSchemaLimits::engine_default())
        .map_err(|error| AwbcVerifyError::InvalidInvariant {
            at: "runtime type codec uses".to_owned(),
            message: error.to_string(),
        })
}

#[cfg(test)]
mod declaration_tests {
    use super::*;

    fn action_row(semantic: u8, shape: AwbcRuntimeTypeShape) -> AwbcRuntimeType {
        AwbcRuntimeType::new(
            crate::pattern::RuntimeSemanticTypeId::from_bytes([semantic; 32]),
            shape,
        )
        .with_nominal_declaration(
            crate::entry::RuntimeNominalDeclarationId::try_action(
                [17; 32],
                arcweft_id::PublicId::try_new_engine_owned("action.feedback.submit").unwrap(),
            )
            .unwrap(),
        )
    }

    fn record(arguments: Vec<AwbcTypeId>) -> AwbcRuntimeTypeShape {
        AwbcRuntimeTypeShape::NominalRecord {
            public_id: AwbcStringId(0),
            layout: [9; 32],
            arguments,
            shape: RuntimeNominalRecordShape::Record,
            fields: vec![],
        }
    }

    #[test]
    fn action_declarations_require_one_exact_non_generic_record_payload() {
        let mut program = AwbcProgram::default();
        program.strings.push("Payload".to_owned());
        program.runtime_types.push(action_row(1, record(vec![])));
        verify_runtime_types(&program).unwrap();
        for shape in [
            AwbcRuntimeTypeShape::Unit,
            AwbcRuntimeTypeShape::Variant {
                owner: crate::awbc::schema::AwbcVariantIdentity::Nominal {
                    public_id: AwbcStringId(0),
                    layout: [9; 32],
                },
                arguments: vec![],
                cases: vec![],
            },
            AwbcRuntimeTypeShape::Nominal {
                public_id: AwbcStringId(0),
                layout: [9; 32],
                arguments: vec![],
            },
            record(vec![AwbcTypeId(0)]),
        ] {
            program.runtime_types[0] = action_row(1, shape);
            assert!(verify_runtime_types(&program).is_err());
        }
        program.runtime_types[0] = action_row(1, record(vec![]));
        program.runtime_types.push(action_row(2, record(vec![])));
        assert!(verify_runtime_types(&program).is_err());
    }

    #[test]
    fn structural_nominal_variants_keep_their_declaration_identity() {
        let program = AwbcProgram {
            strings: vec!["Empty".to_owned()],
            runtime_types: vec![
                AwbcRuntimeType::new(
                    crate::pattern::RuntimeSemanticTypeId::from_bytes([1; 32]),
                    AwbcRuntimeTypeShape::Variant {
                        owner: crate::awbc::schema::AwbcVariantIdentity::Nominal {
                            public_id: AwbcStringId(0),
                            layout: [9; 32],
                        },
                        arguments: vec![],
                        cases: vec![],
                    },
                )
                .with_nominal_declaration(
                    crate::entry::RuntimeNominalDeclarationId::from_bytes([17; 32]),
                ),
            ],
            ..AwbcProgram::default()
        };
        verify_runtime_types(&program).unwrap();
    }
}

fn verify_runtime_type_scopes(program: &AwbcProgram) -> Result<(), AwbcVerifyError> {
    for (index, owner) in program.runtime_types.iter().enumerate() {
        let at = format!("runtime type {index}");
        let scope_validation = match owner.shape() {
            AwbcRuntimeTypeShape::BoundType(reference) => owner.scope().validate_type(*reference),
            AwbcRuntimeTypeShape::Array { length, .. } => owner.scope().validate_length(*length),
            AwbcRuntimeTypeShape::Function { contract, .. } => {
                contract.child_scope(owner.scope()).map(|_| ())
            }
            _ => Ok(()),
        };
        scope_validation.map_err(|error| AwbcVerifyError::InvalidInvariant {
            at: at.clone(),
            message: format!("runtime type has an invalid lexical scope: {error}"),
        })?;
        let child_scope = match owner.shape() {
            AwbcRuntimeTypeShape::Function { contract, .. } => contract
                .child_scope(owner.scope())
                .map_err(|error| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: format!("function type has an invalid child scope: {error}"),
                })?,
            _ => owner.scope().clone(),
        };
        let mut invalid_child = None;
        owner.shape().visit_structural_type_refs(&mut |child| {
            if invalid_child.is_some() {
                return;
            }
            if let Some(row) = program.runtime_types.get(child.index())
                && !row.scope().is_root()
                && row.scope() != &child_scope
            {
                invalid_child = Some(child);
            }
        });
        if let Some(child) = invalid_child {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: format!(
                    "runtime type child {child:?} is neither closed nor in the owner's child scope"
                ),
            });
        }
    }
    Ok(())
}

fn verify_constants(program: &AwbcProgram) -> Result<(), AwbcVerifyError> {
    for (index, constant) in program.constants.iter().enumerate() {
        let at = format!("constant {index}");
        match constant {
            AwbcConstant::String(id) => check_string(program, *id, &at)?,
            AwbcConstant::Char(value) => {
                if char::from_u32(*value).is_none() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "char constant is not a Unicode scalar value".to_owned(),
                    });
                }
            }
            AwbcConstant::Tuple(items) | AwbcConstant::Sequence(items) => {
                for item in items {
                    check_index(program.constants.len(), item.0, "constants", &at)?;
                }
            }
            AwbcConstant::Record { ty, fields } => {
                check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                for field in fields {
                    check_index(program.constants.len(), field.0, "constants", &at)?;
                }
                match program.runtime_types[ty.index()].shape() {
                    AwbcRuntimeTypeShape::Record {
                        fields: type_fields,
                        ..
                    }
                    | AwbcRuntimeTypeShape::NominalRecord {
                        fields: type_fields,
                        ..
                    } => {
                        if type_fields.len() != fields.len() {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at: format!("constant {index}"),
                                message: "record constant field count does not match type"
                                    .to_owned(),
                            });
                        }
                    }
                    _ => {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at,
                            message: "record constant references a non-record type".to_owned(),
                        });
                    }
                }
            }
            AwbcConstant::Variant { ty, case, payload } => {
                check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                if let Some(payload) = payload {
                    check_index(program.constants.len(), payload.0, "constants", &at)?;
                }
                match program.runtime_types[ty.index()].shape() {
                    AwbcRuntimeTypeShape::Variant { cases, .. } => {
                        let Some(case_layout) = cases.get(*case as usize) else {
                            return Err(AwbcVerifyError::IndexOutOfBounds {
                                table: "variant cases",
                                index: *case,
                                at: format!("constant {index}"),
                            });
                        };
                        if case_layout.payload.is_some() != payload.is_some() {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at: format!("constant {index}"),
                                message: "variant constant payload shape does not match type"
                                    .to_owned(),
                            });
                        }
                    }
                    _ => {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at,
                            message: "variant constant references a non-variant type".to_owned(),
                        });
                    }
                }
            }
            AwbcConstant::Opaque { ty, payload } => {
                check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                check_index(program.constants.len(), payload.0, "constants", &at)?;
                if payload.index() >= index {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "opaque constant payload must precede its owner row".to_owned(),
                    });
                }
                let owner = program.opaque_owner(*ty).map_err(|error| {
                    AwbcVerifyError::InvalidInvariant {
                        at: format!("constant {index}"),
                        message: error.to_string(),
                    }
                })?;
                if !owner.is_some_and(|owner| {
                    owner.admission() == RuntimeOpaqueTypeAdmission::ExactIdentity
                        && owner.value_class() == crate::value::RuntimeOpaqueValueClass::Plain
                        && owner.persistence()
                            == crate::value::RuntimeOpaquePersistence::ConstantAndSnapshot
                }) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: format!("constant {index}"),
                        message:
                            "opaque constant requires an exact constant-admissible opaque type row"
                                .to_owned(),
                    });
                }
            }
            AwbcConstant::Range { start, end, .. } => {
                if let Some(start) = start {
                    check_index(program.constants.len(), start.0, "constants", &at)?;
                }
                if let Some(end) = end {
                    check_index(program.constants.len(), end.0, "constants", &at)?;
                }
            }
            AwbcConstant::DenseNumeric(dense) => {
                let dimensions = dense
                    .dimensions()
                    .iter()
                    .map(|dimension| usize::try_from(*dimension))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "dense dimension exceeds the platform shape domain".to_owned(),
                    })?;
                crate::math::TensorShape::new(dimensions)
                    .and_then(|shape| shape.validate_element_count(dense.elements().len()))
                    .map_err(|error| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: error.to_string(),
                    })?;
            }
            AwbcConstant::Unit
            | AwbcConstant::Bool(_)
            | AwbcConstant::Int { .. }
            | AwbcConstant::UInt { .. }
            | AwbcConstant::F16Bits(_)
            | AwbcConstant::BF16Bits(_)
            | AwbcConstant::F128Bits(_)
            | AwbcConstant::F32Bits(_)
            | AwbcConstant::F64Bits(_)
            | AwbcConstant::Color(_)
            | AwbcConstant::DurationNanos(_)
            | AwbcConstant::EntityRef(_)
            | AwbcConstant::Bytes(_) => {}
        }
    }
    verify_constant_graph(program)?;
    Ok(())
}

fn verify_constant_graph(program: &AwbcProgram) -> Result<(), AwbcVerifyError> {
    let mut complete = BTreeSet::new();
    for index in 0..program.constants.len() {
        verify_constant_graph_from(
            program,
            AwbcConstantId(u32::try_from(index).map_err(|_| {
                AwbcVerifyError::InvalidInvariant {
                    at: "constants".to_owned(),
                    message: "constant table exceeds the u32 index space".to_owned(),
                }
            })?),
            0,
            &mut BTreeSet::new(),
            &mut complete,
        )?;
    }
    Ok(())
}

fn verify_constant_graph_from(
    program: &AwbcProgram,
    id: crate::awbc::schema::AwbcConstantId,
    depth: usize,
    visiting: &mut BTreeSet<crate::awbc::schema::AwbcConstantId>,
    complete: &mut BTreeSet<crate::awbc::schema::AwbcConstantId>,
) -> Result<(), AwbcVerifyError> {
    if complete.contains(&id) {
        return Ok(());
    }
    if depth > 64 {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: format!("constant {}", id.0),
            message: "constant graph exceeds depth 64".to_owned(),
        });
    }
    if !visiting.insert(id) {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: format!("constant {}", id.0),
            message: "constant graph contains a cycle".to_owned(),
        });
    }
    let constant = &program.constants[id.index()];
    let mut visit =
        |child| verify_constant_graph_from(program, child, depth + 1, visiting, complete);
    match constant {
        AwbcConstant::Tuple(items) | AwbcConstant::Sequence(items) => {
            for child in items {
                visit(*child)?;
            }
        }
        AwbcConstant::Record { fields, .. } => {
            for child in fields {
                visit(*child)?;
            }
        }
        AwbcConstant::Variant { payload, .. } => {
            if let Some(child) = payload {
                visit(*child)?;
            }
        }
        AwbcConstant::Range { start, end, .. } => {
            if let Some(child) = start {
                visit(*child)?;
            }
            if let Some(child) = end {
                visit(*child)?;
            }
        }
        AwbcConstant::Opaque { payload, .. } => visit(*payload)?,
        AwbcConstant::Unit
        | AwbcConstant::Bool(_)
        | AwbcConstant::Int { .. }
        | AwbcConstant::UInt { .. }
        | AwbcConstant::F16Bits(_)
        | AwbcConstant::BF16Bits(_)
        | AwbcConstant::F128Bits(_)
        | AwbcConstant::F32Bits(_)
        | AwbcConstant::F64Bits(_)
        | AwbcConstant::String(_)
        | AwbcConstant::Color(_)
        | AwbcConstant::Char(_)
        | AwbcConstant::DurationNanos(_)
        | AwbcConstant::EntityRef(_)
        | AwbcConstant::Bytes(_)
        | AwbcConstant::DenseNumeric(_) => {}
    }
    visiting.remove(&id);
    complete.insert(id);
    Ok(())
}

fn verify_effect_sets(
    program: &AwbcProgram,
    context: AwbcVerifyContext<'_>,
) -> Result<(), AwbcVerifyError> {
    for (index, effect_set) in program.effect_sets.iter().enumerate() {
        for effect in &effect_set.effects {
            check_string(program, *effect, &format!("effect set {index}"))?;
            let name = &program.strings[effect.index()];
            EffectId::parse(name).map_err(|error| AwbcVerifyError::InvalidInvariant {
                at: format!("effect set {index}"),
                message: error.to_string(),
            })?;
            if let Some(allowed) = context.allowed_effects
                && !allowed.contains(name)
            {
                return Err(AwbcVerifyError::EffectDenied {
                    effect: name.clone(),
                });
            }
        }
        if effect_set.effects.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(AwbcVerifyError::NonCanonicalEffectSet { effect_set: index });
        }
    }
    Ok(())
}

fn verify_signatures(
    program: &AwbcProgram,
    budget: AwbcVerifyBudget,
) -> Result<(), AwbcVerifyError> {
    for (index, signature) in program.signatures.iter().enumerate() {
        if signature.params.len() > budget.params_per_signature {
            return Err(AwbcVerifyError::SignatureBudgetExceeded {
                signature: index,
                budget: "params_per_signature",
            });
        }
        for ty in &signature.params {
            check_index(
                program.runtime_types.len(),
                ty.0,
                "runtime_types",
                &format!("signature {index}"),
            )?;
        }
        if let Some(result) = signature.result {
            check_index(
                program.runtime_types.len(),
                result.0,
                "runtime_types",
                &format!("signature {index}"),
            )?;
        }
        check_index(
            program.effect_sets.len(),
            signature.effects.0,
            "effect_sets",
            &format!("signature {index}"),
        )?;
    }
    Ok(())
}

fn verify_frame_layouts(
    program: &AwbcProgram,
    budget: AwbcVerifyBudget,
) -> Result<(), AwbcVerifyError> {
    for (index, layout) in program.frame_layouts.iter().enumerate() {
        if layout.scopes.len() > budget.scope_definitions_per_function {
            return Err(AwbcVerifyError::FrameBudgetExceeded {
                layout: index,
                budget: "scope_definitions_per_function",
            });
        }
        let mut scope_depths = Vec::<u32>::with_capacity(layout.scopes.len());
        for (scope_index, scope) in layout.scopes.iter().enumerate() {
            if matches!(scope.kind, crate::scope::RuntimeScopeFrameKind::Control)
                && !matches!(
                    scope.identity,
                    crate::scope::RuntimeScopeIdentity::Anonymous
                )
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: format!("frame layout {index} scope {scope_index}"),
                    message: "generated control scope cannot carry an authored namespace"
                        .to_owned(),
                });
            }
            let depth = match scope.parent {
                None => 1,
                Some(parent) => scope_depths
                    .get(parent.index())
                    .copied()
                    .and_then(|depth| depth.checked_add(1))
                    .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                        at: format!("frame layout {index} scope {scope_index}"),
                        message: "scope parent must be an earlier definition in the same frame"
                            .to_owned(),
                    })?,
            };
            if depth > layout.max_scope_depth {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: format!("frame layout {index} scope {scope_index}"),
                    message: "scope parent chain exceeds frame maximum depth".to_owned(),
                });
            }
            scope_depths.push(depth);
        }
        if layout.slots.len() > budget.frame_slots_per_function {
            return Err(AwbcVerifyError::FrameBudgetExceeded {
                layout: index,
                budget: "frame_slots_per_function",
            });
        }
        for slot in &layout.slots {
            check_optional_string(program, slot.name, &format!("frame layout {index}"))?;
            check_index(
                program.runtime_types.len(),
                slot.ty.0,
                "runtime_types",
                &format!("frame layout {index}"),
            )?;
            if slot.scope_depth > layout.max_scope_depth {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: format!("frame layout {index}"),
                    message: "slot scope depth exceeds frame maximum".to_owned(),
                });
            }
        }
    }
    Ok(())
}

fn verify_function_blocks(program: &AwbcProgram) -> Result<Vec<usize>, AwbcVerifyError> {
    let mut owners = vec![None; program.blocks.len()];
    for (function_index, function) in program.functions.iter().enumerate() {
        let at = format!("function {function_index}");
        function
            .flags
            .validate_for_kind(function.kind)
            .map_err(|source| AwbcVerifyError::InvalidFunctionRoles {
                function: function_index,
                source,
            })?;
        check_optional_string(program, function.public_id, &at)?;
        check_index(
            program.signatures.len(),
            function.signature.0,
            "signatures",
            &at,
        )?;
        check_index(
            program.frame_layouts.len(),
            function.frame_layout.0,
            "frame_layouts",
            &at,
        )?;
        let range = checked_range(function.blocks, program.blocks.len(), "blocks", &at)?;
        if !range.contains(&function.entry_block.index()) {
            return Err(AwbcVerifyError::EntryBlockOutsideFunction {
                function: function_index,
                block: function.entry_block.0,
            });
        }
        for block_index in range {
            if owners[block_index].replace(function_index).is_some() {
                return Err(AwbcVerifyError::InvalidTableOwnership {
                    table: "blocks",
                    index: block_index,
                });
            }
            let actual = program.blocks[block_index].owner.0;
            if actual as usize != function_index {
                return Err(AwbcVerifyError::BlockOwnerMismatch {
                    block: block_index,
                    actual,
                    expected: function_index,
                });
            }
        }
        verify_parameter_layout(program, function_index)?;
    }
    owners
        .into_iter()
        .enumerate()
        .map(|(index, owner)| {
            owner.ok_or(AwbcVerifyError::InvalidTableOwnership {
                table: "blocks",
                index,
            })
        })
        .collect()
}

fn verify_parameter_layout(
    program: &AwbcProgram,
    function_index: usize,
) -> Result<(), AwbcVerifyError> {
    let function = &program.functions[function_index];
    let signature = &program.signatures[function.signature.index()];
    let layout = &program.frame_layouts[function.frame_layout.index()];
    let at = format!("function {function_index} type context");
    let invalid_context = |message: &str| AwbcVerifyError::InvalidInvariant {
        at: at.clone(),
        message: message.to_owned(),
    };
    let scope = match function.type_context {
        None => crate::plan::RuntimeTypeScope::root(),
        Some(context) => {
            let lexical_body = matches!(
                context,
                crate::awbc::schema::AwbcFunctionTypeContext::ProgramBody(_)
            );
            if lexical_body != (function.kind == AwbcFunctionKind::ProgramTask) {
                return Err(invalid_context(
                    "function kind does not own this type context role",
                ));
            }
            let row = program
                .runtime_types
                .get(context.owner_type().index())
                .ok_or_else(|| invalid_context("function context type is absent"))?;
            let AwbcRuntimeTypeShape::Function {
                contract,
                parameters,
                result,
            } = row.shape()
            else {
                return Err(invalid_context("function context is not function-shaped"));
            };
            let effects = crate::effect_row::EffectSet::from_labels(
                program.effect_sets[signature.effects.index()]
                    .effects
                    .iter()
                    .map(|effect| program.strings[effect.index()].as_str()),
            )
            .map_err(|_| invalid_context("function effect set contains an invalid identity"))?;
            // A Program body borrows this lexical binder. Its independent
            // signature and effects are authenticated by its original Source
            // template before task admission, rather than inherited here.
            if !row.scope().is_root()
                || (!lexical_body
                    && (parameters != &signature.params
                        || Some(*result) != signature.result
                        || contract.invocation()
                            != &crate::effect_row::EffectFormula::literal(effects, None)))
            {
                return Err(invalid_context(
                    "function context does not authenticate its exact signature",
                ));
            }
            contract
                .child_scope(row.scope())
                .map_err(|_| invalid_context("function context has an invalid binder"))?
        }
    };
    for ty in signature
        .params
        .iter()
        .copied()
        .chain(signature.result)
        .chain(layout.slots.iter().map(|slot| slot.ty))
    {
        let row = program
            .runtime_types
            .get(ty.index())
            .ok_or_else(|| invalid_context("function slot type is absent"))?;
        if !row.scope().is_root() && row.scope() != &scope {
            return Err(invalid_context(
                "function slot escapes its authenticated lexical type scope",
            ));
        }
    }
    let parameter_slots = layout
        .slots
        .iter()
        .take_while(|slot| slot.role == AwbcFrameSlotRole::Parameter)
        .collect::<Vec<_>>();
    if parameter_slots.len() != signature.params.len()
        || parameter_slots
            .iter()
            .zip(&signature.params)
            .any(|(slot, ty)| slot.ty != *ty)
        || layout
            .slots
            .iter()
            .skip(parameter_slots.len())
            .any(|slot| slot.role == AwbcFrameSlotRole::Parameter)
    {
        return Err(AwbcVerifyError::ParameterLayoutMismatch {
            function: function_index,
        });
    }
    Ok(())
}

fn verify_block_instructions(program: &AwbcProgram) -> Result<Vec<usize>, AwbcVerifyError> {
    let mut owners = vec![None; program.instructions.len()];
    for (block_index, block) in program.blocks.iter().enumerate() {
        check_optional_index(
            program.source_map.len(),
            block.source_map.map(|id| id.0),
            "source_map",
            &format!("block {block_index}"),
        )?;
        let range = checked_range(
            block.instructions,
            program.instructions.len(),
            "instructions",
            &format!("block {block_index}"),
        )?;
        for instruction_index in range {
            if owners[instruction_index].replace(block_index).is_some() {
                return Err(AwbcVerifyError::InvalidTableOwnership {
                    table: "instructions",
                    index: instruction_index,
                });
            }
        }
    }
    owners
        .into_iter()
        .enumerate()
        .map(|(index, owner)| {
            owner.ok_or(AwbcVerifyError::InvalidTableOwnership {
                table: "instructions",
                index,
            })
        })
        .collect()
}

fn verify_resume_points(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    for (index, resume) in program.resume_points.iter().enumerate() {
        let at = format!("resume point {index}");
        check_index(program.functions.len(), resume.function.0, "functions", &at)?;
        check_index(program.blocks.len(), resume.block.0, "blocks", &at)?;
        check_index(
            program.frame_layouts.len(),
            resume.frame_layout.0,
            "frame_layouts",
            &at,
        )?;
        let function = &program.functions[resume.function.index()];
        if verifier.block_owner[resume.block.index()] != resume.function.index()
            || function.frame_layout != resume.frame_layout
        {
            return Err(AwbcVerifyError::ResumePointMismatch {
                resume: u32::try_from(index).expect("AWBC resume indices originate from u32 ids"),
                at,
            });
        }
    }
    Ok(())
}

fn verify_patterns(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    for (index, pattern) in program.patterns.iter().enumerate() {
        let at = format!("pattern {index}");
        match pattern {
            AwbcPattern::Or(alternatives) if alternatives.len() < 2 => {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "Or pattern needs at least two alternatives".to_owned(),
                });
            }
            AwbcPattern::Bind { expected, .. } => {
                if let Some(ty) = expected {
                    check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                }
            }
            AwbcPattern::Literal(constant) => {
                check_index(program.constants.len(), constant.0, "constants", &at)?;
            }
            AwbcPattern::Entity(_) | AwbcPattern::Discard => {}
            AwbcPattern::Or(items)
            | AwbcPattern::Tuple(items)
            | AwbcPattern::Sequence { items, .. } => {
                for child in items {
                    check_index(program.patterns.len(), child.0, "patterns", &at)?;
                }
            }
            AwbcPattern::Record { ty, fields, .. } => {
                if let Some(ty) = ty {
                    check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                }
                let mut ordinals = BTreeSet::new();
                for field in fields {
                    check_index(program.patterns.len(), field.pattern.0, "patterns", &at)?;
                    if !ordinals.insert(field.field) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "record pattern contains duplicate field ordinals".to_owned(),
                        });
                    }
                }
            }
            AwbcPattern::Variant {
                ty,
                case_name,
                payload,
                ..
            } => {
                check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                check_string(program, *case_name, &at)?;
                if let Some(payload) = payload {
                    check_index(program.patterns.len(), payload.0, "patterns", &at)?;
                }
            }
            AwbcPattern::Whole { inner, .. } => {
                check_index(program.patterns.len(), inner.0, "patterns", &at)?;
            }
        }
    }
    let mut state = vec![0_u8; program.patterns.len()];
    for index in 0..program.patterns.len() {
        visit_pattern(verifier, index, 0, &mut state)?;
    }
    Ok(())
}

fn visit_pattern(
    verifier: &Verifier<'_, '_>,
    index: usize,
    depth: usize,
    state: &mut [u8],
) -> Result<(), AwbcVerifyError> {
    if depth > verifier.budget.pattern_depth {
        return Err(AwbcVerifyError::PatternDepthExceeded {
            pattern: index,
            limit: verifier.budget.pattern_depth,
        });
    }
    match state[index] {
        1 => return Err(AwbcVerifyError::PatternCycle { pattern: index }),
        2 => return Ok(()),
        _ => {}
    }
    state[index] = 1;
    for child in pattern_children(&verifier.program.patterns[index]) {
        visit_pattern(verifier, child.index(), depth + 1, state)?;
    }
    state[index] = 2;
    Ok(())
}

fn pattern_children(pattern: &AwbcPattern) -> Vec<AwbcPatternId> {
    match pattern {
        AwbcPattern::Or(items)
        | AwbcPattern::Tuple(items)
        | AwbcPattern::Sequence { items, .. } => items.clone(),
        AwbcPattern::Record { fields, .. } => fields.iter().map(|field| field.pattern).collect(),
        AwbcPattern::Variant {
            payload: Some(payload),
            ..
        } => vec![*payload],
        AwbcPattern::Whole { inner, .. } => vec![*inner],
        AwbcPattern::Bind { .. }
        | AwbcPattern::Discard
        | AwbcPattern::Literal(_)
        | AwbcPattern::Entity(_)
        | AwbcPattern::Variant { payload: None, .. } => Vec::new(),
    }
}

fn verify_runtime_tables(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    verify_callable_states(program)?;
    verify_defer_sites(program)?;
    super::callable_specialization::verify(program, verifier.budget)?;
    for (index, intrinsic) in program.intrinsics.iter().enumerate() {
        let at = format!("intrinsic {index}");
        check_index(
            program.signatures.len(),
            intrinsic.signature.0,
            "signatures",
            &at,
        )?;
        if let crate::value::RuntimeCallTarget::External(call) = &intrinsic.identity {
            let count = call.operands().iter().try_fold(0_usize, |count, row| {
                count.checked_add(row.expansion_width as usize)
            });
            let expected = program.signatures[intrinsic.signature.index()].params.len();
            if count != Some(expected) {
                return Err(AwbcVerifyError::ExternalOperandLayout {
                    intrinsic: index,
                    signature: intrinsic.signature,
                    expected,
                    width: count,
                });
            }
            call.validate_binding_types(|position| {
                program.signatures[intrinsic.signature.index()]
                    .params
                    .get(position as usize)
                    .is_some_and(|ty| {
                        program
                            .builtin_variant_payload_item(
                                *ty,
                                crate::pattern::RuntimeBuiltinVariantCaseIdentity::OptionSome,
                            )
                            .is_some()
                    })
            })
            .map_err(|error| AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: error.to_string(),
            })?;
        }
        if intrinsic.revision != 1 {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "intrinsic revision must remain 1".to_owned(),
            });
        }
    }
    for (index, call) in program.host_calls.iter().enumerate() {
        let at = format!("host call {index}");
        check_string(program, call.public_id, &at)?;
        check_capability(verifier, call.capability, &at)?;
        check_string(program, call.operation, &at)?;
        check_index(
            program.signatures.len(),
            call.signature.0,
            "signatures",
            &at,
        )?;
        for argument in &call.arguments {
            check_optional_string(program, argument.name, &at)?;
        }
        if call.arguments.len() != program.signatures[call.signature.index()].params.len() {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "host-call argument descriptors must match signature arity".to_owned(),
            });
        }
    }
    for (index, task) in program.task_plans.iter().enumerate() {
        let at = format!("task plan {index}");
        check_string(program, task.cancel_scope, &at)?;
        check_index(
            program.runtime_types.len(),
            task.payload_type().0,
            "runtime_types",
            &at,
        )?;
        let host = match &task.execution {
            crate::awbc::schema::AwbcTaskPlanExecution::Host(host) => {
                if !matches!(task.handle_type, crate::task::TaskHandleType::Need { .. }) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "Host task must issue Need<T>".into(),
                    });
                }
                host
            }
            crate::awbc::schema::AwbcTaskPlanExecution::Program(program_task) => {
                if program.original_source.is_none() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "Program task requires its original Task Source".into(),
                    });
                }
                check_index(
                    program.functions.len(),
                    program_task.kernel.0,
                    "functions",
                    &at,
                )?;
                let kernel = &program.functions[program_task.kernel.index()];
                check_index(
                    program.signatures.len(),
                    kernel.signature.0,
                    "signatures",
                    &at,
                )?;
                if kernel.kind != AwbcFunctionKind::ProgramTask
                    || program_task.capture_modes.len()
                        != program.signatures[kernel.signature.index()].params.len()
                    || program.signatures[kernel.signature.index()].result
                        != Some(task.payload_type())
                {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message:
                            "Program task requires its own kernel with the exact payload result"
                                .into(),
                    });
                }
                program_task.verify_fanout_contract(program, task, &at)?;
                continue;
            }
        };
        check_index(
            program.signatures.len(),
            host.signature.0,
            "signatures",
            &at,
        )?;
        for argument in &host.arguments {
            check_optional_string(program, argument.name, &at)?;
        }
        if host.arguments.len() != program.signatures[host.signature.index()].params.len() {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "task argument descriptors must match signature arity".to_owned(),
            });
        }
        match &host.request {
            AwbcTaskRequestProjection::AssetLoad { argument_name, .. } => {
                check_string(program, *argument_name, &at)?
            }
            AwbcTaskRequestProjection::ExternCapability {
                capability,
                operation,
                ..
            } => {
                check_capability(verifier, *capability, &at)?;
                check_string(program, *operation, &at)?;
            }
            AwbcTaskRequestProjection::SourceTemplate { capability } => {
                check_capability(verifier, *capability, &at)?;
            }
        }
        match &host.kind {
            AwbcHostTaskPlanKind::NeedProducer { .. } => {
                if host.arguments.iter().any(|argument| argument.spread) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "Need producer argument rows cannot contain spreads".to_owned(),
                    });
                }
                let AwbcHostTaskPlanKind::NeedProducer { contract, .. } = &host.kind else {
                    unreachable!("the selected kind was matched")
                };
                let valid = match &host.request {
                    AwbcTaskRequestProjection::AssetLoad { argument_name, .. } => {
                        !program.strings[argument_name.index()].is_empty()
                            && host.arguments.len() == 1
                    }
                    AwbcTaskRequestProjection::ExternCapability {
                        capability,
                        operation,
                        contract: request_contract,
                    } => {
                        !program.strings[capability.index()].is_empty()
                            && !program.strings[operation.index()].is_empty()
                            && request_contract.as_bytes() == contract.as_bytes()
                            && u32::try_from(host.arguments.len()).is_ok()
                    }
                    AwbcTaskRequestProjection::SourceTemplate { .. } => false,
                };
                if !valid {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "selected Need request requires its exact nonempty asset or manifest contract and argument count".to_owned(),
                    });
                }
            }
            AwbcHostTaskPlanKind::AwaitMany {
                child,
                captures,
                request_function,
                limit,
                ..
            } => {
                if !matches!(
                    &host.request,
                    AwbcTaskRequestProjection::SourceTemplate { .. }
                ) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "AwaitMany task plans require an original Source template"
                            .to_owned(),
                    });
                }
                check_index(program.task_plans.len(), child.0, "task_plans", &at)?;
                let child_plan = &program.task_plans[child.index()];
                let child_host =
                    child_plan
                        .host()
                        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "AwaitMany child requires a Host execution contract".into(),
                        })?;
                check_index(
                    program.functions.len(),
                    request_function.0,
                    "functions",
                    &at,
                )?;
                if !matches!(
                    child_host.kind,
                    AwbcHostTaskPlanKind::Template {
                        family: crate::task::NeedProducerFamily::AwaitManyChild,
                        ..
                    }
                ) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message:
                            "AwaitMany child must reference its admitted child producer template"
                                .into(),
                    });
                }
                if *limit == 0 {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "await-many task limit must be non-zero".to_owned(),
                    });
                }
                verify_task_request_kernel(program, task, *request_function, &at)?;
                let AwbcHostTaskPlanKind::Template {
                    request_function: child_function,
                    ..
                } = child_host.kind
                else {
                    unreachable!("child kind checked above");
                };
                verify_task_request_kernel(program, child_plan, child_function, &at)?;
                let base_inputs = &program.signatures[program.functions[request_function.index()]
                    .signature
                    .index()]
                .params;
                let child_inputs = &program.signatures
                    [program.functions[child_function.index()].signature.index()]
                .params;
                if base_inputs.len() != captures.len()
                    || child_inputs.len() != base_inputs.len() + 1
                    || child_inputs[..base_inputs.len()] != *base_inputs
                    || crate::program_types::RuntimeProgramTypes::Awbc(program)
                        .fanout_output_kind(
                            program.runtime_types[task.payload_type().index()].semantic_identity(),
                            program.runtime_types[child_plan.payload_type().index()]
                                .semantic_identity(),
                        )
                        .is_err()
                {
                    return Err(AwbcVerifyError::InvalidInvariant { at, message: "AwaitMany capture ABI or aggregate payload differs from its child template".into() });
                }
            }
            AwbcHostTaskPlanKind::Template {
                request_function, ..
            } => {
                if !matches!(
                    host.request,
                    AwbcTaskRequestProjection::SourceTemplate { .. }
                ) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "Host template task plans require an original Source template"
                            .into(),
                    });
                }
                check_index(
                    program.functions.len(),
                    request_function.0,
                    "functions",
                    &at,
                )?;
                verify_task_request_kernel(program, task, *request_function, &at)?;
            }
        }
    }
    for (index, effect) in program.effect_plans.iter().enumerate() {
        let at = format!("effect plan {index}");
        check_index(
            program.signatures.len(),
            effect.signature.0,
            "signatures",
            &at,
        )?;
        if let Some(capability) = effect.capability {
            check_capability(verifier, capability, &at)?;
        }
        verify_effect_audio_payload(program, index, effect)?;
        for constant in effect.static_args() {
            check_index(program.constants.len(), constant.0, "constants", &at)?;
        }
        verify_effect_payload_shape(program, index, effect)?;
        for access in &effect.resources {
            check_index(program.resources.len(), access.resource.0, "resources", &at)?;
        }
    }
    for (index, choice) in program.choices.iter().enumerate() {
        let at = format!("choice {index}");
        if choice.options.is_empty() {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "a choice cannot wait without options".to_owned(),
            });
        }
        check_optional_string(program, choice.public_id, &at)?;
        let range = checked_range(
            choice.options,
            program.choice_options.len(),
            "choice_options",
            &at,
        )?;
        let mut ids = BTreeSet::new();
        for id in program.choice_options[range]
            .iter()
            .map(|option| option.public_id)
        {
            check_string(program, id, &at)?;
            if !ids.insert(&program.strings[id.index()]) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "duplicate choice option identity".into(),
                });
            }
        }
    }
    for (index, option) in program.choice_options.iter().enumerate() {
        let at = format!("choice option {index}");
        check_string(program, option.public_id, &at)?;
        arcweft_id::PublicId::validate_text(&program.strings[option.public_id.index()]).map_err(
            |error| AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: format!("invalid choice option identity {error}"),
            },
        )?;
        check_string(program, option.label, &at)?;
        check_optional_index(
            program.functions.len(),
            option.target.map(|id| id.0),
            "functions",
            &at,
        )?;
        if let Some(target) = option.target
            && program.flow_identity(target).is_none()
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "choice target has no exact semantic Flow binding".to_owned(),
            });
        }
        check_optional_index(
            program.effect_plans.len(),
            option.out_effect.map(|id| id.0),
            "effect_plans",
            &at,
        )?;
        for effect in &option.effects {
            check_index(program.effect_plans.len(), effect.0, "effect_plans", &at)?;
        }
    }
    verify_content_and_line_tables(verifier)?;
    verify_stream_tables(verifier)?;
    for (index, helper) in program.pure_helpers.iter().enumerate() {
        let at = format!("pure helper {index}");
        check_string(program, helper.public_id, &at)?;
        check_index(
            program.signatures.len(),
            helper.signature.0,
            "signatures",
            &at,
        )?;
        check_index(program.functions.len(), helper.function.0, "functions", &at)?;
        let function = &program.functions[helper.function.index()];
        if function.signature != helper.signature || function.kind != AwbcFunctionKind::PureHelper {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "pure-helper table does not match function signature/kind".to_owned(),
            });
        }
    }
    let mut pure_programs = std::collections::BTreeSet::new();
    let semantic_types = program
        .runtime_types
        .iter()
        .map(AwbcRuntimeType::semantic_identity)
        .collect::<BTreeSet<_>>();
    for (index, binding) in program.pure_programs.iter().enumerate() {
        let at = format!("pure program {index}");
        if !pure_programs.insert(binding.program) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "stable pure-program identity is duplicated".to_owned(),
            });
        }
        check_index(
            program.functions.len(),
            binding.function.0,
            "functions",
            &at,
        )?;
        let function = &program.functions[binding.function.index()];
        let signature = &program.signatures[function.signature.index()];
        let context = function
            .type_context
            .and_then(|context| program.runtime_types.get(context.owner_type().index()))
            .map(AwbcRuntimeType::semantic_identity);
        if context != binding.function_type {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "pure-program frame context does not match its owning function".to_owned(),
            });
        }
        if function.kind != AwbcFunctionKind::Ordinary
            || !program.effect_sets[signature.effects.index()]
                .effects
                .is_empty()
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "pure program requires an effect-free ordinary function frame".to_owned(),
            });
        }
        if signature.params.len() != binding.input_types.len() || signature.result.is_none() {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "pure-program semantic signature does not match function arity".to_owned(),
            });
        }
        for (parameter, semantic_identity) in
            signature.params.iter().zip(binding.input_types.iter())
        {
            if !semantic_types.contains(semantic_identity)
                || runtime_semantic_identity(program, *parameter) != Some(*semantic_identity)
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "pure-program input semantic identity does not match function type"
                        .to_owned(),
                });
            }
        }
        if !semantic_types.contains(&binding.result_type)
            || runtime_semantic_identity(
                program,
                signature
                    .result
                    .expect("pure-program function result checked above"),
            ) != Some(binding.result_type)
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "pure-program result semantic identity does not match function type"
                    .to_owned(),
            });
        }
    }
    for (index, method) in program.trait_methods.iter().enumerate() {
        let at = format!("trait method {index}");
        check_string(program, method.public_id, &at)?;
        check_index(
            program.signatures.len(),
            method.signature.0,
            "signatures",
            &at,
        )?;
        check_index(program.functions.len(), method.function.0, "functions", &at)?;
        let function = &program.functions[method.function.index()];
        if function.signature != method.signature || function.kind != AwbcFunctionKind::TraitMethod
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "trait-method table does not match function signature/kind".to_owned(),
            });
        }
        verify_trait_method_receiver(program, index, method)?;
    }
    Ok(())
}

fn verify_task_request_kernel(
    program: &AwbcProgram,
    task: &crate::awbc::schema::AwbcTaskPlan,
    function: AwbcFunctionId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    let host = task
        .host()
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.into(),
            message: "request kernel requires a Host task".into(),
        })?;
    let function = program.functions.get(function.index()).ok_or_else(|| {
        AwbcVerifyError::InvalidInvariant {
            at: at.into(),
            message: "task request function is absent".into(),
        }
    })?;
    let signature = program
        .signatures
        .get(function.signature.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.into(),
            message: "task request signature is absent".into(),
        })?;
    let result = signature
        .result
        .and_then(|ty| program.runtime_types.get(ty.index()));
    if function.kind != AwbcFunctionKind::Ordinary
        || !function
            .flags
            .contains(crate::awbc::schema::AwbcFunctionFlag::Deterministic)
        || !program
            .effect_sets
            .get(signature.effects.index())
            .is_some_and(|effects| effects.effects.is_empty())
        || !matches!(result.map(AwbcRuntimeType::shape), Some(AwbcRuntimeTypeShape::Tuple(items)) if *items == program.signatures[host.signature.index()].params)
    {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.into(),
            message:
                "task request kernel must be deterministic and return the exact argument tuple"
                    .into(),
        });
    }
    Ok(())
}

fn verify_defer_sites(program: &AwbcProgram) -> Result<(), AwbcVerifyError> {
    for (index, function_id) in program.defer_sites.iter().enumerate() {
        let at = format!("defer site {index}");
        check_index(program.functions.len(), function_id.0, "functions", &at)?;
        let function = &program.functions[function_id.index()];
        if function.kind != AwbcFunctionKind::Ordinary {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "defer site target must be an executable ordinary function".to_owned(),
            });
        }
        let Some(signature) = program.signatures.get(function.signature.index()) else {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "defer site target signature is absent".to_owned(),
            });
        };
        if !signature.result.is_some_and(|result| {
            matches!(
                program
                    .runtime_types
                    .get(result.index())
                    .map(AwbcRuntimeType::shape),
                Some(AwbcRuntimeTypeShape::Unit)
            )
        }) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "defer site target must return Unit".to_owned(),
            });
        }
    }
    Ok(())
}

fn runtime_semantic_identity(
    program: &AwbcProgram,
    ty: AwbcTypeId,
) -> Option<crate::pattern::RuntimeSemanticTypeId> {
    program
        .runtime_types
        .get(ty.index())
        .map(AwbcRuntimeType::semantic_identity)
}

fn verify_trait_method_receiver(
    program: &AwbcProgram,
    index: usize,
    method: &AwbcTraitMethod,
) -> Result<(), AwbcVerifyError> {
    let at = format!("trait method {index}");
    let signature = &program.signatures[method.signature.index()];
    let Some(receiver_ty) = signature.params.first().copied() else {
        return Err(AwbcVerifyError::InvalidInvariant {
            at,
            message: "trait method signature must include receiver parameter".to_owned(),
        });
    };
    match method.receiver {
        AwbcTraitReceiverMode::Owned | AwbcTraitReceiverMode::SharedRef => {
            if method.receiver_state_slot.is_some() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "non-mut trait receiver cannot declare receiver_state_slot".to_owned(),
                });
            }
        }
        AwbcTraitReceiverMode::MutRef => {
            let Some(slot) = method.receiver_state_slot else {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "mut trait receiver must declare receiver_state_slot".to_owned(),
                });
            };
            let function = &program.functions[method.function.index()];
            let layout = &program.frame_layouts[function.frame_layout.index()];
            check_index(layout.slots.len(), slot.0, "frame_slots", &at)?;
            let slot = &layout.slots[slot.index()];
            if slot.role != AwbcFrameSlotRole::Parameter || slot.ty != receiver_ty {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "mut receiver state slot must be a receiver parameter slot".to_owned(),
                });
            }
        }
    }
    Ok(())
}

fn verify_effect_audio_payload(
    program: &AwbcProgram,
    effect_index: usize,
    effect: &AwbcEffectPlan,
) -> Result<(), AwbcVerifyError> {
    match &effect.payload {
        AwbcEffectPayload::Audio(command) => {
            verify_audio_command_refs(program, effect_index, effect.signature, *command)
        }
        _ => Ok(()),
    }
}

fn verify_effect_payload_shape(
    program: &AwbcProgram,
    effect_index: usize,
    effect: &AwbcEffectPlan,
) -> Result<(), AwbcVerifyError> {
    let static_count = effect.static_args().len();
    let parameter_count = program.signatures[effect.signature.index()].params.len();
    match effect.kind() {
        AwbcEffectKind::Audio => Ok(()),
        AwbcEffectKind::Wait => {
            use crate::awbc::schema::AwbcWaitDuration;
            let AwbcEffectPayload::Wait(duration) = effect.payload else {
                unreachable!("effect kind is derived from its payload");
            };
            let signature = &program.signatures[effect.signature.index()];
            let valid = signature.result.is_none()
                && match duration {
                    AwbcWaitDuration::Constant(constant) => {
                        signature.params.is_empty()
                            && matches!(
                                program.constants.get(constant.index()),
                                Some(AwbcConstant::DurationNanos(_))
                            )
                    }
                    AwbcWaitDuration::Input => matches!(signature.params.as_slice(), [ty]
                    if matches!(program.runtime_types.get(ty.index()).map(AwbcRuntimeType::shape), Some(AwbcRuntimeTypeShape::Duration))),
                };
            if valid {
                Ok(())
            } else {
                Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "wait requires one exact Duration source and no result",
                ))
            }
        }
        AwbcEffectKind::EmitAction => {
            let AwbcEffectPayload::EmitAction { payload_type } = effect.payload else {
                unreachable!("kind follows the typed payload");
            };
            check_index(
                program.runtime_types.len(),
                payload_type.0,
                "runtime_types",
                &format!("effect plan {effect_index}"),
            )?;
            let semantic = program.runtime_types[payload_type.index()].semantic_identity();
            let signature = &program.signatures[effect.signature.index()];
            let declared = &program.effect_sets[signature.effects.index()];
            if RuntimeProgramTypes::Awbc(program)
                .action_declaration(semantic)
                .is_err()
                || signature.params.as_slice() != [payload_type]
                || signature.result.is_some()
                || effect.capability.is_some()
                || !declared.effects.iter().any(|id| {
                    EffectId::parse(&program.strings[id.index()])
                        .is_ok_and(|effect| effect.covers(&EffectId::action_emit()))
                })
            {
                return Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "Action emission requires its original Action payload, exact unary signature and engine action.emit effect",
                ));
            }
            Ok(())
        }
        AwbcEffectKind::RegistryWrite => {
            let AwbcEffectPayload::RegistryWrite { key, value_type } = &effect.payload else {
                unreachable!("effect kind is derived from its payload");
            };
            check_index(
                program.runtime_types.len(),
                value_type.0,
                "runtime_types",
                &format!("effect plan {effect_index}"),
            )?;
            let signature = &program.signatures[effect.signature.index()];
            if signature.params.as_slice() != [*value_type] || signature.result.is_some() {
                return Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "registry write requires exactly its original value type and no result",
                ));
            }
            verify_registry_effect_authority(program, effect_index, effect, key)
        }
        AwbcEffectKind::RegistryDrop => {
            use crate::effect::RuntimeDropPolicyKind;
            let AwbcEffectPayload::RegistryDrop { target, policy } = &effect.payload else {
                unreachable!("effect kind is derived from its payload");
            };
            check_index(
                program.runtime_types.len(),
                target.item_type().0,
                "runtime_types",
                &format!("effect plan {effect_index}"),
            )?;
            if !matches!(
                target.key().scope(),
                arcweft_id::LifetimeScopeKind::Flow | arcweft_id::LifetimeScopeKind::Line
            ) {
                return Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "registry drop requires a reached Flow or Line scope",
                ));
            }
            let signature = &program.signatures[effect.signature.index()];
            let valid_params = if *policy == RuntimeDropPolicyKind::Stop {
                matches!(signature.params.as_slice(), [fade]
                    if matches!(program.runtime_types.get(fade.index()).map(AwbcRuntimeType::shape), Some(AwbcRuntimeTypeShape::Duration)))
            } else {
                signature.params.is_empty()
            };
            if !valid_params || signature.result.is_some() {
                return Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "registry drop accepts only its Stop Duration operand and no result",
                ));
            }
            verify_registry_effect_authority(program, effect_index, effect, target.key())
        }

        AwbcEffectKind::Call => {
            require_effect_static_minimum(effect_index, effect.kind(), static_count, 1)?;
            require_effect_parameter_count(effect_index, effect.kind(), parameter_count, &[0])
        }
        AwbcEffectKind::Log => {
            require_effect_static_minimum(effect_index, effect.kind(), static_count, 2)?;
            if !(static_count - 2).is_multiple_of(2) {
                return Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "log fields must use name/value static-argument pairs",
                ));
            }
            let evaluated_count = 1 + (static_count - 2) / 2;
            require_effect_parameter_count(
                effect_index,
                effect.kind(),
                parameter_count,
                &[0, evaluated_count],
            )
        }
        AwbcEffectKind::SignalWrite | AwbcEffectKind::MetricWrite | AwbcEffectKind::Ensure => {
            require_effect_static_count(effect_index, effect.kind(), static_count, 2)?;
            require_effect_parameter_count(effect_index, effect.kind(), parameter_count, &[0, 2])
        }
        AwbcEffectKind::EmitEvent => {
            require_effect_static_minimum(effect_index, effect.kind(), static_count, 1)?;
            if !(static_count - 1).is_multiple_of(2) {
                return Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "event fields must use name/value static-argument pairs",
                ));
            }
            let evaluated_count = 1 + (static_count - 1) / 2;
            require_effect_parameter_count(
                effect_index,
                effect.kind(),
                parameter_count,
                &[0, evaluated_count],
            )
        }
        AwbcEffectKind::Panic | AwbcEffectKind::Fail | AwbcEffectKind::Bail => {
            require_effect_static_count(effect_index, effect.kind(), static_count, 1)?;
            require_effect_parameter_count(effect_index, effect.kind(), parameter_count, &[0, 1])
        }
        AwbcEffectKind::Assert => {
            require_effect_static_count(effect_index, effect.kind(), static_count, 4)?;
            require_effect_parameter_count(effect_index, effect.kind(), parameter_count, &[0, 1])?;
            let guard = effect_static_bytes(program, effect, 0).ok_or_else(|| {
                malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "assert guard must be a byte-array constant",
                )
            })?;
            let guard: [u8; 16] = guard.try_into().map_err(|_| {
                malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "assert guard must contain exactly 16 bytes",
                )
            })?;
            RuntimeAssertionGuardId::try_from_bytes(guard).map_err(|error| {
                malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    format!("invalid assert guard: {error}"),
                )
            })?;
            let profile = effect_static_string(program, effect, 3).ok_or_else(|| {
                malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    "assert profile must be a string constant",
                )
            })?;
            if crate::effect::RuntimeAssertionProfile::from_wire_name(profile).is_none() {
                return Err(malformed_effect_payload(
                    effect_index,
                    effect.kind(),
                    format!("unknown assert profile `{profile}`"),
                ));
            }
            Ok(())
        }
        AwbcEffectKind::Out | AwbcEffectKind::Break => require_static_only_effect(
            effect_index,
            effect.kind(),
            static_count,
            parameter_count,
            2,
        ),
        AwbcEffectKind::Return
        | AwbcEffectKind::Close
        | AwbcEffectKind::Select
        | AwbcEffectKind::Continue => require_static_only_effect(
            effect_index,
            effect.kind(),
            static_count,
            parameter_count,
            1,
        ),
    }
}

fn require_static_only_effect(
    effect_index: usize,
    kind: AwbcEffectKind,
    static_count: usize,
    parameter_count: usize,
    expected_static_count: usize,
) -> Result<(), AwbcVerifyError> {
    require_effect_static_count(effect_index, kind, static_count, expected_static_count)?;
    require_effect_parameter_count(effect_index, kind, parameter_count, &[0])
}

fn require_effect_static_count(
    effect_index: usize,
    kind: AwbcEffectKind,
    actual: usize,
    expected: usize,
) -> Result<(), AwbcVerifyError> {
    if actual == expected {
        return Ok(());
    }
    Err(malformed_effect_payload(
        effect_index,
        kind,
        format!("expected {expected} static arguments, found {actual}"),
    ))
}

fn require_effect_static_minimum(
    effect_index: usize,
    kind: AwbcEffectKind,
    actual: usize,
    minimum: usize,
) -> Result<(), AwbcVerifyError> {
    if actual >= minimum {
        return Ok(());
    }
    Err(malformed_effect_payload(
        effect_index,
        kind,
        format!("expected at least {minimum} static arguments, found {actual}"),
    ))
}

fn require_effect_parameter_count(
    effect_index: usize,
    kind: AwbcEffectKind,
    actual: usize,
    allowed: &[usize],
) -> Result<(), AwbcVerifyError> {
    if allowed.contains(&actual) {
        return Ok(());
    }
    Err(malformed_effect_payload(
        effect_index,
        kind,
        format!("expected evaluated argument count in {allowed:?}, found {actual}"),
    ))
}

fn verify_registry_effect_authority(
    program: &AwbcProgram,
    effect_index: usize,
    effect: &AwbcEffectPlan,
    key: &arcweft_id::LifetimeRegistryKey,
) -> Result<(), AwbcVerifyError> {
    if effect
        .capability
        .and_then(|id| program.strings.get(id.index()))
        .is_none_or(|name| name != EffectId::STATE_WRITE_LABEL)
    {
        return Err(malformed_effect_payload(
            effect_index,
            effect.kind(),
            "registry mutation requires its state.write capability",
        ));
    }
    let signature = &program.signatures[effect.signature.index()];
    let required = EffectId::state_write(key);
    let declared = &program.effect_sets[signature.effects.index()];
    let mut covered = false;
    for effect in &declared.effects {
        let actual =
            EffectId::parse(program.strings[effect.index()].as_str()).map_err(|source| {
                AwbcVerifyError::InvalidEffectIdentity {
                    effect: effect.0,
                    source,
                }
            })?;
        covered |= actual.covers(&required);
    }
    if !covered {
        return Err(malformed_effect_payload(
            effect_index,
            effect.kind(),
            "registry key is not covered by the original declared effect row",
        ));
    }
    Ok(())
}

fn malformed_effect_payload(
    effect: usize,
    kind: AwbcEffectKind,
    message: impl Into<String>,
) -> AwbcVerifyError {
    AwbcVerifyError::MalformedEffectPayload {
        effect,
        message: format!("{kind:?}: {}", message.into()),
    }
}

fn effect_static_string<'a>(
    program: &'a AwbcProgram,
    effect: &AwbcEffectPlan,
    index: usize,
) -> Option<&'a str> {
    let constant = program
        .constants
        .get(effect.static_args().get(index)?.index())?;
    let AwbcConstant::String(string) = constant else {
        return None;
    };
    program.strings.get(string.index()).map(String::as_str)
}

fn effect_static_bytes<'a>(
    program: &'a AwbcProgram,
    effect: &AwbcEffectPlan,
    index: usize,
) -> Option<&'a [u8]> {
    let constant = program
        .constants
        .get(effect.static_args().get(index)?.index())?;
    let AwbcConstant::Bytes(bytes) = constant else {
        return None;
    };
    Some(bytes)
}

fn verify_audio_command_refs(
    program: &AwbcProgram,
    effect_index: usize,
    signature: AwbcSignatureId,
    command: AwbcAudioCommandId,
) -> Result<(), AwbcVerifyError> {
    check_index(
        program.audio_commands.len(),
        command.0,
        "audio_commands",
        &format!("effect plan {effect_index}"),
    )?;
    let arg_count = program.signatures[signature.index()].params.len();
    for value in program.audio_commands[command.index()].value_refs() {
        match value {
            AwbcAudioValueRef::Arg(arg) if arg.index() >= arg_count => {
                return Err(AwbcVerifyError::MalformedAudioPayload {
                    effect: effect_index,
                    message: format!(
                        "audio arg {} exceeds effect signature arity {arg_count}",
                        arg.0
                    ),
                });
            }
            AwbcAudioValueRef::Arg(_) => {}
            AwbcAudioValueRef::Const(constant) => check_index(
                program.constants.len(),
                constant.0,
                "constants",
                &format!("effect plan {effect_index} audio payload"),
            )?,
        }
    }
    Ok(())
}

fn verify_callable_states(program: &AwbcProgram) -> Result<(), AwbcVerifyError> {
    for (index, state) in program.callable_states.iter().enumerate() {
        let at = format!("callable state {index}");
        let invalid = |message: &str| AwbcVerifyError::InvalidInvariant {
            at: at.clone(),
            message: message.to_owned(),
        };
        let Some(AwbcRuntimeTypeShape::Function {
            contract,
            parameters,
            result,
        }) = program
            .runtime_types
            .get(state.function_type.index())
            .map(AwbcRuntimeType::shape)
        else {
            return Err(invalid(
                "callable state function type is absent or not a function",
            ));
        };
        check_index(
            program.runtime_types.len(),
            state.result.0,
            "runtime_types",
            &at,
        )?;
        let Some(origin) = program.callable_states.get(state.origin.index()) else {
            return Err(invalid("callable origin state is absent"));
        };
        if origin.origin != state.origin || origin.position != RuntimeCallablePosition::Unapplied {
            return Err(invalid(
                "callable origin must identify an unapplied origin state",
            ));
        }

        let group = match &state.position {
            RuntimeCallablePosition::Unapplied => 0,
            RuntimeCallablePosition::WithinGroup { group, bound } => {
                if bound.is_empty()
                    || bound.windows(2).any(|pair| pair[0] >= pair[1])
                    || bound.iter().any(|coordinate| {
                        coordinate.group != *group
                            || !state.retained.iter().any(|input| {
                                input.role == RuntimeCallableRetainedRole::Parameter(*coordinate)
                            })
                    })
                {
                    return Err(invalid("callable partial position is not canonical"));
                }
                *group
            }
            RuntimeCallablePosition::AfterGroup { completed } => completed
                .checked_add(1)
                .ok_or_else(|| invalid("callable completed group overflows"))?,
        };

        let mut retained_roles = BTreeSet::new();
        for input in &state.retained {
            check_index(
                program.runtime_types.len(),
                input.ty.0,
                "runtime_types",
                &at,
            )?;
            if !retained_roles.insert(input.role) {
                return Err(invalid("callable retained roles are duplicated"));
            }
        }
        if state
            .parameters
            .windows(2)
            .any(|pair| pair[0].coordinate >= pair[1].coordinate)
        {
            return Err(invalid("callable parameters are not coordinate ordered"));
        }
        for input in &state.parameters {
            if input.coordinate.group != group
                || retained_roles
                    .contains(&RuntimeCallableRetainedRole::Parameter(input.coordinate))
            {
                return Err(invalid(
                    "callable parameter coordinate disagrees with its position",
                ));
            }
            check_index(
                program.runtime_types.len(),
                input.abi_ty.0,
                "runtime_types",
                &at,
            )?;
            check_index(
                program.runtime_types.len(),
                input.binding_ty.0,
                "runtime_types",
                &at,
            )?;
            match input.kind {
                RuntimeCallableParameterKind::Fixed if input.abi_ty == input.binding_ty => {}
                RuntimeCallableParameterKind::Optional
                    if program.builtin_variant_payload_item(
                        input.binding_ty,
                        crate::pattern::RuntimeBuiltinVariantCaseIdentity::OptionSome,
                    ) == Some(input.abi_ty) => {}
                RuntimeCallableParameterKind::Rest
                    if matches!(
                        program
                            .runtime_types
                            .get(input.binding_ty.index())
                            .map(AwbcRuntimeType::shape),
                        Some(AwbcRuntimeTypeShape::Sequence {
                            kind: RuntimePlanSequenceKind::Vec,
                            item,
                        }) if *item == input.abi_ty
                    ) => {}
                _ => return Err(invalid("callable parameter ABI/binding shape is invalid")),
            }
        }

        let attached_input_type = match &state.attached {
            RuntimeCallableAttachedContract::None => None,
            RuntimeCallableAttachedContract::Required { ty } => {
                check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                Some(*ty)
            }
            RuntimeCallableAttachedContract::Optional { value, binding } => {
                check_index(program.runtime_types.len(), value.0, "runtime_types", &at)?;
                check_index(program.runtime_types.len(), binding.0, "runtime_types", &at)?;
                if program.builtin_variant_payload_item(
                    *binding,
                    crate::pattern::RuntimeBuiltinVariantCaseIdentity::OptionSome,
                ) != Some(*value)
                {
                    return Err(invalid(
                        "optional attached binding must be Option of its value type",
                    ));
                }
                Some(*binding)
            }
            RuntimeCallableAttachedContract::Defaulted { ty, default } => {
                check_index(program.runtime_types.len(), ty.0, "runtime_types", &at)?;
                match default {
                    RuntimeCallableDefault::RequiresSpecialization => {
                        if !matches!(
                            state.transition,
                            RuntimeCallableTransition::RequiresSpecialization
                        ) {
                            return Err(invalid(
                                "unbound callable default requires its generic specialization state",
                            ));
                        }
                    }
                    RuntimeCallableDefault::Body { function, captures } => {
                        if matches!(
                            state.transition,
                            RuntimeCallableTransition::RequiresSpecialization
                        ) {
                            return Err(invalid(
                                "a generic callable state cannot own a closed default body",
                            ));
                        }
                        let capture_types = captures
                            .iter()
                            .map(|source| callable_state_input_type(state, *source, None))
                            .collect::<Option<Vec<_>>>()
                            .ok_or_else(|| invalid("default callable capture source is invalid"))?;
                        verify_callable_body(program, *function, &capture_types, &[], *ty, &at)?;
                    }
                }
                Some(*ty)
            }
        };
        if parameters.len() != state.parameters.len()
            || parameters
                .iter()
                .take(state.parameters.len())
                .zip(&state.parameters)
                .any(|(abi, input)| *abi != input.abi_ty)
            || result != &state.result
        {
            return Err(invalid(
                "callable function arrow disagrees with its state layout",
            ));
        }

        match &state.transition {
            RuntimeCallableTransition::RequiresSpecialization => {
                if contract.binder().is_empty() {
                    return Err(invalid(
                        "callable specialization state requires a generic function type",
                    ));
                }
            }
            RuntimeCallableTransition::Retain {
                state: target_id,
                values,
            } => {
                let Some(target) = program.callable_states.get(target_id.index()) else {
                    return Err(invalid("callable result state is absent"));
                };
                if attached_input_type.is_some()
                    || target.origin != state.origin
                    || target.function_type != state.result
                    || !state
                        .position
                        .advances_over(&state.parameters, &target.position)
                    || values.len() != target.retained.len()
                {
                    return Err(invalid(
                        "callable retained transition has an incompatible target",
                    ));
                }
                for (source, retained) in values.iter().zip(&target.retained) {
                    let Some(source_type) = callable_state_input_type(state, *source, None) else {
                        return Err(invalid("callable retained transition source is invalid"));
                    };
                    let role = match *source {
                        RuntimeCallableInputSource::Retained { position } => state
                            .retained
                            .get(position as usize)
                            .map(|input| input.role),
                        RuntimeCallableInputSource::Argument { position } => state
                            .parameters
                            .get(position as usize)
                            .map(|input| RuntimeCallableRetainedRole::Parameter(input.coordinate)),
                        RuntimeCallableInputSource::Attached => None,
                    };
                    if source_type != retained.ty || role != Some(retained.role) {
                        return Err(invalid("callable retained transition changes a typed role"));
                    }
                }
            }
            RuntimeCallableTransition::Invoke {
                function,
                captures,
                arguments,
            } => {
                let capture_types =
                    callable_state_input_types(state, captures, attached_input_type).ok_or_else(
                        || invalid("callable invocation capture projection is invalid"),
                    )?;
                let argument_types =
                    callable_state_input_types(state, arguments, attached_input_type).ok_or_else(
                        || invalid("callable invocation argument projection is invalid"),
                    )?;
                verify_callable_body(
                    program,
                    *function,
                    &capture_types,
                    &argument_types,
                    state.result,
                    &at,
                )?;
            }
        }

        let mut partial_parameter_sets = BTreeSet::new();
        for partial in &state.partials {
            let Some(target) = program.callable_states.get(partial.state.index()) else {
                return Err(invalid("callable partial target state is absent"));
            };
            if !crate::program_types::callable_partial_preserves_contract(
                program,
                state.function_type,
                target.function_type,
            ) {
                return Err(invalid(
                    "callable partial target changes the invocation contract",
                ));
            }
            let mut bound = match &state.position {
                RuntimeCallablePosition::WithinGroup { bound, .. } => bound.to_vec(),
                RuntimeCallablePosition::Unapplied | RuntimeCallablePosition::AfterGroup { .. } => {
                    Vec::new()
                }
            };
            if partial.parameters.is_empty()
                || partial.parameters.len() > state.parameters.len()
                || (partial.parameters.len() == state.parameters.len()
                    && attached_input_type.is_none())
                || partial.parameters.windows(2).any(|pair| pair[0] >= pair[1])
                || !partial_parameter_sets.insert(partial.parameters.to_vec())
                || partial.parameters.iter().any(|coordinate| {
                    !state
                        .parameters
                        .iter()
                        .any(|input| input.coordinate == *coordinate)
                })
            {
                return Err(invalid("callable partial coordinates are invalid"));
            }
            bound.extend_from_slice(&partial.parameters);
            bound.sort_unstable();
            if bound.windows(2).any(|pair| pair[0] == pair[1])
                || target.origin != state.origin
                || target.result != state.result
                || target.position
                    != (RuntimeCallablePosition::WithinGroup {
                        group,
                        bound: bound.into_boxed_slice(),
                    })
                || target.parameters.iter().ne(state
                    .parameters
                    .iter()
                    .filter(|input| !partial.parameters.contains(&input.coordinate)))
                || !state.partial_projects_to(partial, target)
                || partial.values.len() != target.retained.len()
            {
                return Err(invalid(
                    "callable partial target has an incompatible layout",
                ));
            }
            for (source, retained) in partial.values.iter().zip(&target.retained) {
                let (role, source_type) = match *source {
                    RuntimeCallableInputSource::Retained { position } => state
                        .retained
                        .get(position as usize)
                        .map(|input| (input.role, input.ty)),
                    RuntimeCallableInputSource::Argument { position } => partial
                        .parameters
                        .get(position as usize)
                        .and_then(|coordinate| {
                            state
                                .parameters
                                .iter()
                                .find(|input| input.coordinate == *coordinate)
                        })
                        .map(|input| {
                            (
                                RuntimeCallableRetainedRole::Parameter(input.coordinate),
                                input.binding_ty,
                            )
                        }),
                    RuntimeCallableInputSource::Attached => None,
                }
                .ok_or_else(|| invalid("callable partial retained projection is invalid"))?;
                if role != retained.role || source_type != retained.ty {
                    return Err(invalid("callable partial projection changes a typed role"));
                }
            }
        }
    }
    Ok(())
}

fn callable_state_input_type(
    state: &RuntimeCallableStateDefinition<AwbcTypeId, AwbcFunctionId>,
    source: RuntimeCallableInputSource,
    attached: Option<AwbcTypeId>,
) -> Option<AwbcTypeId> {
    match source {
        RuntimeCallableInputSource::Retained { position } => {
            state.retained.get(position as usize).map(|input| input.ty)
        }
        RuntimeCallableInputSource::Argument { position } => state
            .parameters
            .get(position as usize)
            .map(|input| input.binding_ty),
        RuntimeCallableInputSource::Attached => attached,
    }
}

fn callable_state_input_types(
    state: &RuntimeCallableStateDefinition<AwbcTypeId, AwbcFunctionId>,
    sources: &[RuntimeCallableInputSource],
    attached: Option<AwbcTypeId>,
) -> Option<Vec<AwbcTypeId>> {
    sources
        .iter()
        .copied()
        .map(|source| callable_state_input_type(state, source, attached))
        .collect()
}

fn verify_callable_body(
    program: &AwbcProgram,
    function: crate::awbc::schema::AwbcFunctionId,
    captures: &[AwbcTypeId],
    arguments: &[AwbcTypeId],
    result: AwbcTypeId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    check_index(program.functions.len(), function.0, "functions", at)?;
    let target = &program.functions[function.index()];
    if !matches!(
        target.kind,
        AwbcFunctionKind::Ordinary | AwbcFunctionKind::Synthetic
    ) && !(target.kind == AwbcFunctionKind::Flow
        && target.semantic_role == crate::plan::RuntimeFunctionSemanticRole::Flow)
    {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "callable transition target must be an executable function".to_owned(),
        });
    }
    let signature = program
        .signatures
        .get(target.signature.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "callable transition target signature is absent".to_owned(),
        })?;
    let inputs = captures
        .iter()
        .chain(arguments)
        .copied()
        .collect::<Vec<_>>();
    if signature.params != inputs || signature.result != Some(result) {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "callable transition target ABI disagrees with typed projections".to_owned(),
        });
    }
    let layout = program
        .frame_layouts
        .get(target.frame_layout.index())
        .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "callable transition target frame layout is absent".to_owned(),
        })?;
    let parameters = layout
        .slots
        .iter()
        .filter(|slot| slot.role == AwbcFrameSlotRole::Parameter)
        .map(|slot| slot.ty)
        .collect::<Vec<_>>();
    if parameters != inputs {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: at.to_owned(),
            message: "callable transition target frame parameters disagree with its signature"
                .to_owned(),
        });
    }
    Ok(())
}

fn verify_content_and_line_tables(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    if program.plain_text_context_template.is_some() {
        program
            .validated_plain_text_context_template()
            .map_err(|error| AwbcVerifyError::InvalidInvariant {
                at: "plain-text context template".to_owned(),
                message: error.to_string(),
            })?;
    }
    for (index, template) in program.content_templates.iter().enumerate() {
        let at = format!("content template {index}");
        let expected = crate::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(index)
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "dialogue content template table exceeds the template identity domain"
                    .to_owned(),
            })?;
        if template.id != expected {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "dialogue content template IDs are not canonical and contiguous"
                    .to_owned(),
            });
        }
        for (slot_index, slot) in template.slots.iter().enumerate() {
            let expected =
                crate::runtime_id::RuntimeDialogueValueSlotId::from_zero_based(slot_index)
                    .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message:
                            "dialogue content template slot count exceeds the slot identity domain"
                                .to_owned(),
                    })?;
            if slot.slot != expected {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "dialogue content template slots are not canonical and contiguous"
                        .to_owned(),
                });
            }
            check_index(
                program.runtime_types.len(),
                slot.semantic_type.0,
                "runtime_types",
                &at,
            )?;
            match slot.role {
                crate::awbc::schema::AwbcDialogueValueRole::Interpolation => {
                    if !is_inline_text_runtime_type(program, slot.semantic_type) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "dialogue interpolation slot type is outside the closed inline-text algebra"
                                .to_owned(),
                        });
                    }
                }
                crate::awbc::schema::AwbcDialogueValueRole::Content => {
                    if !is_exact_dialogue_content_type(program, slot.semantic_type) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message:
                                "dialogue content slot type is not the exact Content opaque owner"
                                    .to_owned(),
                        });
                    }
                }
                crate::awbc::schema::AwbcDialogueValueRole::Formatted => {
                    if !is_exact_dialogue_content_type(program, slot.semantic_type) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message:
                                "dialogue formatted slot type is not the exact Content opaque owner"
                                    .to_owned(),
                        });
                    }
                }
            }
        }
        for (effect_index, effect) in template.effects.iter().enumerate() {
            let expected =
                crate::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(effect_index)
                    .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message:
                            "dialogue content effect count exceeds the effect-site identity domain"
                                .to_owned(),
                    })?;
            if effect.site != expected {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "dialogue content effect sites are not canonical and contiguous"
                        .to_owned(),
                });
            }
            for capture_type in &effect.capture_types {
                check_index(
                    program.runtime_types.len(),
                    capture_type.0,
                    "runtime_types",
                    &at,
                )?;
            }
        }
    }
    for (index, content) in program.content_units.iter().enumerate() {
        let at = format!("content unit {index}");
        check_string(program, content.public_id, &at)?;
        let Some(template) = program
            .content_templates
            .iter()
            .find(|template| template.id == content.template)
        else {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "content unit references a missing immutable content template".to_owned(),
            });
        };
        if usize::try_from(content.effect_site_count).ok() != Some(template.effects.len()) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "content unit effect-site count disagrees with its template manifest"
                    .to_owned(),
            });
        }
        let mut marks = BTreeSet::new();
        for mark in &content.marks {
            check_string(program, mark.label, &at)?;
            if !marks.insert(mark.id) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "content unit repeats a dialogue mark identity".to_owned(),
                });
            }
        }
        check_optional_index(
            program.line_task_groups.len(),
            content.line_task_group.map(|id| id.0),
            "line_task_groups",
            &at,
        )?;
        check_optional_index(
            program.display_map.len(),
            content.display.map(|id| id.0),
            "display_map",
            &at,
        )?;
        check_optional_index(
            program.source_map.len(),
            content.source.map(|id| id.0),
            "source_map",
            &at,
        )?;
        for resource in &content.resources {
            check_index(program.resources.len(), resource.0, "resources", &at)?;
        }
    }
    let mut cancellation_handler_functions = BTreeSet::new();
    for (index, group) in program.line_task_groups.iter().enumerate() {
        let at = format!("line task group {index}");
        check_index(
            program.runtime_types.len(),
            group.result_type.0,
            "runtime_types",
            &at,
        )?;
        let activation = program
            .functions
            .get(group.activation.index())
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "line task group activation function is absent".to_owned(),
            })?;
        if activation.kind != AwbcFunctionKind::LineActivation {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "line task group activation must target a LineActivation function"
                    .to_owned(),
            });
        }
        let capture_types = program
            .signatures
            .get(activation.signature.index())
            .map(|signature| signature.params.as_slice())
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "line task group activation signature is absent".to_owned(),
            })?;
        if capture_types.len() != activation.input_ownership.len()
            || activation.input_ownership.iter().enumerate().any(|(position, input)| {
                input.source != crate::plan::RuntimeFunctionInputSource::Capture { position: position as u32 }
                    || input.pattern.is_some()
                    || !input.unrestricted_bindings.is_empty()
                    || !matches!(input.transfer,
                        crate::plan::RuntimeFunctionInputTransfer::Transferred(
                            crate::plan::RuntimeFunctionCaptureMode::Copy
                            | crate::plan::RuntimeFunctionCaptureMode::SnapshotClone
                            | crate::plan::RuntimeFunctionCaptureMode::Move))
                    || matches!(input.transfer,
                        crate::plan::RuntimeFunctionInputTransfer::Transferred(
                            crate::plan::RuntimeFunctionCaptureMode::Copy
                            | crate::plan::RuntimeFunctionCaptureMode::SnapshotClone))
                        && input.requirement != crate::value::ownership::RuntimeValueOwnershipRequirement::Unrestricted
                        && !super::code::runtime_type_permits_copy(program, capture_types[position], 0)
            })
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "line activation must own its exact positional Copy/Move input ABI"
                    .to_owned(),
            });
        }
        let activation_layout = program
            .frame_layouts
            .get(activation.frame_layout.index())
            .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "line task activation frame layout is absent".to_owned(),
            })?;
        let mut known_registers = BTreeSet::new();
        let mut task_types = Vec::with_capacity(group.shared_inputs.len());
        for export in &group.shared_inputs {
            let slot = activation_layout.slots.get(export.register.index());
            if !known_registers.insert(export.register)
                || slot.is_none_or(|slot| {
                    !matches!(
                        slot.role,
                        AwbcFrameSlotRole::Local | AwbcFrameSlotRole::Parameter
                    ) || slot.scope_depth != 0
                        || slot.ty != export.ty
                })
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line shared input must name one distinct typed root register"
                        .to_owned(),
                });
            }
            task_types.push(export.ty);
        }
        check_index(
            program.line_task_nodes.len(),
            group.root.0,
            "line_task_nodes",
            &at,
        )?;
        let node_end =
            group
                .nodes
                .checked_end()
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line task node range overflows".to_owned(),
                })?;
        if group.nodes.start > group.root.0
            || group.root.0 >= node_end
            || node_end as usize > program.line_task_nodes.len()
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "line task root is outside its dense node range".to_owned(),
            });
        }
        let mut scheduled_action_types = BTreeMap::new();
        for operation in &program.line_operations {
            let AwbcLineOperation::Schedule {
                group: owner,
                child,
                captures,
                ..
            } = operation
            else {
                continue;
            };
            if owner.index() != index {
                continue;
            }
            let Some(AwbcLineTaskNode::Child { scope, .. }) =
                program.line_task_nodes.get(child.index())
            else {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "scheduled capture schema has no child action".to_owned(),
                });
            };
            let types = captures
                .iter()
                .map(|capture| capture.ty)
                .collect::<Vec<_>>();
            if scheduled_action_types.insert(*scope, types).is_some() {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "scheduled action has multiple capture schemas".to_owned(),
                });
            }
        }
        let mut scheduled_children = BTreeSet::new();
        for (site_index, site) in group.handle_sites.iter().enumerate() {
            let Some(child) = site.scheduled_child else {
                continue;
            };
            let site_index =
                u32::try_from(site_index).map_err(|_| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line handle site index exceeds the AWBC identity domain".to_owned(),
                })?;
            if child.0 < group.nodes.start
                || child.0 >= node_end
                || !scheduled_children.insert(child)
                || !matches!(
                    program.line_task_nodes.get(child.index()),
                    Some(AwbcLineTaskNode::Child {
                        trigger: crate::awbc::schema::AwbcLineTaskTrigger::Scheduled(trigger),
                        join: crate::awbc::schema::AwbcChildJoinPolicy::Join,
                        cancel: crate::awbc::schema::AwbcChildCancelPolicy::CancelAndJoin,
                        scope,
                    }) if trigger.0 == site_index
                        && matches!(
                            program.line_task_nodes.get(scope.index()),
                            Some(AwbcLineTaskNode::Action(_))
                        )
                )
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message:
                        "scheduled handle site must pair one-to-one with a joined action child"
                            .to_owned(),
                });
            }
        }
        for (node_index, node) in program.line_task_nodes
            [group.nodes.start as usize..node_end as usize]
            .iter()
            .enumerate()
        {
            let AwbcLineTaskNode::Child {
                trigger: crate::awbc::schema::AwbcLineTaskTrigger::Scheduled(site),
                ..
            } = node
            else {
                continue;
            };
            let global = group
                .nodes
                .start
                .checked_add(u32::try_from(node_index).map_err(|_| {
                    AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "scheduled child index exceeds the AWBC identity domain"
                            .to_owned(),
                    }
                })?)
                .ok_or_else(|| AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "scheduled child identity overflows".to_owned(),
                })?;
            if group
                .handle_sites
                .get(site.index())
                .and_then(|site| site.scheduled_child)
                != Some(crate::awbc::schema::AwbcLineTaskNodeId(global))
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "scheduled child does not point back to its sole handle site"
                        .to_owned(),
                });
            }
            if let AwbcLineTaskNode::Child { scope, .. } = node
                && !scheduled_action_types.contains_key(scope)
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "scheduled action has no capture schema".to_owned(),
                });
            }
        }
        for handler in &group.cancel_handlers {
            check_index(
                program.functions.len(),
                handler.function.0,
                "functions",
                &at,
            )?;
            if program.functions[handler.function.index()].kind
                != AwbcFunctionKind::LineCancellationHandler
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message:
                        "line cancellation handler must target a LineCancellationHandler function"
                            .to_owned(),
                });
            }
            if !cancellation_handler_functions.insert(handler.function) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line cancellation handler function is shared by multiple groups or triggers"
                        .to_owned(),
                });
            }
            if program
                .signatures
                .get(
                    program.functions[handler.function.index()]
                        .signature
                        .index(),
                )
                .is_none_or(|signature| {
                    signature.params != task_types || signature.result.is_some()
                })
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line cancellation handler capture or Unit result signature disagrees with its group"
                        .to_owned(),
                });
            }
        }
        for (node_offset, node) in program.line_task_nodes
            [group.nodes.start as usize..node_end as usize]
            .iter()
            .enumerate()
        {
            let contained = |node: crate::awbc::schema::AwbcLineTaskNodeId| {
                group.nodes.start <= node.0 && node.0 < node_end
            };
            let children = match node {
                AwbcLineTaskNode::Sequence(children)
                | AwbcLineTaskNode::Start(children)
                | AwbcLineTaskNode::Parallel { children, .. } => Some(children.as_slice()),
                AwbcLineTaskNode::Child { scope, .. } => {
                    if !contained(*scope) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "line child scope escapes its dense group node range"
                                .to_owned(),
                        });
                    }
                    None
                }
                AwbcLineTaskNode::Action(_) => None,
            };
            if children.is_some_and(|children| children.iter().any(|child| !contained(*child))) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line node child escapes its dense group node range".to_owned(),
                });
            }
            let node_id = crate::awbc::schema::AwbcLineTaskNodeId(
                group.nodes.start + u32::try_from(node_offset).unwrap_or(u32::MAX),
            );
            let expected_types = scheduled_action_types.get(&node_id).unwrap_or(&task_types);
            if let AwbcLineTaskNode::Action(function) = node
                && program
                    .functions
                    .get(function.index())
                    .is_none_or(|function| {
                        function.kind != AwbcFunctionKind::LineTask
                            || program
                                .signatures
                                .get(function.signature.index())
                                .is_none_or(|signature| signature.params != *expected_types)
                    })
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line action capture signature disagrees with its group".to_owned(),
                });
            }
        }
        for cleanup in [
            group.cleanup_completed,
            group.cleanup_cancelled,
            group.cleanup_failed,
        ]
        .into_iter()
        .flatten()
        {
            let signature = program
                .functions
                .get(cleanup.index())
                .filter(|function| function.kind == AwbcFunctionKind::LineTask)
                .and_then(|function| program.signatures.get(function.signature.index()));
            if signature.is_none_or(|signature| signature.params != task_types) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "line cleanup capture signature disagrees with its group".to_owned(),
                });
            }
        }
        let shared_consumers = group
            .cancel_handlers
            .iter()
            .map(|handler| handler.function)
            .chain(
                [
                    group.cleanup_completed,
                    group.cleanup_cancelled,
                    group.cleanup_failed,
                ]
                .into_iter()
                .flatten(),
            )
            .chain(
                program.line_task_nodes[group.nodes.start as usize..node_end as usize]
                    .iter()
                    .enumerate()
                    .filter_map(|(offset, node)| {
                        let id = crate::awbc::schema::AwbcLineTaskNodeId(
                            group.nodes.start + offset as u32,
                        );
                        match node {
                            AwbcLineTaskNode::Action(function)
                                if !scheduled_action_types.contains_key(&id) =>
                            {
                                Some(*function)
                            }
                            _ => None,
                        }
                    }),
            );
        for consumer in shared_consumers {
            let function = &program.functions[consumer.index()];
            if function.input_ownership.len() != task_types.len()
                || function.input_ownership.iter().zip(&task_types).any(|(input, ty)| {
                    input.requirement != crate::value::ownership::RuntimeValueOwnershipRequirement::Unrestricted
                        && !super::code::runtime_type_permits_copy(program, *ty, 0)
                })
            {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: at.clone(),
                    message: "unscheduled Line work requires an unrestricted shared input ABI".to_owned(),
                });
            }
        }
    }
    for (index, function) in program.functions.iter().enumerate() {
        if function.kind == AwbcFunctionKind::LineCancellationHandler
            && !cancellation_handler_functions
                .contains(&AwbcFunctionId(u32::try_from(index).unwrap_or(u32::MAX)))
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: format!("function {index}"),
                message: "LineCancellationHandler function has no exact owning group handler row"
                    .to_owned(),
            });
        }
    }
    for (index, node) in program.line_task_nodes.iter().enumerate() {
        let at = format!("line task node {index}");
        match node {
            AwbcLineTaskNode::Sequence(nodes)
            | AwbcLineTaskNode::Start(nodes)
            | AwbcLineTaskNode::Parallel {
                children: nodes, ..
            } => {
                for node in nodes {
                    check_index(
                        program.line_task_nodes.len(),
                        node.0,
                        "line_task_nodes",
                        &at,
                    )?;
                }
            }
            AwbcLineTaskNode::Child {
                trigger: _,
                cancel,
                scope,
                ..
            } => {
                check_index(
                    program.line_task_nodes.len(),
                    scope.0,
                    "line_task_nodes",
                    &at,
                )?;
                if matches!(cancel, crate::awbc::schema::AwbcChildCancelPolicy::Detach) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "line child detach policy has no verified ownership boundary"
                            .to_owned(),
                    });
                }
            }
            AwbcLineTaskNode::Action(function) => {
                check_index(program.functions.len(), function.0, "functions", &at)?;
                if program.functions[function.index()].kind != AwbcFunctionKind::LineTask {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "line action must target a LineTask function".to_owned(),
                    });
                }
            }
        }
    }
    Ok(())
}

fn runtime_shape(program: &AwbcProgram, ty: AwbcTypeId) -> Option<&AwbcRuntimeTypeShape> {
    program
        .runtime_types
        .get(ty.index())
        .map(AwbcRuntimeType::shape)
}

fn is_inline_text_runtime_type(program: &AwbcProgram, ty: AwbcTypeId) -> bool {
    matches!(
        runtime_shape(program, ty),
        Some(
            AwbcRuntimeTypeShape::Bool
                | AwbcRuntimeTypeShape::Int(_)
                | AwbcRuntimeTypeShape::UInt(_)
                | AwbcRuntimeTypeShape::Float(_)
                | AwbcRuntimeTypeShape::String
                | AwbcRuntimeTypeShape::Char
                | AwbcRuntimeTypeShape::Duration
                | AwbcRuntimeTypeShape::EntityRef(_)
                | AwbcRuntimeTypeShape::Progress
        )
    )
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

fn verify_stream_tables(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    for (index, stream) in program.stream_plans.iter().enumerate() {
        let at = format!("stream plan {index}");
        check_string(program, stream.public_id, &at)?;
        check_index(
            program.runtime_types.len(),
            stream.item_type.0,
            "runtime_types",
            &at,
        )?;
        check_index(
            program.runtime_types.len(),
            stream.error_type.0,
            "runtime_types",
            &at,
        )?;
        check_index(
            program.functions.len(),
            stream.transform.0,
            "functions",
            &at,
        )?;
        if program.functions[stream.transform.index()].kind != AwbcFunctionKind::StreamTransform {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "stream transform references wrong function kind".to_owned(),
            });
        }
    }
    Ok(())
}

fn verify_entries(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    let mut ids = BTreeSet::new();
    let mut runtime_ids = BTreeSet::new();
    for (entry_index, entry) in program.entries.iter().enumerate() {
        let at = format!("entry {entry_index}");
        check_string(program, entry.public_id, &at)?;
        if !runtime_ids.insert(entry.runtime_id.clone()) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: at.clone(),
                message: "duplicate semantic runtime entry identity".to_owned(),
            });
        }
        if !ids.insert(entry.public_id) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "duplicate public entry id".to_owned(),
            });
        }
        if let AwbcEntryKind::Custom(kind) = entry.kind {
            check_string(program, kind, &format!("entry {entry_index}"))?;
        }
        match &entry.target {
            AwbcEntryTarget::Function { function } => {
                verify_entry_function(program, entry_index, *function)?;
            }
            AwbcEntryTarget::Routes(routes) => {
                if routes.is_empty() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "route entry must contain at least one route".to_owned(),
                    });
                }
                for (route_index, route) in routes.iter().enumerate() {
                    let capture_count =
                        verify_route_segments(program, entry_index, route_index, route)?;
                    if let Some(previous) = route_index
                        .checked_sub(1)
                        .and_then(|index| routes.get(index))
                        && previous
                            .method
                            .cmp(&route.method)
                            .then_with(|| route_dispatch_cmp(program, previous, route))
                            != Ordering::Less
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: format!("entry {entry_index} route {route_index}"),
                            message: "routes are not in canonical method/dispatch order".to_owned(),
                        });
                    }
                    if routes[..route_index].iter().any(|previous| {
                        previous.method == route.method
                            && route_dispatch_overlaps(program, previous, route)
                    }) {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: format!("entry {entry_index} route {route_index}"),
                            message: "same-method route dispatch patterns overlap".to_owned(),
                        });
                    }
                    verify_entry_function(program, entry_index, route.target)?;
                    let layout = &program.frame_layouts
                        [program.functions[route.target.index()].frame_layout.index()];
                    let signature = &program.signatures
                        [program.functions[route.target.index()].signature.index()];
                    if route.bindings.len() != signature.params.len()
                        || capture_count != route.bindings.len()
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: format!("entry {entry_index}"),
                            message: "route bindings must cover every target parameter and capture"
                                .to_owned(),
                        });
                    }
                    let mut captures = BTreeSet::new();
                    for (index, binding) in route.bindings.iter().enumerate() {
                        if binding.parameter.index().ok() != Some(index) {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at: format!("entry {entry_index} route {route_index}"),
                                message: "route parameter coordinates are not complete and ordered"
                                    .to_owned(),
                            });
                        }
                        let parameter_registers = layout
                            .slots
                            .iter()
                            .filter(|slot| slot.role == AwbcFrameSlotRole::Parameter)
                            .count();
                        if parameter_registers != signature.params.len() {
                            return Err(AwbcVerifyError::InvalidInvariant {
                                at: format!("entry {entry_index} route {route_index}"),
                                message: "route target frame parameters differ from its signature"
                                    .to_owned(),
                            });
                        }
                        match binding.source {
                            AwbcRouteBindingSource::PathCapture(capture) => {
                                let capture = capture.index().map_err(|_| {
                                    AwbcVerifyError::InvalidInvariant {
                                        at: format!("entry {entry_index}"),
                                        message: "route capture coordinate is invalid".to_owned(),
                                    }
                                })?;
                                if capture >= capture_count || !captures.insert(capture) {
                                    return Err(AwbcVerifyError::InvalidInvariant {
                                        at: format!("entry {entry_index}"),
                                        message:
                                            "route capture coordinates are not complete and unique"
                                                .to_owned(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn verify_entry_runtime_contracts(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    let mut callable_ids = BTreeSet::new();
    for (index, executable) in program.callable_executables.iter().enumerate() {
        let at = format!("callable executable {index}");
        if !callable_ids.insert(executable.role.callable.clone()) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "duplicate stable callable executable identity".to_owned(),
            });
        }
        check_index(
            program.functions.len(),
            executable.function.0,
            "functions",
            &at,
        )?;
        if !matches!(
            program.functions[executable.function.index()].kind,
            AwbcFunctionKind::Ordinary | AwbcFunctionKind::PureHelper | AwbcFunctionKind::Flow
        ) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "role callable maps to a non-callable Product AWBC function".to_owned(),
            });
        }
    }

    let mut bound_flow_ids = BTreeSet::new();
    let mut bound_flow_functions = BTreeSet::new();
    for (index, binding) in program.flow_bindings.iter().enumerate() {
        let at = format!("flow binding {index}");
        if !bound_flow_ids.insert(binding.flow.clone()) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "duplicate stable Flow binding identity".to_owned(),
            });
        }
        if !bound_flow_functions.insert(binding.function) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "multiple semantic Flow identities map to one Product function".to_owned(),
            });
        }
        check_index(
            program.functions.len(),
            binding.function.0,
            "functions",
            &at,
        )?;
        let function = &program.functions[binding.function.index()];
        if function.kind != AwbcFunctionKind::Flow {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "semantic Flow binding maps to a non-flow Product function".to_owned(),
            });
        }
    }
    for (index, function) in program.functions.iter().enumerate() {
        let function_id = AwbcFunctionId(u32::try_from(index).unwrap_or(u32::MAX));
        if function.kind == AwbcFunctionKind::Flow && !bound_flow_functions.contains(&function_id) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: format!("function {index}"),
                message: "Flow function has no exact semantic Flow binding".to_owned(),
            });
        }
    }

    let mut flow_ids = BTreeSet::new();
    for (index, executable) in program.flow_executables.iter().enumerate() {
        let at = format!("flow executable {index}");
        if !flow_ids.insert(executable.metadata.flow.clone()) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "duplicate stable flow executable identity".to_owned(),
            });
        }
        check_index(
            program.functions.len(),
            executable.function.0,
            "functions",
            &at,
        )?;
        let function = &program.functions[executable.function.index()];
        if function.kind != AwbcFunctionKind::Flow {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "flow executable maps to a non-flow Product AWBC function".to_owned(),
            });
        }
        if program.flow_function(&executable.metadata.flow) != Some(executable.function) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "flow executable metadata differs from the typed Flow binding".to_owned(),
            });
        }
        if let Some(controller) = executable.metadata.controller.as_ref() {
            let Some(callable) = find_callable_executable(program, controller) else {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "flow controller role has no exact callable executable".to_owned(),
                });
            };
            if callable.function != executable.function {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "flow controller and flow metadata map to different functions"
                        .to_owned(),
                });
            }
        }
    }

    let mut referenced_callables = BTreeSet::new();
    let mut referenced_flows = BTreeSet::new();
    for (entry_index, entry) in program.entries.iter().enumerate() {
        let at = format!("entry {entry_index} runtime contract");
        if let AwbcEntryTarget::Function {
            function: target, ..
        } = &entry.target
        {
            check_index(program.functions.len(), target.0, "functions", &at)?;
        }
        match (&entry.kind, &entry.target, &entry.roles) {
            (
                AwbcEntryKind::Game | AwbcEntryKind::Editor | AwbcEntryKind::Test,
                AwbcEntryTarget::Function {
                    function: target, ..
                },
                RuntimeEntryRoles::Stateful(roles),
            ) => {
                if entry.binding != roles.binding {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "top-level entry binding differs from stateful role binding"
                            .to_owned(),
                    });
                }
                if !roles.command_policy.root_limits.is_valid() {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "stateful entry has invalid durable-root execution limits"
                            .to_owned(),
                    });
                }
                for (label, role, arity) in [
                    ("initializer", &roles.initializer, 0_usize),
                    ("reducer", &roles.reducer, 2_usize),
                ] {
                    let Some(executable) = find_callable_executable(program, role) else {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: format!("{label} role has no exact callable executable"),
                        });
                    };
                    let function = &program.functions[executable.function.index()];
                    let signature = &program.signatures[function.signature.index()];
                    let effect_free = program
                        .effect_sets
                        .get(signature.effects.index())
                        .is_some_and(|effects| effects.effects.is_empty());
                    if function.kind != AwbcFunctionKind::Ordinary
                        || signature.params.len() != arity
                        || signature.result.is_none()
                        || !effect_free
                        || function
                            .flags
                            .contains(crate::awbc::schema::AwbcFunctionFlag::MaySuspend)
                    {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: format!(
                                "{label} role does not map to the required pure callable shape"
                            ),
                        });
                    }
                    referenced_callables.insert((role.callable.clone(), role.contract));
                }
                let Some(flow) = program.flow_executables.iter().find(|executable| {
                    executable.metadata.flow == roles.initial_flow.flow
                        && executable.metadata.contract == roles.initial_flow.contract
                }) else {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "initial-flow role has no exact flow executable".to_owned(),
                    });
                };
                if flow.function != *target {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "stateful target differs from its bound initial flow".to_owned(),
                    });
                }
                let function = &program.functions[flow.function.index()];
                let signature = &program.signatures[function.signature.index()];
                let [parameter] = signature.params.as_slice() else {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "stateful initial flow must have exactly one parameter".to_owned(),
                    });
                };
                let parameter_type = &program.runtime_types[parameter.index()];
                if parameter_type.semantic_identity() != roles.state.semantic_identity {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "initial flow does not receive the selected owned state role"
                            .to_owned(),
                    });
                }
                for (name, role) in [("state", &roles.state), ("event", &roles.event)] {
                    role.validate_for_program(crate::program_types::RuntimeProgramTypes::Awbc(
                        program,
                    ))
                    .map_err(|error| AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: format!("{name} role does not match its program type: {error}"),
                    })?;
                }
                referenced_flows
                    .insert((roles.initial_flow.flow.clone(), roles.initial_flow.contract));
            }
            (
                AwbcEntryKind::Agent,
                AwbcEntryTarget::Function {
                    function: target, ..
                },
                RuntimeEntryRoles::Agent(roles),
            ) => {
                if entry.binding != roles.binding {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "top-level entry binding differs from Agent role binding"
                            .to_owned(),
                    });
                }
                let Some(callable) = find_callable_executable(program, &roles.controller) else {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "Agent controller role has no exact callable executable"
                            .to_owned(),
                    });
                };
                if callable.function != *target
                    || program.functions[target.index()].kind != AwbcFunctionKind::Flow
                {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "Agent controller target differs from its callable executable"
                            .to_owned(),
                    });
                }
                let Some(flow) = program.flow_executables.iter().find(|flow| {
                    flow.function == *target
                        && flow.metadata.controller.as_ref() == Some(&roles.controller)
                }) else {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at: at.clone(),
                        message: "Agent controller target has no exact flow executable".to_owned(),
                    });
                };
                referenced_callables
                    .insert((roles.controller.callable.clone(), roles.controller.contract));
                referenced_flows.insert((flow.metadata.flow.clone(), flow.metadata.contract));
            }
            (
                AwbcEntryKind::Cli
                | AwbcEntryKind::Server
                | AwbcEntryKind::Activity
                | AwbcEntryKind::Bench
                | AwbcEntryKind::Custom(_),
                AwbcEntryTarget::Function { .. } | AwbcEntryTarget::Routes(_),
                RuntimeEntryRoles::None,
            ) => {
                let functions = match &entry.target {
                    AwbcEntryTarget::Function { function, .. } => std::slice::from_ref(function),
                    AwbcEntryTarget::Routes(routes) => {
                        for route in routes {
                            let Some(flow) = program
                                .flow_executables
                                .iter()
                                .find(|flow| flow.function == route.target)
                            else {
                                return Err(AwbcVerifyError::InvalidInvariant {
                                    at: at.clone(),
                                    message: "route target has no exact flow executable".to_owned(),
                                });
                            };
                            referenced_flows
                                .insert((flow.metadata.flow.clone(), flow.metadata.contract));
                        }
                        &[]
                    }
                };
                for function in functions {
                    let Some(flow) = program
                        .flow_executables
                        .iter()
                        .find(|flow| flow.function == *function)
                    else {
                        return Err(AwbcVerifyError::InvalidInvariant {
                            at: at.clone(),
                            message: "entry target has no exact flow executable".to_owned(),
                        });
                    };
                    referenced_flows.insert((flow.metadata.flow.clone(), flow.metadata.contract));
                }
            }
            _ => {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at,
                    message: "entry kind, target, and semantic roles are incompatible".to_owned(),
                });
            }
        }
    }

    for executable in &program.callable_executables {
        if !referenced_callables
            .contains(&(executable.role.callable.clone(), executable.role.contract))
        {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: executable.role.callable.as_str().to_owned(),
                message: "callable executable is not reachable from an entry role".to_owned(),
            });
        }
    }
    for executable in &program.flow_executables {
        if !referenced_flows.contains(&(
            executable.metadata.flow.clone(),
            executable.metadata.contract,
        )) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: executable.metadata.flow.canonical_label(),
                message: "flow executable is not reachable from an entry role".to_owned(),
            });
        }
    }
    Ok(())
}

fn find_callable_executable<'a>(
    program: &'a AwbcProgram,
    role: &RuntimeCallableRole,
) -> Option<&'a crate::awbc::schema::AwbcCallableExecutable> {
    program
        .callable_executables
        .iter()
        .find(|executable| executable.role == *role)
}

fn verify_route_segments(
    program: &AwbcProgram,
    entry_index: usize,
    route_index: usize,
    route: &AwbcRoute,
) -> Result<usize, AwbcVerifyError> {
    let at = format!("entry {entry_index} route {route_index}");
    let mut capture_count = 0usize;
    for segment in &route.segments {
        match segment {
            AwbcRouteSegment::Literal(literal) => {
                check_string(program, *literal, &at)?;
                let value = &program.strings[literal.index()];
                if value.is_empty()
                    || value.starts_with(':')
                    || value.contains('/')
                    || value.chars().any(char::is_control)
                {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "route literal segment is not canonical".to_owned(),
                    });
                }
            }
            AwbcRouteSegment::Capture(coordinate) => {
                if coordinate.index().ok() != Some(capture_count) {
                    return Err(AwbcVerifyError::InvalidInvariant {
                        at,
                        message: "route capture coordinates are not complete and ordered"
                            .to_owned(),
                    });
                }
                capture_count += 1;
            }
        }
    }
    Ok(capture_count)
}

fn route_dispatch_overlaps(program: &AwbcProgram, left: &AwbcRoute, right: &AwbcRoute) -> bool {
    left.segments.len() == right.segments.len()
        && left
            .segments
            .iter()
            .zip(right.segments.iter())
            .all(|(left, right)| match (left, right) {
                (AwbcRouteSegment::Literal(left), AwbcRouteSegment::Literal(right)) => {
                    program.strings[left.index()] == program.strings[right.index()]
                }
                (
                    AwbcRouteSegment::Literal(_) | AwbcRouteSegment::Capture(_),
                    AwbcRouteSegment::Capture(_),
                )
                | (AwbcRouteSegment::Capture(_), AwbcRouteSegment::Literal(_)) => true,
            })
}

fn route_dispatch_cmp(program: &AwbcProgram, left: &AwbcRoute, right: &AwbcRoute) -> Ordering {
    for (left, right) in left.segments.iter().zip(right.segments.iter()) {
        let ordering = match (left, right) {
            (AwbcRouteSegment::Literal(left), AwbcRouteSegment::Literal(right)) => {
                program.strings[left.index()].cmp(&program.strings[right.index()])
            }
            (AwbcRouteSegment::Literal(_), AwbcRouteSegment::Capture(_)) => Ordering::Less,
            (AwbcRouteSegment::Capture(_), AwbcRouteSegment::Literal(_)) => Ordering::Greater,
            (AwbcRouteSegment::Capture(_), AwbcRouteSegment::Capture(_)) => Ordering::Equal,
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.segments.len().cmp(&right.segments.len())
}

fn verify_entry_function(
    program: &AwbcProgram,
    entry_index: usize,
    function: AwbcFunctionId,
) -> Result<(), AwbcVerifyError> {
    check_index(
        program.functions.len(),
        function.0,
        "functions",
        &format!("entry {entry_index}"),
    )?;
    if program.flow_identity(function).is_none() {
        return Err(AwbcVerifyError::InvalidInvariant {
            at: format!("entry {entry_index}"),
            message: "entry target has no exact semantic Flow binding".to_owned(),
        });
    }
    Ok(())
}

fn verify_maps_and_resources(verifier: &Verifier<'_, '_>) -> Result<(), AwbcVerifyError> {
    let program = verifier.program;
    let mut displays = BTreeSet::new();
    for (index, display) in program.display_map.iter().enumerate() {
        check_index(
            program.content_units.len(),
            display.content.0,
            "content_units",
            &format!("display map {index}"),
        )?;
        check_string(
            program,
            display.display_key,
            &format!("display map {index}"),
        )?;
        if !displays.insert(display.content) {
            return Err(AwbcVerifyError::DuplicateMapIdentity { entry: index });
        }
    }
    let mut sources = BTreeSet::new();
    for (index, source) in program.source_map.iter().enumerate() {
        check_string(program, source.source_file, &format!("source map {index}"))?;
        check_optional_string(program, source.anchor, &format!("source map {index}"))?;
        if source.start > source.end
            || source.end - source.start > verifier.budget.source_span_bytes
        {
            return Err(AwbcVerifyError::InvalidSourceSpan {
                entry: index,
                start: source.start,
                end: source.end,
            });
        }
        let identity = match source.location {
            AwbcCodeLocation::Instruction(id) => {
                check_index(
                    program.instructions.len(),
                    id.0,
                    "instructions",
                    &format!("source map {index}"),
                )?;
                (0_u8, id.0)
            }
            AwbcCodeLocation::Block(id) => {
                check_index(
                    program.blocks.len(),
                    id.0,
                    "blocks",
                    &format!("source map {index}"),
                )?;
                (1_u8, id.0)
            }
            AwbcCodeLocation::ResumePoint(id) => {
                check_index(
                    program.resume_points.len(),
                    id.0,
                    "resume_points",
                    &format!("source map {index}"),
                )?;
                (2_u8, id.0)
            }
        };
        if !sources.insert(identity) {
            return Err(AwbcVerifyError::DuplicateMapIdentity { entry: index });
        }
    }
    let mut resources = BTreeSet::new();
    for (index, resource) in program.resources.iter().enumerate() {
        let at = format!("resource {index}");
        check_string(program, resource.public_id, &at)?;
        check_string(program, resource.kind, &at)?;
        if !resources.insert(resource.public_id) {
            return Err(AwbcVerifyError::InvalidInvariant {
                at,
                message: "duplicate resource public id".to_owned(),
            });
        }
    }
    Ok(())
}

fn check_capability(
    verifier: &Verifier<'_, '_>,
    capability: AwbcStringId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    check_string(verifier.program, capability, at)?;
    if let Some(allowed) = verifier.context.allowed_capabilities {
        let name = &verifier.program.strings[capability.index()];
        if !allowed.contains(name) {
            return Err(AwbcVerifyError::CapabilityDenied {
                capability: name.clone(),
            });
        }
    }
    Ok(())
}

pub(super) fn check_index(
    len: usize,
    index: u32,
    table: &'static str,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    if index as usize >= len {
        Err(AwbcVerifyError::IndexOutOfBounds {
            table,
            index,
            at: at.to_owned(),
        })
    } else {
        Ok(())
    }
}

pub(super) fn check_optional_index(
    len: usize,
    index: Option<u32>,
    table: &'static str,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    if let Some(index) = index {
        check_index(len, index, table, at)?;
    }
    Ok(())
}

pub(super) fn checked_range(
    range: AwbcTableRange,
    len: usize,
    table: &'static str,
    at: &str,
) -> Result<std::ops::Range<usize>, AwbcVerifyError> {
    let Some(end) = range.checked_end() else {
        return Err(AwbcVerifyError::RangeOutOfBounds {
            table,
            start: range.start,
            len: range.len,
            at: at.to_owned(),
        });
    };
    if end as usize > len {
        return Err(AwbcVerifyError::RangeOutOfBounds {
            table,
            start: range.start,
            len: range.len,
            at: at.to_owned(),
        });
    }
    Ok(range.start as usize..end as usize)
}

pub(super) fn check_string(
    program: &AwbcProgram,
    id: AwbcStringId,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    check_index(program.strings.len(), id.0, "strings", at)
}

pub(super) fn check_optional_string(
    program: &AwbcProgram,
    id: Option<AwbcStringId>,
    at: &str,
) -> Result<(), AwbcVerifyError> {
    check_optional_index(program.strings.len(), id.map(|id| id.0), "strings", at)
}

pub(super) fn block_is_in_function(
    verifier: &Verifier<'_, '_>,
    function: usize,
    block: AwbcBlockId,
) -> bool {
    block.index() < verifier.block_owner.len() && verifier.block_owner[block.index()] == function
}

pub(crate) fn types_compatible(
    program: &AwbcProgram,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
) -> bool {
    types_compatible_inner(program, expected, actual, &mut BTreeSet::new())
}

fn types_compatible_inner(
    program: &AwbcProgram,
    expected: AwbcTypeId,
    actual: AwbcTypeId,
    visiting: &mut BTreeSet<(AwbcTypeId, AwbcTypeId)>,
) -> bool {
    if expected == actual {
        return true;
    }
    let Some(expected_row) = program.runtime_types.get(expected.index()) else {
        return false;
    };
    let Some(actual_row) = program.runtime_types.get(actual.index()) else {
        return false;
    };
    let expected_type = expected_row.shape();
    let actual_type = actual_row.shape();
    if matches!(expected_type, AwbcRuntimeTypeShape::Dynamic)
        || matches!(actual_type, AwbcRuntimeTypeShape::Dynamic)
    {
        return true;
    }
    if !visiting.insert((expected, actual)) {
        return false;
    }
    let compatible =
        match (expected_type, actual_type) {
            (
                AwbcRuntimeTypeShape::Function {
                    contract: expected_contract,
                    parameters: expected_parameters,
                    result: expected_result,
                },
                AwbcRuntimeTypeShape::Function {
                    contract: actual_contract,
                    parameters: actual_parameters,
                    result: actual_result,
                },
            ) => {
                expected_contract == actual_contract
                    && expected_parameters.len() == actual_parameters.len()
                    && expected_parameters.iter().zip(actual_parameters).all(
                        |(expected, actual)| {
                            types_compatible_inner(program, *actual, *expected, visiting)
                        },
                    )
                    && types_compatible_inner(program, *expected_result, *actual_result, visiting)
            }
            (
                AwbcRuntimeTypeShape::Opaque {
                    arguments: expected_arguments,
                    ..
                },
                AwbcRuntimeTypeShape::Opaque {
                    arguments: actual_arguments,
                    ..
                },
            ) => expected_row
                .try_opaque_owner(&program.strings)
                .ok()
                .flatten()
                .zip(actual_row.try_opaque_owner(&program.strings).ok().flatten())
                .is_some_and(|(expected, actual)| {
                    expected.accepts_owner(&actual)
                        && expected_arguments.len() == actual_arguments.len()
                        && expected_arguments.iter().zip(actual_arguments).all(
                            |(expected, actual)| {
                                types_compatible_inner(program, *expected, *actual, visiting)
                            },
                        )
                }),
            (AwbcRuntimeTypeShape::Choice(expected), AwbcRuntimeTypeShape::Choice(actual)) => {
                actual.iter().all(|actual| {
                    expected.iter().any(|expected| {
                        types_compatible_inner(program, *expected, *actual, visiting)
                    })
                })
            }
            (AwbcRuntimeTypeShape::Choice(expected), _) => expected
                .iter()
                .any(|expected| types_compatible_inner(program, *expected, actual, visiting)),
            (_, AwbcRuntimeTypeShape::Choice(actual)) => actual
                .iter()
                .all(|actual| types_compatible_inner(program, expected, *actual, visiting)),
            _ => false,
        };
    visiting.remove(&(expected, actual));
    compatible
}

pub(super) fn effect_set_is_subset(
    program: &AwbcProgram,
    subset: AwbcEffectSetId,
    superset: AwbcEffectSetId,
) -> bool {
    let Some(subset) = program.effect_sets.get(subset.index()) else {
        return false;
    };
    let Some(superset) = program.effect_sets.get(superset.index()) else {
        return false;
    };
    subset.effects.iter().all(|effect| {
        if superset.effects.binary_search(effect).is_ok() {
            return true;
        }
        EffectId::parse(&program.strings[effect.index()]).is_ok_and(|required| {
            // Canonical strings group the unscoped identity and all its
            // scoped grants. Any of those grants may cover the requirement.
            let first = superset.effects.partition_point(|candidate| {
                program.strings[candidate.index()].as_str() < required.path()
            });
            superset.effects[first..]
                .iter()
                .map(|candidate| program.strings[candidate.index()].as_str())
                .take_while(|candidate| {
                    *candidate == required.path()
                        || candidate
                            .strip_prefix(required.path())
                            .is_some_and(|suffix| suffix.starts_with('('))
                })
                .any(|candidate| {
                    EffectId::parse(candidate).is_ok_and(|permitted| permitted.covers(&required))
                })
        })
    })
}
