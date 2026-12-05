use crate::awbc_lower::audio::constant_audio_command;
use crate::awbc_lower::{AwbcLowerOptions, table_index, table_range_len};
use arcweft_core::awbc::schema::{
    AwbcAgentTypeShape, AwbcAudioCleanup, AwbcAudioCommand, AwbcAudioCommandId, AwbcBlock,
    AwbcBlockId, AwbcCallableExecutable, AwbcChildCleanup, AwbcChoice, AwbcChoiceId,
    AwbcChoiceOption, AwbcConstant, AwbcConstantId, AwbcContentUnit, AwbcContentUnitId,
    AwbcDialogueContentEffectSlot, AwbcDialogueContentSlot, AwbcDialogueContentTemplate,
    AwbcDialogueValueRole, AwbcDisplayMapEntry, AwbcEffectKind, AwbcEffectPlan, AwbcEffectPlanId,
    AwbcEffectSet, AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget, AwbcFlowBinding,
    AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFunction, AwbcFunctionFlags,
    AwbcFunctionId, AwbcFunctionKind, AwbcHostArgument, AwbcHostCall, AwbcHostCallId,
    AwbcHostCallMode, AwbcHostTaskPlanKind, AwbcInstruction, AwbcInstructionId,
    AwbcLineCleanupPolicy, AwbcLineTaskGroupId, AwbcPattern, AwbcPatternId,
    AwbcPresentationCleanup, AwbcProgram, AwbcPureProgramBinding, AwbcRegisterId, AwbcResumePoint,
    AwbcResumePointId, AwbcRoute, AwbcRouteBinding, AwbcRouteBindingSource, AwbcRouteSegment,
    AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcSafePointKind, AwbcSignature, AwbcSignatureId,
    AwbcSignedIntKind, AwbcStreamPlan, AwbcStreamPlanId, AwbcStringId,
    AwbcStructuralRuntimeTypeKind, AwbcSyntheticRuntimeTypeKind, AwbcTableRange, AwbcTaskClass,
    AwbcTaskPlan, AwbcTaskPlanId, AwbcTaskPolicy, AwbcTaskRequestProjection, AwbcTaskRestartPolicy,
    AwbcTerminator, AwbcTraitMethodId, AwbcTypeId, AwbcUnsignedIntKind, AwbcVariantIdentity,
};
use arcweft_core::effect::{LineEffectRequest, RuntimeEffectExpr, RuntimeWaitTarget};
use arcweft_core::entry::{RuntimeCallableExecutableCode, RuntimeCallableRole, RuntimeEntryRoles};
use arcweft_core::line_task::{
    AudioCleanup, ChildTaskCleanup, LineCleanupPolicy, PresentationCleanup,
};
use arcweft_core::pattern::{RuntimeCheckedType, RuntimeSemanticTypeId, RuntimeVariantIdentity};
use arcweft_core::plan::{
    FlowRuntimeId, RuntimeDialogueContentApplicationKey, RuntimeDialogueValueRole,
    RuntimeEffectSet, RuntimeEntryKind, RuntimeEntrySpec, RuntimeEntryTarget,
    RuntimeHostCallTarget, RuntimePlan, RuntimeTraitMethodId,
};
use arcweft_core::runtime_id::{
    RuntimeDialogueContentTemplateId, RuntimeFunctionSiteId, RuntimeLocalDeclarationId,
    RuntimePlanTypeId,
};
use arcweft_core::step::RuntimeHostCallMode;
use arcweft_core::stream::StreamRuntimeId;
use arcweft_core::task::{
    HostRestartPolicy, NeedProducerRequestProjection, RuntimeHostArgumentTemplate, TaskClass,
    TaskPolicy,
};
use arcweft_core::value::{RuntimeExpr, RuntimeInt, RuntimeRange, RuntimeUInt, RuntimeValue};
use arcweft_text_model::DialogueContentCatalog;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AwbcLowerDiagnostic {
    pub kind: AwbcLowerDiagnosticKind,
    pub path: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AwbcLowerDiagnosticKind {
    Warning,
    Error,
}

impl AwbcLowerDiagnostic {
    pub fn error(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: AwbcLowerDiagnosticKind::Error,
            path: path.into(),
            message: message.into(),
        }
    }

    pub fn warning(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: AwbcLowerDiagnosticKind::Warning,
            path: path.into(),
            message: message.into(),
        }
    }

    pub const fn is_error(&self) -> bool {
        matches!(self.kind, AwbcLowerDiagnosticKind::Error)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AwbcLowerStats {
    pub strings: usize,
    pub constants: usize,
    pub functions: usize,
    pub blocks: usize,
    pub instructions: usize,
    pub patterns: usize,
    pub effects: usize,
    pub audio_commands: usize,
    pub task_plans: usize,
    pub line_task_groups: usize,
    pub stream_plans: usize,
    pub trait_methods: usize,
    pub callable_executables: usize,
    pub callable_states: usize,
    pub flow_bindings: usize,
    pub flow_executables: usize,
    pub entries: usize,
    pub content_templates: usize,
}

impl AwbcLowerStats {
    pub fn from_program(program: &AwbcProgram) -> Self {
        Self {
            strings: program.strings.len(),
            constants: program.constants.len(),
            functions: program.functions.len(),
            blocks: program.blocks.len(),
            instructions: program.instructions.len(),
            patterns: program.patterns.len(),
            effects: program.effect_plans.len(),
            audio_commands: program.audio_commands.len(),
            task_plans: program.task_plans.len(),
            line_task_groups: program.line_task_groups.len(),
            stream_plans: program.stream_plans.len(),
            trait_methods: program.trait_methods.len(),
            callable_executables: program.callable_executables.len(),
            callable_states: program.callable_states.len(),
            flow_bindings: program.flow_bindings.len(),
            flow_executables: program.flow_executables.len(),
            entries: program.entries.len(),
            content_templates: program.content_templates.len(),
        }
    }
}

/// Deterministic table inventory. Each `intern_*` method owns one table's
/// stable key; lowerers never scan unrelated tables ad hoc.
#[derive(Debug)]
pub struct AwbcInventory {
    pub(crate) program: AwbcProgram,
    pub(crate) diagnostics: Vec<AwbcLowerDiagnostic>,
    pub(crate) options: AwbcLowerOptions,
    strings: BTreeMap<String, AwbcStringId>,
    semantic_types: BTreeMap<RuntimeSemanticTypeId, AwbcTypeId>,
    plan_types: BTreeMap<RuntimePlanTypeId, AwbcTypeId>,
    reserved_types: BTreeMap<AwbcTypeId, RuntimeSemanticTypeId>,
    pending_types: BTreeMap<AwbcTypeId, AwbcRuntimeType>,
    unit_type: AwbcTypeId,
    dynamic_type: AwbcTypeId,
    constants: BTreeMap<String, AwbcConstantId>,
    signatures: BTreeMap<String, AwbcSignatureId>,
    frame_layouts: BTreeMap<AwbcFunctionId, AwbcFrameLayoutId>,
    effects: BTreeMap<AwbcEffectPlan, AwbcEffectPlanId>,
    audio_commands: BTreeMap<String, AwbcAudioCommandId>,
    tasks: BTreeMap<AwbcTaskPlan, AwbcTaskPlanId>,
    program_tasks: BTreeMap<arcweft_core::task::TaskPlanSemanticDigest, AwbcTaskPlanId>,
    source_reads: arcweft_core::plan::RuntimeTaskSourceReadContext,
    host_calls: BTreeMap<AwbcHostCall, AwbcHostCallId>,
    streams: BTreeMap<StreamRuntimeId, AwbcStreamPlanId>,
    choices: BTreeMap<String, AwbcChoiceId>,
    flow_functions: BTreeMap<FlowRuntimeId, AwbcFunctionId>,
    trait_methods: BTreeMap<RuntimeTraitMethodId, AwbcTraitMethodId>,
    function_sites: BTreeMap<RuntimeFunctionSiteId, AwbcFunctionId>,
    pending_closures: Vec<PendingAwbcClosure>,
    block_emission: Option<BlockEmission>,
}

/// The sole open instruction range for the function currently being emitted.
/// Nested value control shares this range and its lexical frame.
#[derive(Clone, Debug)]
struct BlockEmission {
    owner: AwbcFunctionId,
    entry: AwbcBlockId,
    entry_safe_point: AwbcSafePointKind,
    instruction_start: u32,
}

#[derive(Clone, Debug)]
pub(crate) enum PendingAwbcClosure {
    ProgramTask {
        source: arcweft_core::plan::RuntimeTaskPlanBuildCoordinate,
        function: AwbcFunctionId,
        path: String,
    },
    TaskRequest {
        definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity,
        function: AwbcFunctionId,
        inputs: Box<[RuntimeLocalDeclarationId]>,
        arguments: Box<[RuntimeExpr]>,
        path: String,
    },
    /// A plan-owned function site. Its ordered input rows are the sole ABI
    /// authority; each row's synthetic input local is bound to the body
    /// pattern before the site body executes.
    FunctionSite {
        site: arcweft_core::runtime_id::RuntimeFunctionSiteId,
        function: AwbcFunctionId,
        path: String,
    },
    /// Protected `fmt` operand thunk. A checked FormatContent instruction
    /// resumes this body on the same fiber and retains its source-order result.
    FormatOperand {
        definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity,
        function: AwbcFunctionId,
        captures: Box<
            [(
                RuntimeLocalDeclarationId,
                arcweft_core::value::RuntimeLocalReadMode,
            )],
        >,
        result: RuntimePlanTypeId,
        expression: arcweft_core::value::RuntimeExpr,
        path: String,
    },
}

impl AwbcInventory {
    /// Canonical symbol shared by function-value bindings and their target
    /// frame slots. Source spelling does not name an admitted local.
    pub(crate) fn local_name(
        &mut self,
        local: arcweft_core::runtime_id::RuntimeLocalDeclarationId,
    ) -> AwbcStringId {
        self.intern_string(&format!("local.{local}"))
    }

    pub fn new(options: AwbcLowerOptions) -> Self {
        let program = AwbcProgram::default();
        let semantic_types = program
            .runtime_types
            .iter()
            .enumerate()
            .map(|(index, ty)| (ty.semantic_identity(), AwbcTypeId(table_index(index))))
            .collect::<BTreeMap<_, _>>();
        let unit_type = *semantic_types
            .get(&RuntimeCheckedType::Unit.semantic_identity_digest())
            .expect("default AWBC inventory owns its canonical Unit row");
        let dynamic_type = *semantic_types
            .get(&AwbcSyntheticRuntimeTypeKind::Dynamic.semantic_identity())
            .expect("default AWBC inventory owns its canonical Dynamic row");
        Self {
            program,
            diagnostics: Vec::new(),
            options,
            strings: BTreeMap::new(),
            semantic_types,
            plan_types: BTreeMap::new(),
            reserved_types: BTreeMap::new(),
            pending_types: BTreeMap::new(),
            unit_type,
            dynamic_type,
            constants: BTreeMap::new(),
            signatures: BTreeMap::new(),
            frame_layouts: BTreeMap::new(),
            effects: BTreeMap::new(),
            audio_commands: BTreeMap::new(),
            tasks: BTreeMap::new(),
            program_tasks: BTreeMap::new(),
            source_reads: arcweft_core::plan::RuntimeTaskSourceReadContext::new(
                options.original_source_limits.seal,
            ),
            host_calls: BTreeMap::new(),
            streams: BTreeMap::new(),
            choices: BTreeMap::new(),
            flow_functions: BTreeMap::new(),
            trait_methods: BTreeMap::new(),
            function_sites: BTreeMap::new(),
            pending_closures: Vec::new(),
            block_emission: None,
        }
    }

    pub fn finish(mut self) -> AwbcProgram {
        self.program.flow_bindings = self
            .flow_functions
            .into_iter()
            .map(|(flow, function)| AwbcFlowBinding { flow, function })
            .collect();
        self.program
    }

    pub(crate) fn lower_callable_states(&mut self, plan: &RuntimePlan) {
        let mut states = Vec::with_capacity(plan.callable_states().len());
        for (state_id, definition) in plan.callable_states().iter_with_ids() {
            let mapped = definition.clone().try_map(
                |ty| {
                    self.plan_type(ty)
                        .ok_or_else(|| format!("callable state type {ty} was not reserved in AWBC"))
                },
                |site| {
                    self.function_site_function(site).ok_or_else(|| {
                        format!("callable state body site {site} was not lowered to AWBC")
                    })
                },
                |state| Ok::<_, String>(state),
            );
            match mapped {
                Ok(state) => states.push(state),
                Err(message) => self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("callable_state.{state_id}"),
                    message,
                )),
            }
        }
        self.program.callable_states = states;
        for (index, definition) in plan.callable_specializations().iter().enumerate() {
            let mapped = definition.clone().try_map(
                |ty| {
                    self.plan_type(ty)
                        .ok_or_else(|| format!("specialization type {ty} was not reserved in AWBC"))
                },
                Ok::<_, String>,
            );
            match mapped {
                Ok(definition) => self.program.callable_specializations.push(definition),
                Err(message) => self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("callable_specialization.{index}"),
                    message,
                )),
            }
        }
    }

    pub fn lower_pure_program_bindings(&mut self, plan: &RuntimePlan) {
        for binding in plan.pure_programs() {
            let Some(function) = self.function_site_function(binding.site()) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    binding.program().to_string(),
                    "pure-program function site has no Product AWBC function",
                ));
                continue;
            };
            if self.program.functions.get(function.index()).is_none() {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    binding.program().to_string(),
                    "pure-program binding references a missing Product AWBC function",
                ));
                continue;
            }
            self.program.pure_programs.push(AwbcPureProgramBinding {
                program: binding.program(),
                function,
                function_type: binding.function_type(),
                input_types: binding.input_types().to_vec(),
                result_type: binding.result_type(),
            });
        }
    }

    pub fn take_diagnostics(&mut self) -> Vec<AwbcLowerDiagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    pub fn diagnostic(&mut self, diagnostic: AwbcLowerDiagnostic) {
        self.diagnostics.push(diagnostic);
    }

    pub fn intern_runtime_primitives(&mut self) {
        let _ = self.unit_ty();
        let _ = self.dynamic_ty();
        self.intern_type(AwbcRuntimeTypeShape::Bool);
        self.intern_type(AwbcRuntimeTypeShape::Int(AwbcSignedIntKind::I64));
        self.intern_type(AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::U64));
        self.intern_type(AwbcRuntimeTypeShape::F32);
        self.intern_type(AwbcRuntimeTypeShape::F64);
        self.intern_type(AwbcRuntimeTypeShape::String);
    }

    pub fn intern_dialogue_content_catalog(
        &mut self,
        catalog: &DialogueContentCatalog,
        plan: &RuntimePlan,
    ) {
        for template in catalog.templates() {
            let slot_result = template
                .slots()
                .iter()
                .map(|slot| {
                    let semantic_type = self.semantic_types.get(&slot.semantic_type()).copied().ok_or_else(
                        || AwbcLowerDiagnostic::error(
                            format!("dialogue.template.{}", template.id()),
                            format!(
                                "template slot {} references semantic type {:?} absent from AWBC runtime type inventory",
                                slot.slot(),
                                slot.semantic_type()
                            ),
                        ),
                    )?;
                let role = match slot.role() {
                    RuntimeDialogueValueRole::Interpolation => {
                        AwbcDialogueValueRole::Interpolation
                    }
                    RuntimeDialogueValueRole::Content => AwbcDialogueValueRole::Content,
                    RuntimeDialogueValueRole::Formatted => AwbcDialogueValueRole::Formatted,
                };
                Ok(AwbcDialogueContentSlot {
                    slot: slot.slot(),
                    role,
                    semantic_type,
                })
            })
            .collect::<Result<Vec<_>, AwbcLowerDiagnostic>>();
            let slots = match slot_result {
                Ok(slots) => slots,
                Err(diagnostic) => {
                    self.diagnostic(diagnostic);
                    continue;
                }
            };
            let Some(plan_template) = plan.dialogue_content_templates().get(template.id()) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("dialogue.template.{}", template.id()),
                    "dialogue content template is absent from the runtime plan manifest",
                ));
                continue;
            };
            let effect_result = plan_template
                .effects()
                .iter()
                .map(|effect| {
                    let capture_types = effect
                        .capture_types()
                        .iter()
                        .map(|ty| {
                            self.plan_type(*ty).ok_or_else(|| {
                                AwbcLowerDiagnostic::error(
                                    format!("dialogue.template.{}", template.id()),
                                    format!(
                                        "effect site {} references plan type {ty:?} absent from the AWBC type inventory",
                                        effect.site()
                                    ),
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(AwbcDialogueContentEffectSlot {
                        site: effect.site(),
                        trigger: effect.trigger(),
                        capture_types,
                    })
                })
                .collect::<Result<Vec<_>, AwbcLowerDiagnostic>>();
            let effects = match effect_result {
                Ok(effects) => effects,
                Err(diagnostic) => {
                    self.diagnostic(diagnostic);
                    continue;
                }
            };
            let expected = RuntimeDialogueContentTemplateId::from_zero_based(
                self.program.content_templates.len(),
            );
            if expected != Some(template.id()) {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("dialogue.template.{}", template.id()),
                    "dialogue content template IDs are not canonical and contiguous",
                ));
                continue;
            }
            let authority = AwbcDialogueContentTemplate {
                id: template.id(),
                digest: template.digest(),
                slots,
                effects,
            };
            if let Some(existing) = self
                .program
                .content_templates
                .iter()
                .find(|existing| existing.id == authority.id)
            {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("dialogue.template.{}", template.id()),
                    if existing == &authority {
                        "dialogue content template identity was registered more than once"
                    } else {
                        "dialogue content template identity was registered with conflicting authority"
                    },
                ));
            } else {
                self.program.content_templates.push(authority);
            }
        }
        if !self.options.emit_display_map {
            return;
        }
        for spec in catalog.records() {
            let line = spec.line().public_label().into_string();
            let key = self.intern_string(&line);
            if !self
                .program
                .content_templates
                .iter()
                .any(|template| template.id == spec.template_id())
            {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("dialogue.line.{line}"),
                    "dialogue line references an unregistered content template",
                ));
                continue;
            };
            let application =
                RuntimeDialogueContentApplicationKey::new(spec.line().clone(), spec.template_id());
            let content = match self.intern_content_unit(&application, None) {
                Ok(content) => content,
                Err(error) => {
                    self.diagnostic(error);
                    continue;
                }
            };
            self.program.display_map.push(AwbcDisplayMapEntry {
                content,
                display_key: key,
            });
        }
    }

    pub fn intern_string(&mut self, value: &str) -> AwbcStringId {
        if let Some(id) = self.strings.get(value).copied() {
            return id;
        }
        let id = AwbcStringId(table_index(self.program.strings.len()));
        self.program.strings.push(value.to_owned());
        self.strings.insert(value.to_owned(), id);
        id
    }

    pub fn string(&self, id: AwbcStringId) -> &str {
        self.program
            .strings
            .get(id.index())
            .map(String::as_str)
            .expect("AWBC string IDs are issued by this inventory")
    }

    pub fn dynamic_ty(&self) -> AwbcTypeId {
        self.dynamic_type
    }

    pub fn unit_ty(&self) -> AwbcTypeId {
        self.unit_type
    }

    pub fn bool_ty(&mut self) -> AwbcTypeId {
        self.intern_type(AwbcRuntimeTypeShape::Bool)
    }

    pub fn i64_ty(&mut self) -> AwbcTypeId {
        self.intern_type(AwbcRuntimeTypeShape::Int(AwbcSignedIntKind::I64))
    }

    pub fn string_ty(&mut self) -> AwbcTypeId {
        self.intern_type(AwbcRuntimeTypeShape::String)
    }

    pub fn intern_type(&mut self, shape: AwbcRuntimeTypeShape) -> AwbcTypeId {
        let semantic_identity = self
            .canonical_non_plan_type_identity(&shape)
            .expect("plan-backed AWBC shapes must use intern_semantic_type");
        self.intern_semantic_type(semantic_identity, shape)
            .expect("canonical non-plan AWBC types cannot conflict")
    }

    pub(crate) fn intern_semantic_type(
        &mut self,
        semantic_identity: RuntimeSemanticTypeId,
        shape: AwbcRuntimeTypeShape,
    ) -> Result<AwbcTypeId, AwbcLowerDiagnostic> {
        if let Some(id) = self.semantic_types.get(&semantic_identity).copied() {
            if self
                .program
                .runtime_types
                .get(id.index())
                .is_some_and(|row| row.shape() == &shape)
            {
                return Ok(id);
            }
            return Err(AwbcLowerDiagnostic::error(
                format!("type.{semantic_identity:?}"),
                "one semantic type identity projects to conflicting AWBC shapes",
            ));
        }
        let id = AwbcTypeId(table_index(self.program.runtime_types.len()));
        self.program
            .runtime_types
            .push(AwbcRuntimeType::new(semantic_identity, shape));
        self.semantic_types.insert(semantic_identity, id);
        Ok(id)
    }

    pub(crate) fn plan_type(&self, plan_type: RuntimePlanTypeId) -> Option<AwbcTypeId> {
        self.plan_types.get(&plan_type).copied()
    }

    pub(crate) fn semantic_type(
        &self,
        semantic_identity: RuntimeSemanticTypeId,
    ) -> Option<AwbcTypeId> {
        self.semantic_types.get(&semantic_identity).copied()
    }

    pub(crate) fn reserve_plan_type(
        &mut self,
        plan_type: RuntimePlanTypeId,
        semantic_identity: RuntimeSemanticTypeId,
    ) -> Result<AwbcTypeId, AwbcLowerDiagnostic> {
        if self.plan_types.contains_key(&plan_type) {
            return Err(AwbcLowerDiagnostic::error(
                format!("type.{plan_type}"),
                "RuntimePlan type was reserved more than once",
            ));
        }
        let awbc_type = if let Some(existing) = self.semantic_types.get(&semantic_identity) {
            *existing
        } else {
            let index = self
                .program
                .runtime_types
                .len()
                .checked_add(self.reserved_types.len())
                .and_then(|index| u32::try_from(index).ok())
                .ok_or_else(|| {
                    AwbcLowerDiagnostic::error(
                        format!("type.{plan_type}"),
                        "AWBC runtime type identity space is exhausted",
                    )
                })?;
            let id = AwbcTypeId(index);
            self.semantic_types.insert(semantic_identity, id);
            self.reserved_types.insert(id, semantic_identity);
            id
        };
        self.plan_types.insert(plan_type, awbc_type);
        Ok(awbc_type)
    }

    pub(crate) fn define_plan_type(
        &mut self,
        plan_type: RuntimePlanTypeId,
        shape: AwbcRuntimeTypeShape,
        scope: arcweft_core::plan::RuntimeTypeScope,
        nominal_declaration: Option<&arcweft_core::entry::RuntimeNominalDeclarationId>,
        data_codec: Option<arcweft_core::entry::RuntimeCodecUse>,
        data_codec_arguments: Option<Vec<arcweft_core::entry::RuntimeCodecUse>>,
        length_invariants: &[arcweft_core::entry::RuntimeRecordLengthInvariant],
    ) -> Result<(), AwbcLowerDiagnostic> {
        let awbc_type = self.plan_type(plan_type).ok_or_else(|| {
            AwbcLowerDiagnostic::error(
                format!("type.{plan_type}"),
                "RuntimePlan type has no reserved AWBC identity",
            )
        })?;
        if let Some(existing) = self.program.runtime_types.get(awbc_type.index()).cloned() {
            if existing.shape() != &shape || existing.scope() != &scope {
                return Err(AwbcLowerDiagnostic::error(
                    format!("type.{plan_type}"),
                    "plan semantic identity conflicts with a canonical AWBC type shape",
                ));
            }
            let mut updated = existing;
            if let Some(declaration) = nominal_declaration {
                if updated
                    .nominal_declaration()
                    .is_some_and(|actual| actual != declaration)
                {
                    return Err(AwbcLowerDiagnostic::error(
                        format!("type.{plan_type}"),
                        "plan semantic identity conflicts with its canonical AWBC nominal declaration",
                    ));
                }
                updated = updated.with_nominal_declaration(declaration.clone());
            }
            if let Some(codec) = data_codec {
                if updated.data_codec().is_some_and(|actual| actual != &codec) {
                    return Err(AwbcLowerDiagnostic::error(
                        format!("type.{plan_type}"),
                        "plan semantic identity conflicts with its canonical AWBC codec use",
                    ));
                }
                if updated.data_codec().is_none() {
                    updated = updated.with_data_codec(codec);
                }
            }
            if let Some(arguments) = data_codec_arguments {
                if updated
                    .data_codec_arguments()
                    .is_some_and(|actual| actual != arguments.as_slice())
                {
                    return Err(AwbcLowerDiagnostic::error(
                        format!("type.{plan_type}"),
                        "plan semantic identity conflicts with its canonical AWBC codec arguments",
                    ));
                }
                if updated.data_codec_arguments().is_none() {
                    updated = updated.with_data_codec_arguments(arguments);
                }
            }
            if !updated.length_invariants().is_empty()
                && updated.length_invariants() != length_invariants
            {
                return Err(AwbcLowerDiagnostic::error(
                    format!("type.{plan_type}"),
                    "plan semantic identity conflicts with its canonical AWBC record invariant",
                ));
            }
            updated = updated.with_length_invariants(length_invariants);
            self.program.runtime_types[awbc_type.index()] = updated;
            return Ok(());
        }
        let semantic_identity = self
            .reserved_types
            .get(&awbc_type)
            .copied()
            .ok_or_else(|| {
                AwbcLowerDiagnostic::error(
                    format!("type.{plan_type}"),
                    "reserved AWBC runtime type owner is absent",
                )
            })?;
        let mut row = AwbcRuntimeType::new(semantic_identity, shape)
            .with_scope(scope)
            .with_length_invariants(length_invariants);
        if let Some(declaration) = nominal_declaration {
            row = row.with_nominal_declaration(declaration.clone());
        }
        if let Some(codec) = data_codec {
            row = row.with_data_codec(codec);
        }
        if let Some(arguments) = data_codec_arguments {
            row = row.with_data_codec_arguments(arguments);
        }
        if self.pending_types.insert(awbc_type, row).is_some() {
            return Err(AwbcLowerDiagnostic::error(
                format!("type.{plan_type}"),
                "reserved AWBC runtime type was defined more than once",
            ));
        }
        Ok(())
    }

    pub(crate) fn commit_plan_types(&mut self) -> Result<(), AwbcLowerDiagnostic> {
        if self.pending_types.len() != self.reserved_types.len() {
            return Err(AwbcLowerDiagnostic::error(
                "runtime_types",
                "AWBC type preflight left one or more reserved rows undefined",
            ));
        }
        let expected_start = self.program.runtime_types.len();
        for (offset, (id, row)) in std::mem::take(&mut self.pending_types)
            .into_iter()
            .enumerate()
        {
            if id.index() != expected_start + offset {
                return Err(AwbcLowerDiagnostic::error(
                    "runtime_types",
                    "AWBC type preflight produced a non-contiguous row reservation",
                ));
            }
            self.program.runtime_types.push(row);
        }
        self.reserved_types.clear();
        Ok(())
    }

    fn canonical_non_plan_type_identity(
        &self,
        shape: &AwbcRuntimeTypeShape,
    ) -> Option<RuntimeSemanticTypeId> {
        let checked = match shape {
            AwbcRuntimeTypeShape::Unit => RuntimeCheckedType::Unit,
            AwbcRuntimeTypeShape::Bool => RuntimeCheckedType::Bool,
            AwbcRuntimeTypeShape::Int(kind) => RuntimeCheckedType::Signed(match kind {
                AwbcSignedIntKind::I8 => arcweft_core::value::RuntimeSignedIntWidth::I8,
                AwbcSignedIntKind::I16 => arcweft_core::value::RuntimeSignedIntWidth::I16,
                AwbcSignedIntKind::I32 => arcweft_core::value::RuntimeSignedIntWidth::I32,
                AwbcSignedIntKind::I64 => arcweft_core::value::RuntimeSignedIntWidth::I64,
                AwbcSignedIntKind::I128 => arcweft_core::value::RuntimeSignedIntWidth::I128,
                AwbcSignedIntKind::ISize => arcweft_core::value::RuntimeSignedIntWidth::ISize,
            }),
            AwbcRuntimeTypeShape::UInt(kind) => RuntimeCheckedType::Unsigned(match kind {
                AwbcUnsignedIntKind::U8 => arcweft_core::value::RuntimeUnsignedIntWidth::U8,
                AwbcUnsignedIntKind::U16 => arcweft_core::value::RuntimeUnsignedIntWidth::U16,
                AwbcUnsignedIntKind::U32 => arcweft_core::value::RuntimeUnsignedIntWidth::U32,
                AwbcUnsignedIntKind::U64 => arcweft_core::value::RuntimeUnsignedIntWidth::U64,
                AwbcUnsignedIntKind::U128 => arcweft_core::value::RuntimeUnsignedIntWidth::U128,
                AwbcUnsignedIntKind::USize => arcweft_core::value::RuntimeUnsignedIntWidth::USize,
            }),
            AwbcRuntimeTypeShape::F32 => RuntimeCheckedType::F32,
            AwbcRuntimeTypeShape::F64 => RuntimeCheckedType::F64,
            AwbcRuntimeTypeShape::String => RuntimeCheckedType::String,
            AwbcRuntimeTypeShape::Color => RuntimeCheckedType::Color,
            AwbcRuntimeTypeShape::Char => RuntimeCheckedType::Char,
            AwbcRuntimeTypeShape::Duration => RuntimeCheckedType::Duration,
            AwbcRuntimeTypeShape::Progress => RuntimeCheckedType::Progress,
            AwbcRuntimeTypeShape::EntityRef(reference) => RuntimeCheckedType::EntityReference(
                reference
                    .as_ref()
                    .map(|child| self.program.runtime_types[child.index()].semantic_identity()),
            ),
            AwbcRuntimeTypeShape::AgentValue => RuntimeCheckedType::AgentValue,
            AwbcRuntimeTypeShape::Bytes => RuntimeCheckedType::Bytes,
            AwbcRuntimeTypeShape::Never => RuntimeCheckedType::Never,
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::Leaf(agent)) => {
                RuntimeCheckedType::Agent(arcweft_core::plan::RuntimeAgentTypeProjection::try_leaf(
                    *agent,
                )?)
            }
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::Probe(_)) => return None,
            AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::DataShape(_)) => return None,
            AwbcRuntimeTypeShape::Dynamic => {
                return Some(AwbcSyntheticRuntimeTypeKind::Dynamic.semantic_identity());
            }
            shape @ (AwbcRuntimeTypeShape::MatrixF32
            | AwbcRuntimeTypeShape::MatrixF64
            | AwbcRuntimeTypeShape::TensorF32
            | AwbcRuntimeTypeShape::TensorF64) => RuntimeCheckedType::DenseNumeric(
                shape
                    .dense_numeric_type()
                    .expect("matched dense type family"),
            ),
            AwbcRuntimeTypeShape::Record { public_id, fields } => {
                let public_id = public_id.map(|id| self.string(id).to_owned());
                let fields = fields
                    .iter()
                    .map(|field| {
                        let semantic_identity = self
                            .program
                            .runtime_types
                            .get(field.ty.index())?
                            .semantic_identity();
                        Some((self.string(field.name?).to_owned(), semantic_identity))
                    })
                    .collect::<Option<Vec<_>>>()?;
                return Some(
                    AwbcStructuralRuntimeTypeKind::Record { public_id, fields }.semantic_identity(),
                );
            }
            AwbcRuntimeTypeShape::BoundType(_)
            | AwbcRuntimeTypeShape::PresentationResource(_)
            | AwbcRuntimeTypeShape::Tuple(_)
            | AwbcRuntimeTypeShape::Sequence { .. }
            | AwbcRuntimeTypeShape::Variant { .. }
            | AwbcRuntimeTypeShape::Choice(_)
            | AwbcRuntimeTypeShape::Nominal { .. }
            | AwbcRuntimeTypeShape::NominalRecord { .. }
            | AwbcRuntimeTypeShape::Opaque { .. }
            | AwbcRuntimeTypeShape::Range(_)
            | AwbcRuntimeTypeShape::Iterator(_)
            | AwbcRuntimeTypeShape::Array { .. }
            | AwbcRuntimeTypeShape::Map { .. }
            | AwbcRuntimeTypeShape::Need(_)
            | AwbcRuntimeTypeShape::Task(_)
            | AwbcRuntimeTypeShape::Traversal { .. }
            | AwbcRuntimeTypeShape::Stream { .. }
            | AwbcRuntimeTypeShape::Shared(_)
            | AwbcRuntimeTypeShape::Reference(_)
            | AwbcRuntimeTypeShape::Function { .. } => return None,
        };
        Some(checked.semantic_identity_digest())
    }

    pub fn intern_effect_set(&mut self, effects: &RuntimeEffectSet) -> AwbcEffectSetId {
        let ids = effects
            .iter()
            .map(|effect| self.intern_string(effect.as_str()))
            .collect::<Vec<_>>();
        if let Some((index, _)) = self
            .program
            .effect_sets
            .iter()
            .enumerate()
            .find(|(_, candidate)| candidate.effects == ids)
        {
            return AwbcEffectSetId(table_index(index));
        }
        let id = AwbcEffectSetId(table_index(self.program.effect_sets.len()));
        self.program
            .effect_sets
            .push(AwbcEffectSet { effects: ids });
        id
    }

    pub fn intern_signature(
        &mut self,
        params: Vec<AwbcTypeId>,
        result: Option<AwbcTypeId>,
        effects: AwbcEffectSetId,
    ) -> AwbcSignatureId {
        let key = format!("{params:?}->{result:?}/{effects:?}");
        if let Some(id) = self.signatures.get(&key).copied() {
            return id;
        }
        let id = AwbcSignatureId(table_index(self.program.signatures.len()));
        self.program.signatures.push(AwbcSignature {
            params,
            result,
            effects,
        });
        self.signatures.insert(key, id);
        id
    }

    pub fn intern_unit_signature(&mut self) -> AwbcSignatureId {
        self.intern_signature(Vec::new(), None, AwbcEffectSetId(0))
    }

    pub fn intern_frame_layout(
        &mut self,
        owner: AwbcFunctionId,
        layout: AwbcFrameLayout,
    ) -> AwbcFrameLayoutId {
        if let Some(id) = self.frame_layouts.get(&owner).copied() {
            if self.program.frame_layouts[id.index()] != layout {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("function {}", owner.0),
                    "one function owner has conflicting frame layouts",
                ));
            }
            return id;
        }
        let id = AwbcFrameLayoutId(table_index(self.program.frame_layouts.len()));
        self.program.frame_layouts.push(layout);
        self.frame_layouts.insert(owner, id);
        id
    }

    pub fn constant_runtime_value(&mut self, value: &RuntimeValue) -> AwbcConstantId {
        let key = format!("runtime:{value:?}");
        if let Some(id) = self.constants.get(&key).copied() {
            return id;
        }
        let constant = self.runtime_value_constant(value);
        let id = AwbcConstantId(table_index(self.program.constants.len()));
        self.program.constants.push(constant);
        self.constants.insert(key, id);
        id
    }

    /// Interns one accepted runtime value under its exact plan-owned type row.
    /// Container and owner-bearing constants recursively retain that row's
    /// child coordinates instead of inferring a parallel type from the value.
    pub(crate) fn constant_runtime_value_typed(
        &mut self,
        value: &RuntimeValue,
        ty: AwbcTypeId,
    ) -> AwbcConstantId {
        let key = format!("runtime-typed:{}:{value:?}", ty.0);
        if let Some(id) = self.constants.get(&key).copied() {
            return id;
        }
        let constant = self.runtime_value_constant_typed(value, ty);
        let id = AwbcConstantId(table_index(self.program.constants.len()));
        self.program.constants.push(constant);
        self.constants.insert(key, id);
        id
    }

    pub fn constant_string(&mut self, value: &str) -> AwbcConstantId {
        let key = format!("string:{value}");
        if let Some(id) = self.constants.get(&key).copied() {
            return id;
        }
        let id = AwbcConstantId(table_index(self.program.constants.len()));
        let string = self.intern_string(value);
        self.program.constants.push(AwbcConstant::String(string));
        self.constants.insert(key, id);
        id
    }

    pub fn constant_bytes(&mut self, value: &[u8]) -> AwbcConstantId {
        let key = format!("bytes:{value:02x?}");
        if let Some(id) = self.constants.get(&key).copied() {
            return id;
        }
        let id = AwbcConstantId(table_index(self.program.constants.len()));
        self.program
            .constants
            .push(AwbcConstant::Bytes(value.to_vec()));
        self.constants.insert(key, id);
        id
    }

    pub fn constant_unit(&mut self) -> AwbcConstantId {
        let key = "unit".to_owned();
        if let Some(id) = self.constants.get(&key).copied() {
            return id;
        }
        let id = AwbcConstantId(table_index(self.program.constants.len()));
        self.program.constants.push(AwbcConstant::Unit);
        self.constants.insert(key, id);
        id
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive conversion owns the complete runtime-value constant vocabulary"
    )]
    fn runtime_value_constant(&mut self, value: &RuntimeValue) -> AwbcConstant {
        match value {
            RuntimeValue::Unit => AwbcConstant::Unit,
            RuntimeValue::Bool(value) => AwbcConstant::Bool(*value),
            RuntimeValue::Int(value) => signed_constant(*value),
            RuntimeValue::UInt(value) => unsigned_constant(*value),
            RuntimeValue::F32(value) => AwbcConstant::F32Bits(value.to_bits()),
            RuntimeValue::F64(value) => AwbcConstant::F64Bits(value.to_bits()),
            RuntimeValue::String(value) => AwbcConstant::String(self.intern_string(value)),
            RuntimeValue::Color(value) => AwbcConstant::Color(*value),
            RuntimeValue::Char(value) => AwbcConstant::Char(u32::from(*value)),
            RuntimeValue::Duration(value) => AwbcConstant::DurationNanos(value.as_nanos()),
            RuntimeValue::EntityRef(value) => AwbcConstant::EntityRef(value.clone()),
            RuntimeValue::Tuple(items) => AwbcConstant::Tuple(
                items
                    .iter()
                    .map(|item| self.constant_runtime_value(item))
                    .collect(),
            ),
            RuntimeValue::Seq(seq) => AwbcConstant::Sequence(
                seq.clone()
                    .into_values()
                    .iter()
                    .map(|item| self.constant_runtime_value(item))
                    .collect(),
            ),
            RuntimeValue::Record(fields) => {
                // Producer-owned untyped payloads retain their real record
                // coordinates and names even though their child values have
                // no source type annotation. Typed constants use the admitted
                // plan rows in runtime_value_constant_typed instead.
                let layout = fields
                    .iter()
                    .map(|field| arcweft_core::awbc::schema::AwbcRecordField {
                        field: field.field(),
                        name: Some(self.intern_string(field.name())),
                        ty: self.dynamic_ty(),
                    })
                    .collect();
                let ty = self.intern_type(AwbcRuntimeTypeShape::Record {
                    public_id: None,
                    fields: layout,
                });
                AwbcConstant::Record {
                    ty,
                    fields: fields
                        .iter()
                        .map(|field| self.constant_runtime_value(field.value()))
                        .collect(),
                }
            }
            RuntimeValue::NominalRecord(record) => {
                panic!(
                    "nominal runtime record `{}` cannot be encoded as an AWBC constant before \
                     its nominal schema is registered",
                    record.type_id().as_str()
                )
            }
            RuntimeValue::Opaque(opaque) => {
                assert_eq!(
                    opaque.persistence(),
                    arcweft_core::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
                    "snapshot-only opaque handles cannot enter the AWBC constant pool"
                );
                assert_eq!(
                    opaque.value_class(),
                    arcweft_core::value::RuntimeOpaqueValueClass::Plain,
                    "affine opaque handles cannot enter the AWBC constant pool"
                );
                panic!(
                    "runtime opaque value `{}` requires an exact accepted type row",
                    opaque.producer().as_str()
                )
            }
            RuntimeValue::Reduction(_) => {
                panic!("runtime reduction state cannot be encoded as an AWBC constant")
            }
            RuntimeValue::NeedHandle(_) => {
                panic!("runtime Need handle cannot be encoded as an AWBC constant")
            }
            RuntimeValue::PresentationResource(_) => {
                panic!("runtime presentation resource cannot be encoded as an AWBC constant")
            }
            RuntimeValue::Progress(_) => {
                panic!("runtime Progress publications cannot be encoded as AWBC constants")
            }
            RuntimeValue::Agent(value) => panic!(
                "typed Agent runtime value `{}` must be produced by AWBC MakeAgent and cannot be encoded as a constant",
                value.label()
            ),
            RuntimeValue::Variant(variant) => panic!(
                "runtime variant `{:?}` case {} `{}` requires a checked RuntimeExpr::Variant type and cannot be encoded through the type-erased constant API",
                variant.owner(),
                variant.ordinal(),
                variant.name()
            ),
            RuntimeValue::Range(range) => self.range_constant(range),
            RuntimeValue::Iterator(_) => {
                panic!("runtime iterator state cannot be encoded as an AWBC constant")
            }
            RuntimeValue::Callable(_) => {
                panic!("runtime callable state cannot be encoded as an AWBC constant")
            }
            value @ (RuntimeValue::MatrixF32(_)
            | RuntimeValue::MatrixF64(_)
            | RuntimeValue::TensorF32(_)
            | RuntimeValue::TensorF64(_)) => AwbcConstant::DenseNumeric(
                arcweft_core::math::RuntimeDenseNumericPayload::try_from(value)
                    .expect("admitted dense value retains portable shape and storage"),
            ),
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "the typed constant projection exhaustively preserves container child coordinates"
    )]
    fn runtime_value_constant_typed(
        &mut self,
        value: &RuntimeValue,
        ty: AwbcTypeId,
    ) -> AwbcConstant {
        let row = self
            .program
            .runtime_types
            .get(ty.index())
            .cloned()
            .expect("typed constants use a committed AWBC runtime type row");
        match (value, row.shape()) {
            (RuntimeValue::Tuple(values), AwbcRuntimeTypeShape::Tuple(items)) => {
                assert_eq!(
                    values.len(),
                    items.len(),
                    "accepted tuple constant must match its exact AWBC type arity"
                );
                AwbcConstant::Tuple(
                    values
                        .iter()
                        .zip(items)
                        .map(|(value, item)| self.constant_runtime_value_typed(value, *item))
                        .collect(),
                )
            }
            (RuntimeValue::Seq(values), AwbcRuntimeTypeShape::Sequence { item, .. }) => {
                AwbcConstant::Sequence(
                    values
                        .clone()
                        .into_values()
                        .iter()
                        .map(|value| self.constant_runtime_value_typed(value, *item))
                        .collect(),
                )
            }
            (RuntimeValue::Seq(values), AwbcRuntimeTypeShape::Array { item, length }) => {
                assert_eq!(
                    u64::try_from(values.len()).ok(),
                    length.constant(),
                    "accepted array constant must match its exact AWBC length"
                );
                AwbcConstant::Sequence(
                    values
                        .clone()
                        .into_values()
                        .iter()
                        .map(|value| self.constant_runtime_value_typed(value, *item))
                        .collect(),
                )
            }
            (RuntimeValue::Record(values), AwbcRuntimeTypeShape::Record { fields, .. }) => {
                assert_eq!(
                    values.len(),
                    fields.len(),
                    "accepted record constant must match its exact AWBC field count"
                );
                for (value, field) in values.iter().zip(fields) {
                    assert_eq!(
                        value.name(),
                        self.string(
                            field
                                .name
                                .expect("accepted anonymous record fields are named")
                        ),
                        "accepted record constant must match its exact AWBC field order"
                    );
                }
                AwbcConstant::Record {
                    ty,
                    fields: values
                        .iter()
                        .zip(fields)
                        .map(|(value, field)| {
                            self.constant_runtime_value_typed(value.value(), field.ty)
                        })
                        .collect(),
                }
            }
            (
                RuntimeValue::NominalRecord(value),
                AwbcRuntimeTypeShape::NominalRecord {
                    public_id,
                    layout,
                    fields,
                    ..
                },
            ) => {
                assert_eq!(
                    value.type_id().as_str(),
                    self.string(*public_id),
                    "accepted nominal record constant must retain its exact nominal owner"
                );
                assert_eq!(
                    value.layout().as_bytes(),
                    layout,
                    "accepted nominal record constant must retain its exact layout"
                );
                assert_eq!(
                    value.fields().len(),
                    fields.len(),
                    "accepted nominal record constant must match its exact field count"
                );
                AwbcConstant::Record {
                    ty,
                    fields: value
                        .fields()
                        .iter()
                        .zip(fields)
                        .map(|(value, field)| self.constant_runtime_value_typed(value, field.ty))
                        .collect(),
                }
            }
            (
                RuntimeValue::Variant(variant),
                AwbcRuntimeTypeShape::Variant {
                    owner: expected_owner,
                    cases,
                    ..
                },
            ) => {
                let owner_matches = match (variant.owner(), expected_owner) {
                    (
                        RuntimeVariantIdentity::Nominal {
                            nominal,
                            semantic_identity,
                            layout,
                        },
                        AwbcVariantIdentity::Nominal {
                            public_id,
                            layout: expected_layout,
                        },
                    ) => {
                        nominal.as_str() == self.string(*public_id)
                            && *semantic_identity == row.semantic_identity()
                            && layout.as_bytes() == expected_layout
                    }
                    (
                        RuntimeVariantIdentity::Builtin(runtime),
                        AwbcVariantIdentity::Builtin(awbc),
                    ) => runtime == awbc,
                    _ => false,
                };
                assert!(
                    owner_matches,
                    "accepted variant constant must retain its exact AWBC owner"
                );
                let ordinal = variant.ordinal();
                let case = usize::try_from(ordinal)
                    .ok()
                    .and_then(|ordinal| cases.get(ordinal))
                    .expect("accepted variant constant ordinal exists in its exact AWBC type");
                assert_eq!(
                    variant.name(),
                    self.string(case.name),
                    "accepted variant constant must retain its exact case name"
                );
                let payload = match (variant.payload(), case.payload) {
                    (Some(value), Some(payload_ty)) => {
                        Some(self.constant_runtime_value_typed(value, payload_ty))
                    }
                    (None, None) => None,
                    _ => panic!(
                        "accepted variant constant payload must match its exact AWBC case schema"
                    ),
                };
                AwbcConstant::Variant {
                    ty,
                    case: ordinal,
                    payload,
                }
            }
            (RuntimeValue::Opaque(value), AwbcRuntimeTypeShape::Opaque { arguments, .. }) => {
                let owner = row
                    .try_opaque_owner(&self.program.strings)
                    .expect("accepted AWBC opaque owner has a valid producer identity")
                    .expect("typed opaque constant references an opaque row");
                assert!(
                    owner.accepts_opaque_value(value),
                    "accepted opaque constant must retain its exact AWBC owner"
                );
                assert_eq!(
                    value.persistence(),
                    arcweft_core::value::RuntimeOpaquePersistence::ConstantAndSnapshot,
                    "snapshot-only opaque handles cannot enter the AWBC constant pool"
                );
                assert_eq!(
                    value.value_class(),
                    arcweft_core::value::RuntimeOpaqueValueClass::Plain,
                    "affine opaque handles cannot enter the AWBC constant pool"
                );
                let payload = match arguments.as_slice() {
                    [payload_ty] => self.constant_runtime_value_typed(value.payload(), *payload_ty),
                    [] => self.constant_runtime_value(value.payload()),
                    _ => panic!(
                        "opaque constant payload schema must have zero or one exact type argument"
                    ),
                };
                AwbcConstant::Opaque { ty, payload }
            }
            (value, AwbcRuntimeTypeShape::Choice(alternatives)) => {
                let mut accepted = alternatives.iter().copied().filter(|alternative| {
                    self.program
                        .checked_type(*alternative)
                        .is_ok_and(|checked| checked.accepts_value(value))
                });
                let selected = accepted
                    .next()
                    .expect("accepted choice constant matches one exact alternative");
                assert!(
                    accepted.next().is_none(),
                    "accepted choice constant must have one unambiguous exact alternative"
                );
                self.runtime_value_constant_typed(value, selected)
            }
            (RuntimeValue::EntityRef(reference), AwbcRuntimeTypeShape::EntityRef(expected))
                if expected.accepts(reference) =>
            {
                self.runtime_value_constant(value)
            }
            (RuntimeValue::Unit, AwbcRuntimeTypeShape::Unit)
            | (RuntimeValue::Bool(_), AwbcRuntimeTypeShape::Bool)
            | (RuntimeValue::F32(_), AwbcRuntimeTypeShape::F32)
            | (RuntimeValue::F64(_), AwbcRuntimeTypeShape::F64)
            | (RuntimeValue::String(_), AwbcRuntimeTypeShape::String)
            | (RuntimeValue::Color(_), AwbcRuntimeTypeShape::Color)
            | (RuntimeValue::Char(_), AwbcRuntimeTypeShape::Char)
            | (RuntimeValue::Duration(_), AwbcRuntimeTypeShape::Duration)
            | (RuntimeValue::MatrixF32(_), AwbcRuntimeTypeShape::MatrixF32)
            | (RuntimeValue::MatrixF64(_), AwbcRuntimeTypeShape::MatrixF64)
            | (RuntimeValue::TensorF32(_), AwbcRuntimeTypeShape::TensorF32)
            | (RuntimeValue::TensorF64(_), AwbcRuntimeTypeShape::TensorF64)
            | (RuntimeValue::Range(_), AwbcRuntimeTypeShape::Range(_)) => {
                self.runtime_value_constant(value)
            }
            (RuntimeValue::Int(value), AwbcRuntimeTypeShape::Int(kind))
                if signed_kind(*value) == *kind =>
            {
                signed_constant(*value)
            }
            (RuntimeValue::UInt(value), AwbcRuntimeTypeShape::UInt(kind))
                if unsigned_kind(*value) == *kind =>
            {
                unsigned_constant(*value)
            }
            (_, AwbcRuntimeTypeShape::Dynamic) => self.runtime_value_constant(value),
            _ => panic!(
                "accepted runtime constant does not match its exact AWBC type row {}",
                ty.0
            ),
        }
    }

    fn range_constant(&mut self, range: &RuntimeRange) -> AwbcConstant {
        match range {
            RuntimeRange::Int {
                start,
                end,
                inclusive,
            } => AwbcConstant::Range {
                start: start.map(|value| self.constant_runtime_value(&RuntimeValue::Int(value))),
                end: end.map(|value| self.constant_runtime_value(&RuntimeValue::Int(value))),
                inclusive: *inclusive,
            },
            RuntimeRange::UInt {
                start,
                end,
                inclusive,
            } => AwbcConstant::Range {
                start: start.map(|value| self.constant_runtime_value(&RuntimeValue::UInt(value))),
                end: end.map(|value| self.constant_runtime_value(&RuntimeValue::UInt(value))),
                inclusive: *inclusive,
            },
        }
    }

    pub fn intern_pattern(&mut self, pattern: AwbcPattern) -> AwbcPatternId {
        let id = AwbcPatternId(table_index(self.program.patterns.len()));
        self.program.patterns.push(pattern);
        id
    }

    pub fn push_instruction(&mut self, instruction: AwbcInstruction) -> AwbcInstructionId {
        let id = AwbcInstructionId(table_index(self.program.instructions.len()));
        self.program.instructions.push(instruction);
        id
    }

    pub fn push_block(&mut self, block: AwbcBlock) -> AwbcBlockId {
        let id = AwbcBlockId(table_index(self.program.blocks.len()));
        self.program.blocks.push(block);
        id
    }

    pub(crate) fn begin_function_blocks(
        &mut self,
        owner: AwbcFunctionId,
        entry_safe_point: AwbcSafePointKind,
    ) -> AwbcBlockId {
        let entry = AwbcBlockId(table_index(self.program.blocks.len()));
        self.block_emission = Some(BlockEmission {
            owner,
            entry,
            entry_safe_point,
            instruction_start: table_index(self.program.instructions.len()),
        });
        entry
    }

    pub(crate) fn close_function_block(
        &mut self,
        terminator: AwbcTerminator,
        safe_point: AwbcSafePointKind,
    ) -> AwbcBlockId {
        let emission = self
            .block_emission
            .as_mut()
            .expect("function block context is established");
        let id = AwbcBlockId(table_index(self.program.blocks.len()));
        let end = table_index(self.program.instructions.len());
        let block = AwbcBlock {
            owner: emission.owner,
            instructions: AwbcTableRange::new(
                emission.instruction_start,
                end - emission.instruction_start,
            ),
            terminator,
            safe_point: if id == emission.entry {
                emission.entry_safe_point
            } else {
                safe_point
            },
            source_map: None,
        };
        emission.instruction_start = end;
        self.push_block(block)
    }

    pub(crate) fn reopen_function_block(&mut self) -> AwbcBlockId {
        self.block_emission
            .as_mut()
            .expect("function block context is established")
            .instruction_start = table_index(self.program.instructions.len());
        AwbcBlockId(table_index(self.program.blocks.len()))
    }

    pub fn push_resume_point(&mut self, resume: AwbcResumePoint) -> AwbcResumePointId {
        let id = AwbcResumePointId(table_index(self.program.resume_points.len()));
        self.program.resume_points.push(resume);
        id
    }

    pub fn push_function(&mut self, function: AwbcFunction) -> AwbcFunctionId {
        let id = AwbcFunctionId(table_index(self.program.functions.len()));
        self.program.functions.push(function);
        id
    }

    pub fn reserve_function_slot(
        &mut self,
        definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity,
    ) -> AwbcFunctionId {
        let id = AwbcFunctionId(table_index(self.program.functions.len()));
        self.program.functions.push(AwbcFunction {
            definition,
            semantic_role: arcweft_core::plan::RuntimeFunctionSemanticRole::Ordinary,
            public_id: None,
            kind: AwbcFunctionKind::Synthetic,
            signature: AwbcSignatureId::default(),
            type_context: None,
            input_ownership: Vec::new(),
            frame_layout: AwbcFrameLayoutId::default(),
            blocks: AwbcTableRange::new(0, 0),
            entry_block: AwbcBlockId::default(),
            flags: AwbcFunctionFlags::empty(),
        });
        id
    }

    /// Registers a Flow routing label for the same already-issued function row.
    pub fn bind_flow_function(&mut self, flow: &FlowRuntimeId, function: AwbcFunctionId) {
        self.flow_functions.insert(flow.clone(), function);
    }

    pub fn replace_function(
        &mut self,
        id: AwbcFunctionId,
        function: AwbcFunction,
    ) -> AwbcFunctionId {
        if let Some(slot) = self.program.functions.get_mut(id.index()) {
            *slot = function;
        } else {
            debug_assert_eq!(id.index(), self.program.functions.len());
            self.program.functions.push(function);
        }
        id
    }

    pub fn flow_function(&self, flow: &FlowRuntimeId) -> Option<AwbcFunctionId> {
        self.flow_functions.get(flow).copied()
    }

    pub(crate) fn record_trait_method(
        &mut self,
        method: RuntimeTraitMethodId,
        lowered: AwbcTraitMethodId,
    ) {
        self.trait_methods.insert(method, lowered);
    }

    pub(crate) fn trait_method(&self, method: RuntimeTraitMethodId) -> Option<AwbcTraitMethodId> {
        self.trait_methods.get(&method).copied()
    }

    pub fn function_site_function(&self, site: RuntimeFunctionSiteId) -> Option<AwbcFunctionId> {
        self.function_sites.get(&site).copied()
    }

    pub fn reserve_function_site_slot(
        &mut self,
        site: RuntimeFunctionSiteId,
        definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity,
    ) -> AwbcFunctionId {
        if let Some(function) = self.function_site_function(site) {
            return function;
        }
        let function = self.reserve_function_slot(definition);
        self.function_sites.insert(site, function);
        function
    }

    pub(crate) fn push_pending_closure(&mut self, closure: PendingAwbcClosure) {
        self.pending_closures.push(closure);
    }

    pub(crate) fn pop_pending_closure(&mut self) -> Option<PendingAwbcClosure> {
        self.pending_closures.pop()
    }

    pub fn intern_content_unit(
        &mut self,
        application: &RuntimeDialogueContentApplicationKey,
        group: Option<AwbcLineTaskGroupId>,
    ) -> Result<AwbcContentUnitId, AwbcLowerDiagnostic> {
        let public_id = application.line().public_label().into_string();
        let template = application.template();
        if !self
            .program
            .content_templates
            .iter()
            .any(|candidate| candidate.id == template)
        {
            return Err(AwbcLowerDiagnostic::error(
                format!("dialogue.template.{template}"),
                "content unit references a template that was not admitted into the AWBC template table",
            ));
        }
        if let Some((index, _)) = self
            .program
            .content_units
            .iter()
            .enumerate()
            .find(|(_, unit)| self.string(unit.public_id) == public_id && unit.template == template)
        {
            return Ok(AwbcContentUnitId(table_index(index)));
        }
        let id = AwbcContentUnitId(table_index(self.program.content_units.len()));
        let public_id = self.intern_string(&public_id);
        self.program.content_units.push(AwbcContentUnit {
            public_id,
            template,
            marks: Vec::new(),
            effect_site_count: 0,
            line_task_group: group,
            display: None,
            source: None,
            resources: Vec::new(),
        });
        Ok(id)
    }

    pub(crate) fn dialogue_template_manifest(
        &self,
        template: RuntimeDialogueContentTemplateId,
    ) -> Option<&AwbcDialogueContentTemplate> {
        self.program
            .content_templates
            .iter()
            .find(|candidate| candidate.id == template)
    }

    pub fn intern_effect(&mut self, effect: &LineEffectRequest) -> AwbcEffectPlanId {
        if let LineEffectRequest::Audio(command) = effect {
            let command = constant_audio_command(self, command, "line_task.audio");
            return self.intern_audio_effect(command, 0);
        }
        let kind = effect_kind(effect);
        let signature = self.intern_unit_signature();
        let capability = effect_capability(effect).map(|capability| self.intern_string(capability));
        let static_args = effect_static_args(self, effect);
        self.intern_effect_plan(AwbcEffectPlan {
            signature,
            capability,
            payload: arcweft_core::awbc::schema::AwbcEffectPayload::try_from((kind, static_args))
                .expect("constant effect kind has a static payload"),
            resources: Vec::new(),
        })
    }

    pub fn intern_evaluated_effect(
        &mut self,
        effect: &RuntimeEffectExpr,
        declared_effects: &RuntimeEffectSet,
    ) -> Option<AwbcEffectPlanId> {
        if let RuntimeEffectExpr::Wait(duration) = effect {
            let Some(duration_type) = self.plan_type(duration.ty()) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    "effect.wait_duration_type",
                    "wait Duration type was not admitted from its runtime plan",
                ));
                return None;
            };
            let effects = self.intern_effect_set(declared_effects);
            let signature = self.intern_signature(vec![duration_type], None, effects);
            return Some(self.intern_effect_plan(AwbcEffectPlan {
                signature,
                capability: None,
                payload: arcweft_core::awbc::schema::AwbcEffectPayload::Wait(
                    arcweft_core::awbc::schema::AwbcWaitDuration::Input,
                ),
                resources: Vec::new(),
            }));
        }
        if let RuntimeEffectExpr::EmitAction { payload } = effect {
            let payload_type = self.plan_type(payload.ty())?;
            let effect_set = self.intern_effect_set(declared_effects);
            let signature = self.intern_signature(vec![payload_type], None, effect_set);
            return Some(self.intern_effect_plan(AwbcEffectPlan {
                signature,
                capability: None,
                payload: arcweft_core::awbc::schema::AwbcEffectPayload::EmitAction { payload_type },
                resources: Vec::new(),
            }));
        }
        if let RuntimeEffectExpr::RegistryDrop { target, policy } = effect {
            let Some(item_type) = self.semantic_type(*target.item_type()) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    "effect.registry_drop_item_type",
                    "registry drop item type was not admitted from its runtime plan",
                ));
                return None;
            };
            let params = effect
                .argument_exprs()
                .into_iter()
                .map(|arg| self.plan_type(arg.ty()))
                .collect::<Option<Vec<_>>>()?;
            let effect_set = self.intern_effect_set(declared_effects);
            let signature = self.intern_signature(params, None, effect_set);
            let capability = Some(self.intern_string(arcweft_id::EffectId::STATE_WRITE_LABEL));
            return Some(self.intern_effect_plan(AwbcEffectPlan {
                signature,
                capability,
                payload: arcweft_core::awbc::schema::AwbcEffectPayload::RegistryDrop {
                    target: target.with_item_type(item_type),
                    policy: policy.kind(),
                },
                resources: Vec::new(),
            }));
        }
        if let RuntimeEffectExpr::RegistryWrite { key, value } = effect {
            let Some(value_type) = self.plan_type(value.ty()) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    "effect.registry_value_type",
                    "registry write value type was not admitted from the original runtime plan",
                ));
                return None;
            };
            let effect_set = self.intern_effect_set(declared_effects);
            let signature = self.intern_signature(vec![value_type], None, effect_set);
            let capability = Some(self.intern_string(arcweft_id::EffectId::STATE_WRITE_LABEL));
            return Some(self.intern_effect_plan(AwbcEffectPlan {
                signature,
                capability,
                payload: arcweft_core::awbc::schema::AwbcEffectPayload::RegistryWrite {
                    key: key.clone(),
                    value_type,
                },
                resources: Vec::new(),
            }));
        }
        let descriptor = effect.host_descriptor()?;
        let arg_count = effect.argument_exprs().len();
        let effect_set = self.intern_effect_set(declared_effects);
        let kind = effect_kind(&descriptor);
        let signature = self.intern_signature(vec![self.dynamic_ty(); arg_count], None, effect_set);
        let capability =
            effect_capability(&descriptor).map(|capability| self.intern_string(capability));
        let static_args = effect_static_args(self, &descriptor);
        Some(
            self.intern_effect_plan(AwbcEffectPlan {
                signature,
                capability,
                payload: arcweft_core::awbc::schema::AwbcEffectPayload::try_from((
                    kind,
                    static_args,
                ))
                .expect("constant effect kind has a static payload"),
                resources: Vec::new(),
            }),
        )
    }

    pub fn intern_audio_effect(
        &mut self,
        command: AwbcAudioCommand,
        arg_count: usize,
    ) -> AwbcEffectPlanId {
        let audio = self.intern_audio_command(command);
        let signature =
            self.intern_signature(vec![self.dynamic_ty(); arg_count], None, AwbcEffectSetId(0));
        let capability = Some(self.intern_string("audio"));
        self.intern_effect_plan(AwbcEffectPlan {
            signature,
            capability,
            payload: arcweft_core::awbc::schema::AwbcEffectPayload::Audio(audio),
            resources: Vec::new(),
        })
    }

    fn intern_effect_plan(&mut self, plan: AwbcEffectPlan) -> AwbcEffectPlanId {
        if let Some(id) = self.effects.get(&plan).copied() {
            return id;
        }
        let id = AwbcEffectPlanId(table_index(self.program.effect_plans.len()));
        self.effects.insert(plan.clone(), id);
        self.program.effect_plans.push(plan);
        id
    }

    fn intern_audio_command(&mut self, command: AwbcAudioCommand) -> AwbcAudioCommandId {
        let key = format!("audio:{command:?}");
        if let Some(id) = self.audio_commands.get(&key).copied() {
            return id;
        }
        let id = AwbcAudioCommandId(table_index(self.program.audio_commands.len()));
        self.program.audio_commands.push(command);
        self.audio_commands.insert(key, id);
        id
    }

    pub(crate) fn program_task_body<'plan>(
        &mut self,
        plan: &'plan arcweft_core::plan::RuntimePlan,
        source: &arcweft_core::plan::RuntimeTaskPlanBuildCoordinate,
        path: &str,
    ) -> Option<arcweft_core::plan::RuntimeProgramTaskBodyRef<'plan>> {
        match plan.task_program_body(source, &mut self.source_reads) {
            Ok(body) => Some(body),
            Err(error) => {
                self.diagnostic(AwbcLowerDiagnostic::error(path, error.to_string()));
                None
            }
        }
    }

    pub(crate) fn intern_program_task(
        &mut self,
        plan: &arcweft_core::plan::RuntimePlan,
        coordinate: &arcweft_core::plan::RuntimeTaskPlanBuildCoordinate,
        path: &str,
    ) -> Option<AwbcTaskPlanId> {
        let source = self.program_task_body(plan, coordinate, path)?;
        let key = source.task_plan().key();
        if let Some(task) = self.program_tasks.get(&key) {
            return Some(*task);
        }
        let producer = source.producer();
        let body = match source.body() {
            arcweft_core::plan::RuntimeProgramTaskKernelRef::Flow(_) => {
                arcweft_core::awbc::schema::AwbcProgramTaskKernel::Flow
            }
            arcweft_core::plan::RuntimeProgramTaskKernelRef::Fanout(fanout) => {
                let position = |local| {
                    table_index(
                        source
                            .captures()
                            .iter()
                            .position(|capture| capture.local == local)
                            .expect("admitted Fanout controls and free inputs are parent captures"),
                    )
                };
                let worker = self.intern_program_task(plan, &fanout.worker.producer.plan, path)?;
                arcweft_core::awbc::schema::AwbcProgramTaskKernel::Fanout {
                    worker,
                    source: position(fanout.source),
                    limit: position(fanout.limit),
                    inputs: fanout
                        .worker
                        .captures
                        .iter()
                        .map(|capture| {
                            if capture.local == fanout.item {
                                arcweft_core::awbc::schema::AwbcProgramFanoutInput::Item
                            } else {
                                arcweft_core::awbc::schema::AwbcProgramFanoutInput::Capture {
                                    position: position(capture.local),
                                }
                            }
                        })
                        .collect(),
                }
            }
        };
        let Some(payload_type) = self.semantic_type(RuntimeSemanticTypeId::from_bytes(
            *producer.handle_type.payload_type().as_bytes(),
        )) else {
            self.diagnostic(AwbcLowerDiagnostic::error(
                path,
                "original Program payload has no admitted AWBC type",
            ));
            return None;
        };
        let kernel = self.reserve_function_slot(
            producer
                .function
                .generated_child(arcweft_core::plan::RuntimeGeneratedFunctionRole::TaskBody),
        );
        self.push_pending_closure(PendingAwbcClosure::ProgramTask {
            source: coordinate.clone(),
            function: kernel,
            path: format!("{path}.body"),
        });
        let row = AwbcTaskPlan {
            class: awbc_task_class(&producer.class),
            priority: producer.priority.0,
            cancel_scope: self.intern_string(&producer.cancel_scope.0),
            policy: awbc_task_policy(producer.policy),
            handle_type: producer.handle_type.map_payload(|_| payload_type),
            execution: arcweft_core::awbc::schema::AwbcTaskPlanExecution::Program(
                arcweft_core::awbc::schema::AwbcProgramTaskPlan {
                    source: key.into(),
                    kernel,
                    delivery: source.delivery(),
                    capture_modes: source
                        .captures()
                        .iter()
                        .map(|capture| capture.mode)
                        .collect(),
                    body,
                },
            ),
        };
        let task = self.intern_task_plan(row);
        self.program_tasks.insert(key, task);
        Some(task)
    }

    pub fn intern_await_many_task(
        &mut self,
        plan: &arcweft_core::plan::RuntimePlan,
        target: &arcweft_core::task::AwaitManyTarget,
        captures: Vec<AwbcRegisterId>,
        item_binding: AwbcRegisterId,
    ) -> Option<AwbcTaskPlanId> {
        if target.limit == 0 {
            self.diagnostic(AwbcLowerDiagnostic::error(
                "await_many.limit",
                "AwaitMany limit must be positive",
            ));
            return None;
        }
        let base_key = self.original_task_plan_key(plan, &target.base.definition.plan)?;
        let child_key = self.original_task_plan_key(plan, &target.child.definition.plan)?;
        let inputs = target.captures().collect::<Vec<_>>();
        let mut child_inputs = inputs.clone();
        child_inputs.push(target.item_binding);
        let child_function = self.intern_task_request_function(&target.child, child_inputs);
        let child = self.intern_producer_template(
            &target.child,
            AwbcHostTaskPlanKind::Template {
                family: target.child.definition.family,
                contract: target.child.definition.contract,
                site: target.child.definition.producer_site,
                plan: child_key,
                request_function: child_function,
            },
        )?;
        let request_function = self.intern_task_request_function(&target.base, inputs);
        self.intern_producer_template(
            &target.base,
            AwbcHostTaskPlanKind::AwaitMany {
                contract: target.base.definition.contract,
                site: target.base.definition.producer_site,
                plan: base_key,
                child,
                captures,
                request_function,
                item_binding,
                limit: target.limit,
            },
        )
    }

    fn intern_task_request_function(
        &mut self,
        producer: &arcweft_core::task::NeedProducerTemplate,
        inputs: Vec<RuntimeLocalDeclarationId>,
    ) -> AwbcFunctionId {
        let request = &producer.request;
        let definition = producer
            .definition
            .function
            .generated_child(arcweft_core::plan::RuntimeGeneratedFunctionRole::TaskRequest);
        let function = self.reserve_function_slot(definition);
        self.push_pending_closure(PendingAwbcClosure::TaskRequest {
            definition,
            function,
            inputs: inputs.into_boxed_slice(),
            arguments: request.args.iter().map(|arg| arg.value().clone()).collect(),
            path: format!("task_request.{}", request.operation.capability()),
        });
        function
    }

    fn intern_producer_template(
        &mut self,
        template: &arcweft_core::task::NeedProducerTemplate,
        kind: AwbcHostTaskPlanKind,
    ) -> Option<AwbcTaskPlanId> {
        let params = template
            .request
            .args
            .iter()
            .map(|arg| self.plan_type(arg.value().ty()))
            .collect::<Option<Vec<_>>>()?;
        let signature = self.intern_signature(params, None, AwbcEffectSetId(0));
        let arguments = self.intern_host_arguments(&template.request.args);
        let Some(payload_type) = self.semantic_type(RuntimeSemanticTypeId::from_bytes(
            *template.definition.handle_type.payload_type().as_bytes(),
        )) else {
            self.diagnostic(AwbcLowerDiagnostic::error(
                "task.payload",
                "producer payload type was not admitted by AWBC type preflight",
            ));
            return None;
        };
        let row = AwbcTaskPlan {
            class: awbc_task_class(&template.definition.class),
            priority: template.definition.priority.0,
            cancel_scope: self.intern_string(&template.definition.cancel_scope.0),
            policy: awbc_task_policy(template.definition.policy),
            handle_type: template
                .definition
                .handle_type
                .map_payload(|_| payload_type),
            execution: arcweft_core::awbc::schema::AwbcTaskPlanExecution::Host(
                arcweft_core::awbc::schema::AwbcHostTaskPlan {
                    signature,
                    request: AwbcTaskRequestProjection::SourceTemplate {
                        capability: self.intern_string(template.request.operation.capability()),
                    },
                    arguments,
                    kind,
                },
            ),
        };
        Some(self.intern_task_plan(row))
    }
    /// Interns the closed typed producer row used by both StartNeed and
    /// Product snapshot re-projection. Argument descriptors are derived from
    /// the sealed request binding, and their types come from the checked
    /// source-order expressions lowered by the caller.
    pub fn intern_need_producer_task(
        &mut self,
        original: &RuntimePlan,
        target: &arcweft_core::plan::RuntimeNeedProducerStartTarget,
    ) -> Option<AwbcTaskPlanId> {
        let key = self.original_task_plan_key(original, target.task_plan())?;
        let plan = target.plan();
        let expressions = target.arguments();
        let names = match plan.request() {
            NeedProducerRequestProjection::AssetLoad { argument_name, .. } => {
                vec![Some(argument_name.clone())]
            }
            NeedProducerRequestProjection::ExternCapability { argument_names, .. } => {
                argument_names.to_vec()
            }
        };
        if names.len() != expressions.len() {
            self.diagnostic(AwbcLowerDiagnostic::error(
                "need_producer.arguments",
                format!(
                    "selected producer plan binds {} arguments but the call has {} expressions",
                    names.len(),
                    expressions.len()
                ),
            ));
            return None;
        }
        let mut params = Vec::with_capacity(expressions.len());
        for (index, argument) in expressions.iter().enumerate() {
            let expression = argument.value();
            let Some(ty) = self.plan_type(expression.ty()) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("need_producer.argument.{index}"),
                    "Need producer argument type was not admitted by AWBC type preflight",
                ));
                return None;
            };
            let argument_identity = self.program.runtime_types[ty.index()].semantic_identity();
            if plan.argument_types().get(index) != Some(&argument_identity) {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("need_producer.argument.{index}"),
                    "selected producer argument type identity differs from the checked call expression",
                ));
                return None;
            }
            params.push(ty);
        }
        let signature = self.intern_signature(params, None, AwbcEffectSetId(0));
        let arguments = names
            .iter()
            .map(|name| AwbcHostArgument {
                name: name.as_deref().map(|name| self.intern_string(name)),
                spread: false,
            })
            .collect();
        let Some(payload_type) = self.semantic_type(plan.payload_type()) else {
            self.diagnostic(AwbcLowerDiagnostic::error(
                "need_producer.payload",
                format!(
                    "selected Need payload type {:?} was not admitted by AWBC type preflight",
                    plan.payload_type()
                ),
            ));
            return None;
        };
        let request = match plan.request() {
            NeedProducerRequestProjection::AssetLoad {
                kind,
                argument_name,
            } => AwbcTaskRequestProjection::AssetLoad {
                kind: *kind,
                argument_name: self.intern_string(argument_name),
            },
            NeedProducerRequestProjection::ExternCapability {
                capability,
                operation,
                contract,
                ..
            } => AwbcTaskRequestProjection::ExternCapability {
                capability: self.intern_string(&capability.0),
                operation: self.intern_string(operation),
                contract: *contract,
            },
        };
        let row = AwbcTaskPlan {
            class: awbc_task_class(plan.class()),
            priority: plan.priority().0,
            cancel_scope: self.intern_string(&plan.cancel_scope().0),
            policy: awbc_task_policy(plan.policy()),
            handle_type: arcweft_core::task::TaskHandleType::Need {
                payload: payload_type,
            },
            execution: arcweft_core::awbc::schema::AwbcTaskPlanExecution::Host(
                arcweft_core::awbc::schema::AwbcHostTaskPlan {
                    signature,
                    request,
                    arguments,
                    kind: AwbcHostTaskPlanKind::NeedProducer {
                        plan: key.into(),
                        contract: plan.contract(),
                        site: plan.site(),
                        restart: match plan.restart() {
                            HostRestartPolicy::MustBeQuiescent => {
                                AwbcTaskRestartPolicy::MustBeQuiescent
                            }
                            HostRestartPolicy::Restartable => AwbcTaskRestartPolicy::Restartable,
                        },
                    },
                },
            ),
        };
        Some(self.intern_task_plan(row))
    }

    pub(crate) fn intern_host_call(
        &mut self,
        plan: &arcweft_core::plan::RuntimePlan,
        target: &RuntimeHostCallTarget,
    ) -> Option<(AwbcHostCallId, AwbcTypeId)> {
        let key = self.original_task_plan_key(plan, &target.producer.plan)?;
        let Some(result_type) = self.plan_type(target.result) else {
            self.diagnostic(AwbcLowerDiagnostic::error(
                "host_call.result",
                format!(
                    "host call `{}` result was not admitted by AWBC type preflight",
                    target.public_id
                ),
            ));
            return None;
        };
        let mut params = Vec::with_capacity(target.args.len());
        for (index, argument) in target.args.iter().enumerate() {
            let Some(ty) = self.plan_type(argument.value().ty()) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    format!("host_call.argument.{index}"),
                    format!(
                        "host call `{}` argument was not admitted by AWBC type preflight",
                        target.public_id
                    ),
                ));
                return None;
            };
            params.push(ty);
        }
        let signature = self.intern_signature(params, Some(result_type), AwbcEffectSetId(0));
        let mode = match target.mode {
            RuntimeHostCallMode::Immediate => AwbcHostCallMode::Immediate,
            RuntimeHostCallMode::Suspend => AwbcHostCallMode::Suspend,
        };
        let public_id = self.intern_string(&target.public_id);
        let capability = self.intern_string(&target.capability);
        let operation = self.intern_string(&target.operation);
        let arguments = self.intern_host_arguments(&target.args);
        let descriptor = AwbcHostCall {
            producer: arcweft_core::task::HostCallProducerDefinition {
                contract: target.producer.contract,
                plan: key,
                site: target.producer.site,
            },
            public_id,
            capability,
            operation,
            contract: target.contract,
            signature,
            mode,
            deterministic: target.deterministic,
            arguments,
        };
        if let Some(id) = self.host_calls.get(&descriptor).copied() {
            return Some((id, result_type));
        }
        let id = AwbcHostCallId(table_index(self.program.host_calls.len()));
        self.program.host_calls.push(descriptor.clone());
        self.host_calls.insert(descriptor, id);
        Some((id, result_type))
    }

    fn original_task_plan_key(
        &mut self,
        plan: &arcweft_core::plan::RuntimePlan,
        coordinate: &arcweft_core::plan::RuntimeTaskPlanBuildCoordinate,
    ) -> Option<arcweft_core::task::TaskPlanSemanticDigest> {
        match plan.task_plan(coordinate) {
            Some(source) => Some(source.key()),
            None => {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    "task_plan.original_source",
                    "task coordinate does not belong to the original completed RuntimePlan",
                ));
                None
            }
        }
    }

    fn intern_task_plan(&mut self, row: AwbcTaskPlan) -> AwbcTaskPlanId {
        if let Some(id) = self.tasks.get(&row).copied() {
            return id;
        }
        let id = AwbcTaskPlanId(table_index(self.program.task_plans.len()));
        self.program.task_plans.push(row.clone());
        self.tasks.insert(row, id);
        id
    }

    fn intern_host_arguments(
        &mut self,
        arguments: &[RuntimeHostArgumentTemplate],
    ) -> Vec<AwbcHostArgument> {
        arguments
            .iter()
            .map(|argument| self.intern_host_argument(argument))
            .collect()
    }

    fn intern_host_argument(&mut self, argument: &RuntimeHostArgumentTemplate) -> AwbcHostArgument {
        AwbcHostArgument {
            name: argument.name().map(|name| self.intern_string(name)),
            spread: argument.is_spread(),
        }
    }

    pub fn reserve_stream_plan_id(&mut self, stream: StreamRuntimeId, id: AwbcStreamPlanId) {
        self.streams.insert(stream, id);
    }

    pub fn push_stream_plan(
        &mut self,
        stream: StreamRuntimeId,
        plan: AwbcStreamPlan,
    ) -> AwbcStreamPlanId {
        let id = AwbcStreamPlanId(table_index(self.program.stream_plans.len()));
        self.program.stream_plans.push(plan);
        self.streams.entry(stream).or_insert(id);
        id
    }

    pub fn stream_plan_id(&self, stream: &StreamRuntimeId) -> Option<AwbcStreamPlanId> {
        self.streams.get(stream).copied()
    }

    pub fn intern_choice(
        &mut self,
        key: String,
        public_id: Option<AwbcStringId>,
        options: Vec<AwbcChoiceOption>,
    ) -> AwbcChoiceId {
        if let Some(id) = self.choices.get(&key).copied() {
            return id;
        }
        let option_start = table_index(self.program.choice_options.len());
        self.program.choice_options.extend(options);
        let id = AwbcChoiceId(table_index(self.program.choices.len()));
        self.program.choices.push(AwbcChoice {
            public_id,
            options: AwbcTableRange::new(
                option_start,
                table_range_len(option_start, self.program.choice_options.len()),
            ),
        });
        self.choices.insert(key, id);
        id
    }

    pub fn lower_entries(&mut self, plan: &RuntimePlan) {
        let entries = plan.entries().iter().collect::<Vec<_>>();
        self.lower_selected_entries(plan, &entries);
    }

    pub fn lower_selected_entries(&mut self, plan: &RuntimePlan, entries: &[&RuntimeEntrySpec]) {
        self.lower_callable_executables(plan, entries);
        self.lower_flow_executables(plan, entries);
        for entry in entries {
            self.lower_entry(entry);
        }
    }

    fn lower_callable_executables(&mut self, plan: &RuntimePlan, entries: &[&RuntimeEntrySpec]) {
        for executable in plan.callable_executables().iter().filter(|executable| {
            entries.iter().any(|entry| match &entry.roles {
                RuntimeEntryRoles::Stateful(roles) => {
                    (roles.initializer.callable == executable.callable
                        && roles.initializer.contract == executable.contract)
                        || (roles.reducer.callable == executable.callable
                            && roles.reducer.contract == executable.contract)
                }
                RuntimeEntryRoles::Agent(roles) => {
                    roles.controller.callable == executable.callable
                        && roles.controller.contract == executable.contract
                }
                RuntimeEntryRoles::None => false,
            })
        }) {
            let function = match &executable.code {
                RuntimeCallableExecutableCode::FunctionSite(site) => {
                    self.function_site_function(*site)
                }
                RuntimeCallableExecutableCode::ControllerFlow(flow) => self.flow_function(flow),
            };
            let Some(function) = function else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    executable.callable.as_str(),
                    "callable executable maps to missing Product AWBC function",
                ));
                continue;
            };
            self.program
                .callable_executables
                .push(AwbcCallableExecutable {
                    role: RuntimeCallableRole {
                        callable: executable.callable.clone(),
                        contract: executable.contract,
                    },
                    function,
                });
        }
    }

    fn lower_flow_executables(&mut self, plan: &RuntimePlan, entries: &[&RuntimeEntrySpec]) {
        for executable in plan.flow_executables().iter().filter(|executable| {
            entries
                .iter()
                .any(|entry| entry.references_flow(&executable.flow))
        }) {
            let Some(function) = self.flow_function(&executable.flow) else {
                self.diagnostic(AwbcLowerDiagnostic::error(
                    executable.flow.canonical_label(),
                    "flow executable maps to missing Product AWBC function",
                ));
                continue;
            };
            self.program.flow_executables.push(AwbcFlowExecutable {
                metadata: executable.clone(),
                function,
            });
        }
    }

    fn lower_entry(&mut self, entry: &RuntimeEntrySpec) {
        let entry_public_id = entry.id.public_label().into_string();
        let public_id = self.intern_string(&entry_public_id);
        let kind = match &entry.kind {
            RuntimeEntryKind::Game => AwbcEntryKind::Game,
            RuntimeEntryKind::Editor => AwbcEntryKind::Editor,
            RuntimeEntryKind::Cli => AwbcEntryKind::Cli,
            RuntimeEntryKind::Server => AwbcEntryKind::Server,
            RuntimeEntryKind::Activity => AwbcEntryKind::Activity,
            RuntimeEntryKind::Test => AwbcEntryKind::Test,
            RuntimeEntryKind::Bench => AwbcEntryKind::Bench,
            RuntimeEntryKind::Agent => AwbcEntryKind::Agent,
            RuntimeEntryKind::Custom(value) => AwbcEntryKind::Custom(self.intern_string(value)),
        };
        let target = match &entry.target {
            RuntimeEntryTarget::Flow(flow) | RuntimeEntryTarget::Controller(flow) => {
                let flow_public_id = flow.public_label().into_string();
                if let Some(function) = self.flow_function(flow) {
                    AwbcEntryTarget::Function { function }
                } else {
                    self.diagnostic(AwbcLowerDiagnostic::error(
                        entry_public_id.clone(),
                        format!("entry targets missing flow {flow_public_id}"),
                    ));
                    AwbcEntryTarget::Function {
                        function: AwbcFunctionId(0),
                    }
                }
            }
            RuntimeEntryTarget::Routes(routes) => {
                let routes = routes
                    .iter()
                    .map(|route| {
                        let target_public_id = route.target.public_label().into_string();
                        let target = self.flow_function(&route.target).unwrap_or_else(|| {
                            self.diagnostic(AwbcLowerDiagnostic::error(
                                entry_public_id.clone(),
                                format!("route targets missing flow {target_public_id}"),
                            ));
                            AwbcFunctionId(0)
                        });
                        AwbcRoute {
                            method: route.method,
                            segments: route
                                .path
                                .segments()
                                .iter()
                                .map(|segment| match segment {
                                    arcweft_core::plan::RuntimeRoutePathSegment::Literal(
                                        literal,
                                    ) => AwbcRouteSegment::Literal(self.intern_string(literal)),
                                    arcweft_core::plan::RuntimeRoutePathSegment::Capture(
                                        coordinate,
                                    ) => AwbcRouteSegment::Capture(*coordinate),
                                })
                                .collect(),
                            target,
                            bindings: route
                                .bindings
                                .iter()
                                .map(|binding| {
                                    AwbcRouteBinding {
                                    parameter: binding.parameter,
                                    source: match &binding.source {
                                        arcweft_core::plan::RuntimeRouteBindingSource::PathCapture(
                                            capture,
                                        ) => AwbcRouteBindingSource::PathCapture(*capture),
                                    },
                                }
                                })
                                .collect(),
                        }
                    })
                    .collect();
                AwbcEntryTarget::Routes(routes)
            }
        };
        self.program.entries.push(AwbcEntry {
            runtime_id: entry.id.clone(),
            binding: entry.binding,
            public_id,
            kind,
            target,
            roles: entry.roles.clone(),
        });
    }
}

