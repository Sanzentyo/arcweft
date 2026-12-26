use super::AwbcCodecError;
use super::wire::{Reader, Wire, Writer};
use crate::awbc::schema::{
    AwbcBlockId, AwbcCallableExecutable, AwbcCodeLocation, AwbcContentUnit, AwbcContentUnitId,
    AwbcDialogueContentEffectSlot, AwbcDialogueContentSlot, AwbcDialogueContentTemplate,
    AwbcDialogueMark, AwbcDigest, AwbcDisplayMapEntry, AwbcDisplayMapId, AwbcEntry, AwbcEntryKind,
    AwbcEntryTarget, AwbcFlowBinding, AwbcFlowExecutable, AwbcFunctionId, AwbcHeader,
    AwbcInstructionId, AwbcLineTaskGroupId, AwbcProgram, AwbcPureProgramBinding, AwbcRegisterId,
    AwbcResourceId, AwbcResourceRef, AwbcResourceResidency, AwbcResumePointId, AwbcRoute,
    AwbcRouteBinding, AwbcRouteBindingSource, AwbcRouteSegment, AwbcSignatureId,
    AwbcSourceMapEntry, AwbcSourceMapId, AwbcStringId, AwbcTraitMethod, AwbcTraitReceiverMode,
};
use crate::entry::{
    AgentBudget, AgentPolicyHash, CallableContractHash, EntryBindingIdentity, FlowContractHash,
    FlowParameterCoordinate, RootExecutionLimits, RuntimeAgentEntryRoles, RuntimeBuiltinSchema,
    RuntimeBytesFormat, RuntimeCallableId, RuntimeCallableRole, RuntimeCommandConstructorId,
    RuntimeCommandContract, RuntimeCommandPolicy, RuntimeCommandTargetId,
    RuntimeDialogueContentTemplateDigest, RuntimeEntryRoles, RuntimeEnumRepr, RuntimeEnumTagStyle,
    RuntimeFlowExecutable, RuntimeFlowRole, RuntimeMapKind, RuntimeNominalRole,
    RuntimeNominalSchemaIdentity, RuntimeNominalTypeId, RuntimeSchemaField, RuntimeSchemaLimits,
    RuntimeSchemaValueField, RuntimeSchemaVariant, RuntimeStatefulEntryRoles, RuntimeTypeSchema,
    TypeLayoutHash,
};
use crate::pattern::{
    RuntimeBuiltinVariantIdentity, RuntimeOpaqueTypeOwner, RuntimeSemanticTypeId,
};
use crate::plan::RuntimeDialogueContentEffectTrigger;
use crate::plan::{EntryRuntimeId, FlowRuntimeId};
use crate::runtime_id::RuntimeDialogueContentTemplateId;
use crate::value::RuntimeRecordFieldId;

mod codec_use;
#[cfg(test)]
mod schema_tests;

impl Wire for AwbcProgram {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.header.write_wire(writer)?;
        self.original_source.write_wire(writer)?;
        writer.write_table(&self.strings)?;
        writer.write_table(&self.runtime_types)?;
        writer.write_table(&self.constants)?;
        writer.write_table(&self.effect_sets)?;
        writer.write_table(&self.signatures)?;
        writer.write_table(&self.frame_layouts)?;
        writer.write_table(&self.functions)?;
        writer.write_table(&self.defer_sites)?;
        writer.write_table(&self.blocks)?;
        writer.write_table(&self.instructions)?;
        writer.write_table(&self.resume_points)?;
        writer.write_table(&self.patterns)?;
        writer.write_table(&self.match_arms)?;
        writer.write_table(&self.intrinsics)?;
        writer.write_table(&self.host_calls)?;
        writer.write_table(&self.task_plans)?;
        writer.write_table(&self.audio_commands)?;
        writer.write_table(&self.effect_plans)?;
        writer.write_table(&self.choices)?;
        writer.write_table(&self.choice_options)?;
        writer.write_table(&self.content_templates)?;
        self.plain_text_context_template.write_wire(writer)?;
        writer.write_table(&self.content_units)?;
        writer.write_table(&self.line_task_groups)?;
        writer.write_table(&self.line_task_nodes)?;
        writer.write_table(&self.line_operations)?;
        writer.write_table(&self.stream_plans)?;
        writer.write_table(&self.pure_helpers)?;
        writer.write_table(&self.pure_programs)?;
        writer.write_table(&self.trait_methods)?;
        writer.write_table(&self.display_map)?;
        writer.write_table(&self.source_map)?;
        writer.write_table(&self.resources)?;
        writer.write_table(&self.callable_executables)?;
        writer.write_table(&self.callable_states)?;
        writer.write_table(&self.callable_specializations)?;
        writer.write_table(&self.flow_bindings)?;
        writer.write_table(&self.flow_executables)?;
        writer.write_table(&self.entries)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let budget = reader.budget();
        Ok(Self {
            header: AwbcHeader::read_wire(reader)?,
            original_source: Option::<crate::plan::RuntimeTaskSourceArtifact>::read_wire(reader)?,
            strings: reader.read_string_table(budget.strings)?,
            runtime_types: reader.read_table("runtime_types", budget.runtime_types)?,
            constants: reader.read_table("constants", budget.constants)?,
            effect_sets: reader.read_table("effect_sets", budget.effect_sets)?,
            signatures: reader.read_table("signatures", budget.signatures)?,
            frame_layouts: reader.read_table("frame_layouts", budget.frame_layouts)?,
            functions: reader.read_table("functions", budget.functions)?,
            defer_sites: reader.read_table("defer_sites", budget.defer_sites)?,
            blocks: reader.read_table("blocks", budget.blocks)?,
            instructions: reader.read_table("instructions", budget.instructions)?,
            resume_points: reader.read_table("resume_points", budget.resume_points)?,
            patterns: reader.read_table("patterns", budget.patterns)?,
            match_arms: reader.read_table("match_arms", budget.match_arms)?,
            intrinsics: reader.read_table("intrinsics", budget.intrinsics)?,
            host_calls: reader.read_table("host_calls", budget.host_calls)?,
            task_plans: reader.read_table("task_plans", budget.task_plans)?,
            audio_commands: reader.read_table("audio_commands", budget.audio_commands)?,
            effect_plans: reader.read_table("effect_plans", budget.effect_plans)?,
            choices: reader.read_table("choices", budget.choices)?,
            choice_options: reader.read_table("choice_options", budget.choice_options)?,
            content_templates: reader.read_table("content_templates", budget.content_templates)?,
            plain_text_context_template: Option::<
                crate::value::RuntimeDialoguePlainTextContextTemplateRef,
            >::read_wire(reader)?,
            content_units: reader.read_table("content_units", budget.content_units)?,
            line_task_groups: reader.read_table("line_task_groups", budget.line_task_groups)?,
            line_task_nodes: reader.read_table("line_task_nodes", budget.line_task_nodes)?,
            line_operations: reader.read_table("line_operations", budget.line_operations)?,
            stream_plans: reader.read_table("stream_plans", budget.stream_plans)?,
            pure_helpers: reader.read_table("pure_helpers", budget.pure_helpers)?,
            pure_programs: reader.read_table("pure_programs", budget.pure_programs)?,
            trait_methods: reader.read_table("trait_methods", budget.trait_methods)?,
            display_map: reader.read_table("display_map", budget.display_map)?,
            source_map: reader.read_table("source_map", budget.source_map)?,
            resources: reader.read_table("resources", budget.resources)?,
            callable_executables: reader
                .read_table("callable_executables", budget.callable_executables)?,
            callable_states: reader.read_table("callable_states", budget.callable_states)?,
            callable_specializations: reader
                .read_table("callable_specializations", budget.callable_specializations)?,
            flow_bindings: reader.read_table("flow_bindings", budget.flow_bindings)?,
            flow_executables: reader.read_table("flow_executables", budget.flow_executables)?,
            entries: reader.read_table("entries", budget.entries)?,
        })
    }
}

