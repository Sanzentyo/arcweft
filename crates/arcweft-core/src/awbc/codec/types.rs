use super::AwbcCodecError;
use super::wire::{Reader, Wire, Writer, wire_id};
use crate::awbc::schema::{
    AwbcAgentTypeShape, AwbcAudioCommandId, AwbcBlockId, AwbcChoiceId, AwbcChoiceOptionId,
    AwbcConstant, AwbcConstantId, AwbcContentUnitId, AwbcDigest, AwbcDisplayMapId,
    AwbcEffectPlanId, AwbcEffectSet, AwbcEffectSetId, AwbcEntryId, AwbcFrameLayout,
    AwbcFrameLayoutId, AwbcFrameSlot, AwbcFrameSlotRole, AwbcFunctionFlags, AwbcFunctionId,
    AwbcHeader, AwbcHostCallId, AwbcInstructionId, AwbcIntrinsicId, AwbcLineHandleSiteId,
    AwbcLineOperationId, AwbcLineTaskGroupId, AwbcLineTaskNodeId, AwbcMatchArmId, AwbcPatternId,
    AwbcPureHelperId, AwbcRecordField, AwbcRegisterId, AwbcResourceId, AwbcResumePointId,
    AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcScopeDefinition, AwbcScopeId, AwbcSignature,
    AwbcSignatureId, AwbcSignedIntKind, AwbcSourceMapId, AwbcStreamPlanId, AwbcStringId,
    AwbcTableRange, AwbcTaskPlanId, AwbcTraitMethodId, AwbcTypeId, AwbcUnsignedIntKind,
    AwbcVariantCase, AwbcVariantIdentity,
};
use crate::entry::{
    RuntimeCodecUse, RuntimeLengthComparison, RuntimeMapKind, RuntimeNominalRecordShape,
    RuntimeRecordLengthInvariant,
};
use crate::pattern::{
    RuntimeBuiltinVariantIdentity, RuntimeOpaqueTypeAdmission, RuntimeOpaqueTypeOwner,
    RuntimeOpaqueTypeProducerId, RuntimeSemanticTypeId,
};
use crate::plan::{
    RuntimeAgentOperationalType, RuntimeArrayLength, RuntimeBoundConstReference,
    RuntimeBoundTypeReference, RuntimeFunctionTypeContract, RuntimeLineId, RuntimePlanSequenceKind,
    RuntimeTypeBinder, RuntimeTypeScope,
};
use crate::value::{
    ImportedProjectTarget, RuntimeEntityReference, RuntimeHandleKind, RuntimeOpaquePersistence,
    RuntimeOpaqueValueClass, RuntimeRecordFieldId,
};
use arcweft_character::id::CharacterLookId;
use arcweft_id::{DeclarationIdentityFamily, PublicId};

#[cfg(test)]
mod record_tests;

wire_id!(
    AwbcStringId,
    AwbcTypeId,
    AwbcConstantId,
    AwbcEffectSetId,
    AwbcSignatureId,
    AwbcFrameLayoutId,
    AwbcFunctionId,
    AwbcBlockId,
    AwbcInstructionId,
    AwbcRegisterId,
    AwbcScopeId,
    AwbcResumePointId,
    AwbcPatternId,
    AwbcMatchArmId,
    AwbcChoiceId,
    AwbcChoiceOptionId,
    AwbcIntrinsicId,
    AwbcHostCallId,
    AwbcTaskPlanId,
    AwbcAudioCommandId,
    AwbcEffectPlanId,
    AwbcContentUnitId,
    AwbcLineTaskGroupId,
    AwbcLineTaskNodeId,
    AwbcLineHandleSiteId,
    AwbcLineOperationId,
    AwbcStreamPlanId,
    AwbcPureHelperId,
    AwbcTraitMethodId,
    AwbcDisplayMapId,
    AwbcSourceMapId,
    AwbcResourceId,
    AwbcEntryId,
);

impl Wire for AwbcDigest {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.0.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        <[u8; 32]>::read_wire(reader).map(Self)
    }
}

impl Wire for RuntimeTypeBinder {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.types().write_wire(writer)?;
        self.const_lengths().write_wire(writer)?;
        self.effects().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self::new(
            u16::read_wire(reader)?,
            u16::read_wire(reader)?,
            u32::read_wire(reader)?,
        ))
    }
}

impl Wire for RuntimeTypeScope {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_table(self.binders())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let count = reader.read_len()?;
        Reader::check_limit(
            "runtime_type_scope_depth",
            count,
            crate::plan::MAX_RUNTIME_PLAN_TYPE_DEPTH,
        )?;
        let binders = reader.read_items(count)?;
        Self::try_from_binders(binders.into_boxed_slice()).map_err(|error| {
            AwbcCodecError::InvalidMetadata {
                kind: "runtime type scope",
                message: error.to_string(),
                offset: reader.offset(),
            }
        })
    }
}

pub(super) fn read_bound_type_reference(
    reader: &mut Reader<'_>,
) -> Result<RuntimeBoundTypeReference, AwbcCodecError> {
    let depth = u32::read_wire(reader)?;
    let slot = u16::read_wire(reader)?;
    Ok(RuntimeBoundTypeReference::from_coordinates(depth, slot))
}

pub(super) fn read_bound_const_reference(
    reader: &mut Reader<'_>,
) -> Result<RuntimeBoundConstReference, AwbcCodecError> {
    let depth = u32::read_wire(reader)?;
    let slot = u16::read_wire(reader)?;
    Ok(RuntimeBoundConstReference::from_coordinates(depth, slot))
}

pub(super) fn read_bound_effect_reference(
    reader: &mut Reader<'_>,
) -> Result<crate::plan::RuntimeBoundEffectReference, AwbcCodecError> {
    let depth = u32::read_wire(reader)?;
    let slot = u32::read_wire(reader)?;
    Ok(crate::plan::RuntimeBoundEffectReference::from_coordinates(
        depth, slot,
    ))
}