fn signed_constant(value: RuntimeInt) -> AwbcConstant {
    let bits = match value {
        RuntimeInt::I8(value) => i128::from(value).to_le_bytes(),
        RuntimeInt::I16(value) => i128::from(value).to_le_bytes(),
        RuntimeInt::I32(value) => i128::from(value).to_le_bytes(),
        RuntimeInt::I64(value) => i128::from(value).to_le_bytes(),
        RuntimeInt::I128(value) => value.to_le_bytes(),
        RuntimeInt::ISize(value) => i128::from(value).to_le_bytes(),
    };
    AwbcConstant::Int {
        kind: signed_kind(value),
        bits,
    }
}

fn unsigned_constant(value: RuntimeUInt) -> AwbcConstant {
    let bits = match value {
        RuntimeUInt::U8(value) => u128::from(value).to_le_bytes(),
        RuntimeUInt::U16(value) => u128::from(value).to_le_bytes(),
        RuntimeUInt::U32(value) => u128::from(value).to_le_bytes(),
        RuntimeUInt::U64(value) => u128::from(value).to_le_bytes(),
        RuntimeUInt::U128(value) => value.to_le_bytes(),
        RuntimeUInt::USize(value) => u128::from(value).to_le_bytes(),
    };
    AwbcConstant::UInt {
        kind: unsigned_kind(value),
        bits,
    }
}