impl Wire for crate::plan::RuntimeTaskSourceArtifact {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.expected_executable().write_wire(writer)?;
        writer.write_len(self.bytes().len())?;
        writer.write_bytes(self.bytes());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let expected_executable = <[u8; 32]>::read_wire(reader)?;
        let length = reader.read_len()?;
        let limits = reader.budget().original_source;
        Reader::check_limit("original_source_bytes", length, limits.codec.encoded_bytes)?;
        let bytes = reader.read_exact(length)?;
        Self::preflight_encoded(bytes, limits)
            .map_err(|source| AwbcCodecError::OriginalSource { offset, source })?;
        Ok(Self::from_encoded_source(
            expected_executable,
            bytes.to_vec(),
        ))
    }
}

impl Wire for AwbcPureProgramBinding {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.program.write_wire(writer)?;
        self.function.write_wire(writer)?;
        self.function_type.write_wire(writer)?;
        self.input_types.write_wire(writer)?;
        self.result_type.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            program: arcweft_id::runtime_program::RuntimePureProgramId::read_wire(reader)?,
            function: crate::awbc::schema::AwbcFunctionId::read_wire(reader)?,
            function_type: Option::<RuntimeSemanticTypeId>::read_wire(reader)?,
            input_types: Vec::<RuntimeSemanticTypeId>::read_wire(reader)?,
            result_type: RuntimeSemanticTypeId::read_wire(reader)?,
        })
    }
}

impl Wire for arcweft_id::runtime_program::RuntimePureProgramId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.as_bytes().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        <[u8; 32]>::read_wire(reader).map(Self::from_checked_digest)
    }
}

impl Wire for AwbcTraitMethod {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.public_id.write_wire(writer)?;
        self.signature.write_wire(writer)?;
        self.function.write_wire(writer)?;
        self.receiver.write_wire(writer)?;
        self.receiver_state_slot.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            public_id: AwbcStringId::read_wire(reader)?,
            signature: AwbcSignatureId::read_wire(reader)?,
            function: AwbcFunctionId::read_wire(reader)?,
            receiver: AwbcTraitReceiverMode::read_wire(reader)?,
            receiver_state_slot: Option::<AwbcRegisterId>::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcDialogueMark {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.id.get().get().write_wire(writer)?;
        self.label.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            id: super::runtime::runtime_dialogue_mark_id(reader)?,
            label: AwbcStringId::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcTraitReceiverMode {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.encoded());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_encoded(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "trait receiver mode",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcDialogueContentTemplate {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.id.write_wire(writer)?;
        self.digest.write_wire(writer)?;
        self.slots.write_wire(writer)?;
        self.effects.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            id: RuntimeDialogueContentTemplateId::read_wire(reader)?,
            digest: RuntimeDialogueContentTemplateDigest::read_wire(reader)?,
            slots: Vec::<AwbcDialogueContentSlot>::read_wire(reader)?,
            effects: Vec::<AwbcDialogueContentEffectSlot>::read_wire(reader)?,
        })
    }
}

impl Wire for crate::value::RuntimeDialoguePlainTextContextTemplateRef {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.id().write_wire(writer)?;
        self.digest().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self::from_encoded_identity(
            RuntimeDialogueContentTemplateId::read_wire(reader)?,
            RuntimeDialogueContentTemplateDigest::read_wire(reader)?,
        ))
    }
}