impl Wire for RuntimeArrayLength {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Constant(value) => {
                writer.write_u8(0);
                value.write_wire(writer)?;
            }
            Self::Bound(reference) => {
                writer.write_u8(1);
                reference.depth().write_wire(writer)?;
                reference.slot().write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::Constant(u64::read_wire(reader)?)),
            1 => Ok(Self::Bound(read_bound_const_reference(reader)?)),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "runtime array length",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for RuntimeEntityReference {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.transaction(|writer| self.visit_identity(writer))
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => {
                let family_offset = reader.offset();
                let family_tag = reader.read_u8()?;
                let family = DeclarationIdentityFamily::from_semantic_tag(family_tag).ok_or(
                    AwbcCodecError::UnknownTag {
                        kind: "entity reference family",
                        tag: family_tag,
                        offset: family_offset,
                    },
                )?;
                let public_id_offset = reader.offset();
                let public_id =
                    PublicId::try_new_engine_owned(reader.read_str()?).map_err(|error| {
                        AwbcCodecError::InvalidMetadata {
                            kind: "entity reference public ID",
                            message: error.to_string(),
                            offset: public_id_offset,
                        }
                    })?;
                family.validate_public_id(&public_id).map_err(|error| {
                    AwbcCodecError::InvalidMetadata {
                        kind: "entity reference public ID family",
                        message: error.to_string(),
                        offset: public_id_offset,
                    }
                })?;
                Ok(Self::Project { family, public_id })
            }
            1 => {
                let path = reader.read_runtime_id_path(
                    crate::runtime_id::RuntimeIdFamily::Line,
                    "entity reference dialogue line",
                )?;
                Ok(Self::DialogueLine(RuntimeLineId::from_source_path(path)))
            }
            2 => {
                let character = arcweft_character::id::CharacterId::read_wire(reader)?;
                let look_offset = reader.offset();
                let look = CharacterLookId::try_new(reader.read_str()?).map_err(|error| {
                    AwbcCodecError::InvalidMetadata {
                        kind: "entity reference character look",
                        message: error.to_string(),
                        offset: look_offset,
                    }
                })?;
                Ok(Self::CharacterLook { character, look })
            }
            3 => {
                let family_tag = reader.read_u8()?;
                let family = arcweft_id::ProjectEntityReferenceFamily::from_semantic_tag(
                    family_tag,
                )
                .ok_or(AwbcCodecError::UnknownTag {
                    kind: "imported entity family",
                    tag: family_tag,
                    offset,
                })?;
                let public_id =
                    PublicId::try_new_engine_owned(reader.read_str()?).map_err(|error| {
                        AwbcCodecError::InvalidMetadata {
                            kind: "imported entity public ID",
                            message: error.to_string(),
                            offset,
                        }
                    })?;
                let generation = reader
                    .read_exact(32)?
                    .try_into()
                    .expect("exact 32-byte digest");
                let semantic = reader
                    .read_exact(32)?
                    .try_into()
                    .expect("exact 32-byte digest");
                let value_type = reader
                    .read_exact(32)?
                    .try_into()
                    .expect("exact 32-byte digest");
                let target_offset = reader.offset();
                let target = match reader.read_u8()? {
                    0 => ImportedProjectTarget::Public,
                    1 => {
                        ImportedProjectTarget::Flow(crate::plan::FlowRuntimeId::read_wire(reader)?)
                    }
                    2 => ImportedProjectTarget::Line(RuntimeLineId::from_source_path(
                        reader.read_runtime_id_path(
                            crate::runtime_id::RuntimeIdFamily::Line,
                            "imported entity line identity",
                        )?,
                    )),
                    tag => {
                        return Err(AwbcCodecError::UnknownTag {
                            kind: "imported entity target",
                            tag,
                            offset: target_offset,
                        });
                    }
                };
                crate::value::RuntimeImportedProjectEntityReference::from_source_parts(
                    family, public_id, generation, semantic, value_type, target,
                )
                .map(Self::ImportedProject)
                .map_err(|error| AwbcCodecError::InvalidMetadata {
                    kind: "imported entity owner",
                    message: error.to_string(),
                    offset,
                })
            }
            4 => crate::plan::FlowRuntimeId::read_wire(reader).map(Self::StructuralFlow),
            5 => {
                use arcweft_interaction_model::presentation::{
                    PresentationAddressIdentity, PresentationAddressIdentityKind as Kind,
                    PresentationResourceKind,
                };
                let kind = match reader.read_u8()? {
                    0 => Kind::Target,
                    1 => Kind::Slot(
                        PresentationResourceKind::from_semantic_tag(reader.read_u8()?).ok_or_else(
                            || AwbcCodecError::InvalidMetadata {
                                kind: "presentation address resource",
                                message: "unknown resource".to_owned(),
                                offset,
                            },
                        )?,
                    ),
                    tag => {
                        return Err(AwbcCodecError::UnknownTag {
                            kind: "presentation address kind",
                            tag,
                            offset,
                        });
                    }
                };
                let text = reader.read_str()?;
                kind.validate_text(text)
                    .map_err(|error| AwbcCodecError::InvalidMetadata {
                        kind: "presentation address identity",
                        message: error.to_string(),
                        offset,
                    })?;
                let id = PublicId::try_new_engine_owned(text).map_err(|error| {
                    AwbcCodecError::InvalidMetadata {
                        kind: "presentation address identity",
                        message: error.to_string(),
                        offset,
                    }
                })?;
                PresentationAddressIdentity::try_new(kind, id)
                    .map(Self::PresentationAddress)
                    .map_err(|error| AwbcCodecError::InvalidMetadata {
                        kind: "presentation address identity",
                        message: error.to_string(),
                        offset,
                    })
            }
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "entity reference",
                tag,
                offset,
            }),
        }
    }
}

impl<R: Wire> Wire for crate::value::RuntimeEntityReferenceType<R> {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.kind_tag());
        if let Some(character) = self.look_owner() {
            writer.write_str(character.as_str())?;
        }
        self.declaration().is_some().write_wire(writer)?;
        if let Some(id) = self.declaration() {
            writer.write_str(id.as_str())?;
        }
        self.payload().is_some().write_wire(writer)?;
        if let Some(payload) = self.payload() {
            payload.write_wire(writer)?;
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        if tag == Self::CHARACTER_LOOK_TAG {
            let character = arcweft_character::id::CharacterId::read_wire(reader)?;
            if bool::read_wire(reader)? || bool::read_wire(reader)? {
                return Err(AwbcCodecError::InvalidMetadata {
                    kind: "Character look reference type",
                    message: "look selector cannot carry project declaration metadata".into(),
                    offset,
                });
            }
            return Ok(Self::CharacterLook(character));
        }
        let family = arcweft_id::ProjectEntityReferenceFamily::from_semantic_tag(tag).ok_or(
            AwbcCodecError::UnknownTag {
                kind: "entity reference type family",
                tag,
                offset,
            },
        )?;
        let declaration = if bool::read_wire(reader)? {
            Some(
                PublicId::try_new_engine_owned(reader.read_str()?).map_err(|error| {
                    AwbcCodecError::InvalidMetadata {
                        kind: "entity reference type declaration",
                        message: error.to_string(),
                        offset,
                    }
                })?,
            )
        } else {
            None
        };
        let payload = if bool::read_wire(reader)? {
            Some(R::read_wire(reader)?)
        } else {
            None
        };
        Self::try_new(family, payload, declaration).map_err(|error| {
            AwbcCodecError::InvalidMetadata {
                kind: "entity reference type",
                message: error.to_string(),
                offset,
            }
        })
    }
}

impl Wire for AwbcTableRange {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.start.write_wire(writer)?;
        self.len.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            start: u32::read_wire(reader)?,
            len: u32::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcHeader {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.abi_version.write_wire(writer)?;
        self.minimum_runtime_abi.write_wire(writer)?;
        self.feature_bits.write_wire(writer)?;
        self.runtime_layout_digest.write_wire(writer)?;
        self.host_abi_digest.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            abi_version: u32::read_wire(reader)?,
            minimum_runtime_abi: u32::read_wire(reader)?,
            feature_bits: u64::read_wire(reader)?,
            runtime_layout_digest: AwbcDigest::read_wire(reader)?,
            host_abi_digest: AwbcDigest::read_wire(reader)?,
        })
    }
}

impl Wire for arcweft_primitives::float::FloatFormat {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_semantic_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "float format",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcSignedIntKind {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.encoded());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_encoded(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "signed integer kind",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcUnsignedIntKind {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.encoded());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_encoded(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "unsigned integer kind",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcRecordField {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.field.write_wire(writer)?;
        self.name.write_wire(writer)?;
        self.ty.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            field: RuntimeRecordFieldId::read_wire(reader)?,
            name: Option::<AwbcStringId>::read_wire(reader)?,
            ty: AwbcTypeId::read_wire(reader)?,
        })
    }
}

impl Wire for RuntimeNominalRecordShape {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "nominal record shape",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcVariantCase {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.name.write_wire(writer)?;
        self.payload.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            name: AwbcStringId::read_wire(reader)?,
            payload: Option::<AwbcTypeId>::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcVariantIdentity {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Nominal { public_id, layout } => {
                writer.write_u8(0);
                public_id.write_wire(writer)?;
                layout.write_wire(writer)
            }
            Self::Builtin(owner) => {
                writer.write_u8(1);
                owner.write_wire(writer)
            }
        }
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::Nominal {
                public_id: AwbcStringId::read_wire(reader)?,
                layout: <[u8; 32]>::read_wire(reader)?,
            }),
            1 => RuntimeBuiltinVariantIdentity::read_wire(reader).map(Self::Builtin),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "variant identity",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for RuntimeBuiltinVariantIdentity {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_wire_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "builtin variant identity",
            tag,
            offset,
        })
    }
}

impl Wire for RuntimeOpaqueTypeAdmission {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.encoded());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_encoded(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "opaque type admission",
            tag,
            offset,
        })
    }
}

impl Wire for RuntimeOpaqueTypeOwner {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_str(self.producer().as_str())?;
        self.semantic_identity().write_wire(writer)?;
        self.admission().write_wire(writer)?;
        self.value_class().write_wire(writer)?;
        self.persistence().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let producer =
            RuntimeOpaqueTypeProducerId::try_new(String::read_wire(reader)?).map_err(|error| {
                AwbcCodecError::InvalidMetadata {
                    kind: "opaque producer identity",
                    message: error.to_string(),
                    offset,
                }
            })?;
        Ok(Self::with_admission(
            producer,
            RuntimeSemanticTypeId::read_wire(reader)?,
            RuntimeOpaqueTypeAdmission::read_wire(reader)?,
            RuntimeOpaqueValueClass::read_wire(reader)?,
            RuntimeOpaquePersistence::read_wire(reader)?,
        ))
    }
}

