use crate::container::BundleDigest;
use arcweft_core::{awbc::schema::AwbcProgram, value::RuntimeDialogueOpaqueRole};
use arcweft_presentation::fx::FxRuntimeType;
use arcweft_view::{
    ViewValueProgramId, ViewValueProgramInventory,
    style::{
        ViewSpecifiedValue, ViewStyleDeclaration, ViewStylePatch, ViewStyleProgram, ViewStyleRule,
        ViewStyleSelector, ViewStyleSheet, ViewStyleSourceId, ViewStyleToken,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::resource_codec::budget::{SectionCodecBudget, check_budget};
use crate::resource_codec::error::SectionCodecError;
use crate::resource_codec::kind::ProductSectionCodecKind;
use crate::resource_codec::table::PublicIdTable;

use super::compat::ViewResourceCompatibility;
use super::model::{
    ViewFxArgumentSourceRef, ViewInputOptions, ViewInputResource, ViewProgramInstruction,
    ViewProgramResource, ViewStyleApplicationTarget, ViewStyleResource, ViewTextResource,
    ViewTextSourceKind, ViewThemeResource, ViewValueInputNamespace, ViewValueInputSource,
};
use super::validated::RetainedViewEvaluationSite;

mod control_flow;
use control_flow::{ScopeEvent, ScopedInstructions};
mod part;
mod style;
pub(in crate::resource_codec::view) mod style_environment;
mod text;
mod theme;
mod transcript;

pub use part::ViewExportValidationError;
pub use style_environment::{ViewStyleEnvironmentSourceError, ViewStyleEnvironmentSourceRole};

use self::transcript::{
    decode_view_section, encode_view_section, export_json_bytes, validate_canonical_view_transcript,
};

/// Decode limits for migrated View resource families.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewResourceBudget {
    pub common: SectionCodecBudget,
    pub value_programs: usize,
    pub value_program_instructions: usize,
    pub value_inputs: usize,
    pub program_instructions: usize,
    pub fx_arguments: usize,
    pub definitions: usize,
    pub definition_parameters: usize,
    pub handlers: usize,
    pub handler_captures: usize,
    pub exported_parts: usize,
    pub semantic_targets: usize,
    pub layout_bounds: usize,
    pub scroll_regions: usize,
    pub surfaces: usize,
    pub text_blocks: usize,
    pub action_buttons: usize,
    pub focus_groups: usize,
    pub focus_targets: usize,
    pub focus_edges: usize,
    pub style_rules: usize,
    pub style_tokens: usize,
    pub style_sheets: usize,
    pub style_patches: usize,
    pub style_declarations: usize,
    pub style_token_depth: usize,
    pub selector_depth: usize,
    pub part_count: usize,
    pub environment_conditions: usize,
    pub environment_wrappers: usize,
    pub environment_clauses: usize,
    pub source_map_refs: usize,
    pub text_sources: usize,
    pub input_options: usize,
    pub palette_entries: usize,
    pub transcript_bytes: usize,
}

/// Human/tool export view generated from compact bytes. This is not accepted as a
/// product resource input format.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewResourceExport<T> {
    pub schema_version: u32,
    pub codec: ProductSectionCodecKind,
    pub codec_name: String,
    pub canonical_digest: BundleDigest,
    pub resource: T,
}

impl Default for ViewResourceBudget {
    fn default() -> Self {
        Self {
            common: SectionCodecBudget {
                records: 262_144,
                items: 262_144,
                public_ids: 262_144,
                strings: 262_144,
                string_bytes: 16 * 1024 * 1024,
                references: 1_000_000,
                depth: 64,
                ..SectionCodecBudget::default()
            },
            value_programs: 65_536,
            value_program_instructions: 1_000_000,
            value_inputs: 512,
            program_instructions: 262_144,
            fx_arguments: 1_000_000,
            definitions: 65_536,
            definition_parameters: 262_144,
            handlers: 65_536,
            handler_captures: 262_144,
            exported_parts: 65_536,
            semantic_targets: 262_144,
            layout_bounds: 262_144,
            scroll_regions: 65_536,
            surfaces: 262_144,
            text_blocks: 262_144,
            action_buttons: 65_536,
            focus_groups: 65_536,
            focus_targets: 262_144,
            focus_edges: 1_000_000,
            style_rules: 262_144,
            style_tokens: 65_536,
            style_sheets: 65_536,
            style_patches: 262_144,
            style_declarations: 1_000_000,
            style_token_depth: 64,
            selector_depth: 32,
            part_count: 65_536,
            environment_conditions: 65_536,
            environment_wrappers: 262_144,
            environment_clauses: 262_144,
            source_map_refs: 262_144,
            text_sources: 262_144,
            input_options: 65_536,
            palette_entries: 4_096,
            transcript_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Exact lexical declaration used by expression and handler admission. State
/// identity belongs to the binding lifetime, rather than a parallel target map.
#[derive(Clone, Copy)]
struct ScopedViewLocalDeclaration {
    value_type: arcweft_id::RuntimeSemanticTypeId,
    retained_field: Option<arcweft_view::ViewRetainedField>,
}

impl ScopedViewLocalDeclaration {
    const fn derived(value_type: arcweft_id::RuntimeSemanticTypeId) -> Self {
        Self {
            value_type,
            retained_field: None,
        }
    }

    fn from_binding(binding: &arcweft_view::ViewBindingProgram, index: usize) -> Option<Self> {
        let output = binding.outputs.get(index)?;
        let retained_field = match &binding.lifetime {
            arcweft_view::ViewBindingLifetime::Derived => None,
            arcweft_view::ViewBindingLifetime::Retained { fields } => Some(*fields.get(index)?),
        };
        Some(Self {
            value_type: output.value_type,
            retained_field,
        })
    }
}

impl ViewProgramResource {
    fn validate_execution_inputs(
        &self,
        definition: &super::model::ViewDefinitionResource,
        inputs: &[arcweft_view::ViewExecutionInput],
        locals: &[BTreeMap<arcweft_view::ViewLocalCoordinate, ScopedViewLocalDeclaration>],
    ) -> Result<(), SectionCodecError> {
        let mut sources = BTreeSet::new();
        if inputs.iter().any(|input| {
            !sources.insert(input.source)
                || match input.source {
                    arcweft_view::ViewExecutionInputSource::Parameter(coordinate) => definition
                        .parameters
                        .get(coordinate.index())
                        .is_none_or(|parameter| {
                            usize::from(parameter.ordinal) != coordinate.index()
                                || parameter.semantic_type != input.value_type()
                        }),
                    arcweft_view::ViewExecutionInputSource::Local(coordinate) => locals
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(&coordinate))
                        .is_none_or(|local| local.value_type != input.value_type()),
                }
        }) {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_expression_program_binding",
            ));
        }
        Ok(())
    }