impl Wire for RuntimeDialogueContentEffectTrigger {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Content => writer.write_u8(0),
            Self::Delay { duration } => {
                writer.write_u8(1);
                duration.as_nanos().write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::Content),
            1 => Ok(Self::Delay {
                duration: crate::time::LogicalDuration::from_nanos(u64::read_wire(reader)?),
            }),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "dialogue content effect trigger",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for AwbcDialogueContentEffectSlot {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.site.get().get().write_wire(writer)?;
        self.trigger.write_wire(writer)?;
        self.capture_types.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let site = u32::read_wire(reader)?;
        let site = std::num::NonZeroU32::new(site)
            .map(crate::runtime_id::RuntimeDialogueEffectSiteId::from_accepted_ordinal)
            .ok_or_else(|| AwbcCodecError::InvalidMetadata {
                kind: "dialogue content effect site",
                message: "effect-site identity must be nonzero".to_owned(),
                offset,
            })?;
        Ok(Self {
            site,
            trigger: RuntimeDialogueContentEffectTrigger::read_wire(reader)?,
            capture_types: Vec::<crate::awbc::schema::AwbcTypeId>::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcContentUnit {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.public_id.write_wire(writer)?;
        self.template.write_wire(writer)?;
        self.marks.write_wire(writer)?;
        self.effect_site_count.write_wire(writer)?;
        self.line_task_group.write_wire(writer)?;
        self.display.write_wire(writer)?;
        self.source.write_wire(writer)?;
        self.resources.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            public_id: AwbcStringId::read_wire(reader)?,
            template: RuntimeDialogueContentTemplateId::read_wire(reader)?,
            marks: Vec::<AwbcDialogueMark>::read_wire(reader)?,
            effect_site_count: u32::read_wire(reader)?,
            line_task_group: Option::<AwbcLineTaskGroupId>::read_wire(reader)?,
            display: Option::<AwbcDisplayMapId>::read_wire(reader)?,
            source: Option::<AwbcSourceMapId>::read_wire(reader)?,
            resources: Vec::<AwbcResourceId>::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeDialogueContentTemplateId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.get().get().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let value = u32::read_wire(reader)?;
        std::num::NonZeroU32::new(value)
            .map(RuntimeDialogueContentTemplateId::from_nonzero)
            .ok_or_else(|| AwbcCodecError::InvalidMetadata {
                kind: "dialogue content template",
                message: "template identity must be nonzero".to_owned(),
                offset,
            })
    }
}

impl Wire for crate::runtime_id::RuntimeFormatAttemptId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.get().get().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let value = u32::read_wire(reader)?;
        std::num::NonZeroU32::new(value)
            .map(crate::runtime_id::RuntimeFormatAttemptId::from_accepted_ordinal)
            .ok_or_else(|| AwbcCodecError::InvalidMetadata {
                kind: "format attempt",
                message: "format attempt identity must be nonzero".to_owned(),
                offset,
            })
    }
}

impl Wire for RuntimeDialogueContentTemplateDigest {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_bytes(self.as_bytes());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(RuntimeDialogueContentTemplateDigest::from_bytes(
            <[u8; 32]>::read_wire(reader)?,
        ))
    }
}