impl Wire for RuntimeRecordFieldId {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u32_var(self.get().get());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let value = reader.read_u32_var()?;
        let ordinal = value
            .checked_sub(1)
            .and_then(|ordinal| usize::try_from(ordinal).ok());
        ordinal
            .and_then(|ordinal| Self::try_from_zero_based_ordinal(ordinal).ok())
            .ok_or_else(|| AwbcCodecError::InvalidMetadata {
                kind: "record field identity",
                message: "field identity must be a nonzero u32".to_owned(),
                offset,
            })
    }
}

impl Wire for RuntimeHandleKind {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.encoded());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_encoded(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "runtime handle kind",
            tag,
            offset,
        })
    }
}

impl Wire for RuntimePlanSequenceKind {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_semantic_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "runtime sequence kind",
            tag,
            offset,
        })
    }
}

impl Wire for RuntimeOpaqueValueClass {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Plain => writer.write_u8(0),
            Self::AffineHandle(kind) => {
                writer.write_u8(1);
                kind.write_wire(writer)?;
            }
            Self::PresentationHandle => {
                writer.write_u8(2);
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => Ok(Self::Plain),
            1 => RuntimeHandleKind::read_wire(reader).map(Self::AffineHandle),
            2 => Ok(Self::PresentationHandle),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "opaque value class",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for RuntimeOpaquePersistence {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_semantic_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "opaque persistence",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcRuntimeType {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.semantic_identity().write_wire(writer)?;
        self.scope().write_wire(writer)?;
        writer.write_u8(u8::from(self.nominal_declaration().is_some()));
        if let Some(declaration) = self.nominal_declaration() {
            declaration.write_wire(writer)?;
        }
        write_runtime_type_shape(self.shape(), self.length_invariants(), writer)?;
        match self.data_codec() {
            Some(codec) => {
                writer.write_u8(1);
                codec.write_wire(writer)?;
            }
            None => writer.write_u8(0),
        }
        match self.data_codec_arguments() {
            Some(arguments) => {
                writer.write_u8(1);
                writer.write_table(arguments)?;
            }
            None => writer.write_u8(0),
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let semantic_identity = crate::pattern::RuntimeSemanticTypeId::read_wire(reader)?;
        let scope = RuntimeTypeScope::read_wire(reader)?;
        let declaration = Option::<crate::entry::RuntimeNominalDeclarationId>::read_wire(reader)?;
        let offset = reader.offset();
        let shape_tag = reader.read_u8()?;
        let shape = match shape_tag {
            38 => AwbcRuntimeTypeShape::BoundType(read_bound_type_reference(reader)?),
            0 => AwbcRuntimeTypeShape::Unit,
            1 => AwbcRuntimeTypeShape::Bool,
            2 => AwbcRuntimeTypeShape::Int(AwbcSignedIntKind::read_wire(reader)?),
            3 => AwbcRuntimeTypeShape::UInt(AwbcUnsignedIntKind::read_wire(reader)?),
            4 => AwbcRuntimeTypeShape::Float(arcweft_primitives::float::FloatFormat::read_wire(
                reader,
            )?),
            6 => AwbcRuntimeTypeShape::String,
            7 => AwbcRuntimeTypeShape::Char,
            8 => AwbcRuntimeTypeShape::Duration,
            9 => AwbcRuntimeTypeShape::EntityRef(
                crate::value::RuntimeEntityReferenceType::read_wire(reader)?,
            ),
            10 => AwbcRuntimeTypeShape::Tuple(Vec::<AwbcTypeId>::read_wire(reader)?),
            11 => AwbcRuntimeTypeShape::Sequence {
                kind: RuntimePlanSequenceKind::read_wire(reader)?,
                item: AwbcTypeId::read_wire(reader)?,
            },
            12 => AwbcRuntimeTypeShape::Record {
                public_id: Option::<AwbcStringId>::read_wire(reader)?,
                fields: Vec::<AwbcRecordField>::read_wire(reader)?,
            },
            13 => AwbcRuntimeTypeShape::Variant {
                owner: AwbcVariantIdentity::read_wire(reader)?,
                arguments: Vec::<AwbcTypeId>::read_wire(reader)?,
                cases: Vec::<AwbcVariantCase>::read_wire(reader)?,
            },
            14 => AwbcRuntimeTypeShape::DenseNumeric(
                crate::math::RuntimeDenseNumericType::read_wire(reader)?,
            ),
            18 => AwbcRuntimeTypeShape::Task(AwbcTypeId::read_wire(reader)?),
            19 => AwbcRuntimeTypeShape::Need(AwbcTypeId::read_wire(reader)?),
            20 => AwbcRuntimeTypeShape::Dynamic,
            21 => AwbcRuntimeTypeShape::Choice(Vec::<AwbcTypeId>::read_wire(reader)?),
            22 => AwbcRuntimeTypeShape::Nominal {
                public_id: AwbcStringId::read_wire(reader)?,
                layout: <[u8; 32]>::read_wire(reader)?,
                arguments: Vec::<AwbcTypeId>::read_wire(reader)?,
            },
            23 => AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId::read_wire(reader)?,
                admission: RuntimeOpaqueTypeAdmission::read_wire(reader)?,
                value_class: RuntimeOpaqueValueClass::read_wire(reader)?,
                persistence: RuntimeOpaquePersistence::read_wire(reader)?,
                arguments: Vec::<AwbcTypeId>::read_wire(reader)?,
            },
            24 | 42 => AwbcRuntimeTypeShape::NominalRecord {
                public_id: AwbcStringId::read_wire(reader)?,
                layout: <[u8; 32]>::read_wire(reader)?,
                arguments: Vec::<AwbcTypeId>::read_wire(reader)?,
                shape: RuntimeNominalRecordShape::read_wire(reader)?,
                fields: Vec::<AwbcRecordField>::read_wire(reader)?,
            },
            25 => AwbcRuntimeTypeShape::Bytes,
            26 => AwbcRuntimeTypeShape::Never,
            27 => AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::read_wire(reader)?),
            28 => AwbcRuntimeTypeShape::Progress,
            29 => AwbcRuntimeTypeShape::Range(AwbcTypeId::read_wire(reader)?),
            30 => AwbcRuntimeTypeShape::Iterator(AwbcTypeId::read_wire(reader)?),
            31 => AwbcRuntimeTypeShape::Array {
                item: AwbcTypeId::read_wire(reader)?,
                length: RuntimeArrayLength::read_wire(reader)?,
            },
            32 => AwbcRuntimeTypeShape::Map {
                kind: RuntimeMapKind::read_wire(reader)?,
                key: AwbcTypeId::read_wire(reader)?,
                value: AwbcTypeId::read_wire(reader)?,
            },
            33 => AwbcRuntimeTypeShape::Stream {
                item: AwbcTypeId::read_wire(reader)?,
                error: AwbcTypeId::read_wire(reader)?,
            },
            34 => AwbcRuntimeTypeShape::Shared(AwbcTypeId::read_wire(reader)?),
            35 => AwbcRuntimeTypeShape::Reference(AwbcTypeId::read_wire(reader)?),
            36 => AwbcRuntimeTypeShape::Function {
                contract: RuntimeFunctionTypeContract::read_wire(reader)?,
                parameters: Vec::<AwbcTypeId>::read_wire(reader)?,
                result: AwbcTypeId::read_wire(reader)?,
            },
            37 => AwbcRuntimeTypeShape::AgentValue,
            39 => AwbcRuntimeTypeShape::Color,
            40 => AwbcRuntimeTypeShape::Traversal {
                source: AwbcTypeId::read_wire(reader)?,
                mapping: AwbcTypeId::read_wire(reader)?,
            },
            41 => {
                let tag = u8::read_wire(reader)?;
                let kind = arcweft_interaction_model::presentation::PresentationResourceKind::from_semantic_tag(tag)
                    .ok_or(AwbcCodecError::UnknownTag { kind: "presentation resource", tag, offset })?;
                AwbcRuntimeTypeShape::PresentationResource(kind)
            }
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "runtime type",
                    tag,
                    offset,
                });
            }
        };
        let invariants = if shape_tag == 42 {
            let invariants = Vec::<RuntimeRecordLengthInvariant>::read_wire(reader)?;
            if invariants.is_empty() {
                return Err(AwbcCodecError::InvalidMetadata {
                    kind: "record length invariants",
                    message: "constrained record metadata requires at least one invariant"
                        .to_owned(),
                    offset,
                });
            }
            invariants
        } else {
            Vec::new()
        };
        let data_codec = Option::<RuntimeCodecUse>::read_wire(reader)?;
        let data_codec_arguments = Option::<Vec<RuntimeCodecUse>>::read_wire(reader)?;
        let mut ty = AwbcRuntimeType::new(semantic_identity, shape)
            .with_scope(scope)
            .with_length_invariants(invariants);
        if let Some(declaration) = declaration {
            ty = ty.with_nominal_declaration(declaration);
        }
        if let Some(codec) = data_codec {
            ty = ty.with_data_codec(codec);
        }
        if let Some(arguments) = data_codec_arguments {
            ty = ty.with_data_codec_arguments(arguments);
        }
        Ok(ty)
    }
}