    fn validate_expression_program<'a>(
        &self,
        program: &'a AwbcProgram,
        definition: &super::model::ViewDefinitionResource,
        expression: &arcweft_view::ViewExpressionProgram,
        locals: &[BTreeMap<arcweft_view::ViewLocalCoordinate, ScopedViewLocalDeclaration>],
    ) -> Result<&'a arcweft_core::awbc::schema::AwbcSignature, SectionCodecError> {
        let invalid = || SectionCodecError::NonCanonicalTable("view_expression_program_binding");
        let binding = program
            .pure_program_binding(expression.program)
            .ok_or_else(invalid)?;
        let function = program
            .functions
            .get(binding.function.index())
            .ok_or_else(invalid)?;
        let signature = program
            .signatures
            .get(function.signature.index())
            .ok_or_else(invalid)?;
        self.validate_execution_inputs(definition, &expression.inputs, locals)?;
        if function
            .type_context
            .and_then(|context| program.runtime_types.get(context.owner_type().index()))
            .map(|ty| ty.semantic_identity())
            != binding.function_type
            || binding.result_type != expression.result_type
            || signature
                .result
                .and_then(|ty| program.runtime_types.get(ty.index()))
                .map(|ty| ty.semantic_identity())
                != Some(expression.result_type)
            || binding.input_types.len() != expression.inputs.len()
            || signature.params.len() != expression.inputs.len()
            || expression
                .inputs
                .iter()
                .zip(&binding.input_types)
                .zip(&signature.params)
                .any(|((input, ty), signature_type)| {
                    *ty != input.value_type()
                        || program
                            .runtime_types
                            .get(signature_type.index())
                            .is_none_or(|ty| ty.semantic_identity() != input.value_type())
                })
            || !program
                .effect_sets
                .get(signature.effects.index())
                .is_some_and(|effects| effects.effects.is_empty())
        {
            return Err(invalid());
        }
        Ok(signature)
    }

    pub fn encode_canonical_section(&self) -> Result<Vec<u8>, SectionCodecError> {
        self.encode_canonical_section_with_budget(&ViewResourceBudget::default())
    }

    pub(in crate::resource_codec::view) fn encode_canonical_section_with_budget(
        &self,
        budget: &ViewResourceBudget,
    ) -> Result<Vec<u8>, SectionCodecError> {
        let mut section = self.clone();
        section.canonicalize();
        section.validate(budget)?;
        encode_view_section(
            ProductSectionCodecKind::ViewProgram,
            "view_program",
            &section,
            section.public_ids(),
            section.record_count(),
            budget,
        )
    }

    pub fn decode_canonical_section(bytes: &[u8]) -> Result<Self, SectionCodecError> {
        Self::decode_canonical_section_with_budget(bytes, ViewResourceBudget::default())
    }

    pub fn decode_canonical_section_with_budget(
        bytes: &[u8],
        budget: ViewResourceBudget,
    ) -> Result<Self, SectionCodecError> {
        let (mut section, transcript): (Self, _) = decode_view_section(
            bytes,
            ProductSectionCodecKind::ViewProgram,
            "view_program",
            &budget,
            Self::public_ids,
            Self::record_count,
        )?;
        section.canonicalize();
        section.validate(&budget)?;
        validate_canonical_view_transcript(&transcript, &section)?;
        Ok(section)
    }

    pub fn canonical_digest(&self) -> Result<BundleDigest, SectionCodecError> {
        self.encode_canonical_section()
            .map(|bytes| BundleDigest::of(&bytes))
    }

    pub fn export_json_bytes(&self) -> Result<Vec<u8>, SectionCodecError> {
        let mut section = self.clone();
        section.canonicalize();
        let digest = section.canonical_digest()?;
        export_json_bytes(ProductSectionCodecKind::ViewProgram, &section, digest)
    }

    pub fn compatibility_with(&self, next: &Self) -> ViewResourceCompatibility {
        if self == next {
            return ViewResourceCompatibility::ContentOnly;
        }
        if self.adapter_requirements != next.adapter_requirements {
            return ViewResourceCompatibility::RestartRequired;
        }
        if self.definitions != next.definitions || self.handlers != next.handlers {
            return ViewResourceCompatibility::CodeGenerational;
        }
        ViewResourceCompatibility::ContentOnly
    }

    /// Joins every View default and handler to its exact verified AWBC pure-program
    /// binding. The View wire keeps only the stable program identity; helper
    /// indices remain derived execution data. Product bytecode body integrity
    /// is owned once by the canonical bundle content root/signature, while this
    /// join proves the local typed ABI and opaque result owner.
    pub fn validate_awbc_programs(
        &self,
        program: &AwbcProgram,
        text: Option<&ViewTextResource>,
    ) -> Result<(), SectionCodecError> {
        let definitions = self.validate_application_bindings()?;
        self.validate_handlers()?;
        for intrinsic in &program.intrinsics {
            let arcweft_core::value::RuntimeCallTarget::PresentationView(call) =
                &intrinsic.identity
            else {
                continue;
            };
            let definition = definitions.get(call.view().as_str()).ok_or(
                SectionCodecError::NonCanonicalTable("view_construction_owner"),
            )?;
            if definition.construction_identity != Some(call.definition())
                || definition.parameters.len() != call.parameters() as usize
            {
                return Err(SectionCodecError::NonCanonicalTable(
                    "view_construction_abi",
                ));
            }
        }
        let bindings = program
            .pure_programs
            .iter()
            .map(|binding| (binding.program, binding))
            .collect::<BTreeMap<_, _>>();
        if bindings.len() != program.pure_programs.len() {
            return Err(SectionCodecError::NonCanonicalTable("awbc_pure_programs"));
        }
        let runtime_types = program
            .runtime_types
            .iter()
            .map(|ty| (ty.semantic_identity(), ty))
            .collect::<BTreeMap<_, _>>();
        if runtime_types.len() != program.runtime_types.len() {
            return Err(SectionCodecError::NonCanonicalTable(
                "awbc_runtime_type_semantic_identity",
            ));
        }
        for definition in &self.definitions {
            if let Some(contract) = definition.parameter_contract {
                let contract = program.semantic_type_id(contract).ok_or(
                    SectionCodecError::NonCanonicalTable("view_parameter_contract"),
                )?;
                let arcweft_core::awbc::schema::AwbcRuntimeTypeShape::Function {
                    contract: signature,
                    parameters,
                    ..
                } = program.runtime_types[contract.index()].shape()
                else {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_parameter_contract",
                    ));
                };
                if signature.binder().is_empty()
                    || !program.parameter_contract_accepts_types(contract, [])
                    || parameters.len() != definition.parameters.len()
                    || parameters
                        .iter()
                        .zip(&definition.parameters)
                        .any(|(ty, parameter)| {
                            program
                                .runtime_types
                                .get(ty.index())
                                .is_none_or(|ty| ty.semantic_identity() != parameter.semantic_type)
                        })
                {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_parameter_contract",
                    ));
                }
            }
            for parameter in &definition.parameters {
                let runtime_type = runtime_types.get(&parameter.semantic_type).ok_or(
                    SectionCodecError::NonCanonicalTable("view_parameter_runtime_type"),
                )?;
                if parameter.role == super::model::ViewParameterRole::Dialogue {
                    let accepted = parameter.semantic_type
                        == RuntimeDialogueOpaqueRole::View.semantic_identity()
                        && runtime_type
                            .try_opaque_owner(&program.strings)
                            .ok()
                            .flatten()
                            .is_some_and(|owner| {
                                RuntimeDialogueOpaqueRole::View.accepts_exact_owner(&owner)
                            });
                    if !accepted {
                        return Err(SectionCodecError::NonCanonicalTable(
                            "view_dialogue_parameter_owner",
                        ));
                    }
                }
            }
        }
        for definition in &self.definitions {
            for parameter in &definition.parameters {
                let Some(default) = &parameter.default_program else {
                    continue;
                };
                let signature =
                    self.validate_expression_program(program, definition, default, &[])?;
                let binding = bindings[&default.program];
                if default.inputs.iter().any(|input| {
                    input
                        .parameter()
                        .is_none_or(|input| input.index() >= usize::from(parameter.ordinal))
                }) || !match definition.parameter_contract {
                    Some(contract) => {
                        let source_contract = binding
                            .function_type
                            .map(|identity| {
                                program.semantic_type_id(identity).ok_or(
                                    SectionCodecError::NonCanonicalTable(
                                        "view_default_program_context",
                                    ),
                                )
                            })
                            .transpose()?;
                        program.semantic_type_id(contract).is_some_and(|contract| {
                            signature.result.is_some_and(|result| {
                                program.parameter_contract_accepts_default(
                                    contract,
                                    usize::from(parameter.ordinal),
                                    source_contract,
                                    result,
                                )
                            })
                        })
                    }
                    None => program.types_compatible(
                        program
                            .runtime_types
                            .iter()
                            .position(|ty| ty.semantic_identity() == parameter.semantic_type)
                            .and_then(|index| u32::try_from(index).ok())
                            .map(arcweft_core::awbc::schema::AwbcTypeId)
                            .ok_or(SectionCodecError::NonCanonicalTable(
                                "view_default_parameter_type",
                            ))?,
                        signature
                            .result
                            .ok_or(SectionCodecError::NonCanonicalTable(
                                "view_default_result_type",
                            ))?,
                    ),
                } {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_default_program_signature",
                    ));
                }
            }
        }
        let mut referenced_text = BTreeSet::new();
        for definition in &self.definitions {
            let mut locals = vec![BTreeMap::new()];
            let mut declared = BTreeSet::new();
            let buttons = self
                .action_buttons
                .iter()
                .filter(|button| button.view.as_deref() == Some(definition.public_id.as_str()))
                .map(|button| (button.public_id.as_str(), button))
                .collect::<BTreeMap<_, _>>();
            let mut visited_buttons = BTreeSet::new();
            for event in ScopedInstructions::new(&self.instructions, definition.body)? {
                let instruction = match event? {
                    ScopeEvent::Enter { outputs } => {
                        locals.push(
                            outputs
                                .iter()
                                .map(|output| {
                                    (
                                        output.coordinate,
                                        ScopedViewLocalDeclaration::derived(output.value_type),
                                    )
                                })
                                .collect(),
                        );
                        continue;
                    }
                    ScopeEvent::Exit => {
                        locals.pop();
                        continue;
                    }
                    ScopeEvent::Program(expression) => {
                        self.validate_expression_program(program, definition, expression, &locals)?;
                        continue;
                    }
                    ScopeEvent::Instruction { instruction, .. } => instruction,
                };
                let mut sources = Vec::new();
                match instruction {
                    ViewProgramInstruction::BeginScope => locals.push(BTreeMap::new()),
                    ViewProgramInstruction::EndScope => {
                        if locals.len() <= 1 {
                            return Err(SectionCodecError::NonCanonicalTable("view_local_scope"));
                        }
                        locals.pop();
                    }
                    ViewProgramInstruction::CallView {
                        view, arguments, ..
                    } => {
                        let target = definitions
                            .get(view.as_str())
                            .ok_or(SectionCodecError::NonCanonicalTable("view_call_definition"))?;
                        let mut result_types = Vec::new();
                        for argument in arguments {
                            let signature = self.validate_expression_program(
                                program,
                                definition,
                                &argument.value,
                                &locals,
                            )?;
                            let result =
                                signature
                                    .result
                                    .ok_or(SectionCodecError::NonCanonicalTable(
                                        "view_call_argument_type",
                                    ))?;
                            result_types.push((usize::from(argument.ordinal), result));
                        }
                        if let Some(contract) = target.parameter_contract {
                            if !program.semantic_type_id(contract).is_some_and(|contract| {
                                program.parameter_contract_accepts_types(contract, result_types)
                            }) {
                                return Err(SectionCodecError::NonCanonicalTable(
                                    "view_call_argument_contract",
                                ));
                            }
                        }
                    }
                    ViewProgramInstruction::Match {
                        program: selection, ..
                    } => {
                        use arcweft_core::awbc::schema::{
                            AwbcRuntimeTypeShape as Shape, AwbcUnsignedIntKind,
                        };
                        let invalid = || SectionCodecError::NonCanonicalTable("view_match_outputs");
                        let signature = self.validate_expression_program(
                            program,
                            definition,
                            &selection.execution,
                            &locals,
                        )?;
                        let Some(Shape::Tuple(result)) = signature
                            .result
                            .and_then(|ty| program.runtime_types.get(ty.index()))
                            .map(|ty| ty.shape())
                        else {
                            return Err(invalid());
                        };
                        let [tag, payload] = result.as_slice() else {
                            return Err(invalid());
                        };
                        if !matches!(
                            program.runtime_types.get(tag.index()).map(|ty| ty.shape()),
                            Some(Shape::UInt(AwbcUnsignedIntKind::U32))
                        ) {
                            return Err(invalid());
                        }
                        let alternatives = match program
                            .runtime_types
                            .get(payload.index())
                            .map(|ty| ty.shape())
                        {
                            Some(Shape::Choice(alternatives)) => alternatives.as_slice(),
                            _ => std::slice::from_ref(payload),
                        };
                        let mut payloads = BTreeSet::new();
                        for ty in alternatives {
                            let outputs =
                                match program.runtime_types.get(ty.index()).map(|ty| ty.shape()) {
                                    Some(Shape::Unit) => &[][..],
                                    Some(Shape::Tuple(types)) if !types.is_empty() => {
                                        types.as_slice()
                                    }
                                    Some(Shape::Never) if selection.arms.is_empty() => continue,
                                    _ => return Err(invalid()),
                                };
                            payloads.insert(
                                outputs
                                    .iter()
                                    .map(|ty| {
                                        program
                                            .runtime_types
                                            .get(ty.index())
                                            .map(|ty| ty.semantic_identity())
                                            .ok_or_else(invalid)
                                    })
                                    .collect::<Result<Vec<_>, _>>()?,
                            );
                        }
                        let mut ordinal = 0usize;
                        let mut used_payloads = BTreeSet::new();
                        for arm in &selection.arms {
                            let types = arm
                                .outputs
                                .iter()
                                .map(|output| output.value_type)
                                .collect::<Vec<_>>();
                            if !payloads.contains(&types) {
                                return Err(invalid());
                            }
                            used_payloads.insert(types);
                            for output in &arm.outputs {
                                if output.coordinate.program != selection.execution.program
                                    || usize::from(output.coordinate.output) != ordinal
                                    || !declared.insert(output.coordinate)
                                {
                                    return Err(invalid());
                                }
                                ordinal += 1;
                            }
                        }
                        if used_payloads != payloads {
                            return Err(invalid());
                        }
                    }
                    ViewProgramInstruction::Branch { condition, .. } => {
                        let signature = self
                            .validate_expression_program(program, definition, condition, &locals)?;
                        if !signature
                            .result
                            .and_then(|ty| program.runtime_types.get(ty.index()))
                            .is_some_and(|ty| {
                                matches!(
                                    ty.shape(),
                                    arcweft_core::awbc::schema::AwbcRuntimeTypeShape::Bool
                                )
                            })
                        {
                            return Err(SectionCodecError::NonCanonicalTable(
                                "view_branch_condition_result",
                            ));
                        }
                    }
                    ViewProgramInstruction::RepeatKeyed {
                        program: repeat, ..
                    } => {
                        let signature = self.validate_expression_program(
                            program,
                            definition,
                            &repeat.source.execution,
                            &locals,
                        )?;
                        let shape = signature
                            .result
                            .and_then(|ty| program.runtime_types.get(ty.index()))
                            .map(|ty| ty.shape())
                            .ok_or(SectionCodecError::NonCanonicalTable("view_repeat_result"))?;
                        let arcweft_core::awbc::schema::AwbcRuntimeTypeShape::Sequence {
                            kind: arcweft_core::plan::RuntimePlanSequenceKind::Vec,
                            item,
                        } = shape
                        else {
                            return Err(SectionCodecError::NonCanonicalTable("view_repeat_result"));
                        };
                        let item = program
                            .runtime_types
                            .get(item.index())
                            .ok_or(SectionCodecError::NonCanonicalTable("view_repeat_result"))?;
                        self.validate_owned_outputs(
                            program,
                            &repeat.source,
                            item.shape(),
                            &mut declared,
                        )?;
                    }
                    ViewProgramInstruction::BindLocal {
                        program: binding, ..
                    } => {
                        let signature = self.validate_expression_program(
                            program,
                            definition,
                            &binding.execution,
                            &locals,
                        )?;
                        let shape = signature
                            .result
                            .and_then(|ty| program.runtime_types.get(ty.index()))
                            .map(|ty| ty.shape())
                            .ok_or(SectionCodecError::NonCanonicalTable("view_binding_result"))?;
                        self.validate_owned_outputs(program, binding, shape, &mut declared)?;
                        for (index, output) in binding.outputs.iter().enumerate() {
                            locals.last_mut().expect("root scope remains").insert(
                                output.coordinate,
                                ScopedViewLocalDeclaration::from_binding(binding, index).ok_or(
                                    SectionCodecError::NonCanonicalTable(
                                        "view_binding_state_output",
                                    ),
                                )?,
                            );
                        }
                    }
                    ViewProgramInstruction::BindTextInput { value, text, .. } => {
                        self.validate_execution_inputs(
                            definition,
                            std::slice::from_ref(value),
                            &locals,
                        )?;
                        let arcweft_view::ViewExecutionInputSource::Local(coordinate) =
                            value.source
                        else {
                            return Err(SectionCodecError::NonCanonicalTable(
                                "view_text_input_state",
                            ));
                        };
                        if locals
                            .iter()
                            .rev()
                            .find_map(|scope| scope.get(&coordinate))
                            .is_none_or(|local| {
                                local.retained_field.is_none_or(|field| {
                                    field.access != arcweft_view::ViewStateFieldAccess::ReadWrite
                                })
                            })
                            || !program.runtime_types.iter().any(|ty| {
                                ty.semantic_identity() == value.value_type()
                                    && matches!(
                                        ty.shape(),
                                        arcweft_core::awbc::schema::AwbcRuntimeTypeShape::String
                                    )
                            })
                        {
                            return Err(SectionCodecError::NonCanonicalTable(
                                "view_text_input_state",
                            ));
                        }
                        for argument in text {
                            let signature = self.validate_expression_program(
                                program,
                                definition,
                                argument.program(),
                                &locals,
                            )?;
                            if !signature
                                .result
                                .and_then(|ty| program.runtime_types.get(ty.index()))
                                .is_some_and(|ty| {
                                    matches!(
                                        ty.shape(),
                                        arcweft_core::awbc::schema::AwbcRuntimeTypeShape::String
                                    )
                                })
                            {
                                return Err(SectionCodecError::NonCanonicalTable(
                                    "view_text_input_text",
                                ));
                            }
                        }
                    }
                    ViewProgramInstruction::EmitText { text_source, .. } if text.is_some() => {
                        sources.push(text_source.as_str())
                    }
                    ViewProgramInstruction::OpenElement {
                        element,
                        target: Some(target),
                        ..
                    } if element.is_action_control() => {
                        if let Some(button) = buttons.get(target.as_str()) {
                            if !visited_buttons.insert(target.as_str()) {
                                return Err(SectionCodecError::NonCanonicalTable(
                                    "view_control_element_owner",
                                ));
                            }
                            if let Some(expression) =
                                button.enabled_value().and_then(|value| value.program())
                            {
                                let signature = self.validate_expression_program(
                                    program, definition, expression, &locals,
                                )?;
                                if !signature
                                    .result
                                    .and_then(|ty| program.runtime_types.get(ty.index()))
                                    .is_some_and(|ty| {
                                        matches!(
                                            ty.shape(),
                                            arcweft_core::awbc::schema::AwbcRuntimeTypeShape::Bool
                                        )
                                    })
                                {
                                    return Err(SectionCodecError::NonCanonicalTable(
                                        "view_control_enabled_result",
                                    ));
                                }
                            }
                            button.validate_inputs()?;
                            sources.push(
                                button
                                    .label_source()
                                    .expect("validated control label input"),
                            );
                        }
                    }
                    _ => {}
                }
                for source in sources {
                    let source = text
                        .and_then(|text| {
                            text.sources
                                .iter()
                                .find(|candidate| candidate.public_id == source)
                        })
                        .ok_or(SectionCodecError::NonCanonicalTable(
                            "view_expression_text_source",
                        ))?;
                    if let ViewTextSourceKind::Program {
                        program: expression,
                    } = &source.kind
                    {
                        let signature = self.validate_expression_program(
                            program, definition, expression, &locals,
                        )?;
                        if !signature
                            .result
                            .and_then(|ty| program.runtime_types.get(ty.index()))
                            .is_some_and(|ty| {
                                matches!(
                                    ty.shape(),
                                    arcweft_core::awbc::schema::AwbcRuntimeTypeShape::String
                                )
                            })
                        {
                            return Err(SectionCodecError::NonCanonicalTable(
                                "view_expression_text_result",
                            ));
                        }
                        referenced_text.insert(source.public_id.as_str());
                    }
                }
            }
            if locals.len() != 1 {
                return Err(SectionCodecError::NonCanonicalTable("view_local_scope"));
            }
            if visited_buttons.len() != buttons.len() {
                return Err(SectionCodecError::NonCanonicalTable(
                    "view_control_element_owner",
                ));
            }
        }
        if self.action_buttons.iter().any(|button| {
            button
                .enabled_value()
                .and_then(|value| value.program())
                .is_some()
                && !self
                    .definitions
                    .iter()
                    .any(|definition| button.view.as_deref() == Some(definition.public_id.as_str()))
        }) {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_dynamic_control_owner",
            ));
        }
        if text.is_some_and(|text| {
            text.sources.iter().any(|source| {
                matches!(source.kind, ViewTextSourceKind::Program { .. })
                    && !referenced_text.contains(source.public_id.as_str())
            })
        }) {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_expression_text_owner",
            ));
        }
        for handler in &self.handlers {
            if !handler.result.writes_are_canonical(&handler.captures) {
                return Err(SectionCodecError::NonCanonicalTable(
                    "view_handler_state_writes",
                ));
            }
            let binding =
                bindings
                    .get(&handler.program)
                    .ok_or(SectionCodecError::NonCanonicalTable(
                        "view_handler_pure_program_binding",
                    ))?;
            let function = program.functions.get(binding.function.index()).ok_or(
                SectionCodecError::NonCanonicalTable("view_handler_pure_program_function"),
            )?;
            let signature = program.signatures.get(function.signature.index()).ok_or(
                SectionCodecError::NonCanonicalTable("view_handler_pure_program_signature"),
            )?;
            let signature_inputs = signature
                .params
                .iter()
                .map(|ty| {
                    program
                        .runtime_types
                        .get(ty.index())
                        .map(|row| row.semantic_identity())
                })
                .collect::<Option<Vec<_>>>();
            let signature_result = signature
                .result
                .and_then(|ty| program.runtime_types.get(ty.index()))
                .map(|row| row.semantic_identity());
            let closed_effects = program
                .effect_sets
                .get(signature.effects.index())
                .is_some_and(|effects| effects.effects.is_empty());
            if binding.input_types.len() != handler.captures.len()
                || binding
                    .input_types
                    .iter()
                    .zip(&handler.captures)
                    .any(|(expected, capture)| *expected != capture.value_type())
                || binding.result_type != handler.result.value_type()
                || signature_inputs.as_deref() != Some(binding.input_types.as_slice())
                || signature_result != Some(binding.result_type)
                || !closed_effects
            {
                return Err(SectionCodecError::NonCanonicalTable(
                    "view_handler_pure_program_signature",
                ));
            }
            let result_type = runtime_types.get(&binding.result_type).ok_or(
                SectionCodecError::NonCanonicalTable("view_handler_result_type"),
            )?;
            let accepted_result = match handler.result.role() {
                arcweft_view::ViewHandlerResultRole::DialogueAction => result_type
                    .try_opaque_owner(&program.strings)
                    .ok()
                    .flatten()
                    .is_some_and(|owner| {
                        RuntimeDialogueOpaqueRole::Action.accepts_exact_owner(&owner)
                    }),
                arcweft_view::ViewHandlerResultRole::StateTransition { value, writes } => {
                    let arcweft_core::awbc::schema::AwbcRuntimeTypeShape::Tuple(fields) =
                        result_type.shape()
                    else {
                        return Err(SectionCodecError::NonCanonicalTable(
                            "view_handler_transition_result",
                        ));
                    };
                    fields.len() == writes.len() + 1
                        && fields
                            .first()
                            .and_then(|ty| program.runtime_types.get(ty.index()))
                            .is_some_and(|ty| match value {
                                arcweft_view::ViewHandlerTransitionValueRole::Action {
                                    payload_type,
                                } => {
                                    ty.semantic_identity() == *payload_type
                                        && arcweft_core::program_types::RuntimeProgramTypes::Awbc(
                                            program,
                                        )
                                        .action_declaration(*payload_type)
                                        .is_ok()
                                }
                                arcweft_view::ViewHandlerTransitionValueRole::Unit => matches!(
                                    ty.shape(),
                                    arcweft_core::awbc::schema::AwbcRuntimeTypeShape::Unit
                                ),
                                arcweft_view::ViewHandlerTransitionValueRole::DialogueAction => ty
                                    .try_opaque_owner(&program.strings)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|owner| {
                                        RuntimeDialogueOpaqueRole::Action
                                            .accepts_exact_owner(&owner)
                                    }),
                            })
                        && writes.iter().zip(fields.iter().skip(1)).all(|(write, ty)| {
                            handler
                                .captures
                                .get(write.input())
                                .zip(program.runtime_types.get(ty.index()))
                                .is_some_and(|(capture, ty)| {
                                    capture.value_type() == ty.semantic_identity()
                                })
                        })
                }
            };
            if !accepted_result {
                return Err(SectionCodecError::NonCanonicalTable(
                    "view_handler_result_owner",
                ));
            }
        }
        Ok(())
    }

    /// Canonical public-ID table used when independently lowered View programs
    /// are composed and their source references are rebased.
    pub fn public_id_table(&self) -> Result<PublicIdTable, SectionCodecError> {
        PublicIdTable::new(self.public_ids())
    }

    pub(in crate::resource_codec::view) fn canonicalize(&mut self) {
        self.canonicalize_source_table();
        self.value_programs
            .sort_by_key(arcweft_view::ViewValueProgram::id);
        self.value_inputs
            .sort_by_key(|input| (input.namespace, input.slot));
        self.definitions
            .sort_by(|left, right| left.public_id.cmp(&right.public_id));
        for instruction in &mut self.instructions {
            match instruction {
                ViewProgramInstruction::ApplyFx { arguments, .. } => {
                    arguments.sort_by_key(|argument| argument.parameter);
                }
                _ => {}
            }
        }
        self.handlers.sort_by_key(|handler| handler.program);
        self.exported_parts.sort_by(|left, right| {
            left.target
                .view
                .cmp(&right.target.view)
                .then(left.public_name.cmp(&right.public_name))
                .then(left.target.part.cmp(&right.target.part))
        });
        self.semantic_targets
            .sort_by(|left, right| left.public_id.cmp(&right.public_id));
        self.layout_bounds.sort_by(|left, right| {
            left.public_id
                .cmp(&right.public_id)
                .then(left.kind.cmp(&right.kind))
        });
        self.action_buttons
            .sort_by(|left, right| left.public_id.cmp(&right.public_id));
        self.text_blocks
            .sort_by(|left, right| left.public_id.cmp(&right.public_id));
        self.focus_groups
            .sort_by(|left, right| left.public_id.cmp(&right.public_id));
        self.focus_navigation
            .sort_by(|left, right| left.public_id.cmp(&right.public_id));
    }

    fn validate(&self, budget: &ViewResourceBudget) -> Result<(), SectionCodecError> {
        self.validate_budgets(budget)?;
        self.validate_identity_contracts()?;
        self.validate_value_programs()?;
        self.validate_definitions(budget)?;
        self.validate_exported_parts()?;
        self.validate_control_flow_spans(budget)?;
        self.retained_evaluation_sites()?;
        self.validate_unique_ids()?;
        self.validate_handlers()?;
        self.validate_layout_bounds()?;
        self.validate_text_blocks()?;
        self.validate_focus_targets()?;
        self.validate_application_bindings()?;
        self.validate_source_refs()
    }

    pub(super) fn retained_evaluation_sites(
        &self,
    ) -> Result<
        BTreeMap<arcweft_view::ViewEvaluationSiteId, RetainedViewEvaluationSite>,
        SectionCodecError,
    > {
        let invalid = || SectionCodecError::NonCanonicalTable("view_evaluation_sites");
        let program_end = u32::try_from(self.instructions.len()).map_err(|_| invalid())?;
        let mut sites = BTreeMap::new();
        let mut repeats = Vec::<(u32, arcweft_view::ViewEvaluationSiteId)>::new();
        for (ordinal, instruction) in self.instructions.iter().enumerate() {
            let Some(site) = instruction.retained_evaluation_site() else {
                continue;
            };
            let ordinal = u32::try_from(ordinal).map_err(|_| invalid())?;
            while repeats.last().is_some_and(|(end, _)| ordinal >= *end) {
                repeats.pop();
            }
            let enclosing_repeat = repeats.last().map(|(_, site)| *site);
            let evidence = RetainedViewEvaluationSite {
                instruction: ordinal,
                enclosing_repeat,
            };
            if *site.as_bytes() == [0; 32] || sites.insert(site, evidence).is_some() {
                return Err(invalid());
            }
            if let ViewProgramInstruction::RepeatKeyed { program, .. } = instruction {
                let parent_end = repeats.last().map_or(program_end, |(end, _)| *end);
                let range = program
                    .body_range(ordinal, parent_end)
                    .ok_or_else(invalid)?;
                repeats.push((range.end, site));
            }
        }
        Ok(sites)
    }

    fn validate_identity_contracts(&self) -> Result<(), SectionCodecError> {
        if !valid_resource_identity(self.program_id.as_str())
            || self
                .definitions
                .iter()
                .any(|definition| !valid_resource_identity(definition.public_id.as_str()))
        {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_program_identities",
            ));
        }
        Ok(())
    }

    fn validate_budgets(&self, budget: &ViewResourceBudget) -> Result<(), SectionCodecError> {
        self.validate_execution_budgets(budget)?;
        self.validate_metadata_budgets(budget)
    }

    fn validate_execution_budgets(
        &self,
        budget: &ViewResourceBudget,
    ) -> Result<(), SectionCodecError> {
        check_budget(
            self.value_programs.len(),
            budget.value_programs,
            "view_value_programs",
        )?;
        check_budget(
            self.value_inputs.len(),
            budget.value_inputs,
            "view_value_inputs",
        )?;
        check_budget(
            self.value_programs
                .iter()
                .map(|program| program.program().instructions().len())
                .sum::<usize>(),
            budget.value_program_instructions,
            "view_value_program_instructions",
        )?;
        check_budget(
            self.instructions.len(),
            budget.program_instructions,
            "view_program_instructions",
        )?;
        let mut cases = 0usize;
        let mut outputs = 0usize;
        for selection in self
            .instructions
            .iter()
            .filter_map(|instruction| match instruction {
                ViewProgramInstruction::Match { program, .. } => Some(program),
                _ => None,
            })
        {
            cases = cases.saturating_add(selection.arms.len());
            outputs = selection.arms.iter().fold(outputs, |total, arm| {
                total.saturating_add(arm.outputs.len())
            });
        }
        check_budget(cases, budget.common.items, "view_match_cases")?;
        check_budget(outputs, budget.common.items, "view_match_outputs")?;
        check_budget(
            self.instructions
                .iter()
                .map(|instruction| match instruction {
                    ViewProgramInstruction::ApplyFx { arguments, .. } => arguments.len(),
                    _ => 0,
                })
                .sum::<usize>(),
            budget.fx_arguments,
            "view_fx_arguments",
        )?;
        check_budget(
            self.definitions.len(),
            budget.definitions,
            "view_definitions",
        )?;
        check_budget(
            self.definitions
                .iter()
                .map(|definition| definition.parameters.len())
                .sum::<usize>(),
            budget.definition_parameters,
            "view_definition_parameters",
        )?;
        Ok(())
    }

    fn validate_metadata_budgets(
        &self,
        budget: &ViewResourceBudget,
    ) -> Result<(), SectionCodecError> {
        check_budget(
            self.task_plan_bindings.rows().len(),
            budget.common.items,
            "view_task_plan_bindings",
        )?;
        check_budget(self.handlers.len(), budget.handlers, "view_handlers")?;
        check_budget(
            self.handlers
                .iter()
                .map(|handler| handler.captures.len())
                .sum::<usize>(),
            budget.handler_captures,
            "view_handler_captures",
        )?;
        check_budget(
            self.exported_parts.len(),
            budget.exported_parts,
            "view_exported_parts",
        )?;
        check_budget(
            self.semantic_targets.len(),
            budget.semantic_targets,
            "view_semantic_targets",
        )?;
        check_budget(
            self.layout_bounds.len(),
            budget.layout_bounds,
            "view_layout_bounds",
        )?;
        check_budget(
            self.action_buttons.len(),
            budget.action_buttons,
            "view_action_buttons",
        )?;
        check_budget(
            self.instructions
                .iter()
                .filter(|instruction| {
                    matches!(instruction, ViewProgramInstruction::OpenScroll { .. })
                })
                .count(),
            budget.scroll_regions,
            "view_scroll_regions",
        )?;
        check_budget(
            self.text_blocks.len(),
            budget.text_blocks,
            "view_text_blocks",
        )?;
        check_budget(self.surface_count(), budget.surfaces, "view_surfaces")?;
        check_budget(
            self.focus_groups.len(),
            budget.focus_groups,
            "view_focus_groups",
        )?;
        check_budget(
            self.focus_navigation.len(),
            budget.focus_targets,
            "view_focus_navigation",
        )?;
        check_budget(
            self.focus_navigation
                .iter()
                .map(|target| target.edges.len())
                .sum::<usize>(),
            budget.focus_edges,
            "view_focus_edges",
        )?;
        check_budget(
            self.source_ranges().count(),
            budget.source_map_refs,
            "view_program_source_ranges",
        )?;
        Ok(())
    }

    fn validate_owned_outputs(
        &self,
        program: &arcweft_core::awbc::schema::AwbcProgram,
        binding: &arcweft_view::ViewBindingProgram,
        shape: &arcweft_core::awbc::schema::AwbcRuntimeTypeShape,
        declared: &mut BTreeSet<arcweft_view::ViewLocalCoordinate>,
    ) -> Result<(), SectionCodecError> {
        use arcweft_core::awbc::schema::AwbcRuntimeTypeShape;
        let types: &[arcweft_core::awbc::schema::AwbcTypeId] = match shape {
            AwbcRuntimeTypeShape::Unit if binding.outputs.is_empty() => &[],
            AwbcRuntimeTypeShape::Tuple(types)
                if types.len() == binding.outputs.len() && !types.is_empty() =>
            {
                types
            }
            _ => return Err(SectionCodecError::NonCanonicalTable("view_binding_result")),
        };
        if !binding.outputs_are_canonical() {
            return Err(SectionCodecError::NonCanonicalTable("view_binding_outputs"));
        }
        for (output, ty) in binding.outputs.iter().zip(types) {
            if !declared.insert(output.coordinate)
                || program
                    .runtime_types
                    .get(ty.index())
                    .is_none_or(|ty| ty.semantic_identity() != output.value_type)
            {
                return Err(SectionCodecError::NonCanonicalTable("view_binding_outputs"));
            }
        }
        Ok(())
    }
    fn validate_value_programs(&self) -> Result<(), SectionCodecError> {
        let inventory = ViewValueProgramInventory::from_programs(self.value_programs.clone())
            .map_err(|_| SectionCodecError::NonCanonicalTable("view_value_program_inventory"))?;
        self.validate_value_inputs(&inventory)?;
        for instruction in &self.instructions {
            match instruction {
                ViewProgramInstruction::ApplyFx {
                    arguments,
                    key_program,
                    ..
                } => {
                    validate_optional_program(&inventory, *key_program, Some(FxRuntimeType::I32))?;
                    for argument in arguments {
                        if let ViewFxArgumentSourceRef::Reactive(value_program) = argument.source {
                            validate_program(&inventory, value_program, None)?;
                        }
                    }
                }
                ViewProgramInstruction::OpenElement {
                    element: super::model::ViewElementKind::Scroll,
                    ..
                } => {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_scroll_instruction",
                    ));
                }
                ViewProgramInstruction::OpenElement { .. }
                | ViewProgramInstruction::OpenScroll { .. }
                | ViewProgramInstruction::CloseElement
                | ViewProgramInstruction::BeginScope
                | ViewProgramInstruction::EndScope
                | ViewProgramInstruction::CallView { .. }
                | ViewProgramInstruction::Branch { .. }
                | ViewProgramInstruction::RepeatKeyed { .. }
                | ViewProgramInstruction::Match { .. }
                | ViewProgramInstruction::BindLocal { .. }
                | ViewProgramInstruction::BindTextInput { .. }
                | ViewProgramInstruction::EmitText { .. }
                | ViewProgramInstruction::EmitImage { .. }
                | ViewProgramInstruction::EmitCustom { .. }
                | ViewProgramInstruction::BindHandler { .. }
                | ViewProgramInstruction::AttachSemantic { .. } => {}
            }
        }
        Ok(())
    }

    fn validate_value_inputs(
        &self,
        inventory: &ViewValueProgramInventory,
    ) -> Result<(), SectionCodecError> {
        let mut parameters = BTreeSet::new();
        let mut state = BTreeSet::new();
        for input in &self.value_inputs {
            let (types, slots) = match input.namespace {
                ViewValueInputNamespace::Parameter => {
                    (inventory.parameter_types(), &mut parameters)
                }
                ViewValueInputNamespace::State => (inventory.state_types(), &mut state),
            };
            let source_matches_namespace = matches!(
                (input.namespace, &input.source),
                (
                    ViewValueInputNamespace::Parameter,
                    ViewValueInputSource::DefinitionParameter { .. }
                ) | (
                    ViewValueInputNamespace::State,
                    ViewValueInputSource::Projection { .. }
                        | ViewValueInputSource::LifetimeProjection { .. }
                )
            );
            let source_matches_definition = match &input.source {
                ViewValueInputSource::DefinitionParameter { view, parameter } => self
                    .definitions
                    .iter()
                    .find(|definition| &definition.public_id == view)
                    .and_then(|definition| definition.parameters.get(parameter.index()))
                    .is_some_and(|parameter| {
                        parameter.value_type == Some(input.value_type)
                            && parameter.value_slot == Some(input.slot)
                    }),
                ViewValueInputSource::Projection { .. }
                | ViewValueInputSource::LifetimeProjection { .. } => true,
            };
            if !slots.insert(input.slot)
                || types.get(usize::from(input.slot)).copied() != Some(input.value_type)
                || !valid_value_input_source(&input.source)
                || !source_matches_namespace
                || !source_matches_definition
            {
                return Err(SectionCodecError::NonCanonicalTable("view_value_inputs"));
            }
        }
        if parameters.len() != inventory.parameter_types().len()
            || state.len() != inventory.state_types().len()
        {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_value_input_coverage",
            ));
        }
        Ok(())
    }

    fn validate_definitions(&self, budget: &ViewResourceBudget) -> Result<(), SectionCodecError> {
        reject_duplicates(
            self.definitions
                .iter()
                .map(|definition| definition.public_id.as_str().to_owned()),
            "view_definitions",
        )?;
        let mut spans = self
            .definitions
            .iter()
            .map(|definition| definition.body)
            .collect::<Vec<_>>();
        spans.sort_by_key(|span| (span.start_instruction, span.end_instruction));
        let mut cursor = 0_u32;
        for span in spans {
            if span.start_instruction != cursor
                || span.start_instruction > span.end_instruction
                || span.end_instruction as usize > self.instructions.len()
            {
                return Err(SectionCodecError::NonCanonicalTable(
                    "view_definition_spans",
                ));
            }
            cursor = span.end_instruction;
        }
        if cursor as usize != self.instructions.len() {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_definition_coverage",
            ));
        }
        ViewValueProgramInventory::from_programs(self.value_programs.clone())
            .map_err(|_| SectionCodecError::NonCanonicalTable("view_value_program_inventory"))?;
        for definition in &self.definitions {
            let mut outputs = BTreeSet::new();
            let mut state_fields = BTreeSet::new();
            for instruction in &self.instructions[definition.body.start_instruction as usize
                ..definition.body.end_instruction as usize]
            {
                match instruction {
                    ViewProgramInstruction::RepeatKeyed { program, .. } => {
                        check_budget(
                            program.source.outputs.len(),
                            budget.common.items,
                            "view_repeat_outputs",
                        )?;
                        check_budget(
                            program.source.execution.inputs.len(),
                            budget.common.items,
                            "view_repeat_inputs",
                        )?;
                        check_budget(
                            program.key.inputs.len(),
                            budget.common.items,
                            "view_repeat_key_inputs",
                        )?;
                        if !program.source.outputs_are_canonical()
                            || program
                                .source
                                .outputs
                                .iter()
                                .any(|output| !outputs.insert(output.coordinate))
                        {
                            return Err(SectionCodecError::NonCanonicalTable(
                                "view_repeat_outputs",
                            ));
                        }
                    }
                    ViewProgramInstruction::BindLocal { program, .. } => {
                        if !program.outputs_are_canonical() {
                            return Err(SectionCodecError::NonCanonicalTable(
                                "view_binding_outputs",
                            ));
                        }
                        if let arcweft_view::ViewBindingLifetime::Retained { fields } =
                            &program.lifetime
                            && fields.iter().any(|field| !state_fields.insert(field.field))
                        {
                            return Err(SectionCodecError::NonCanonicalTable("view_state_fields"));
                        }
                        check_budget(
                            program.outputs.len(),
                            budget.common.items,
                            "view_binding_outputs",
                        )?;
                        check_budget(
                            program.execution.inputs.len(),
                            budget.common.items,
                            "view_binding_inputs",
                        )?;
                        for (ordinal, output) in program.outputs.iter().enumerate() {
                            if output.coordinate.program != program.execution.program
                                || usize::from(output.coordinate.output) != ordinal
                                || !outputs.insert(output.coordinate)
                            {
                                return Err(SectionCodecError::NonCanonicalTable(
                                    "view_binding_outputs",
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
            let mut names = BTreeSet::new();
            for (ordinal, parameter) in definition.parameters.iter().enumerate() {
                if usize::from(parameter.ordinal) != ordinal
                    || !valid_identifier(&parameter.name)
                    || !names.insert(parameter.name.as_str())
                {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_definition_parameters",
                    ));
                }
                if let Some(default) = &parameter.default_program {
                    let mut inputs = BTreeSet::new();
                    if default.inputs.iter().any(|input| {
                        !inputs.insert(input.parameter())
                            || input
                                .parameter()
                                .is_none_or(|parameter| parameter.index() >= ordinal)
                            || definition
                                .parameters
                                .get(
                                    input
                                        .parameter()
                                        .map_or(usize::MAX, |parameter| parameter.index()),
                                )
                                .is_none_or(|source| source.semantic_type != input.value_type())
                    }) {
                        return Err(SectionCodecError::NonCanonicalTable(
                            "view_parameter_default_abi",
                        ));
                    }
                }
                if parameter.role == super::model::ViewParameterRole::Dialogue
                    && (parameter.value_type.is_some() || parameter.value_slot.is_some())
                {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_dialogue_parameter_schema",
                    ));
                }
                match (parameter.value_type, parameter.value_slot) {
                    (Some(value_type), Some(value_slot)) => {
                        let expected_source = ViewValueInputSource::DefinitionParameter {
                            view: definition.public_id.clone(),
                            parameter: arcweft_view::ViewParameterCoordinate::try_from_index(
                                ordinal,
                            )
                            .ok_or(
                                SectionCodecError::NonCanonicalTable(
                                    "view_definition_parameter_slots",
                                ),
                            )?,
                        };
                        if !self.value_inputs.iter().any(|input| {
                            input.namespace == ViewValueInputNamespace::Parameter
                                && input.slot == value_slot
                                && input.value_type == value_type
                                && input.source == expected_source
                        }) {
                            return Err(SectionCodecError::NonCanonicalTable(
                                "view_definition_parameter_slots",
                            ));
                        }
                    }
                    (None, None) => {}
                    (Some(_), None) | (None, Some(_)) => {
                        return Err(SectionCodecError::NonCanonicalTable(
                            "view_definition_parameter_slots",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_exported_parts(&self) -> Result<(), SectionCodecError> {
        part::validate_exports(self).map_err(Into::into)
    }

    fn validate_control_flow_spans(
        &self,
        budget: &ViewResourceBudget,
    ) -> Result<(), SectionCodecError> {
        for definition in &self.definitions {
            let mut depth = 0usize;
            let mut targets = BTreeSet::new();
            for event in ScopedInstructions::new(&self.instructions, definition.body)? {
                match event? {
                    ScopeEvent::Instruction {
                        instruction:
                            ViewProgramInstruction::OpenElement {
                                target: Some(target),
                                ..
                            }
                            | ViewProgramInstruction::OpenScroll { target, .. },
                        ..
                    } => {
                        if !targets.insert(target.as_str()) {
                            return Err(SectionCodecError::DuplicatePublicId(format!(
                                "view_element_targets:{target}"
                            )));
                        }
                    }
                    ScopeEvent::Enter { .. }
                    | ScopeEvent::Instruction {
                        instruction: ViewProgramInstruction::BeginScope,
                        ..
                    } => {
                        depth += 1;
                        check_budget(depth, budget.common.depth, "view_local_scope_depth")?;
                    }
                    ScopeEvent::Exit
                    | ScopeEvent::Instruction {
                        instruction: ViewProgramInstruction::EndScope,
                        ..
                    } => {
                        depth = depth
                            .checked_sub(1)
                            .ok_or(SectionCodecError::NonCanonicalTable("view_local_scope"))?;
                    }
                    ScopeEvent::Instruction { .. } | ScopeEvent::Program(_) => {}
                }
            }
        }
        Ok(())
    }

    fn validate_unique_ids(&self) -> Result<(), SectionCodecError> {
        reject_duplicate_keys(
            self.handlers.iter().map(|handler| handler.program),
            "view_handlers",
        )?;
        reject_duplicate_keys(
            self.exported_parts
                .iter()
                .map(|part| (&part.target.view, &part.target.part)),
            "view_exported_part_targets",
        )?;
        reject_duplicate_keys(
            self.exported_parts
                .iter()
                .map(|part| (&part.target.view, &part.public_name)),
            "view_exported_part_public_names",
        )?;
        reject_duplicates(
            self.semantic_targets
                .iter()
                .map(|target| target.public_id.clone()),
            "view_semantic_targets",
        )?;
        reject_duplicates(
            self.layout_bounds
                .iter()
                .map(super::model::ViewLayoutBoundsResource::identity_key),
            "view_layout_bounds",
        )?;
        for button in &self.action_buttons {
            button.validate_inputs()?;
        }
        reject_duplicates(
            self.action_buttons
                .iter()
                .map(|button| button.public_id.clone()),
            "view_action_buttons",
        )?;
        reject_duplicates(
            self.text_blocks.iter().map(|block| block.public_id.clone()),
            "view_text_blocks",
        )?;
        reject_duplicates(
            self.focus_groups
                .iter()
                .map(|group| group.public_id.clone()),
            "view_focus_groups",
        )?;
        reject_duplicates(
            self.focus_navigation
                .iter()
                .map(|target| target.public_id.clone()),
            "view_focus_navigation",
        )
    }

    fn validate_layout_bounds(&self) -> Result<(), SectionCodecError> {
        if self
            .layout_bounds
            .iter()
            .all(super::model::ViewLayoutBoundsResource::is_valid)
        {
            Ok(())
        } else {
            Err(SectionCodecError::NonCanonicalTable("view_layout_bounds"))
        }
    }

    fn validate_text_blocks(&self) -> Result<(), SectionCodecError> {
        if !self
            .text_blocks
            .iter()
            .all(super::model::ViewTextBlockResource::is_valid)
        {
            return Err(SectionCodecError::NonCanonicalTable("view_text_blocks"));
        }
        let text_blocks = self
            .text_blocks
            .iter()
            .map(|block| (block.public_id.as_str(), block))
            .collect::<BTreeMap<_, _>>();
        let mut referenced = BTreeSet::new();
        for definition in &self.definitions {
            let instructions = &self.instructions[definition.body.start_instruction as usize
                ..definition.body.end_instruction as usize];
            for instruction in instructions {
                let ViewProgramInstruction::EmitText {
                    text_source,
                    text_block,
                    ..
                } = instruction
                else {
                    continue;
                };
                let Some(block) = text_blocks.get(text_block.as_str()) else {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_emit_text_block_refs",
                    ));
                };
                if !referenced.insert(text_block.as_str()) {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_emit_text_block_duplicate_refs",
                    ));
                }
                if block.text_source != *text_source {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_emit_text_block_sources",
                    ));
                }
                if block.view.as_deref() != Some(definition.public_id.as_str()) {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_emit_text_block_owners",
                    ));
                }
            }
        }
        if referenced.len() != text_blocks.len() {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_emit_text_block_coverage",
            ));
        }
        Ok(())
    }

    /// Authenticates every handler owner after the complete input catalog is
    /// available. Standalone program codecs validate scoped element bindings;
    /// capture-free text-control callbacks are owned by ViewInput references.
    pub fn validate_handler_owners(
        &self,
        input: Option<&super::model::ViewInputResource>,
    ) -> Result<(), SectionCodecError> {
        let mut referenced = self.validate_handlers()?;
        let handlers = self
            .handlers
            .iter()
            .map(|handler| (handler.program, handler))
            .collect::<BTreeMap<_, _>>();
        for option in input.into_iter().flat_map(|input| &input.options) {
            for program in option
                .change_handler
                .into_iter()
                .chain(option.submit_handler)
            {
                let handler =
                    handlers
                        .get(&program)
                        .ok_or(SectionCodecError::NonCanonicalTable(
                            "view_input_handler_owner",
                        ))?;
                // Text write-back transports the program identity, with no
                // lexical capture packet. Accept exactly that invocation ABI.
                if !handler.captures.is_empty()
                    || !handler.result.writes_are_canonical(&handler.captures)
                {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_input_handler_captures",
                    ));
                }
                referenced.insert(program);
            }
        }
        if referenced.len() != handlers.len() {
            return Err(SectionCodecError::NonCanonicalTable(
                "view_handler_bindings",
            ));
        }
        Ok(())
    }

    fn validate_handlers(
        &self,
    ) -> Result<BTreeSet<arcweft_view::ViewHandlerProgramId>, SectionCodecError> {
        let invalid = || SectionCodecError::NonCanonicalTable("view_handler_bindings");
        let handlers = self
            .handlers
            .iter()
            .map(|handler| (handler.program, handler))
            .collect::<BTreeMap<_, _>>();
        if handlers.len() != self.handlers.len() {
            return Err(SectionCodecError::NonCanonicalTable("view_handlers"));
        }
        let mut referenced = BTreeSet::new();
        let mut event_targets = BTreeSet::new();
        for definition in &self.definitions {
            let mut locals = vec![BTreeMap::new()];
            let mut target = None;
            let mut text_input_targets = BTreeSet::new();
            for event in ScopedInstructions::new(&self.instructions, definition.body)? {
                let (ordinal, instruction) = match event? {
                    ScopeEvent::Enter { outputs } => {
                        locals.push(
                            outputs
                                .iter()
                                .map(|output| {
                                    (
                                        output.coordinate,
                                        ScopedViewLocalDeclaration::derived(output.value_type),
                                    )
                                })
                                .collect(),
                        );
                        continue;
                    }
                    ScopeEvent::Exit => {
                        locals.pop();
                        continue;
                    }
                    ScopeEvent::Program(_) => continue,
                    ScopeEvent::Instruction { index, instruction } => (index, instruction),
                };
                match instruction {
                    ViewProgramInstruction::BeginScope => locals.push(BTreeMap::new()),
                    ViewProgramInstruction::EndScope => {
                        locals.pop();
                    }
                    ViewProgramInstruction::BindLocal { program, .. } => {
                        let scope = locals.last_mut().ok_or_else(invalid)?;
                        for (index, output) in program.outputs.iter().enumerate() {
                            scope.insert(
                                output.coordinate,
                                ScopedViewLocalDeclaration::from_binding(program, index)
                                    .ok_or_else(invalid)?,
                            );
                        }
                        target = None;
                    }
                    ViewProgramInstruction::OpenElement { .. }
                    | ViewProgramInstruction::OpenScroll { .. }
                    | ViewProgramInstruction::EmitText { .. }
                    | ViewProgramInstruction::EmitImage { .. }
                    | ViewProgramInstruction::EmitCustom { .. }
                    | ViewProgramInstruction::CallView { .. } => target = Some(ordinal),
                    ViewProgramInstruction::BindTextInput { value, text, .. } => {
                        let mut label_seen = false;
                        let mut placeholder_seen = false;
                        for argument in text {
                            let seen = match argument {
                                arcweft_view::ViewTextInputTextArgument::Label { .. } => {
                                    &mut label_seen
                                }
                                arcweft_view::ViewTextInputTextArgument::Placeholder { .. } => {
                                    &mut placeholder_seen
                                }
                            };
                            if std::mem::replace(seen, true) {
                                return Err(SectionCodecError::NonCanonicalTable(
                                    "view_text_input_text",
                                ));
                            }
                        }
                        self.validate_execution_inputs(
                            definition,
                            std::slice::from_ref(value),
                            &locals,
                        )
                        .map_err(|_| invalid())?;
                        let arcweft_view::ViewExecutionInputSource::Local(coordinate) =
                            value.source
                        else {
                            return Err(invalid());
                        };
                        if locals.iter().rev().find_map(|scope| scope.get(&coordinate)).is_none_or(|local| local.retained_field.is_none_or(|field| field.access != arcweft_view::ViewStateFieldAccess::ReadWrite))
                            || !target.is_some_and(|node| matches!(self.instructions.get(node as usize), Some(ViewProgramInstruction::OpenElement { element, .. }) if element.is_text_input()) && text_input_targets.insert(node)) {
                            return Err(invalid());
                        }
                    }
                    ViewProgramInstruction::BindHandler { event, handler, .. } => {
                        if matches!(
                            event,
                            arcweft_view::EventKind::TextChange
                                | arcweft_view::EventKind::TextSubmit
                        ) && (!target.is_some_and(|node| text_input_targets.contains(&node))
                            || !matches!(
                                handlers.get(handler).map(|handler| handler.result.role()),
                                Some(arcweft_view::ViewHandlerResultRole::StateTransition { .. })
                            ))
                        {
                            return Err(invalid());
                        }
                        let specification = handlers.get(handler).ok_or_else(invalid)?;
                        self.validate_execution_inputs(
                            definition,
                            &specification.captures,
                            &locals,
                        )
                        .map_err(|_| invalid())?;
                        if !specification
                            .result
                            .writes_are_canonical(&specification.captures)
                        {
                            return Err(invalid());
                        }
                        if let arcweft_view::ViewHandlerResultRole::StateTransition {
                            writes, ..
                        } = specification.result.role()
                        {
                            for write in writes {
                                let capture = specification
                                    .captures
                                    .get(write.input())
                                    .ok_or_else(invalid)?;
                                let arcweft_view::ViewExecutionInputSource::Local(coordinate) =
                                    capture.source
                                else {
                                    return Err(invalid());
                                };
                                if locals
                                    .iter()
                                    .rev()
                                    .find_map(|scope| scope.get(&coordinate))
                                    .is_none_or(|local| {
                                        local.retained_field.is_none_or(|field| {
                                            field.field != write.field()
                                                || field.access
                                                    != arcweft_view::ViewStateFieldAccess::ReadWrite
                                        })
                                    })
                                {
                                    return Err(invalid());
                                }
                            }
                        }
                        if !referenced.insert(*handler)
                            || !target.is_some_and(|node| event_targets.insert((node, *event)))
                        {
                            return Err(invalid());
                        }
                    }
                    ViewProgramInstruction::Branch { .. }
                    | ViewProgramInstruction::RepeatKeyed { .. } => target = None,
                    _ => {}
                }
            }
        }
        Ok(referenced)
    }

    fn validate_focus_targets(&self) -> Result<(), SectionCodecError> {
        let authored_targets = self
            .focus_navigation
            .iter()
            .map(|target| target.public_id.as_str())
            .chain(
                self.semantic_targets
                    .iter()
                    .map(|target| target.public_id.as_str()),
            )
            .chain(
                self.action_buttons
                    .iter()
                    .map(|button| button.public_id.as_str()),
            )
            .collect::<BTreeSet<_>>();
        for explicit in self
            .focus_groups
            .iter()
            .filter_map(|group| group.initial.explicit_target())
            .chain(self.focus_navigation.iter().flat_map(|target| {
                target
                    .edges
                    .iter()
                    .filter_map(|edge| edge.target.explicit_target())
            }))
        {
            if !authored_targets.contains(explicit) {
                return Err(SectionCodecError::NonCanonicalTable(
                    "view_focus_missing_target",
                ));
            }
        }
        Ok(())
    }

    fn validate_application_bindings(
        &self,
    ) -> Result<BTreeMap<&str, &super::model::ViewDefinitionResource>, SectionCodecError> {
        let definitions = self
            .definitions
            .iter()
            .map(|definition| (definition.public_id.as_str(), definition))
            .collect::<BTreeMap<_, _>>();
        if definitions.len() != self.definitions.len() {
            return Err(SectionCodecError::NonCanonicalTable("view_call_definition"));
        }
        for instruction in &self.instructions {
            if let ViewProgramInstruction::CallView {
                view, arguments, ..
            } = instruction
            {
                let target = definitions
                    .get(view.as_str())
                    .ok_or(SectionCodecError::NonCanonicalTable("view_call_definition"))?;
                let mut ordinals = BTreeSet::new();
                let mut names = BTreeSet::new();
                for argument in arguments {
                    if usize::from(argument.ordinal) >= target.parameters.len()
                        || !ordinals.insert(argument.ordinal)
                        || argument
                            .name
                            .as_deref()
                            .is_some_and(|name| !names.insert(name) || !valid_identifier(name))
                    {
                        return Err(SectionCodecError::NonCanonicalTable("view_call_arguments"));
                    }
                    if target.parameter_contract.is_none()
                        && argument.value.result_type
                            != target.parameters[usize::from(argument.ordinal)].semantic_type
                    {
                        return Err(SectionCodecError::NonCanonicalTable(
                            "view_call_argument_type",
                        ));
                    }
                    if let Some(name) = argument.name.as_deref()
                        && target.parameters[usize::from(argument.ordinal)].name != name
                    {
                        return Err(SectionCodecError::NonCanonicalTable(
                            "view_call_argument_names",
                        ));
                    }
                }
                if target.parameters.iter().any(|parameter| {
                    parameter.default_program.is_none() && !ordinals.contains(&parameter.ordinal)
                }) {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_call_required_arguments",
                    ));
                }
            }
            let ViewProgramInstruction::ApplyFx { arguments, .. } = instruction else {
                continue;
            };
            let mut parameters = BTreeSet::new();
            for argument in arguments {
                if !parameters.insert(argument.parameter) {
                    return Err(SectionCodecError::NonCanonicalTable(
                        "view_fx_argument_bindings",
                    ));
                }
            }
        }
        Ok(definitions)
    }

    fn validate_source_refs(&self) -> Result<(), SectionCodecError> {
        self.validate_source_table()
            .map_err(|_| SectionCodecError::NonCanonicalTable("view_program_source_refs"))
    }

    pub(in crate::resource_codec::view) fn public_ids(&self) -> Vec<String> {
        unique_strings(
            [self.program_id.as_str().to_owned()]
                .into_iter()
                .chain(
                    self.source_refs
                        .iter()
                        .map(|source| source.id().as_str().to_owned()),
                )
                .chain(self.definitions.iter().flat_map(|definition| {
                    std::iter::once(definition.public_id.as_str().to_owned())
                        .chain(
                            definition
                                .parameters
                                .iter()
                                .map(|parameter| parameter.name.clone()),
                        )
                        .chain(style_apply_public_ids(&definition.styles))
                }))
                .chain(self.instructions.iter().flat_map(instruction_public_ids))
                .chain(self.exported_parts.iter().flat_map(|part| {
                    [
                        part.target.view.view_id().as_str().to_owned(),
                        part.target.part.as_public_id().as_str().to_owned(),
                        part.public_name.as_public_id().as_str().to_owned(),
                    ]
                }))
                .chain(
                    self.semantic_targets
                        .iter()
                        .flat_map(semantic_target_public_ids),
                )
                .chain(
                    self.layout_bounds
                        .iter()
                        .map(|bounds| bounds.public_id.clone()),
                )
                .chain(
                    self.action_buttons
                        .iter()
                        .flat_map(action_button_public_ids),
                )
                .chain(self.text_blocks.iter().flat_map(text_block_public_ids))
                .chain(self.focus_groups.iter().flat_map(focus_group_public_ids))
                .chain(
                    self.focus_navigation
                        .iter()
                        .flat_map(focus_navigation_public_ids),
                ),
        )
    }

    fn surface_count(&self) -> usize {
        self.instructions.iter().filter(|instruction| {
            matches!(instruction, ViewProgramInstruction::OpenElement { element, .. } if element.paints_surface())
        }).count()
    }

    fn record_count(&self) -> u32 {
        saturating_u32(self.value_programs.len())
            .saturating_add(saturating_u32(self.task_plan_bindings.rows().len()))
            .saturating_add(saturating_u32(self.definitions.len()))
            .saturating_add(saturating_u32(
                self.definitions
                    .iter()
                    .map(|definition| definition.parameters.len())
                    .sum::<usize>(),
            ))
            .saturating_add(saturating_u32(self.value_inputs.len()))
            .saturating_add(saturating_u32(self.instructions.len()))
            .saturating_add(saturating_u32(self.handlers.len()))
            .saturating_add(saturating_u32(
                self.handlers
                    .iter()
                    .map(|handler| handler.captures.len())
                    .sum::<usize>(),
            ))
            .saturating_add(saturating_u32(self.layout_bounds.len()))
            .saturating_add(saturating_u32(self.surface_count()))
            .saturating_add(saturating_u32(self.action_buttons.len()))
            .saturating_add(saturating_u32(self.text_blocks.len()))
            .saturating_add(saturating_u32(self.focus_groups.len()))
            .saturating_add(saturating_u32(self.focus_navigation.len()))
    }
}