impl Wire for AwbcDialogueContentSlot {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.slot.get().get().write_wire(writer)?;
        self.role.write_wire(writer)?;
        self.semantic_type.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let slot = u32::read_wire(reader)?;
        let slot = std::num::NonZeroU32::new(slot)
            .map(crate::runtime_id::RuntimeDialogueValueSlotId::from_accepted_ordinal)
            .ok_or_else(|| AwbcCodecError::InvalidMetadata {
                kind: "dialogue content slot",
                message: "slot identity must be nonzero".to_owned(),
                offset,
            })?;
        Ok(Self {
            slot,
            role: crate::awbc::schema::AwbcDialogueValueRole::read_wire(reader)?,
            semantic_type: crate::awbc::schema::AwbcTypeId::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcDisplayMapEntry {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.content.write_wire(writer)?;
        self.display_key.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            content: AwbcContentUnitId::read_wire(reader)?,
            display_key: AwbcStringId::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcSourceMapEntry {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.location.write_wire(writer)?;
        self.source_file.write_wire(writer)?;
        self.start.write_wire(writer)?;
        self.end.write_wire(writer)?;
        self.anchor.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            location: AwbcCodeLocation::read_wire(reader)?,
            source_file: AwbcStringId::read_wire(reader)?,
            start: u32::read_wire(reader)?,
            end: u32::read_wire(reader)?,
            anchor: Option::<AwbcStringId>::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcCodeLocation {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Instruction(id) => {
                writer.write_u8(0);
                id.write_wire(writer)?;
            }
            Self::Block(id) => {
                writer.write_u8(1);
                id.write_wire(writer)?;
            }
            Self::ResumePoint(id) => {
                writer.write_u8(2);
                id.write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        Ok(match reader.read_u8()? {
            0 => Self::Instruction(AwbcInstructionId::read_wire(reader)?),
            1 => Self::Block(AwbcBlockId::read_wire(reader)?),
            2 => Self::ResumePoint(AwbcResumePointId::read_wire(reader)?),
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "code location",
                    tag,
                    offset,
                });
            }
        })
    }
}

impl Wire for AwbcResourceRef {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.public_id.write_wire(writer)?;
        self.kind.write_wire(writer)?;
        self.digest.write_wire(writer)?;
        self.decoded_len.write_wire(writer)?;
        self.residency.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            public_id: AwbcStringId::read_wire(reader)?,
            kind: AwbcStringId::read_wire(reader)?,
            digest: AwbcDigest::read_wire(reader)?,
            decoded_len: u64::read_wire(reader)?,
            residency: AwbcResourceResidency::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcResourceResidency {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.encoded());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_encoded(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "resource residency",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcEntry {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.runtime_id.write_wire(writer)?;
        self.binding.write_wire(writer)?;
        self.public_id.write_wire(writer)?;
        self.kind.write_wire(writer)?;
        self.target.write_wire(writer)?;
        self.roles.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            runtime_id: EntryRuntimeId::read_wire(reader)?,
            binding: EntryBindingIdentity::read_wire(reader)?,
            public_id: AwbcStringId::read_wire(reader)?,
            kind: AwbcEntryKind::read_wire(reader)?,
            target: AwbcEntryTarget::read_wire(reader)?,
            roles: RuntimeEntryRoles::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcCallableExecutable {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.role.write_wire(writer)?;
        self.function.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            role: RuntimeCallableRole::read_wire(reader)?,
            function: AwbcFunctionId::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcFlowBinding {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.flow.write_wire(writer)?;
        self.function.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            flow: FlowRuntimeId::read_wire(reader)?,
            function: AwbcFunctionId::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcFlowExecutable {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.metadata.write_wire(writer)?;
        self.function.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            metadata: RuntimeFlowExecutable::read_wire(reader)?,
            function: AwbcFunctionId::read_wire(reader)?,
        })
    }
}

macro_rules! wire_digest {
    ($($type:ty),+ $(,)?) => {
        $(
            impl Wire for $type {
                fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
                    self.as_bytes().write_wire(writer)
                }

                fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
                    <[u8; 32]>::read_wire(reader).map(Self::from_bytes)
                }
            }
        )+
    };
}

wire_digest!(
    EntryBindingIdentity,
    TypeLayoutHash,
    CallableContractHash,
    FlowContractHash,
    AgentPolicyHash,
    RuntimeSemanticTypeId,
);

impl Wire for crate::entry::RuntimeNominalDeclarationId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.as_bytes().write_wire(writer)?;
        writer.write_u8(u8::from(self.action().is_some()));
        if let Some(action) = self.action() {
            writer.write_str(action.as_str())?;
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let digest = <[u8; 32]>::read_wire(reader)?;
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::from_bytes(digest)),
            1 => {
                let text = reader.read_str()?;
                if !arcweft_id::ProjectEntityReferenceFamily::Action.accepts_public_id_text(text) {
                    return Err(AwbcCodecError::InvalidMetadata {
                        kind: "Action nominal declaration",
                        message: "invalid Action public ID".to_owned(),
                        offset,
                    });
                }
                let public_id = arcweft_id::PublicId::try_new_engine_owned(text)
                    .expect("the borrowed Action public ID was validated");
                Ok(Self::try_action(digest, public_id)
                    .expect("the borrowed Action public ID has the Action family"))
            }
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "nominal declaration Action identity",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for RuntimeNominalTypeId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_str(self.as_str())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let value = reader.read_str()?;
        Self::try_new(value).map_err(|error| AwbcCodecError::InvalidMetadata {
            kind: "nominal type identity",
            message: error.to_string(),
            offset,
        })
    }
}

impl Wire for RuntimeCallableId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_str(self.as_str())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let value = reader.read_str()?;
        Self::try_new(value).map_err(|error| AwbcCodecError::InvalidMetadata {
            kind: "callable identity",
            message: error.to_string(),
            offset,
        })
    }
}

impl Wire for RuntimeCommandConstructorId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_str(self.as_str())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let value = reader.read_str()?;
        Self::try_new(value).map_err(|error| AwbcCodecError::InvalidMetadata {
            kind: "command constructor identity",
            message: error.to_string(),
            offset,
        })
    }
}

impl Wire for RuntimeCommandTargetId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_str(self.as_str())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let value = reader.read_str()?;
        Self::try_new(value).map_err(|error| AwbcCodecError::InvalidMetadata {
            kind: "command target identity",
            message: error.to_string(),
            offset,
        })
    }
}

impl Wire for FlowRuntimeId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_runtime_id_path(crate::runtime_id::RuntimeIdFamily::Flow, self.path())?;
        writer.write_str(self.public_label_ref().as_str())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let path = reader.read_runtime_id_path(
            crate::runtime_id::RuntimeIdFamily::Flow,
            "flow runtime identity",
        )?;
        let public_id = reader.read_str()?;
        Ok(Self::from_source_path(path, public_id.to_owned()))
    }
}

impl Wire for EntryRuntimeId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_runtime_id_path(crate::runtime_id::RuntimeIdFamily::Entry, self.path())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        reader
            .read_runtime_id_path(
                crate::runtime_id::RuntimeIdFamily::Entry,
                "entry runtime identity",
            )
            .map(Self::from_source_path)
    }
}