impl Wire for RuntimeRecordLengthInvariant {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.field().write_wire(writer)?;
        self.divisor()
            .map_or(0, std::num::NonZeroU64::get)
            .write_wire(writer)?;
        (self.comparison() as u8).write_wire(writer)?;
        self.limit().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let field = RuntimeRecordFieldId::read_wire(reader)?;
        let divisor = std::num::NonZeroU64::new(u64::read_wire(reader)?);
        let offset = reader.offset();
        let tag = u8::read_wire(reader)?;
        let comparison =
            RuntimeLengthComparison::from_tag(tag).ok_or(AwbcCodecError::UnknownTag {
                kind: "length comparison",
                tag,
                offset,
            })?;
        Ok(Self::new(
            field,
            divisor,
            comparison,
            u64::read_wire(reader)?,
        ))
    }
}

fn write_runtime_type_shape(
    shape: &AwbcRuntimeTypeShape,
    invariants: &[RuntimeRecordLengthInvariant],
    writer: &mut Writer,
) -> Result<(), AwbcCodecError> {
    if !invariants.is_empty() && !matches!(shape, AwbcRuntimeTypeShape::NominalRecord { .. }) {
        return Err(AwbcCodecError::InvalidMetadata {
            kind: "record length invariants",
            message: "invariants require a nominal record".to_owned(),
            offset: writer.len(),
        });
    }
    match shape {
        AwbcRuntimeTypeShape::Unit => {
            writer.write_u8(0);
            Ok(())
        }
        AwbcRuntimeTypeShape::Bool => {
            writer.write_u8(1);
            Ok(())
        }
        AwbcRuntimeTypeShape::Int(kind) => write_tagged(writer, 2, kind),
        AwbcRuntimeTypeShape::UInt(kind) => write_tagged(writer, 3, kind),
        AwbcRuntimeTypeShape::Float(format) => write_tagged(writer, 4, format),
        AwbcRuntimeTypeShape::String => {
            writer.write_u8(6);
            Ok(())
        }
        AwbcRuntimeTypeShape::Char => {
            writer.write_u8(7);
            Ok(())
        }
        AwbcRuntimeTypeShape::Duration => {
            writer.write_u8(8);
            Ok(())
        }
        AwbcRuntimeTypeShape::EntityRef(reference) => {
            writer.write_u8(9);
            reference.write_wire(writer)?;
            Ok(())
        }
        AwbcRuntimeTypeShape::DenseNumeric(ty) => write_tagged(writer, 14, ty),
        AwbcRuntimeTypeShape::Dynamic => {
            writer.write_u8(20);
            Ok(())
        }
        AwbcRuntimeTypeShape::Bytes => {
            writer.write_u8(25);
            Ok(())
        }
        AwbcRuntimeTypeShape::Never => {
            writer.write_u8(26);
            Ok(())
        }
        AwbcRuntimeTypeShape::Progress => {
            writer.write_u8(28);
            Ok(())
        }
        AwbcRuntimeTypeShape::AgentValue => {
            writer.write_u8(37);
            Ok(())
        }
        AwbcRuntimeTypeShape::Color => {
            writer.write_u8(39);
            Ok(())
        }
        _ => write_runtime_type_composite_shape(shape, invariants, writer),
    }
}

fn write_runtime_type_composite_shape(
    shape: &AwbcRuntimeTypeShape,
    invariants: &[RuntimeRecordLengthInvariant],
    writer: &mut Writer,
) -> Result<(), AwbcCodecError> {
    match shape {
        AwbcRuntimeTypeShape::PresentationResource(kind) => {
            write_tagged(writer, 41, &kind.semantic_tag())
        }
        AwbcRuntimeTypeShape::Tuple(items) => write_tagged(writer, 10, items),
        AwbcRuntimeTypeShape::Sequence { kind, item } => {
            write_tagged_fields(writer, 11, |writer| {
                kind.write_wire(writer)?;
                item.write_wire(writer)
            })
        }
        AwbcRuntimeTypeShape::Record { public_id, fields } => {
            write_tagged_fields(writer, 12, |writer| {
                public_id.write_wire(writer)?;
                fields.write_wire(writer)
            })
        }
        AwbcRuntimeTypeShape::Variant {
            owner,
            arguments,
            cases,
        } => write_tagged_fields(writer, 13, |writer| {
            owner.write_wire(writer)?;
            arguments.write_wire(writer)?;
            cases.write_wire(writer)
        }),
        AwbcRuntimeTypeShape::Task(result) => write_tagged(writer, 18, result),
        AwbcRuntimeTypeShape::Need(value) => write_tagged(writer, 19, value),
        AwbcRuntimeTypeShape::Choice(alternatives) => write_tagged(writer, 21, alternatives),
        AwbcRuntimeTypeShape::Nominal {
            public_id,
            layout,
            arguments,
        } => write_tagged_fields(writer, 22, |writer| {
            public_id.write_wire(writer)?;
            layout.write_wire(writer)?;
            arguments.write_wire(writer)
        }),
        AwbcRuntimeTypeShape::Opaque {
            producer,
            admission,
            value_class,
            persistence,
            arguments,
        } => write_tagged_fields(writer, 23, |writer| {
            producer.write_wire(writer)?;
            admission.write_wire(writer)?;
            value_class.write_wire(writer)?;
            persistence.write_wire(writer)?;
            arguments.write_wire(writer)
        }),
        AwbcRuntimeTypeShape::NominalRecord {
            public_id,
            layout,
            arguments,
            shape,
            fields,
        } => write_tagged_fields(
            writer,
            if invariants.is_empty() { 24 } else { 42 },
            |writer| {
                public_id.write_wire(writer)?;
                layout.write_wire(writer)?;
                arguments.write_wire(writer)?;
                shape.write_wire(writer)?;
                fields.write_wire(writer)?;
                if !invariants.is_empty() {
                    writer.write_table(invariants)?;
                }
                Ok(())
            },
        ),
        AwbcRuntimeTypeShape::Agent(agent) => write_tagged(writer, 27, agent),
        AwbcRuntimeTypeShape::Range(item) => write_tagged(writer, 29, item),
        AwbcRuntimeTypeShape::Iterator(item) => write_tagged(writer, 30, item),
        AwbcRuntimeTypeShape::Array { item, length } => write_tagged_fields(writer, 31, |writer| {
            item.write_wire(writer)?;
            length.write_wire(writer)
        }),
        AwbcRuntimeTypeShape::Map { kind, key, value } => {
            write_tagged_fields(writer, 32, |writer| {
                kind.write_wire(writer)?;
                key.write_wire(writer)?;
                value.write_wire(writer)
            })
        }
        AwbcRuntimeTypeShape::Stream { item, error } => write_tagged_fields(writer, 33, |writer| {
            item.write_wire(writer)?;
            error.write_wire(writer)
        }),
        AwbcRuntimeTypeShape::Traversal { source, mapping } => {
            write_tagged_fields(writer, 40, |writer| {
                source.write_wire(writer)?;
                mapping.write_wire(writer)
            })
        }
        AwbcRuntimeTypeShape::Shared(value) => write_tagged(writer, 34, value),
        AwbcRuntimeTypeShape::Reference(value) => write_tagged(writer, 35, value),
        AwbcRuntimeTypeShape::Function {
            contract,
            parameters,
            result,
        } => write_tagged_fields(writer, 36, |writer| {
            contract.write_wire(writer)?;
            parameters.write_wire(writer)?;
            result.write_wire(writer)
        }),
        AwbcRuntimeTypeShape::BoundType(reference) => write_tagged_fields(writer, 38, |writer| {
            reference.depth().write_wire(writer)?;
            reference.slot().write_wire(writer)
        }),
        AwbcRuntimeTypeShape::Unit
        | AwbcRuntimeTypeShape::Bool
        | AwbcRuntimeTypeShape::Int(_)
        | AwbcRuntimeTypeShape::UInt(_)
        | AwbcRuntimeTypeShape::Float(_)
        | AwbcRuntimeTypeShape::String
        | AwbcRuntimeTypeShape::Color
        | AwbcRuntimeTypeShape::Char
        | AwbcRuntimeTypeShape::Bytes
        | AwbcRuntimeTypeShape::Duration
        | AwbcRuntimeTypeShape::EntityRef(_)
        | AwbcRuntimeTypeShape::DenseNumeric(_)
        | AwbcRuntimeTypeShape::Dynamic
        | AwbcRuntimeTypeShape::Never
        | AwbcRuntimeTypeShape::Progress
        | AwbcRuntimeTypeShape::AgentValue => {
            unreachable!("scalar runtime type delegated to scalar writer")
        }
    }
}