const fn signed_kind(value: RuntimeInt) -> AwbcSignedIntKind {
    match value {
        RuntimeInt::I8(_) => AwbcSignedIntKind::I8,
        RuntimeInt::I16(_) => AwbcSignedIntKind::I16,
        RuntimeInt::I32(_) => AwbcSignedIntKind::I32,
        RuntimeInt::I64(_) => AwbcSignedIntKind::I64,
        RuntimeInt::I128(_) => AwbcSignedIntKind::I128,
        RuntimeInt::ISize(_) => AwbcSignedIntKind::ISize,
    }
}

const fn unsigned_kind(value: RuntimeUInt) -> AwbcUnsignedIntKind {
    match value {
        RuntimeUInt::U8(_) => AwbcUnsignedIntKind::U8,
        RuntimeUInt::U16(_) => AwbcUnsignedIntKind::U16,
        RuntimeUInt::U32(_) => AwbcUnsignedIntKind::U32,
        RuntimeUInt::U64(_) => AwbcUnsignedIntKind::U64,
        RuntimeUInt::U128(_) => AwbcUnsignedIntKind::U128,
        RuntimeUInt::USize(_) => AwbcUnsignedIntKind::USize,
    }
}

fn effect_kind(effect: &LineEffectRequest) -> AwbcEffectKind {
    match effect {
        LineEffectRequest::Wait(_) => AwbcEffectKind::Wait,
        LineEffectRequest::Audio(_) => AwbcEffectKind::Audio,
        LineEffectRequest::Call(_) => AwbcEffectKind::Call,
        LineEffectRequest::Log(_) => AwbcEffectKind::Log,
        LineEffectRequest::SignalWrite(_) => AwbcEffectKind::SignalWrite,
        LineEffectRequest::MetricWrite(_) => AwbcEffectKind::MetricWrite,
        LineEffectRequest::EmitEvent(_) => AwbcEffectKind::EmitEvent,
        LineEffectRequest::Out(_) => AwbcEffectKind::Out,
        LineEffectRequest::Return(_) => AwbcEffectKind::Return,
        LineEffectRequest::Panic(_) => AwbcEffectKind::Panic,
        LineEffectRequest::Fail(_) => AwbcEffectKind::Fail,
        LineEffectRequest::Bail(_) => AwbcEffectKind::Bail,
        LineEffectRequest::Ensure { .. } => AwbcEffectKind::Ensure,
        LineEffectRequest::Assert(_) => AwbcEffectKind::Assert,
        LineEffectRequest::Close(_) => AwbcEffectKind::Close,
        LineEffectRequest::Select(_) => AwbcEffectKind::Select,
        LineEffectRequest::Break { .. } => AwbcEffectKind::Break,
        LineEffectRequest::Continue { .. } => AwbcEffectKind::Continue,
    }
}