impl Wire for RuntimeCallableRole {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.callable.write_wire(writer)?;
        self.contract.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            callable: RuntimeCallableId::read_wire(reader)?,
            contract: CallableContractHash::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeFlowRole {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.flow.write_wire(writer)?;
        self.contract.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            flow: FlowRuntimeId::read_wire(reader)?,
            contract: FlowContractHash::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeFlowExecutable {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.flow.write_wire(writer)?;
        self.contract.write_wire(writer)?;
        self.controller.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            flow: FlowRuntimeId::read_wire(reader)?,
            contract: FlowContractHash::read_wire(reader)?,
            controller: Option::<RuntimeCallableRole>::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeNominalRole {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.identity.write_wire(writer)?;
        self.semantic_identity.write_wire(writer)?;
        self.layout.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            identity: RuntimeNominalTypeId::read_wire(reader)?,
            semantic_identity: RuntimeSemanticTypeId::read_wire(reader)?,
            layout: TypeLayoutHash::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeCommandContract {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.constructor.write_wire(writer)?;
        self.target.write_wire(writer)?;
        self.payload_layout.write_wire(writer)?;
        self.payload_schema.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            constructor: RuntimeCommandConstructorId::read_wire(reader)?,
            target: RuntimeCommandTargetId::read_wire(reader)?,
            payload_layout: TypeLayoutHash::read_wire(reader)?,
            payload_schema: RuntimeTypeSchema::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeCommandPolicy {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.admitted.write_wire(writer)?;
        self.root_limits.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            admitted: Vec::<RuntimeCommandContract>::read_wire(reader)?,
            root_limits: RootExecutionLimits::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeSchemaLimits {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.max_depth.write_wire(writer)?;
        self.max_nodes.write_wire(writer)?;
        self.max_sequence_items.write_wire(writer)?;
        self.max_string_bytes.write_wire(writer)?;
        self.max_encoded_bytes.write_wire(writer)?;
        self.max_metadata_bytes.write_wire(writer)?;
        self.max_validation_work.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            max_depth: u32::read_wire(reader)?,
            max_nodes: u32::read_wire(reader)?,
            max_sequence_items: u32::read_wire(reader)?,
            max_string_bytes: u64::read_wire(reader)?,
            max_encoded_bytes: u64::read_wire(reader)?,
            max_metadata_bytes: u64::read_wire(reader)?,
            max_validation_work: u64::read_wire(reader)?,
        })
    }
}

impl Wire for RootExecutionLimits {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.schema.write_wire(writer)?;
        self.max_commands_per_transition.write_wire(writer)?;
        self.max_command_bytes_per_transition.write_wire(writer)?;
        self.max_pending_events.write_wire(writer)?;
        self.max_pending_commands.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            schema: RuntimeSchemaLimits::read_wire(reader)?,
            max_commands_per_transition: u32::read_wire(reader)?,
            max_command_bytes_per_transition: u64::read_wire(reader)?,
            max_pending_events: u32::read_wire(reader)?,
            max_pending_commands: u32::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeStatefulEntryRoles {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.binding.write_wire(writer)?;
        self.state.write_wire(writer)?;
        self.initializer.write_wire(writer)?;
        self.event.write_wire(writer)?;
        self.reducer.write_wire(writer)?;
        self.initial_flow.write_wire(writer)?;
        self.command_policy.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            binding: EntryBindingIdentity::read_wire(reader)?,
            state: RuntimeNominalRole::read_wire(reader)?,
            initializer: RuntimeCallableRole::read_wire(reader)?,
            event: RuntimeNominalRole::read_wire(reader)?,
            reducer: RuntimeCallableRole::read_wire(reader)?,
            initial_flow: RuntimeFlowRole::read_wire(reader)?,
            command_policy: RuntimeCommandPolicy::read_wire(reader)?,
        })
    }
}

impl Wire for AgentBudget {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.logical_timeout_millis.write_wire(writer)?;
        self.max_vm_steps.write_wire(writer)?;
        self.max_host_calls.write_wire(writer)?;
        self.max_observations.write_wire(writer)?;
        self.max_captures.write_wire(writer)?;
        self.max_capture_bytes.write_wire(writer)?;
        self.max_rag_queries.write_wire(writer)?;
        self.max_context_bytes.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            logical_timeout_millis: u64::read_wire(reader)?,
            max_vm_steps: u64::read_wire(reader)?,
            max_host_calls: u32::read_wire(reader)?,
            max_observations: u32::read_wire(reader)?,
            max_captures: u32::read_wire(reader)?,
            max_capture_bytes: u64::read_wire(reader)?,
            max_rag_queries: u32::read_wire(reader)?,
            max_context_bytes: u64::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeAgentEntryRoles {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.binding.write_wire(writer)?;
        self.controller.write_wire(writer)?;
        self.policy.write_wire(writer)?;
        self.budget.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            binding: EntryBindingIdentity::read_wire(reader)?,
            controller: RuntimeCallableRole::read_wire(reader)?,
            policy: AgentPolicyHash::read_wire(reader)?,
            budget: AgentBudget::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeEntryRoles {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::None => writer.write_u8(0),
            Self::Stateful(roles) => {
                writer.write_u8(1);
                roles.write_wire(writer)?;
            }
            Self::Agent(roles) => {
                writer.write_u8(2);
                roles.write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        Ok(match reader.read_u8()? {
            0 => Self::None,
            1 => Self::Stateful(Box::new(RuntimeStatefulEntryRoles::read_wire(reader)?)),
            2 => Self::Agent(Box::new(RuntimeAgentEntryRoles::read_wire(reader)?)),
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "entry roles",
                    tag,
                    offset,
                });
            }
        })
    }
}

impl Wire for RuntimeSchemaField {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.rust_name.write_wire(writer)?;
        self.wire_name.write_wire(writer)?;
        self.schema.write_wire(writer)?;
        self.has_default.write_wire(writer)?;
        self.skip.write_wire(writer)?;
        self.bytes_format.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            rust_name: String::read_wire(reader)?,
            wire_name: String::read_wire(reader)?,
            schema: RuntimeTypeSchema::read_wire(reader)?,
            has_default: bool::read_wire(reader)?,
            skip: bool::read_wire(reader)?,
            bytes_format: Option::<RuntimeBytesFormat>::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeSchemaVariant {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.rust_name.write_wire(writer)?;
        self.wire_name.write_wire(writer)?;
        self.payload.write_wire(writer)?;
        match self.discriminant {
            None => writer.write_u8(0),
            Some(discriminant) => {
                writer.write_u8(1);
                writer.write_bytes(&discriminant.to_le_bytes());
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let rust_name = String::read_wire(reader)?;
        let wire_name = String::read_wire(reader)?;
        let payload = Option::<RuntimeTypeSchema>::read_wire(reader)?;
        let offset = reader.offset();
        let discriminant = match reader.read_u8()? {
            0 => None,
            1 => Some(i128::from_le_bytes(
                reader
                    .read_exact(16)?
                    .try_into()
                    .expect("fixed wire width checked"),
            )),
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "runtime schema discriminant",
                    tag,
                    offset,
                });
            }
        };
        Ok(Self {
            rust_name,
            wire_name,
            payload,
            discriminant,
        })
    }
}