fn write_tagged<T: Wire>(writer: &mut Writer, tag: u8, value: &T) -> Result<(), AwbcCodecError> {
    writer.write_u8(tag);
    value.write_wire(writer)
}

fn write_tagged_fields(
    writer: &mut Writer,
    tag: u8,
    write_fields: impl FnOnce(&mut Writer) -> Result<(), AwbcCodecError>,
) -> Result<(), AwbcCodecError> {
    writer.write_u8(tag);
    write_fields(writer)
}

impl Wire for RuntimeAgentOperationalType {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.semantic_tag());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_semantic_tag(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "Agent runtime type",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcAgentTypeShape {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Leaf(agent) => {
                writer.write_u8(0);
                agent.write_wire(writer)
            }
            Self::Probe(value) => {
                writer.write_u8(1);
                value.write_wire(writer)
            }
            Self::DataShape(value) => {
                writer.write_u8(2);
                value.write_wire(writer)
            }
        }
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        match reader.read_u8()? {
            0 => RuntimeAgentOperationalType::read_wire(reader).map(Self::Leaf),
            1 => AwbcTypeId::read_wire(reader).map(Self::Probe),
            2 => AwbcTypeId::read_wire(reader).map(Self::DataShape),
            tag => Err(AwbcCodecError::UnknownTag {
                kind: "Agent runtime type shape",
                tag,
                offset,
            }),
        }
    }
}

impl Wire for AwbcConstant {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        match self {
            Self::Unit => writer.write_u8(0),
            Self::Bool(value) => {
                writer.write_u8(1);
                value.write_wire(writer)?;
            }
            Self::Int { kind, bits } => {
                writer.write_u8(2);
                kind.write_wire(writer)?;
                bits.write_wire(writer)?;
            }
            Self::UInt { kind, bits } => {
                writer.write_u8(3);
                kind.write_wire(writer)?;
                bits.write_wire(writer)?;
            }
            Self::F16Bits(value) => {
                writer.write_u8(20);
                value.write_wire(writer)?;
            }
            Self::BF16Bits(value) => {
                writer.write_u8(21);
                value.write_wire(writer)?;
            }
            Self::F128Bits(value) => {
                writer.write_u8(22);
                writer.write_u128_le(*value);
            }
            Self::F32Bits(value) => {
                writer.write_u8(4);
                writer.write_f32_bits(*value);
            }
            Self::F64Bits(value) => {
                writer.write_u8(5);
                writer.write_f64_bits(*value);
            }
            Self::String(value) => {
                writer.write_u8(6);
                value.write_wire(writer)?;
            }
            Self::Color(value) => {
                writer.write_u8(19);
                for channel in value.rgba8() {
                    channel.write_wire(writer)?;
                }
            }
            Self::Char(value) => {
                writer.write_u8(7);
                value.write_wire(writer)?;
            }
            Self::DurationNanos(value) => {
                writer.write_u8(8);
                value.write_wire(writer)?;
            }
            Self::EntityRef(value) => {
                writer.write_u8(9);
                value.write_wire(writer)?;
            }
            Self::Tuple(items) => {
                writer.write_u8(10);
                items.write_wire(writer)?;
            }
            Self::Sequence(items) => {
                writer.write_u8(11);
                items.write_wire(writer)?;
            }
            Self::Record { ty, fields } => {
                writer.write_u8(12);
                ty.write_wire(writer)?;
                fields.write_wire(writer)?;
            }
            Self::Variant { ty, case, payload } => {
                writer.write_u8(13);
                ty.write_wire(writer)?;
                case.write_wire(writer)?;
                payload.write_wire(writer)?;
            }
            Self::Range {
                start,
                end,
                inclusive,
            } => {
                writer.write_u8(17);
                start.write_wire(writer)?;
                end.write_wire(writer)?;
                inclusive.write_wire(writer)?;
            }
            Self::Bytes(bytes) => {
                writer.write_u8(14);
                bytes.write_wire(writer)?;
            }
            Self::DenseNumeric(dense) => {
                writer.write_u8(15);
                dense.write_wire(writer)?;
            }
            Self::Opaque { ty, payload } => {
                writer.write_u8(18);
                ty.write_wire(writer)?;
                payload.write_wire(writer)?;
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        Ok(match reader.read_u8()? {
            0 => Self::Unit,
            1 => Self::Bool(bool::read_wire(reader)?),
            2 => Self::Int {
                kind: AwbcSignedIntKind::read_wire(reader)?,
                bits: <[u8; 16]>::read_wire(reader)?,
            },
            3 => Self::UInt {
                kind: AwbcUnsignedIntKind::read_wire(reader)?,
                bits: <[u8; 16]>::read_wire(reader)?,
            },
            20 => Self::F16Bits(u16::read_wire(reader)?),
            21 => Self::BF16Bits(u16::read_wire(reader)?),
            22 => Self::F128Bits(reader.read_u128_le()?),
            4 => Self::F32Bits(reader.read_f32_bits()?),
            5 => Self::F64Bits(reader.read_f64_bits()?),
            6 => Self::String(AwbcStringId::read_wire(reader)?),
            19 => Self::Color(crate::value::RuntimeColor::from_rgba8([
                u8::read_wire(reader)?,
                u8::read_wire(reader)?,
                u8::read_wire(reader)?,
                u8::read_wire(reader)?,
            ])),
            7 => Self::Char(u32::read_wire(reader)?),
            8 => Self::DurationNanos(u64::read_wire(reader)?),
            9 => Self::EntityRef(RuntimeEntityReference::read_wire(reader)?),
            10 => Self::Tuple(Vec::<AwbcConstantId>::read_wire(reader)?),
            11 => Self::Sequence(Vec::<AwbcConstantId>::read_wire(reader)?),
            12 => Self::Record {
                ty: AwbcTypeId::read_wire(reader)?,
                fields: Vec::<AwbcConstantId>::read_wire(reader)?,
            },
            13 => Self::Variant {
                ty: AwbcTypeId::read_wire(reader)?,
                case: u32::read_wire(reader)?,
                payload: Option::<AwbcConstantId>::read_wire(reader)?,
            },
            17 => Self::Range {
                start: Option::<AwbcConstantId>::read_wire(reader)?,
                end: Option::<AwbcConstantId>::read_wire(reader)?,
                inclusive: bool::read_wire(reader)?,
            },
            14 => Self::Bytes(Vec::<u8>::read_wire(reader)?),
            15 => Self::DenseNumeric(crate::math::RuntimeDenseNumericPayload::read_wire(reader)?),
            18 => Self::Opaque {
                ty: AwbcTypeId::read_wire(reader)?,
                payload: AwbcConstantId::read_wire(reader)?,
            },
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "constant",
                    tag,
                    offset,
                });
            }
        })
    }
}

impl Wire for crate::math::RuntimeDenseNumericType {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        for part in self.semantic_parts() {
            writer.write_u8(part);
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        Self::from_semantic_parts([reader.read_u8()?, reader.read_u8()?]).ok_or_else(|| {
            AwbcCodecError::InvalidMetadata {
                kind: "dense numeric type",
                offset,
                message: "dense type roles are invalid".to_owned(),
            }
        })
    }
}