fn semantic_target_public_ids(target: &super::model::ViewSemanticTarget) -> Vec<String> {
    [
        Some(target.public_id.clone()),
        Some(target.target.clone()),
        target.view.clone(),
        target.label_text_source.clone(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn action_button_public_ids(button: &super::model::ViewActionButtonResource) -> Vec<String> {
    let action_ids = match &button.action {
        super::model::ViewActionButtonActionResource::Noop => Vec::new(),
        super::model::ViewActionButtonActionResource::ActionInvoke { action, payload } => {
            std::iter::once(action.clone())
                .chain(action_payload_refs(payload.as_ref()))
                .collect()
        }
    };
    [
        Some(button.public_id.clone()),
        button.view.clone(),
        button.containing_scroll_region.clone(),
        button.label_source().map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    .chain(action_ids)
    .collect()
}

fn text_block_public_ids(block: &super::model::ViewTextBlockResource) -> Vec<String> {
    [
        Some(block.public_id.clone()),
        block.view.clone(),
        block.containing_scroll_region.clone(),
        Some(block.text_source.clone()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn focus_group_public_ids(group: &super::model::ViewFocusGroupResource) -> Vec<String> {
    [
        Some(group.public_id.clone()),
        group.view.clone(),
        group.parent.clone(),
        group.initial.explicit_target().map(ToOwned::to_owned),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn focus_navigation_public_ids(target: &super::model::ViewFocusNavigationResource) -> Vec<String> {
    [
        Some(target.public_id.clone()),
        target.view.clone(),
        target.group.clone(),
    ]
    .into_iter()
    .flatten()
    .chain(
        target
            .edges
            .iter()
            .filter_map(|edge| edge.target.explicit_target().map(ToOwned::to_owned)),
    )
    .collect()
}

impl ViewInputResource {
    pub fn encode_canonical_section(&self) -> Result<Vec<u8>, SectionCodecError> {
        let mut section = self.clone();
        section.canonicalize();
        section.validate(&ViewResourceBudget::default())?;
        encode_view_section(
            ProductSectionCodecKind::ViewInput,
            "view_input",
            &section,
            section.public_ids(),
            section.record_count(),
            &ViewResourceBudget::default(),
        )
    }

    pub fn decode_canonical_section(bytes: &[u8]) -> Result<Self, SectionCodecError> {
        Self::decode_canonical_section_with_budget(bytes, ViewResourceBudget::default())
    }

    pub fn decode_canonical_section_with_budget(
        bytes: &[u8],
        budget: ViewResourceBudget,
    ) -> Result<Self, SectionCodecError> {
        let (mut section, transcript): (Self, _) = decode_view_section(
            bytes,
            ProductSectionCodecKind::ViewInput,
            "view_input",
            &budget,
            Self::public_ids,
            Self::record_count,
        )?;
        section.canonicalize();
        section.validate(&budget)?;
        validate_canonical_view_transcript(&transcript, &section)?;
        Ok(section)
    }

    pub fn canonical_digest(&self) -> Result<BundleDigest, SectionCodecError> {
        self.encode_canonical_section()
            .map(|bytes| BundleDigest::of(&bytes))
    }

    pub fn export_json_bytes(&self) -> Result<Vec<u8>, SectionCodecError> {
        let mut section = self.clone();
        section.canonicalize();
        let digest = section.canonical_digest()?;
        export_json_bytes(ProductSectionCodecKind::ViewInput, &section, digest)
    }

    pub fn compatibility_with(&self, next: &Self) -> ViewResourceCompatibility {
        if self == next {
            return ViewResourceCompatibility::ContentOnly;
        }
        if self.adapter_requirements != next.adapter_requirements {
            return ViewResourceCompatibility::RestartRequired;
        }
        self.options
            .iter()
            .fold(
                ViewResourceCompatibility::ContentOnly,
                |compatibility, old| {
                    let next_option = next
                        .options
                        .iter()
                        .find(|candidate| candidate.public_id == old.public_id);
                    compatibility.max(
                        next_option.map_or(ViewResourceCompatibility::RestartRequired, |new| {
                            old.compatibility_with(new)
                        }),
                    )
                },
            )
            .max(if self.options.len() == next.options.len() {
                ViewResourceCompatibility::ContentOnly
            } else {
                ViewResourceCompatibility::RestartRequired
            })
    }

    fn canonicalize(&mut self) {
        self.options
            .sort_by(|left, right| left.public_id.cmp(&right.public_id));
    }

    fn validate(&self, budget: &ViewResourceBudget) -> Result<(), SectionCodecError> {
        check_budget(
            self.options.len(),
            budget.input_options,
            "view_input_options",
        )?;
        reject_duplicates(
            self.options.iter().map(|option| option.public_id.clone()),
            "view_input_options",
        )
    }

    fn public_ids(&self) -> Vec<String> {
        unique_strings(self.options.iter().flat_map(ViewInputOptions::public_ids))
    }

    fn record_count(&self) -> u32 {
        saturating_u32(self.options.len())
    }
}

impl ViewInputOptions {
    fn compatibility_with(&self, next: &Self) -> ViewResourceCompatibility {
        if self.kind != next.kind
            || self.purpose != next.purpose
            || self.multiline != next.multiline
            || self.selection_policy != next.selection_policy
            || self.shortcut_policy != next.shortcut_policy
            || self.tab_policy != next.tab_policy
            || self.vertical_navigation_policy != next.vertical_navigation_policy
            || self.secure_policy != next.secure_policy
            || self.adapter_requirements != next.adapter_requirements
        {
            return ViewResourceCompatibility::RestartRequired;
        }
        ViewResourceCompatibility::ContentOnly
    }

    fn public_ids(&self) -> Vec<String> {
        [
            Some(self.public_id.clone()),
            self.view.clone(),
            self.containing_scroll_region.clone(),
            Some(self.value_text_source.clone()),
            self.placeholder_text_source.clone(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn validate_optional_program(
    inventory: &ViewValueProgramInventory,
    id: Option<ViewValueProgramId>,
    expected: Option<FxRuntimeType>,
) -> Result<(), SectionCodecError> {
    id.map_or(Ok(()), |id| validate_program(inventory, id, expected))
}

fn validate_program(
    inventory: &ViewValueProgramInventory,
    id: ViewValueProgramId,
    expected: Option<FxRuntimeType>,
) -> Result<(), SectionCodecError> {
    let program = inventory
        .get(id)
        .ok_or(SectionCodecError::NonCanonicalTable(
            "view_value_program_reference",
        ))?;
    if expected.is_some_and(|expected| expected != program.return_type()) {
        return Err(SectionCodecError::NonCanonicalTable(
            "view_value_program_return_type",
        ));
    }
    Ok(())
}

fn reject_duplicates(
    values: impl IntoIterator<Item = String>,
    table: &'static str,
) -> Result<(), SectionCodecError> {
    let mut seen = BTreeSet::new();
    for value in values {
        if !seen.insert(value.clone()) {
            return Err(SectionCodecError::DuplicatePublicId(format!(
                "{table}:{value}"
            )));
        }
    }
    Ok(())
}

fn reject_duplicate_keys<T: Ord>(
    values: impl IntoIterator<Item = T>,
    table: &'static str,
) -> Result<(), SectionCodecError> {
    let mut seen = BTreeSet::new();
    for value in values {
        if !seen.insert(value) {
            return Err(SectionCodecError::DuplicatePublicId(table.to_owned()));
        }
    }
    Ok(())
}

fn valid_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    characters
        .next()
        .is_some_and(|character| character == '_' || character.is_alphabetic())
        && characters.all(|character| character == '_' || character.is_alphanumeric())
}

fn valid_resource_identity(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('#')
        && !value.chars().any(char::is_whitespace)
        && !value.chars().any(char::is_control)
}

fn valid_value_input_source(source: &ViewValueInputSource) -> bool {
    match source {
        ViewValueInputSource::DefinitionParameter { .. } => true,
        ViewValueInputSource::Projection { path } => {
            !path.is_empty() && path.iter().all(|segment| valid_identifier(segment))
        }
        ViewValueInputSource::LifetimeProjection { scope, path } => {
            valid_identifier(scope)
                && !path.is_empty()
                && path.iter().all(|segment| valid_identifier(segment))
        }
    }
}

fn unique_strings(values: impl IntoIterator<Item = String>) -> Vec<String> {
    values
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn saturating_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn instruction_public_ids(instruction: &ViewProgramInstruction) -> Vec<String> {
    match instruction {
        ViewProgramInstruction::OpenElement {
            target,
            styles,
            part,
            ..
        } => target
            .iter()
            .cloned()
            .chain(
                part.iter()
                    .map(|part| part.as_public_id().as_str().to_owned()),
            )
            .chain(style_apply_public_ids(styles))
            .collect(),
        ViewProgramInstruction::OpenScroll {
            target,
            styles,
            part,
            ..
        } => std::iter::once(target.clone())
            .chain(
                part.iter()
                    .map(|part| part.as_public_id().as_str().to_owned()),
            )
            .chain(style_apply_public_ids(styles))
            .collect(),
        ViewProgramInstruction::BeginScope
        | ViewProgramInstruction::EndScope
        | ViewProgramInstruction::CloseElement
        | ViewProgramInstruction::Branch { .. }
        | ViewProgramInstruction::Match { .. }
        | ViewProgramInstruction::RepeatKeyed { .. }
        | ViewProgramInstruction::BindLocal { .. }
        | ViewProgramInstruction::BindTextInput { .. }
        | ViewProgramInstruction::ApplyFx { .. } => Vec::new(),
        ViewProgramInstruction::EmitText {
            text_source,
            text_block,
            styles,
            part,
            ..
        } => [
            Some(text_source.clone()),
            Some(text_block.clone()),
            part.as_ref()
                .map(|part| part.as_public_id().as_str().to_owned()),
        ]
        .into_iter()
        .flatten()
        .chain(style_apply_public_ids(styles))
        .collect(),
        ViewProgramInstruction::EmitImage {
            image,
            target,
            styles,
            part,
            ..
        } => [
            Some(image.clone()),
            target.clone(),
            part.as_ref()
                .map(|part| part.as_public_id().as_str().to_owned()),
        ]
        .into_iter()
        .flatten()
        .chain(style_apply_public_ids(styles))
        .collect(),
        ViewProgramInstruction::EmitCustom {
            element,
            styles,
            part,
            ..
        } => [
            Some(element.clone()),
            part.as_ref()
                .map(|part| part.as_public_id().as_str().to_owned()),
        ]
        .into_iter()
        .flatten()
        .chain(style_apply_public_ids(styles))
        .collect(),
        ViewProgramInstruction::CallView {
            view, styles, part, ..
        } => [
            Some(view.as_str().to_owned()),
            part.as_ref()
                .map(|part| part.as_public_id().as_str().to_owned()),
        ]
        .into_iter()
        .flatten()
        .chain(style_apply_public_ids(styles))
        .collect(),
        ViewProgramInstruction::BindHandler { .. } => Vec::new(),
        ViewProgramInstruction::AttachSemantic {
            target,
            label_text_source,
            ..
        } => [Some(target.clone()), label_text_source.clone()]
            .into_iter()
            .flatten()
            .collect(),
    }
}

fn style_apply_public_ids(
    styles: &[ViewStyleApplicationTarget],
) -> impl Iterator<Item = String> + '_ {
    styles.iter().filter_map(|style| match style {
        ViewStyleApplicationTarget::Named { sheet } => Some(sheet.public_id().as_str().to_owned()),
        ViewStyleApplicationTarget::Inline { .. } => None,
    })
}

fn action_payload_refs(
    payload: Option<&super::model::ViewActionPayloadResource>,
) -> impl Iterator<Item = String> + '_ {
    payload.into_iter().filter_map(|payload| match payload {
        super::model::ViewActionPayloadResource::LiteralString { .. } => None,
        super::model::ViewActionPayloadResource::TextControlProjection { input, .. } => {
            Some(input.clone())
        }
    })
}