impl Wire for RuntimeBytesFormat {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_semantic_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "runtime bytes format",
            tag,
            offset,
        })
    }
}

impl Wire for RuntimeMapKind {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_semantic_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "runtime map kind",
            tag,
            offset,
        })
    }
}

impl Wire for RuntimeEnumRepr {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_semantic_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "runtime enum repr",
            tag,
            offset,
        })
    }
}

impl Wire for RuntimeEnumTagStyle {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::External => writer.write_u8(0),
            Self::Internal { tag } => {
                writer.write_u8(1);
                tag.write_wire(writer)?;
            }
            Self::Adjacent { tag, content } => {
                writer.write_u8(2);
                tag.write_wire(writer)?;
                content.write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        Ok(match reader.read_u8()? {
            0 => Self::External,
            1 => Self::Internal {
                tag: String::read_wire(reader)?,
            },
            2 => Self::Adjacent {
                tag: String::read_wire(reader)?,
                content: String::read_wire(reader)?,
            },
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "runtime enum tag style",
                    tag,
                    offset,
                });
            }
        })
    }
}

impl Wire for RuntimeTypeSchema {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Unit => writer.write_u8(0),
            Self::Bool => writer.write_u8(1),
            Self::I8 => writer.write_u8(2),
            Self::I16 => writer.write_u8(3),
            Self::I32 => writer.write_u8(4),
            Self::I64 => writer.write_u8(5),
            Self::I128 => writer.write_u8(6),
            Self::ISize => writer.write_u8(7),
            Self::U8 => writer.write_u8(8),
            Self::U16 => writer.write_u8(9),
            Self::U32 => writer.write_u8(10),
            Self::U64 => writer.write_u8(11),
            Self::U128 => writer.write_u8(12),
            Self::USize => writer.write_u8(13),
            Self::Float(format) => {
                writer.write_u8(14);
                format.write_wire(writer)?;
            }
            Self::String => writer.write_u8(16),
            Self::Char => writer.write_u8(17),
            Self::Bytes { format } => {
                writer.write_u8(18);
                format.write_wire(writer)?;
            }
            Self::Builtin(builtin) => {
                writer.write_u8(19);
                builtin.owner().write_wire(writer)?;
                writer.write_table(builtin.payloads())?;
            }
            Self::Seq(value) => {
                writer.write_u8(20);
                value.write_wire(writer)?;
            }
            Self::Map { kind, key, value } => {
                writer.write_u8(21);
                kind.write_wire(writer)?;
                key.write_wire(writer)?;
                value.write_wire(writer)?;
            }
            Self::Record {
                name,
                fields,
                deny_unknown_fields,
            } => {
                writer.write_u8(22);
                name.write_wire(writer)?;
                fields.write_wire(writer)?;
                deny_unknown_fields.write_wire(writer)?;
            }
            Self::Enum {
                name,
                variants,
                tag,
                repr,
            } => {
                writer.write_u8(23);
                name.write_wire(writer)?;
                variants.write_wire(writer)?;
                tag.write_wire(writer)?;
                repr.write_wire(writer)?;
            }
            Self::Named(name) => {
                writer.write_u8(24);
                name.write_wire(writer)?;
            }
            Self::Tuple(items) => {
                writer.write_u8(25);
                writer.write_table(items)?;
            }
            Self::RecordValue { fields } => {
                writer.write_u8(27);
                writer.write_table(fields)?;
            }
            Self::ExactOpaque { owner, arguments } => {
                writer.write_u8(28);
                owner.write_wire(writer)?;
                writer.write_table(arguments)?;
            }
            Self::NominalRef(identity) => {
                writer.write_u8(29);
                identity.write_wire(writer)?;
            }
            Self::Never => writer.write_u8(30),
            Self::Duration => writer.write_u8(31),
            Self::Progress => writer.write_u8(32),
            Self::DenseNumeric(dense) => {
                writer.write_u8(39);
                for part in dense.semantic_parts() {
                    writer.write_u8(part);
                }
            }
            Self::EntityReference(reference) => {
                writer.write_u8(33);
                reference.write_wire(writer)?;
            }
            Self::AgentValue => writer.write_u8(34),
            Self::Choice(alternatives) => {
                writer.write_u8(35);
                writer.write_table(alternatives)?;
            }
            Self::Array { item, length } => {
                writer.write_u8(36);
                length.write_wire(writer)?;
                item.write_wire(writer)?;
            }
            Self::Color => writer.write_u8(37),
            Self::ExecutableRef(identity) => {
                writer.write_u8(38);
                identity.write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        reader.read_nested(|reader| {
            let offset = reader.offset();
            Ok(match reader.read_u8()? {
                0 => Self::Unit,
                1 => Self::Bool,
                2 => Self::I8,
                3 => Self::I16,
                4 => Self::I32,
                5 => Self::I64,
                6 => Self::I128,
                7 => Self::ISize,
                8 => Self::U8,
                9 => Self::U16,
                10 => Self::U32,
                11 => Self::U64,
                12 => Self::U128,
                13 => Self::USize,
                14 => Self::Float(arcweft_primitives::float::FloatFormat::read_wire(reader)?),
                16 => Self::String,
                17 => Self::Char,
                18 => Self::Bytes {
                    format: RuntimeBytesFormat::read_wire(reader)?,
                },
                19 => {
                    let owner = RuntimeBuiltinVariantIdentity::read_wire(reader)?;
                    let count = reader.read_len()?;
                    RuntimeBuiltinSchema::check_payload_count(owner, count).map_err(|source| {
                        AwbcCodecError::InvalidBuiltinSchema { offset, source }
                    })?;
                    let payloads = reader.read_items::<Self>(count)?;
                    Self::Builtin(RuntimeBuiltinSchema::try_new(owner, payloads).map_err(
                        |source| AwbcCodecError::InvalidBuiltinSchema { offset, source },
                    )?)
                }
                20 => Self::Seq(Box::new(Self::read_wire(reader)?)),
                21 => Self::Map {
                    kind: RuntimeMapKind::read_wire(reader)?,
                    key: Box::new(Self::read_wire(reader)?),
                    value: Box::new(Self::read_wire(reader)?),
                },
                22 => Self::Record {
                    name: String::read_wire(reader)?,
                    fields: Vec::<RuntimeSchemaField>::read_wire(reader)?,
                    deny_unknown_fields: bool::read_wire(reader)?,
                },
                23 => Self::Enum {
                    name: String::read_wire(reader)?,
                    variants: Vec::<RuntimeSchemaVariant>::read_wire(reader)?,
                    tag: RuntimeEnumTagStyle::read_wire(reader)?,
                    repr: Option::<RuntimeEnumRepr>::read_wire(reader)?,
                },
                24 => Self::Named(String::read_wire(reader)?),
                25 => Self::Tuple(Vec::<Self>::read_wire(reader)?.into_boxed_slice()),
                27 => Self::RecordValue {
                    fields: Vec::<RuntimeSchemaValueField>::read_wire(reader)?.into_boxed_slice(),
                },
                28 => Self::ExactOpaque {
                    owner: RuntimeOpaqueTypeOwner::read_wire(reader)?,
                    arguments: Vec::<Self>::read_wire(reader)?.into_boxed_slice(),
                },
                29 => Self::NominalRef(RuntimeNominalSchemaIdentity::read_wire(reader)?),
                30 => Self::Never,
                31 => Self::Duration,
                32 => Self::Progress,
                33 => Self::EntityReference(crate::value::RuntimeEntityReferenceType::read_wire(
                    reader,
                )?),
                34 => Self::AgentValue,
                35 => Self::Choice(Vec::<Self>::read_wire(reader)?.into_boxed_slice()),
                36 => Self::Array {
                    length: u64::read_wire(reader)?,
                    item: Box::new(Self::read_wire(reader)?),
                },
                37 => Self::Color,
                38 => Self::ExecutableRef(RuntimeSemanticTypeId::read_wire(reader)?),
                39 => {
                    let dense = crate::math::RuntimeDenseNumericType::from_semantic_parts([
                        reader.read_u8()?,
                        reader.read_u8()?,
                    ])
                    .ok_or_else(|| AwbcCodecError::InvalidMetadata {
                        kind: "dense numeric type",
                        offset,
                        message: "dense numeric type roles are invalid".to_owned(),
                    })?;
                    Self::DenseNumeric(dense)
                }
                tag => {
                    return Err(AwbcCodecError::UnknownTag {
                        kind: "runtime type schema",
                        tag,
                        offset,
                    });
                }
            })
        })
    }
}