fn effect_capability(effect: &LineEffectRequest) -> Option<&'static str> {
    match effect {
        LineEffectRequest::Audio(_) => Some("audio"),
        LineEffectRequest::Call(_) => Some("host.call"),
        LineEffectRequest::SignalWrite(_) => Some("signal.write"),
        LineEffectRequest::MetricWrite(_) => Some("metric.write"),
        LineEffectRequest::EmitEvent(_) => Some("event.emit"),
        _ => None,
    }
}

fn effect_static_args(
    inventory: &mut AwbcInventory,
    effect: &LineEffectRequest,
) -> Vec<AwbcConstantId> {
    match effect {
        LineEffectRequest::Return(key)
        | LineEffectRequest::Panic(key)
        | LineEffectRequest::Fail(key)
        | LineEffectRequest::Bail(key)
        | LineEffectRequest::Close(key)
        | LineEffectRequest::Select(key) => vec![inventory.constant_string(key)],
        LineEffectRequest::Wait(RuntimeWaitTarget::Duration(duration)) => {
            vec![inventory.constant_runtime_value(&RuntimeValue::Duration(*duration))]
        }
        LineEffectRequest::Call(call) => std::iter::once(inventory.constant_string(&call.callee))
            .chain(call.args.iter().map(|arg| inventory.constant_string(arg)))
            .collect(),
        LineEffectRequest::Log(log) => std::iter::once(inventory.constant_string(&log.level))
            .chain(std::iter::once(inventory.constant_string(&log.message)))
            .chain(log.fields.iter().flat_map(|field| {
                [
                    inventory.constant_string(&field.name),
                    inventory.constant_string(&field.value),
                ]
            }))
            .collect(),
        LineEffectRequest::SignalWrite(write) | LineEffectRequest::MetricWrite(write) => {
            vec![
                inventory.constant_string(&write.target),
                inventory.constant_runtime_value(write.value()),
            ]
        }
        LineEffectRequest::EmitEvent(event) => {
            std::iter::once(inventory.constant_string(&event.event))
                .chain(event.fields.iter().flat_map(|field| {
                    [
                        inventory.constant_string(&field.name),
                        inventory.constant_string(&field.value),
                    ]
                }))
                .collect()
        }
        LineEffectRequest::Out(out) => vec![
            optional_string_constant(inventory, out.label.as_deref()),
            inventory.constant_string(&out.value),
        ],
        LineEffectRequest::Ensure { condition, message } => {
            vec![
                inventory.constant_string(condition),
                inventory.constant_string(message),
            ]
        }
        LineEffectRequest::Assert(assertion) => {
            vec![
                inventory.constant_bytes(assertion.guard().as_bytes()),
                inventory.constant_string(assertion.condition()),
                inventory.constant_string(assertion.message()),
                inventory.constant_string(match assertion.profile() {
                    arcweft_core::effect::RuntimeAssertionProfile::Always => "always",
                    arcweft_core::effect::RuntimeAssertionProfile::DebugOnly => "debug_only",
                }),
            ]
        }
        LineEffectRequest::Break { label, value } => vec![
            optional_string_constant(inventory, label.as_deref()),
            optional_string_constant(inventory, value.as_deref()),
        ],
        LineEffectRequest::Continue { label } => {
            vec![optional_string_constant(inventory, label.as_deref())]
        }
        LineEffectRequest::Audio(_) => Vec::new(),
    }
}