impl Wire for crate::math::RuntimeDenseNumericPayload {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.ty().write_wire(writer)?;
        writer.write_len(self.dimensions().len())?;
        for dimension in self.dimensions() {
            writer.write_u64_var(*dimension);
        }
        writer.write_len(self.elements().len())?;
        match self.elements() {
            crate::math::RuntimeDenseNumericElements::F16(values)
            | crate::math::RuntimeDenseNumericElements::BF16(values) => {
                for value in values {
                    writer.write_u16_le(*value);
                }
            }
            crate::math::RuntimeDenseNumericElements::F128(values) => {
                for value in values {
                    writer.write_u128_le(*value);
                }
            }
            crate::math::RuntimeDenseNumericElements::F32(values) => {
                for value in values {
                    writer.write_f32_bits(*value);
                }
            }
            crate::math::RuntimeDenseNumericElements::F64(values) => {
                for value in values {
                    writer.write_f64_bits(*value);
                }
            }
        }
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let ty = crate::math::RuntimeDenseNumericType::read_wire(reader)?;
        let rank = reader.read_len()?;
        Reader::check_limit("collection_items", rank, reader.budget().collection_items)?;
        let dimensions = (0..rank)
            .map(|_| reader.read_u64_var())
            .collect::<Result<Vec<_>, _>>()?;
        let len = reader.read_len()?;
        Reader::check_limit("tensor_elements", len, reader.budget().tensor_elements)?;
        Self::validate_shape(ty, &dimensions, len).map_err(|error| {
            AwbcCodecError::InvalidMetadata {
                kind: "dense numeric constant",
                offset,
                message: error.to_string(),
            }
        })?;
        let elements = match ty.scalar_format() {
            crate::math::FloatFormat::F16 => crate::math::RuntimeDenseNumericElements::F16(
                (0..len)
                    .map(|_| reader.read_u16_le())
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            crate::math::FloatFormat::BF16 => crate::math::RuntimeDenseNumericElements::BF16(
                (0..len)
                    .map(|_| reader.read_u16_le())
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            crate::math::FloatFormat::F128 => crate::math::RuntimeDenseNumericElements::F128(
                (0..len)
                    .map(|_| reader.read_u128_le())
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            crate::math::FloatFormat::F32 => crate::math::RuntimeDenseNumericElements::F32(
                (0..len)
                    .map(|_| reader.read_f32_bits())
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            crate::math::FloatFormat::F64 => crate::math::RuntimeDenseNumericElements::F64(
                (0..len)
                    .map(|_| reader.read_f64_bits())
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        };
        Self::try_new(ty, dimensions, elements).map_err(|error| AwbcCodecError::InvalidMetadata {
            kind: "dense numeric constant",
            offset,
            message: error.to_string(),
        })
    }
}

impl Wire for AwbcEffectSet {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.effects.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            effects: Vec::<AwbcStringId>::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcSignature {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.params.write_wire(writer)?;
        self.result.write_wire(writer)?;
        self.effects.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            params: Vec::<AwbcTypeId>::read_wire(reader)?,
            result: Option::<AwbcTypeId>::read_wire(reader)?,
            effects: AwbcEffectSetId::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcFrameLayout {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.slots.write_wire(writer)?;
        self.scopes.write_wire(writer)?;
        self.max_scope_depth.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            slots: Vec::<AwbcFrameSlot>::read_wire(reader)?,
            scopes: Vec::<AwbcScopeDefinition>::read_wire(reader)?,
            max_scope_depth: u32::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcScopeDefinition {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.parent.write_wire(writer)?;
        (self.kind as u8).write_wire(writer)?;
        match &self.identity {
            crate::scope::RuntimeScopeIdentity::Anonymous => 0u8.write_wire(writer),
            crate::scope::RuntimeScopeIdentity::Named(name) => {
                1u8.write_wire(writer)?;
                name.as_str().to_owned().write_wire(writer)
            }
        }
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let parent = Option::<AwbcScopeId>::read_wire(reader)?;
        let offset = reader.offset();
        let kind = match u8::read_wire(reader)? {
            0 => crate::scope::RuntimeScopeFrameKind::EmittedLexical,
            1 => crate::scope::RuntimeScopeFrameKind::Control,
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "scope frame kind",
                    tag,
                    offset,
                });
            }
        };
        let offset = reader.offset();
        let identity = match u8::read_wire(reader)? {
            0 => crate::scope::RuntimeScopeIdentity::Anonymous,
            1 => crate::scope::RuntimeScopeIdentity::Named(
                arcweft_id::DeclarationName::try_new(String::read_wire(reader)?).map_err(
                    |error| AwbcCodecError::InvalidMetadata {
                        kind: "scope name",
                        message: error.to_string(),
                        offset,
                    },
                )?,
            ),
            tag => {
                return Err(AwbcCodecError::UnknownTag {
                    kind: "scope identity",
                    tag,
                    offset,
                });
            }
        };
        Ok(Self {
            parent,
            kind,
            identity,
        })
    }
}

impl Wire for AwbcFrameSlot {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.name.write_wire(writer)?;
        self.ty.write_wire(writer)?;
        self.role.write_wire(writer)?;
        self.scope_depth.write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        Ok(Self {
            name: Option::<AwbcStringId>::read_wire(reader)?,
            ty: AwbcTypeId::read_wire(reader)?,
            role: AwbcFrameSlotRole::read_wire(reader)?,
            scope_depth: u32::read_wire(reader)?,
        })
    }
}

impl Wire for AwbcFrameSlotRole {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        writer.write_u8(self.encoded());
        Ok(())
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        let tag = reader.read_u8()?;
        Self::from_encoded(tag).ok_or(AwbcCodecError::UnknownTag {
            kind: "frame slot role",
            tag,
            offset,
        })
    }
}

impl Wire for AwbcFunctionFlags {
    fn write_wire(&self, writer: &mut Writer) -> Result<(), AwbcCodecError> {
        self.bits().write_wire(writer)
    }

    fn read_wire(reader: &mut Reader<'_>) -> Result<Self, AwbcCodecError> {
        let offset = reader.offset();
        AwbcFunctionFlags::try_from_bits(u32::read_wire(reader)?).map_err(|error| {
            AwbcCodecError::InvalidMetadata {
                kind: "function flags",
                message: error.to_string(),
                offset,
            }
        })
    }
}

#[cfg(test)]
mod nominal_variant_wire_tests {
    use super::*;
    use crate::awbc::codec::AwbcDecodeBudget;

    #[test]
    fn nominal_variant_owner_requires_its_complete_layout_in_version_one() {
        let owner = AwbcVariantIdentity::Nominal {
            public_id: AwbcStringId(300),
            layout: [0x42; 32],
        };
        let mut writer = Writer::default();
        owner.write_wire(&mut writer).unwrap();
        let bytes = writer.into_bytes();
        let mut expected = vec![0, 0xac, 0x02];
        expected.extend_from_slice(&[0x42; 32]);
        assert_eq!(bytes, expected);
        assert_eq!(
            AwbcVariantIdentity::read_wire(&mut Reader::new(&bytes, &AwbcDecodeBudget::default()))
                .unwrap(),
            owner
        );
        for length in 3..bytes.len() {
            assert!(
                AwbcVariantIdentity::read_wire(&mut Reader::new(
                    &bytes[..length],
                    &AwbcDecodeBudget::default()
                ))
                .is_err()
            );
        }
    }
}

#[cfg(test)]
mod opaque_wire_tests {
    use super::*;
    use crate::awbc::codec::AwbcDecodeBudget;
    use crate::pattern::RuntimeSemanticTypeId;

    #[test]
    fn opaque_type_and_constant_rows_have_canonical_tags_and_admission_bytes() {
        let ty = AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([9; 32]),
            AwbcRuntimeTypeShape::Opaque {
                producer: AwbcStringId(7),
                admission: RuntimeOpaqueTypeAdmission::ExactIdentity,
                value_class: RuntimeOpaqueValueClass::Plain,
                persistence: RuntimeOpaquePersistence::ConstantAndSnapshot,
                arguments: vec![],
            },
        );
        let mut writer = Writer::default();
        ty.write_wire(&mut writer).expect("encode opaque type");
        let mut expected = vec![9; 32];
        expected.push(0); // Root runtime type scope.
        expected.push(0); // No nominal declaration.
        expected.extend([23, 7]);
        expected.extend([0, 0, 0, 0]);
        expected.extend([0, 0]);
        assert_eq!(writer.into_bytes(), expected);