impl Wire for RuntimeNominalSchemaIdentity {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.nominal().write_wire(writer)?;
        self.semantic_identity().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self::new(
            RuntimeNominalTypeId::read_wire(reader)?,
            RuntimeSemanticTypeId::read_wire(reader)?,
        ))
    }
}

impl Wire for RuntimeSchemaValueField {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.field().write_wire(writer)?;
        writer.write_str(self.name())?;
        self.schema().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self::new(
            RuntimeRecordFieldId::read_wire(reader)?,
            String::read_wire(reader)?,
            RuntimeTypeSchema::read_wire(reader)?,
        ))
    }
}

impl Wire for AwbcEntryKind {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Game => writer.write_u8(0),
            Self::Cli => writer.write_u8(1),
            Self::Server => writer.write_u8(2),
            Self::Activity => writer.write_u8(3),
            Self::Test => writer.write_u8(4),
            Self::Bench => writer.write_u8(5),
            Self::Custom(value) => {
                writer.write_u8(6);
                value.write_wire(writer)?;
            }
            Self::Editor => writer.write_u8(7),
            Self::Agent => writer.write_u8(8),
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        Ok(match reader.read_u8()? {
            0 => Self::Game,
            1 => Self::Cli,
            2 => Self::Server,
            3 => Self::Activity,
            4 => Self::Test,
            5 => Self::Bench,
            6 => Self::Custom(AwbcStringId::read_wire(reader)?),
            7 => Self::Editor,
            8 => Self::Agent,
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "entry kind",
                    tag,
                    offset,
                });
            }
        })
    }
}

impl Wire for AwbcEntryTarget {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Function { function } => {
                writer.write_u8(0);
                function.write_wire(writer)?;
            }
            Self::Routes(routes) => {
                writer.write_u8(1);
                routes.write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        Ok(match reader.read_u8()? {
            0 => Self::Function {
                function: AwbcFunctionId::read_wire(reader)?,
            },
            1 => Self::Routes(Vec::<AwbcRoute>::read_wire(reader)?),
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "entry target",
                    tag,
                    offset,
                });
            }
        })
    }
}