fn optional_string_constant(inventory: &mut AwbcInventory, value: Option<&str>) -> AwbcConstantId {
    match value {
        Some(value) => inventory.constant_string(value),
        None => inventory.constant_unit(),
    }
}

fn awbc_task_class(class: &TaskClass) -> AwbcTaskClass {
    match class {
        TaskClass::LocalView => AwbcTaskClass::LocalView,
        TaskClass::Io => AwbcTaskClass::Io,
        TaskClass::Cpu => AwbcTaskClass::Cpu,
        TaskClass::GpuPrepare => AwbcTaskClass::GpuPrepare,
        TaskClass::ShaderCompile => AwbcTaskClass::ShaderCompile,
        TaskClass::WasmCall => AwbcTaskClass::WasmCall,
        TaskClass::AssetDecode => AwbcTaskClass::AssetDecode,
        TaskClass::AudioDecode => AwbcTaskClass::AudioDecode,
        TaskClass::AudioRender => AwbcTaskClass::AudioRender,
        TaskClass::TtsSynthesis => AwbcTaskClass::TtsSynthesis,
        TaskClass::BgmPrecompose => AwbcTaskClass::BgmPrecompose,
        TaskClass::Lsp => AwbcTaskClass::Lsp,
        TaskClass::Background => AwbcTaskClass::Background,
    }
}