        let constant = AwbcConstant::Opaque {
            ty: AwbcTypeId(3),
            payload: AwbcConstantId(5),
        };
        let mut writer = Writer::default();
        constant
            .write_wire(&mut writer)
            .expect("encode opaque constant");
        assert_eq!(writer.into_bytes(), vec![18, 3, 5]);
    }

    #[test]
    fn opaque_type_decode_rejects_unknown_admission_tag() {
        let mut bytes = vec![0; 32];
        bytes.push(0); // Root runtime type scope.
        bytes.push(0); // No nominal declaration.
        bytes.extend([23, 0]);
        bytes.push(2);
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert!(matches!(
            AwbcRuntimeType::read_wire(&mut reader)
                .expect_err("unknown opaque admission must reject"),
            AwbcCodecError::UnknownTag {
                kind: "opaque type admission",
                tag: 2,
                offset: 36,
            }
        ));
    }

    #[test]
    fn tensor_shape_uses_canonical_varints_while_elements_remain_fixed_bits() {
        let mut values = vec![0; 128];
        values[..2].copy_from_slice(&[0x0102_0304, 0xa0b0_c0d0]);
        let constant = AwbcConstant::DenseNumeric(
            crate::math::RuntimeDenseNumericPayload::try_new(
                crate::math::RuntimeDenseNumericType::Tensor(crate::math::FloatFormat::F32),
                vec![1, 128],
                crate::math::RuntimeDenseNumericElements::F32(values),
            )
            .unwrap(),
        );
        let mut writer = Writer::default();
        constant
            .write_wire(&mut writer)
            .expect("encode tensor constant");
        let bytes = writer.into_bytes();

        assert_eq!(&bytes[..9], &[15, 1, 0, 2, 1, 0x80, 0x01, 0x80, 0x01]);
        assert_eq!(&bytes[9..13], &0x0102_0304_u32.to_le_bytes());
        assert_eq!(&bytes[13..17], &0xa0b0_c0d0_u32.to_le_bytes());

        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert_eq!(
            AwbcConstant::read_wire(&mut reader).expect("decode tensor constant"),
            constant
        );
        reader.finish().expect("consume tensor constant");
    }

    #[test]
    fn tensor_shape_rejects_noncanonical_dimension_varints() {
        let bytes = [15, 1, 0, 2, 0x81, 0x00, 0x80, 0x01, 0];
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());

        assert!(matches!(
            AwbcConstant::read_wire(&mut reader)
                .expect_err("overlong tensor dimension must reject"),
            AwbcCodecError::NonCanonicalVarint { offset: 4 }
        ));
    }

    #[test]
    fn dense_constant_decoder_rejects_roles_and_storage_before_payload() {
        for (bytes, expected) in [
            (vec![15, 2, 0], "dense numeric type"), // Unknown container role.
            (vec![15, 0, 5], "dense numeric type"), // Unknown scalar role.
            (vec![15, 1, 0, 0, 1], "dense numeric constant"), // Rank zero.
            (vec![15, 0, 0, 2, 1, 2, 1], "dense numeric constant"), // Shape mismatch.
            (vec![15, 0, 2, 2, 1, 2, 1], "dense numeric constant"), // Same for binary16.
            (vec![15, 0, 3, 2, 1, 2, 1], "dense numeric constant"), // bfloat16
            (vec![15, 0, 4, 2, 1, 2, 1], "dense numeric constant"), // binary128
        ] {
            let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
            assert!(
                matches!(AwbcConstant::read_wire(&mut reader),
                    Err(AwbcCodecError::InvalidMetadata {kind,..}) if kind==expected
                ),
                "{bytes:?}"
            );
        }
        let mut reader = Reader::new(&[16], &AwbcDecodeBudget::default());
        assert!(matches!(
            AwbcConstant::read_wire(&mut reader),
            Err(AwbcCodecError::UnknownTag { tag: 16, .. })
        ));
    }

    #[test]
    fn entity_reference_wire_roundtrip_preserves_character_look() {
        let reference = RuntimeEntityReference::CharacterLook {
            character: arcweft_character::id::CharacterId::try_new("character.alice")
                .expect("character identity"),
            look: CharacterLookId::try_new("normal").expect("look identity"),
        };
        let mut writer = Writer::default();
        reference
            .write_wire(&mut writer)
            .expect("encode character look identity");
        let bytes = writer.into_bytes();
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert_eq!(
            RuntimeEntityReference::read_wire(&mut reader).expect("decode character look identity"),
            reference
        );
        reader.finish().expect("consume character look identity");
    }
}

#[cfg(test)]
mod map_kind_wire_tests {
    use super::*;
    use crate::awbc::codec::AwbcDecodeBudget;

    #[test]
    fn map_runtime_type_wire_retains_ordering_kind_in_version_one() {
        let identity = RuntimeSemanticTypeId::from_bytes([0x5a; 32]);
        for (kind, tag) in [
            (RuntimeMapKind::Ordered, 0),
            (RuntimeMapKind::Sorted, 1),
            (RuntimeMapKind::BTree, 2),
        ] {
            let ty = AwbcRuntimeType::new(
                identity,
                AwbcRuntimeTypeShape::Map {
                    kind,
                    key: AwbcTypeId(0),
                    value: AwbcTypeId(1),
                },
            );
            let mut writer = Writer::default();
            ty.write_wire(&mut writer).expect("encode map runtime type");
            let bytes = writer.into_bytes();

            let mut expected = vec![0x5a; 32];
            expected.push(0); // Root runtime type scope.
            expected.push(0); // No nominal declaration.
            expected.extend([32, tag, 0, 1]);
            expected.extend([0, 0]);
            assert_eq!(bytes, expected);

            let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
            assert_eq!(
                AwbcRuntimeType::read_wire(&mut reader).expect("decode map runtime type"),
                ty
            );
            reader.finish().expect("consume map runtime type");
        }
    }

    #[test]
    fn map_runtime_type_wire_rejects_unknown_ordering_kind() {
        let mut bytes = vec![0x5a; 32];
        bytes.push(0); // Root runtime type scope.
        bytes.push(0); // No nominal declaration.
        bytes.extend([32, 3, 0, 1]);
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());