impl Wire for AwbcRoute {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.method.write_wire(writer)?;
        self.segments.write_wire(writer)?;
        self.target.write_wire(writer)?;
        self.bindings.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            method: crate::plan::RuntimeHttpMethod::read_wire(reader)?,
            segments: Vec::<AwbcRouteSegment>::read_wire(reader)?,
            target: AwbcFunctionId::read_wire(reader)?,
            bindings: Vec::<AwbcRouteBinding>::read_wire(reader)?,
        })
    }
}

impl Wire for crate::plan::RuntimeHttpMethod {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(match self {
            Self::Get => 0,
            Self::Post => 1,
            Self::Put => 2,
            Self::Patch => 3,
            Self::Delete => 4,
            Self::Head => 5,
            Self::Options => 6,
        });
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::Get),
            1 => Ok(Self::Post),
            2 => Ok(Self::Put),
            3 => Ok(Self::Patch),
            4 => Ok(Self::Delete),
            5 => Ok(Self::Head),
            6 => Ok(Self::Options),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "HTTP method",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for AwbcRouteSegment {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Literal(literal) => {
                writer.write_u8(0);
                literal.write_wire(writer)?;
            }
            Self::Capture(capture) => {
                writer.write_u8(1);
                capture.position().write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::Literal(AwbcStringId::read_wire(reader)?)),
            1 => Ok(Self::Capture(
                crate::plan::RouteCaptureCoordinate::from_position(u32::read_wire(reader)?),
            )),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "route segment",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for AwbcRouteBinding {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.parameter.position().write_wire(writer)?;
        self.source.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            parameter: FlowParameterCoordinate::from_position(u32::read_wire(reader)?),
            source: AwbcRouteBindingSource::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcRouteBindingSource {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::PathCapture(capture) => {
                writer.write_u8(0);
                capture.position().write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::PathCapture(
                crate::plan::RouteCaptureCoordinate::from_position(u32::read_wire(reader)?),
            )),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "route binding source",
                tag,
                offset,
            }),
        }
    }
}

#[cfg(test)]
mod limit_wire_tests {
    use super::*;
    use crate::awbc::codec::AwbcDecodeBudget;

    #[test]
    fn runtime_schema_limits_use_u32_varint_counts_and_u64_byte_budgets() {
        let limits = RuntimeSchemaLimits {
            max_depth: 127,
            max_nodes: 128,
            max_sequence_items: u32::MAX,
            max_string_bytes: 0x0102_0304_0506_0708,
            max_encoded_bytes: u64::MAX,
            max_metadata_bytes: 0x1112_1314_1516_1718,
            max_validation_work: 7,
        };
        let mut writer = Writer::default();
        limits
            .write_wire(&mut writer)
            .expect("encode schema limits");
        let bytes = writer.into_bytes();
        assert_eq!(
            bytes,
            vec![
                0x7f, 0x80, 0x01, 0xff, 0xff, 0xff, 0xff, 0x0f, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03,
                0x02, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x18, 0x17, 0x16, 0x15,
                0x14, 0x13, 0x12, 0x11, 7, 0, 0, 0, 0, 0, 0, 0,
            ]
        );

        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert_eq!(
            RuntimeSchemaLimits::read_wire(&mut reader).expect("decode schema limits"),
            limits
        );
        reader.finish().expect("consume schema limits");
        for end in bytes.len() - 16..bytes.len() {
            let mut reader = Reader::new(&bytes[..end], &AwbcDecodeBudget::default());
            assert!(RuntimeSchemaLimits::read_wire(&mut reader).is_err());
        }
    }

    #[test]
    fn root_limits_reject_a_count_outside_the_canonical_u32_domain() {
        let bytes = [0xff, 0xff, 0xff, 0xff, 0x10];
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert!(matches!(
            RootExecutionLimits::read_wire(&mut reader)
                .expect_err("out-of-domain max depth must reject"),
            AwbcCodecError::NonCanonicalVarint { offset: 0 }
        ));
    }

    #[test]
    fn root_limits_keep_command_bytes_u64_and_queue_counts_u32() {
        let limits = RootExecutionLimits {
            schema: RuntimeSchemaLimits {
                max_depth: 1,
                max_nodes: 1,
                max_sequence_items: 1,
                max_string_bytes: 2,
                max_encoded_bytes: 3,
                max_metadata_bytes: 5,
                max_validation_work: 4,
            },
            max_commands_per_transition: 128,
            max_command_bytes_per_transition: 0x0102_0304_0506_0708,
            max_pending_events: 127,
            max_pending_commands: u32::MAX,
        };
        let mut writer = Writer::default();
        limits.write_wire(&mut writer).expect("encode root limits");
        let bytes = writer.into_bytes();
        assert_eq!(
            bytes,
            vec![
                1, 1, 1, 2, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 4,
                0, 0, 0, 0, 0, 0, 0, 0x80, 1, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 0x7f,
                0xff, 0xff, 0xff, 0xff, 0x0f,
            ]
        );

        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert_eq!(
            RootExecutionLimits::read_wire(&mut reader).expect("decode root limits"),
            limits
        );
        reader.finish().expect("consume root limits");
    }

    #[test]
    fn typed_limit_predicates_reject_platform_counts_outside_u32() {
        if let Ok(too_many) = usize::try_from(u64::from(u32::MAX) + 1) {
            let schema = RuntimeSchemaLimits::engine_default();
            let root = RootExecutionLimits::engine_default();
            assert!(!schema.permits_depth(too_many));
            assert!(!schema.permits_nodes(too_many));
            assert!(!schema.permits_sequence_items(too_many));
            assert!(!root.permits_transition_commands(too_many));
            assert!(!root.permits_pending_events(too_many));
            assert!(!root.permits_pending_commands(too_many));
        }
    }
}

#[cfg(test)]
mod nesting_tests;