const fn awbc_task_policy(policy: TaskPolicy) -> AwbcTaskPolicy {
    match policy {
        TaskPolicy::JoinSameKey => AwbcTaskPolicy::JoinSameKey,
        TaskPolicy::AlwaysStart => AwbcTaskPolicy::AlwaysStart,
    }
}

pub(crate) fn line_cleanup(cleanup: &LineCleanupPolicy) -> AwbcLineCleanupPolicy {
    AwbcLineCleanupPolicy {
        child_tasks: match cleanup.child_tasks {
            ChildTaskCleanup::CancelAndJoin => AwbcChildCleanup::CancelAndJoin,
            ChildTaskCleanup::Detach => AwbcChildCleanup::Detach,
            ChildTaskCleanup::Finish => AwbcChildCleanup::Finish,
        },
        presentation: match cleanup.presentation {
            PresentationCleanup::DropRegistered => AwbcPresentationCleanup::DropRegistered,
            PresentationCleanup::KeepRegistered => AwbcPresentationCleanup::KeepRegistered,
        },
        audio: match cleanup.audio {
            AudioCleanup::StopRegistered => AwbcAudioCleanup::StopRegistered,
            AudioCleanup::FadeRegistered => AwbcAudioCleanup::FadeRegistered,
            AudioCleanup::KeepRegistered => AwbcAudioCleanup::KeepRegistered,
        },
    }
}