        assert!(matches!(
            AwbcRuntimeType::read_wire(&mut reader).expect_err("unknown map kind must reject"),
            AwbcCodecError::UnknownTag {
                kind: "runtime map kind",
                tag: 3,
                offset: 35,
            }
        ));
    }

    #[test]
    fn awbc_type_row_wire_retains_root_and_nominal_argument_codec_uses() {
        let codec = RuntimeCodecUse::Tuple {
            items: vec![
                RuntimeCodecUse::Bytes {
                    format: crate::entry::RuntimeBytesFormat::Hex,
                },
                RuntimeCodecUse::Plain,
            ]
            .into_boxed_slice(),
        };
        let ty = AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x6b; 32]),
            AwbcRuntimeTypeShape::Nominal {
                public_id: AwbcStringId(9),
                layout: [0x3c; 32],
                arguments: vec![AwbcTypeId(1), AwbcTypeId(2)],
            },
        )
        .with_nominal_declaration(crate::entry::RuntimeNominalDeclarationId::from_bytes(
            [0x72; 32],
        ))
        .with_data_codec(codec.clone())
        .with_data_codec_arguments(vec![codec.clone(), RuntimeCodecUse::NominalRef]);
        let mut writer = Writer::default();
        ty.write_wire(&mut writer)
            .expect("encode runtime type codec policy");
        let bytes = writer.into_bytes();
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        let decoded =
            AwbcRuntimeType::read_wire(&mut reader).expect("decode runtime type codec policy");
        reader.finish().expect("consume runtime type codec policy");

        assert_eq!(decoded, ty);
        assert_eq!(decoded.nominal_declaration(), ty.nominal_declaration());
        assert_eq!(decoded.data_codec(), Some(&codec));
        assert_eq!(
            decoded.data_codec_arguments(),
            Some(&[codec, RuntimeCodecUse::NominalRef][..])
        );

        let empty_arguments = AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x6c; 32]),
            AwbcRuntimeTypeShape::Nominal {
                public_id: AwbcStringId(9),
                layout: [0x3d; 32],
                arguments: vec![],
            },
        )
        .with_data_codec(RuntimeCodecUse::Plain)
        .with_data_codec_arguments(Vec::new());
        let absent_arguments = AwbcRuntimeType::new(
            empty_arguments.semantic_identity(),
            empty_arguments.shape().clone(),
        )
        .with_data_codec(RuntimeCodecUse::Plain);
        let mut empty_writer = Writer::default();
        empty_arguments
            .write_wire(&mut empty_writer)
            .expect("encode present empty codec arguments");
        let mut absent_writer = Writer::default();
        absent_arguments
            .write_wire(&mut absent_writer)
            .expect("encode absent codec arguments");
        let empty_bytes = empty_writer.into_bytes();
        let absent_bytes = absent_writer.into_bytes();
        assert_ne!(empty_bytes, absent_bytes);

        let mut empty_reader = Reader::new(&empty_bytes, &AwbcDecodeBudget::default());
        let decoded_empty = AwbcRuntimeType::read_wire(&mut empty_reader)
            .expect("decode present empty codec arguments");
        empty_reader
            .finish()
            .expect("consume empty codec arguments");
        assert_eq!(decoded_empty.data_codec_arguments(), Some(&[][..]));
    }

    #[test]
    fn action_nominal_wire_retains_the_original_declaration_and_rejects_foreign_families() {
        let declaration = crate::entry::RuntimeNominalDeclarationId::try_action(
            [0x72; 32],
            PublicId::try_new_engine_owned("action.feedback.submit").unwrap(),
        )
        .unwrap();
        let ty = AwbcRuntimeType::new(
            RuntimeSemanticTypeId::from_bytes([0x6b; 32]),
            AwbcRuntimeTypeShape::NominalRecord {
                public_id: AwbcStringId(0),
                layout: [0x3c; 32],
                arguments: vec![],
                shape: RuntimeNominalRecordShape::Record,
                fields: vec![],
            },
        )
        .with_nominal_declaration(declaration);
        let mut writer = Writer::default();
        ty.write_wire(&mut writer).unwrap();
        let bytes = writer.into_bytes();
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert_eq!(AwbcRuntimeType::read_wire(&mut reader).unwrap(), ty);
        reader.finish().unwrap();
        for end in 0..bytes.len() {
            assert!(
                AwbcRuntimeType::read_wire(&mut Reader::new(
                    &bytes[..end],
                    &AwbcDecodeBudget::default(),
                ))
                .is_err()
            );
        }
        let mut wrong = bytes;
        let offset = wrong
            .windows(b"action.feedback.submit".len())
            .position(|part| part == b"action.feedback.submit")
            .unwrap();
        wrong[offset..offset + 6].copy_from_slice(b"signal");
        assert!(matches!(
            AwbcRuntimeType::read_wire(&mut Reader::new(&wrong, &AwbcDecodeBudget::default(),)),
            Err(AwbcCodecError::InvalidMetadata {
                kind: "Action nominal declaration",
                ..
            })
        ));
    }
}

#[cfg(test)]
mod scope_kind_tests {
    use super::*;
    use crate::scope::{RuntimeScopeFrameKind, RuntimeScopeIdentity};
    #[test]
    fn scope_frame_kind_roundtrips_and_rejects_an_unknown_wire_tag() {
        for kind in [
            RuntimeScopeFrameKind::EmittedLexical,
            RuntimeScopeFrameKind::Control,
        ] {
            let value = AwbcScopeDefinition {
                parent: None,
                kind,
                identity: RuntimeScopeIdentity::Anonymous,
            };
            let mut writer = Writer::default();
            value.write_wire(&mut writer).unwrap();
            let bytes = writer.into_bytes();
            let mut reader = Reader::new(&bytes, &super::super::AwbcDecodeBudget::default());
            assert_eq!(AwbcScopeDefinition::read_wire(&mut reader).unwrap(), value);
            reader.finish().unwrap();
        }
        let mut writer = Writer::default();
        Option::<AwbcScopeId>::None.write_wire(&mut writer).unwrap();
        let offset = writer.len();
        writer.write_u8(7);
        writer.write_u8(0);
        let bytes = writer.into_bytes();
        let mut reader = Reader::new(&bytes, &super::super::AwbcDecodeBudget::default());
        assert!(
            matches!(AwbcScopeDefinition::read_wire(&mut reader),Err(AwbcCodecError::UnknownTag {kind:"scope frame kind",tag:7,offset:actual}) if actual==offset)
        );
        assert_eq!(crate::awbc::schema::AWBC_CODEC_VERSION, 1);
    }
}

#[cfg(test)]
mod imported_entity_wire_tests {
    use super::*;
    use crate::awbc::codec::AwbcDecodeBudget;
    use crate::value::RuntimeImportedProjectEntityReference;
    use arcweft_id::ProjectEntityReferenceFamily;

    #[test]
    fn imported_entity_wire_preserves_closed_family_original_digests_and_flow_identity() {
        for family in ProjectEntityReferenceFamily::ALL {
            let id = PublicId::try_new(format!("{}.fixture", family.prefix()))
                .expect("closed family ID");
            let flow = (family == ProjectEntityReferenceFamily::Flow).then(|| {
                crate::plan::FlowRuntimeId::from_checked_declaration_digest([0x77; 32], id.as_str())
                    .expect("Flow identity")
            });
            let original = RuntimeImportedProjectEntityReference::try_new(
                family, id, [1; 32], [2; 32], [3; 32], flow,
            )
            .expect("closed imported owner");
            let reference = RuntimeEntityReference::ImportedProject(original.clone());
            let mut writer = Writer::default();
            reference.write_wire(&mut writer).expect("encode owner");
            let bytes = writer.into_bytes();
            let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
            let RuntimeEntityReference::ImportedProject(decoded) =
                RuntimeEntityReference::read_wire(&mut reader).expect("decode owner")
            else {
                panic!("the wire must retain imported provenance, not just logical identity")
            };
            assert_eq!(decoded, original);
            reader.finish().expect("exact wire consumption");
        }
    }

    #[test]
    fn imported_entity_wire_rejects_unknown_family_and_mismatched_public_id() {
        let original = RuntimeEntityReference::ImportedProject(
            RuntimeImportedProjectEntityReference::try_new(
                ProjectEntityReferenceFamily::Signal,
                PublicId::try_new("signal.fixture").expect("ID"),
                [1; 32],
                [2; 32],
                [3; 32],
                None,
            )
            .expect("owner"),
        );
        let mut writer = Writer::default();
        original.write_wire(&mut writer).expect("encode");
        let mut bytes = writer.into_bytes();
        bytes[1] = 255;
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert!(matches!(
            RuntimeEntityReference::read_wire(&mut reader),
            Err(AwbcCodecError::UnknownTag {
                kind: "imported entity family",
                ..
            })
        ));
        bytes[1] = ProjectEntityReferenceFamily::Flow.semantic_tag();
        let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
        assert!(matches!(
            RuntimeEntityReference::read_wire(&mut reader),
            Err(AwbcCodecError::InvalidMetadata {
                kind: "imported entity owner",
                ..
            })
        ));
    }
}

#[cfg(test)]
mod presentation_handle_class_wire_tests {
    use super::*;
    use crate::awbc::codec::AwbcDecodeBudget;

    #[test]
    fn presentation_handle_class_wire_roundtrips_and_rejects_unknown_or_trailing_bytes() {
        {
            let class = RuntimeOpaqueValueClass::PresentationHandle;
            let mut writer = Writer::default();
            class.write_wire(&mut writer).unwrap();
            let bytes = writer.into_bytes();
            assert_eq!(bytes, [2]);
            let mut reader = Reader::new(&bytes, &AwbcDecodeBudget::default());
            assert_eq!(
                RuntimeOpaqueValueClass::read_wire(&mut reader).unwrap(),
                class
            );
            reader.finish().unwrap();
        }
        for bytes in [&[3][..], &[u8::MAX]] {
            let mut reader = Reader::new(bytes, &AwbcDecodeBudget::default());
            assert!(matches!(
                RuntimeOpaqueValueClass::read_wire(&mut reader),
                Err(AwbcCodecError::UnknownTag { .. })
            ));
        }
        let mut reader = Reader::new(&[2, 0], &AwbcDecodeBudget::default());
        assert_eq!(
            RuntimeOpaqueValueClass::read_wire(&mut reader).unwrap(),
            RuntimeOpaqueValueClass::PresentationHandle
        );
        assert!(reader.finish().is_err());
    }
}
