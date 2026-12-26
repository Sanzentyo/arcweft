use crate::BundleAwbcEncoding;
use crate::character_dialogue_generation::{
    decode_section as decode_character_dialogue_generation_section,
    encode_section as encode_character_dialogue_generation_section,
};
use crate::container::{
    ArtifactIdentity, BundleDigest, BundleKind as ContainerBundleKind, BundleSectionKind,
    BundleView, ContentResidency, ExternalSectionPayload, ReadBudget, SectionId, SectionInput,
    encode_bundle,
};
use crate::fx_definitions::FxDefinitions;
use crate::patch::PatchMaterializedTarget;
use crate::resource_codec::runtime::{
    AdapterRequirementsSection as CompactAdapterRequirementsSection,
    EntrypointsSection as CompactEntrypointsSection,
    RuntimeTypesSection as CompactRuntimeTypesSection,
};
use crate::resource_codec::{
    CharacterPresentationCatalogSection, CompactAssetCatalogSection, CompactAudioGraphSection,
    CompactContentCatalogSection, CompactDisplayCatalogSection, SourceMapSection,
};
use crate::resource_codec::{
    ViewInputResource, ViewProgramResource, ViewStyleResource, ViewTextResource, ViewThemeResource,
};
use crate::resource_type_manifests::{
    RESOURCE_TYPE_MANIFESTS_SECTION_SCHEMA, decode_resource_type_manifest_section_v1,
    resource_type_manifest_section_input_v1,
};
use crate::{
    ARCWEFT_BUNDLE_SCHEMA_VERSION, ArcweftBundle, BundleArtifactIdentity, BundleAwbcProgram,
    BundleCodecError, BundleKind, BundleManifest,
};
use arcweft_agent_protocol::artifact::AgentArtifactManifest;
use arcweft_resource_manifest::{ResourceManifestDecodeLimits, ResourceManifestPublicationLimits};
use arcweft_resource_model::registry::ResourceTypeRegistry;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::Arc;

mod source_projection;
mod style_cross_section;
use source_projection::validate_view_sources;
pub use style_cross_section::StyleCrossSectionReferenceError;
use style_cross_section::{validate_style_bundle_view, validate_style_section_inputs};

const AWFB_SECTION_SCHEMA_VERSION: u32 = 1;

/// An immutable product with the identity established from its source.
///
/// A logical product is validated and hashed as a typed model. An AWFB product
/// takes its identity from its validated container. Clones share the same model
/// and provenance across the runtime and its hosts.
#[derive(Clone, Debug)]
pub struct BundleArtifact {
    bundle: Arc<ArcweftBundle>,
    artifact_identity: BundleArtifactIdentity,
}

impl BundleArtifact {
    /// Identifies a bundle from its validated logical content.
    pub fn from_logical(bundle: Arc<ArcweftBundle>) -> Result<Self, BundleCodecError> {
        let identity = bundle.logical_identity()?;
        Ok(Self {
            bundle,
            artifact_identity: BundleArtifactIdentity::LogicalBundle { identity },
        })
    }

    /// Decodes an AWFB product using the host's engine resource types.
    pub fn from_awfb(
        bytes: &[u8],
        base_resource_types: &ResourceTypeRegistry,
    ) -> Result<Self, BundleCodecError> {
        let view = parse_product_container(bytes)?;
        Self::from_awfb_view(&view, base_resource_types)
    }

    /// Decodes a product within the bounds of an already validated container view.
    pub fn from_awfb_view(
        view: &BundleView<'_>,
        base_resource_types: &ResourceTypeRegistry,
    ) -> Result<Self, BundleCodecError> {
        Self::decode_view(view, base_resource_types, None)
    }

    /// Decodes a patch target after rechecking its materialized identity.
    pub fn from_materialized_target(
        target: &PatchMaterializedTarget,
        base_resource_types: &ResourceTypeRegistry,
    ) -> Result<Self, BundleCodecError> {
        let view = parse_product_container(target.bytes())?;
        Self::decode_view(
            &view,
            base_resource_types,
            Some(target.report().target_artifact),
        )
    }

    fn decode_view(
        view: &BundleView<'_>,
        base_resource_types: &ResourceTypeRegistry,
        expected: Option<ArtifactIdentity>,
    ) -> Result<Self, BundleCodecError> {
        let artifact_identity = view.artifact_identity();
        if let Some(expected) = expected
            && artifact_identity != expected
        {
            return Err(BundleCodecError::DecodeAwfb {
                message: format!(
                    "materialized target identity {artifact_identity:?} does not match verified identity {expected:?}"
                ),
            });
        }
        let bundle = decode_product(view, &[], Some(base_resource_types))?;
        Ok(Self {
            bundle: Arc::new(bundle),
            artifact_identity: BundleArtifactIdentity::AwfbContainer {
                identity: artifact_identity,
            },
        })
    }

    /// Returns the decoded product model.
    #[must_use]
    pub fn bundle(&self) -> &ArcweftBundle {
        &self.bundle
    }

    /// Returns the identity of the artifact that supplied the model.
    #[must_use]
    pub const fn artifact_identity(&self) -> BundleArtifactIdentity {
        self.artifact_identity
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ProductManifest<Payload = BundleAwbcEncoding> {
    schema_version: u32,
    bundle_kind: BundleKind,
    #[serde(default)]
    executable_payload: Payload,
    manifest: BundleManifest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<AgentArtifactManifest>,
}

// Missing is distinct from an explicit null or a malformed discriminator.
#[derive(Default)]
struct PayloadName(Option<String>);

impl<'de> Deserialize<'de> for PayloadName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|name| Self(Some(name)))
    }
}

impl From<&ArcweftBundle> for ProductManifest {
    fn from(bundle: &ArcweftBundle) -> Self {
        Self {
            schema_version: bundle.schema_version,
            bundle_kind: bundle.bundle_kind,
            executable_payload: bundle.product_awbc.encoding,
            manifest: bundle.manifest.clone(),
            agent: bundle.agent.clone(),
        }
    }
}

pub(crate) fn to_awfb_bytes(bundle: &ArcweftBundle) -> Result<Vec<u8>, BundleCodecError> {
    let manifest = encode_json(&ProductManifest::from(bundle))?;
    let sections = product_section_inputs(bundle)?;
    encode_bundle(container_kind(bundle.bundle_kind), &manifest, sections).map_err(Into::into)
}

fn product_section_inputs(bundle: &ArcweftBundle) -> Result<Vec<SectionInput>, BundleCodecError> {
    let sections = vec![
        required_section(
            BundleSectionKind::ProgramBytecode,
            bundle.product_awbc.encode_product_section()?,
        ),
        required_section(
            BundleSectionKind::RuntimeTypes,
            CompactRuntimeTypesSection::from_bundle(bundle)
                .and_then(|section| section.encode_canonical_section())?,
        ),
        required_section(
            BundleSectionKind::Entrypoints,
            CompactEntrypointsSection::from_bundle(bundle)
                .and_then(|section| section.encode_canonical_section())?,
        ),
        required_section(
            BundleSectionKind::AdapterRequirements,
            CompactAdapterRequirementsSection::from_bundle(bundle)
                .and_then(|section| section.encode_canonical_section())?,
        ),
        required_section(
            BundleSectionKind::ContentCatalog,
            CompactContentCatalogSection::from_bundle(bundle).encode_canonical_section()?,
        ),
        optional_section(
            BundleSectionKind::DisplayCatalog,
            CompactDisplayCatalogSection::from_bundle(bundle).encode_canonical_section()?,
        ),
        optional_section(
            BundleSectionKind::SourceMap,
            bundle.source_map.encode_canonical_section()?,
        ),
    ]
    .into_iter()
    .chain(optional_asset_catalog_section(bundle)?)
    .chain(optional_audio_graph_section(bundle)?)
    .chain(optional_locale_catalog_section(bundle)?)
    .chain(optional_character_dialogue_generation_section(bundle)?)
    .chain(encode_optional_section(
        BundleSectionKind::ViewProgram,
        bundle.view_program.as_ref(),
        ViewProgramResource::encode_canonical_section,
    )?)
    .chain(encode_optional_section(
        BundleSectionKind::ViewStyle,
        bundle.view_style.as_ref(),
        ViewStyleResource::encode_canonical_section,
    )?)
    .chain(encode_optional_section(
        BundleSectionKind::ViewText,
        bundle.view_text.as_ref(),
        ViewTextResource::encode_canonical_section,
    )?)
    .chain(encode_optional_section(
        BundleSectionKind::ViewInput,
        bundle.view_input.as_ref(),
        ViewInputResource::encode_canonical_section,
    )?)
    .chain(encode_optional_section(
        BundleSectionKind::ViewTheme,
        bundle.view_theme.as_ref(),
        ViewThemeResource::encode_canonical_section,
    )?)
    .chain(optional_fx_definitions_section(bundle)?)
    .chain(optional_resource_type_manifests_section(bundle)?)
    .collect::<Vec<_>>();
    validate_style_section_inputs(bundle.view_style.as_ref(), &sections)
        .map_err(|error| BundleCodecError::EncodeStyleReference(Box::new(error)))?;

    Ok(sections)
}

pub(crate) fn from_awfb_slice(bytes: &[u8]) -> Result<ArcweftBundle, BundleCodecError> {
    from_awfb_slice_with_external_sections_and_resource_types(bytes, &[], None)
}

pub(crate) fn from_awfb_slice_with_resource_types(
    bytes: &[u8],
    base_resource_types: &ResourceTypeRegistry,
) -> Result<ArcweftBundle, BundleCodecError> {
    from_awfb_slice_with_external_sections_and_resource_types(bytes, &[], Some(base_resource_types))
}

pub(crate) fn from_awfb_slice_with_external_sections(
    bytes: &[u8],
    external_sections: &[ExternalSectionPayload],
) -> Result<ArcweftBundle, BundleCodecError> {
    from_awfb_slice_with_external_sections_and_resource_types(bytes, external_sections, None)
}

pub(crate) fn from_awfb_slice_with_external_sections_and_resource_types(
    bytes: &[u8],
    external_sections: &[ExternalSectionPayload],
    base_resource_types: Option<&ResourceTypeRegistry>,
) -> Result<ArcweftBundle, BundleCodecError> {
    let view = parse_product_container(bytes)?;
    decode_product(&view, external_sections, base_resource_types)
}

fn parse_product_container(bytes: &[u8]) -> Result<BundleView<'_>, BundleCodecError> {
    BundleView::parse(bytes, ReadBudget::default()).map_err(Into::into)
}

fn decode_product(
    view: &BundleView<'_>,
    external_sections: &[ExternalSectionPayload],
    base_resource_types: Option<&ResourceTypeRegistry>,
) -> Result<ArcweftBundle, BundleCodecError> {
    let product_manifest = decode_product_manifest(view.manifest())?;
    if product_manifest.schema_version != ARCWEFT_BUNDLE_SCHEMA_VERSION {
        return Err(BundleCodecError::UnsupportedSchema {
            actual: product_manifest.schema_version,
            expected: ARCWEFT_BUNDLE_SCHEMA_VERSION,
        });
    }
    if view.kind() != container_kind(product_manifest.bundle_kind) {
        return Err(BundleCodecError::DecodeAwfb {
            message: "container kind does not match product manifest bundle kind".to_owned(),
        });
    }
    let sections = ProductSections {
        view,
        external_sections,
    };
    let product_awbc = match product_manifest.executable_payload {
        BundleAwbcEncoding::AwbcV1 => sections.required(
            BundleSectionKind::ProgramBytecode,
            BundleAwbcProgram::decode_product_section,
        )?,
    };
    let runtime_types = sections.required(
        BundleSectionKind::RuntimeTypes,
        CompactRuntimeTypesSection::decode_canonical_section,
    )?;
    runtime_types.validate_awbc(product_awbc.program())?;
    let entrypoints = sections.required(
        BundleSectionKind::Entrypoints,
        CompactEntrypointsSection::decode_canonical_section,
    )?;
    entrypoints.validate_manifest(&product_manifest.manifest)?;
    entrypoints.validate_awbc(product_awbc.program())?;
    let adapters = sections.required(
        BundleSectionKind::AdapterRequirements,
        CompactAdapterRequirementsSection::decode_canonical_section,
    )?;
    let content = sections.required(
        BundleSectionKind::ContentCatalog,
        CompactContentCatalogSection::decode_canonical_section,
    )?;
    let character_presentation = sections.optional(
        BundleSectionKind::LocaleCatalog,
        CharacterPresentationCatalogSection::decode_canonical,
    )?;
    let (character_dialogue_generation, character_packages) = sections
        .optional(BundleSectionKind::CharacterDialogueGeneration, |bytes| {
            decode_character_dialogue_generation_section(bytes, &product_awbc.program_owner())
        })?
        .unwrap_or_default();
    if content.dialogue_content.records().is_empty() != character_presentation.is_none() {
        return Err(BundleCodecError::DecodeAwfb {
            message: "AWFB dialogue content and LocaleCatalog presence disagree".to_owned(),
        });
    }
    let assets = sections
        .optional(
            BundleSectionKind::AssetCatalog,
            CompactAssetCatalogSection::decode_canonical_section,
        )?
        .unwrap_or_default();
    let display = sections.required(
        BundleSectionKind::DisplayCatalog,
        CompactDisplayCatalogSection::decode_canonical_section,
    )?;
    let source_map = sections.required(
        BundleSectionKind::SourceMap,
        SourceMapSection::decode_canonical_section,
    )?;
    let view_program = sections.optional(
        BundleSectionKind::ViewProgram,
        ViewProgramResource::decode_canonical_section,
    )?;
    let view_style = sections.optional(
        BundleSectionKind::ViewStyle,
        ViewStyleResource::decode_canonical_section,
    )?;
    validate_view_sources(
        view_program.as_ref(),
        view_style.as_ref(),
        Some(&source_map),
    )?;
    let audio = sections
        .optional(
            BundleSectionKind::AudioGraph,
            CompactAudioGraphSection::decode_canonical_section,
        )?
        .map(|section| section.graph);
    let view_text = sections.optional(
        BundleSectionKind::ViewText,
        ViewTextResource::decode_canonical_section,
    )?;
    let view_input = sections.optional(
        BundleSectionKind::ViewInput,
        ViewInputResource::decode_canonical_section,
    )?;
    let view_theme = sections.optional(
        BundleSectionKind::ViewTheme,
        ViewThemeResource::decode_canonical_section,
    )?;
    let fx_definitions = sections
        .optional(
            BundleSectionKind::FxDefinitions,
            FxDefinitions::decode_canonical_section,
        )?
        .unwrap_or_default();
    let resource_type_manifests = sections.resource_type_manifests(base_resource_types)?;
    validate_style_bundle_view(view_style.as_ref(), view, external_sections)
        .map_err(|error| BundleCodecError::DecodeStyleReference(Box::new(error)))?;

    let bundle = ArcweftBundle {
        schema_version: product_manifest.schema_version,
        bundle_kind: product_manifest.bundle_kind,
        manifest: product_manifest.manifest,
        agent: product_manifest.agent,
        source_map,
        product_awbc,
        dialogue_content: content.dialogue_content,
        character_presentation,
        character_dialogue_generation,
        resource_type_manifests,
        fx_definitions,
        adapter_manifests: adapters.adapter_manifests,
        virtual_files: assets.virtual_files,
        image_assets: assets.image_assets,
        character_packages,
        audio,
        image_objects: display.image_objects,
        view_program,
        view_style,
        view_text,
        view_input,
        view_theme,
    };
    bundle.validate_schema_and_kind()?;
    Ok(bundle)
}

fn optional_resource_type_manifests_section(
    bundle: &ArcweftBundle,
) -> Result<Option<SectionInput>, BundleCodecError> {
    bundle
        .resource_type_manifests
        .as_ref()
        .map_or(Ok(None), |manifests| {
            resource_type_manifest_section_input_v1(
                section_id(BundleSectionKind::ResourceTypeManifests),
                manifests,
            )
            .map_err(BundleCodecError::from)
        })
}

/// Product sections are singletons by kind, even when distinct descriptors
/// have different IDs. Embedded and fetched payloads share the same checks.
struct ProductSections<'a> {
    view: &'a BundleView<'a>,
    external_sections: &'a [ExternalSectionPayload],
}

impl ProductSections<'_> {
    fn descriptor(
        &self,
        kind: BundleSectionKind,
    ) -> Result<Option<&crate::container::SectionDescriptor>, BundleCodecError> {
        let mut matches = self
            .view
            .sections()
            .iter()
            .filter(|entry| entry.known_kind() == Some(kind));
        let descriptor = matches.next();
        if matches.next().is_some() {
            return Err(BundleCodecError::DuplicateSection(kind));
        }
        Ok(descriptor)
    }

    fn bytes(&self, kind: BundleSectionKind, id: SectionId) -> Result<Vec<u8>, BundleCodecError> {
        self.view
            .decoded_section_with_external_payloads(id, self.external_sections)?
            .ok_or(BundleCodecError::MissingSection(kind))
    }

    fn required<T, E: Into<BundleCodecError>>(
        &self,
        kind: BundleSectionKind,
        decode: impl FnOnce(&[u8]) -> Result<T, E>,
    ) -> Result<T, BundleCodecError> {
        self.optional(kind, decode)?
            .ok_or(BundleCodecError::MissingSection(kind))
    }

    fn optional<T, E: Into<BundleCodecError>>(
        &self,
        kind: BundleSectionKind,
        decode: impl FnOnce(&[u8]) -> Result<T, E>,
    ) -> Result<Option<T>, BundleCodecError> {
        let Some(descriptor) = self.descriptor(kind)? else {
            return Ok(None);
        };
        let bytes = self.bytes(kind, descriptor.id())?;
        decode(&bytes).map(Some).map_err(Into::into)
    }

    fn resource_type_manifests(
        &self,
        base: Option<&ResourceTypeRegistry>,
    ) -> Result<
        Option<arcweft_resource_manifest::PublishedResourceTypeManifestSetV1>,
        BundleCodecError,
    > {
        let kind = BundleSectionKind::ResourceTypeManifests;
        let Some(descriptor) = self.descriptor(kind)? else {
            return Ok(None);
        };
        if !descriptor.required()
            || descriptor.schema_version() != RESOURCE_TYPE_MANIFESTS_SECTION_SCHEMA
        {
            return Err(BundleCodecError::DecodeAwfb {
                message: "AWFB ResourceTypeManifests section must be required schema 1".to_owned(),
            });
        }
        let base = base.ok_or_else(|| BundleCodecError::DecodeAwfb {
            message: "AWFB ResourceTypeManifests section requires an explicit engine base registry"
                .to_owned(),
        })?;
        let bytes = self.bytes(kind, descriptor.id())?;
        decode_resource_type_manifest_section_v1(
            &bytes,
            base,
            ResourceManifestDecodeLimits::PRODUCTION,
            ResourceManifestPublicationLimits::PRODUCTION,
        )
        .map(Some)
        .map_err(BundleCodecError::from)
    }
}

fn optional_asset_catalog_section(
    bundle: &ArcweftBundle,
) -> Result<Option<SectionInput>, BundleCodecError> {
    let section = CompactAssetCatalogSection::from_bundle(bundle);
    if section.is_empty() {
        return Ok(None);
    }
    Ok(Some(optional_section(
        BundleSectionKind::AssetCatalog,
        section.encode_canonical_section()?,
    )))
}

fn optional_audio_graph_section(
    bundle: &ArcweftBundle,
) -> Result<Option<SectionInput>, BundleCodecError> {
    encode_optional_section(
        BundleSectionKind::AudioGraph,
        bundle
            .audio
            .clone()
            .map(CompactAudioGraphSection::from_graph)
            .as_ref(),
        CompactAudioGraphSection::encode_canonical_section,
    )
}

fn optional_locale_catalog_section(
    bundle: &ArcweftBundle,
) -> Result<Option<SectionInput>, BundleCodecError> {
    if bundle.dialogue_content.records().is_empty() {
        if bundle.character_presentation.is_some() {
            return Err(BundleCodecError::EncodeAwfb {
                message: "LocaleCatalog is present without executable dialogue content".to_owned(),
            });
        }
        return Ok(None);
    }
    let catalog =
        bundle
            .character_presentation
            .as_ref()
            .ok_or_else(|| BundleCodecError::EncodeAwfb {
                message: "executable dialogue content requires LocaleCatalog".to_owned(),
            })?;
    Ok(Some(optional_section(
        BundleSectionKind::LocaleCatalog,
        CharacterPresentationCatalogSection::encode_canonical(catalog)?,
    )))
}

fn optional_character_dialogue_generation_section(
    bundle: &ArcweftBundle,
) -> Result<Option<SectionInput>, BundleCodecError> {
    if bundle.character_dialogue_generation.is_none() && bundle.character_packages.is_empty() {
        return Ok(None);
    }
    let bytes = encode_character_dialogue_generation_section(
        bundle.character_dialogue_generation.as_ref(),
        &bundle.character_packages,
        &bundle.product_awbc.program_owner(),
    )?;
    Ok(Some(required_section(
        BundleSectionKind::CharacterDialogueGeneration,
        bytes,
    )))
}

fn optional_fx_definitions_section(
    bundle: &ArcweftBundle,
) -> Result<Option<SectionInput>, BundleCodecError> {
    encode_optional_section(
        BundleSectionKind::FxDefinitions,
        (!bundle.fx_definitions.is_empty()).then_some(&bundle.fx_definitions),
        FxDefinitions::encode_canonical_section,
    )
}

fn encode_optional_section<T, E: Into<BundleCodecError>>(
    kind: BundleSectionKind,
    value: Option<&T>,
    encode: impl FnOnce(&T) -> Result<Vec<u8>, E>,
) -> Result<Option<SectionInput>, BundleCodecError> {
    let bytes = value.map(encode).transpose().map_err(Into::into)?;
    Ok(bytes.map(|bytes| optional_section(kind, bytes)))
}

fn required_section(kind: BundleSectionKind, bytes: Vec<u8>) -> SectionInput {
    SectionInput::embedded(
        section_id(kind),
        kind,
        AWFB_SECTION_SCHEMA_VERSION,
        ContentResidency::Startup,
        true,
        bytes,
    )
}

fn optional_section(kind: BundleSectionKind, bytes: Vec<u8>) -> SectionInput {
    SectionInput::embedded(
        section_id(kind),
        kind,
        AWFB_SECTION_SCHEMA_VERSION,
        kind.default_residency(),
        false,
        bytes,
    )
}

fn encode_json<T>(value: &T) -> Result<Vec<u8>, BundleCodecError>
where
    T: Serialize,
{
    serde_json::to_vec(value).map_err(BundleCodecError::EncodeManifest)
}

fn decode_product_manifest(bytes: &[u8]) -> Result<ProductManifest, BundleCodecError> {
    let ProductManifest {
        schema_version,
        bundle_kind,
        executable_payload: PayloadName(payload),
        manifest,
        agent,
    } = serde_json::from_slice(bytes).map_err(BundleCodecError::DecodeManifest)?;
    let name = payload.ok_or(BundleCodecError::MissingProductExecutablePayload)?;
    Ok(ProductManifest {
        schema_version,
        bundle_kind,
        executable_payload: BundleAwbcEncoding::try_from(name)?,
        manifest,
        agent,
    })
}

fn container_kind(kind: BundleKind) -> ContainerBundleKind {
    match kind {
        BundleKind::Game => ContainerBundleKind::Program,
        BundleKind::AgentController => ContainerBundleKind::AgentController,
    }
}

fn section_id(kind: BundleSectionKind) -> SectionId {
    let mut id = [0_u8; 16];
    id[..4].copy_from_slice(&kind.encoded().to_le_bytes());
    id[4..].copy_from_slice(&BundleDigest::of(b"arcweft-awfb-v1-section").as_bytes()[..12]);
    SectionId::from_bytes(id)
}

#[cfg(test)]
mod tests {
    use super::{
        AWFB_SECTION_SCHEMA_VERSION, BundleAwbcEncoding, ProductManifest, container_kind,
        encode_json, from_awfb_slice, from_awfb_slice_with_resource_types, product_section_inputs,
        section_id, to_awfb_bytes,
    };
    use crate::character_package::BundleCharacterPackage;
    use crate::container::{
        BundleDigest, BundleSectionKind, BundleView, ExternalSectionPayload, ReadBudget,
        SectionInput, encode_bundle,
    };
    use crate::fx_definitions::FxDefinitions;
    use crate::resource_codec::SourceMapSection;
    use crate::resource_type_manifests::RESOURCE_TYPE_MANIFESTS_SECTION_SCHEMA;
    use crate::{
        ARCWEFT_BUNDLE_SCHEMA_VERSION, ArcweftBundle, BundleCodecError, BundleFormat,
        BundleManifest, BundleRuntimeBinding,
    };
    use arcweft_character::id::CharacterId;
    use arcweft_character::manifest::CharacterManifest;
    use arcweft_character::package::{CharacterLayerPayload, CharacterPackage};
    use arcweft_core::awbc::schema::{
        AwbcBlock, AwbcBlockId, AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget,
        AwbcFlowBinding, AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFunction,
        AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId, AwbcFunctionKind, AwbcProgram,
        AwbcSafePointKind, AwbcSignature, AwbcSignatureId, AwbcStringId, AwbcTableRange,
        AwbcTerminator,
    };
    use arcweft_core::effect::RuntimeArtifactFingerprint;
    use arcweft_core::entry::{FlowContractHash, RuntimeFlowExecutable};
    use arcweft_presentation::fx::{FxDefinition, FxGraph, FxId, FxNode};
    use arcweft_resource_manifest::{
        ResourceManifestDecodeLimits, ResourceManifestPublicationLimits,
    };
    use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
    use arcweft_text_model::DialogueContentCatalog;
    use std::path::Path;

    #[test]
    fn canonical_source_map_is_required_and_unique_across_distinct_section_ids() {
        let bundle = empty_bundle();
        let manifest = encode_json(&ProductManifest::from(&bundle)).unwrap();
        let kind = BundleSectionKind::SourceMap;
        let decode = |sections| {
            let bytes =
                encode_bundle(container_kind(bundle.bundle_kind), &manifest, sections).unwrap();
            from_awfb_slice(&bytes)
        };
        let mut sections = product_section_inputs(&bundle).unwrap();
        let index = sections
            .iter()
            .position(|section| section.known_kind() == Some(kind))
            .unwrap();
        let original = sections.remove(index);
        assert!(
            matches!(decode(sections.clone()), Err(BundleCodecError::MissingSection(k)) if k == kind)
        );
        sections.push(original);
        decode(sections.clone()).unwrap();
        sections.push(SectionInput::embedded(
            crate::container::SectionId::from_bytes([0x5a; 16]),
            kind,
            AWFB_SECTION_SCHEMA_VERSION,
            kind.default_residency(),
            false,
            bundle.source_map.encode_canonical_section().unwrap(),
        ));
        assert!(
            matches!(decode(sections), Err(BundleCodecError::DuplicateSection(k)) if k == kind)
        );
    }

    #[test]
    fn awfb_product_decodes_verified_external_program_bytecode_section() {
        let bundle = empty_bundle();
        let (bytes, payload) = awfb_with_external_bytecode(&bundle);

        let inline_error =
            super::from_awfb_slice(&bytes).expect_err("external bytecode requires payload");
        assert!(matches!(inline_error,
            BundleCodecError::SectionPayload(crate::container::ExternalSectionPayloadError::MissingPayload(id))
                if id == payload.id()));

        let decoded = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect("external bytecode payload decodes");

        assert_eq!(decoded.product_awbc(), bundle.product_awbc());
        assert_eq!(decoded.manifest, bundle.manifest);
    }

    #[test]
    fn awfb_product_path_decode_accepts_external_sections() {
        let bundle = empty_bundle();
        let (bytes, payload) = awfb_with_external_bytecode(&bundle);

        let decoded = ArcweftBundle::from_product_path_slice_with_external_sections(
            Path::new("game.awfb"),
            &bytes,
            &[payload],
        )
        .expect("external product payload decodes");

        assert_eq!(decoded.product_awbc(), bundle.product_awbc());
        assert_eq!(decoded.manifest, bundle.manifest);
    }

    #[test]
    fn awfb_product_encodes_program_bytecode_as_canonical_awbc() {
        let bundle = empty_bundle();
        let bytes = bundle
            .to_format_bytes(BundleFormat::Awfb)
            .expect("AWFB encodes");
        let view = BundleView::parse(&bytes, ReadBudget::default()).expect("AWFB parses");
        let descriptor = view
            .sections()
            .iter()
            .find(|section| section.known_kind() == Some(BundleSectionKind::ProgramBytecode))
            .expect("program bytecode section exists");
        let bytecode_bytes = view
            .decoded_section(descriptor.id())
            .expect("bytecode section decodes")
            .expect("bytecode section is embedded");

        assert_ne!(bytecode_bytes.first(), Some(&b'{'));
        assert_eq!(
            bytecode_bytes,
            bundle
                .product_awbc_program()
                .encode_canonical()
                .expect("AWBC encodes")
        );
        assert_eq!(
            super::from_awfb_slice(&bytes)
                .expect("AWBC bytecode AWFB decodes")
                .product_awbc(),
            bundle.product_awbc()
        );
    }

    #[test]
    fn documented_product_manifest_round_trips_through_the_product_decoder() {
        let input = include_bytes!("../../../docs/examples/product-awfb-awbc-v1-manifest.json");
        let decoded = super::decode_product_manifest(input).unwrap();
        let expected: serde_json::Value = serde_json::from_slice(input).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), expected);
        assert_eq!(
            decoded.manifest.runtime.entry_flow.as_deref(),
            Some("flow.main")
        );
    }

    #[test]
    fn awfb_product_manifest_discriminator_round_trips_canonically() {
        let bundle = empty_bundle();
        let bytes = bundle
            .to_format_bytes(BundleFormat::Awfb)
            .expect("AWFB encodes");
        let view = BundleView::parse(&bytes, ReadBudget::default()).expect("AWFB parses");
        let manifest = serde_json::from_slice::<serde_json::Value>(view.manifest())
            .expect("product manifest is JSON");

        assert_eq!(
            manifest
                .get("executable_payload")
                .and_then(|value| value.as_str()),
            Some(BundleAwbcEncoding::AwbcV1.wire_name())
        );
        assert_eq!(
            manifest.pointer("/manifest/runtime/artifact_fingerprint"),
            Some(
                &serde_json::to_value(test_runtime_artifact_fingerprint())
                    .expect("runtime artifact fingerprint is JSON")
            )
        );

        let decoded = ArcweftBundle::from_format_slice(BundleFormat::Awfb, &bytes)
            .expect("canonical product manifest decodes");
        assert_eq!(decoded, bundle);
        assert_eq!(
            decoded
                .to_format_bytes(BundleFormat::Awfb)
                .expect("decoded AWFB re-encodes"),
            bytes,
            "canonical product bytes must be deterministic after round-trip"
        );
    }

    #[test]
    fn awfb_product_rejects_missing_executable_payload_discriminator() {
        let bundle = empty_bundle();
        let mut manifest = product_manifest_json(&bundle);
        manifest
            .as_object_mut()
            .expect("product manifest is an object")
            .remove("executable_payload");
        let (bytes, payload) = awfb_with_external_bytecode_and_manifest(&bundle, &manifest);

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("missing executable payload discriminator is rejected");

        assert!(matches!(
            error,
            BundleCodecError::MissingProductExecutablePayload
        ));
    }

    #[test]
    fn awfb_product_rejects_null_executable_payload_as_malformed() {
        let bundle = empty_bundle();
        let mut manifest = product_manifest_json(&bundle);
        manifest["executable_payload"] = serde_json::Value::Null;
        let (bytes, payload) = awfb_with_external_bytecode_and_manifest(&bundle, &manifest);

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("null executable payload discriminator is malformed");

        assert!(
            matches!(error, BundleCodecError::DecodeManifest(ref source) if source.is_data()),
            "{error:?}"
        );
    }

    #[test]
    fn awfb_product_rejects_duplicate_executable_payload_as_malformed() {
        let bundle = empty_bundle();
        let manifest = String::from_utf8(
            encode_json(&ProductManifest::from(&bundle)).expect("canonical manifest encodes"),
        )
        .expect("canonical manifest is UTF-8");
        let manifest_body = manifest
            .strip_prefix('{')
            .expect("canonical manifest is a JSON object");
        let manifest = format!(
            "{{\"executable_payload\":\"{}\",{}",
            BundleAwbcEncoding::AwbcV1.wire_name(),
            manifest_body
        );
        let (bytes, payload) =
            awfb_with_external_bytecode_and_manifest_bytes(&bundle, manifest.as_bytes());

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("duplicate executable payload discriminator is malformed");

        assert!(
            matches!(error, BundleCodecError::DecodeManifest(ref source) if source.is_data()),
            "{error:?}"
        );
    }

    #[test]
    fn awfb_product_rejects_wrong_executable_payload_discriminator() {
        let bundle = empty_bundle();
        let mut manifest = product_manifest_json(&bundle);
        manifest["executable_payload"] = serde_json::Value::String("structured_json_v0".to_owned());
        let (bytes, payload) = awfb_with_external_bytecode_and_manifest(&bundle, &manifest);

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("wrong executable payload discriminator is rejected");

        assert!(matches!(
            error,
            BundleCodecError::UnsupportedProductExecutablePayload { actual }
                if actual == "structured_json_v0"
        ));
    }

    #[test]
    fn awfb_product_rejects_schema_five_after_runtime_artifact_cut() {
        let bundle = empty_bundle();
        let mut manifest = product_manifest_json(&bundle);
        manifest["schema_version"] = serde_json::json!(5);
        let (bytes, payload) = awfb_with_external_bytecode_and_manifest(&bundle, &manifest);

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("schema five product is rejected after the fingerprint cut");

        assert!(matches!(
            error,
            BundleCodecError::UnsupportedSchema {
                actual: 5,
                expected: ARCWEFT_BUNDLE_SCHEMA_VERSION,
            }
        ));
    }

    #[test]
    fn awfb_product_rejects_missing_runtime_artifact_fingerprint() {
        let bundle = empty_bundle();
        let mut manifest = product_manifest_json(&bundle);
        manifest["manifest"]["runtime"]
            .as_object_mut()
            .expect("runtime summary is an object")
            .remove("artifact_fingerprint");
        let (bytes, payload) = awfb_with_external_bytecode_and_manifest(&bundle, &manifest);

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("missing runtime artifact fingerprint is rejected");

        assert!(
            matches!(error, BundleCodecError::DecodeManifest(ref source) if source.is_data()),
            "{error:?}"
        );
    }

    #[test]
    fn awfb_product_rejects_wrong_width_runtime_artifact_fingerprint() {
        let bundle = empty_bundle();
        let mut manifest = product_manifest_json(&bundle);
        manifest["manifest"]["runtime"]["artifact_fingerprint"] =
            serde_json::to_value(vec![0x6a_u8; 31]).expect("short fingerprint is JSON");
        let (bytes, payload) = awfb_with_external_bytecode_and_manifest(&bundle, &manifest);

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("wrong-width runtime artifact fingerprint is rejected");

        assert!(
            matches!(error, BundleCodecError::DecodeManifest(ref source) if source.is_data()),
            "{error:?}"
        );
    }

    #[test]
    fn awfb_product_rejects_zero_runtime_artifact_fingerprint() {
        let bundle = empty_bundle();
        let mut manifest = product_manifest_json(&bundle);
        manifest["manifest"]["runtime"]["artifact_fingerprint"] =
            serde_json::to_value([0_u8; 32]).expect("zero fingerprint is JSON");
        let (bytes, payload) = awfb_with_external_bytecode_and_manifest(&bundle, &manifest);

        let error = ArcweftBundle::from_awfb_slice_with_external_sections(&bytes, &[payload])
            .expect_err("zero runtime artifact fingerprint is rejected");

        assert!(
            matches!(error, BundleCodecError::DecodeManifest(ref source) if source.is_data()),
            "{error:?}"
        );
    }

    #[test]
    fn awfb_product_round_trips_first_class_fx_definitions_section() {
        let definition = FxDefinition::new(
            FxId::try_new("test", "fx.pulse").expect("valid Fx ID"),
            Vec::new(),
            FxGraph::try_new(vec![FxNode::Text {
                properties: Vec::new(),
            }])
            .expect("valid graph"),
        )
        .expect("valid Fx definition");
        let bundle = empty_bundle()
            .with_fx_definitions(FxDefinitions::try_new([definition]).expect("valid Fx inventory"));
        let bytes = bundle
            .to_format_bytes(BundleFormat::Awfb)
            .expect("AWFB encodes");
        let view = BundleView::parse(&bytes, ReadBudget::default()).expect("AWFB parses");
        assert!(
            view.sections()
                .iter()
                .any(|section| { section.known_kind() == Some(BundleSectionKind::FxDefinitions) })
        );

        let decoded = super::from_awfb_slice(&bytes).expect("AWFB decodes");
        assert_eq!(decoded.fx_definitions, bundle.fx_definitions);
    }

    fn awfb_with_external_bytecode(bundle: &ArcweftBundle) -> (Vec<u8>, ExternalSectionPayload) {
        let bytecode_bytes = bundle
            .product_awbc_program()
            .encode_canonical()
            .expect("AWBC encodes");
        awfb_with_external_program_bytecode(bundle, bytecode_bytes)
    }

    fn awfb_with_external_bytecode_and_manifest(
        bundle: &ArcweftBundle,
        manifest: &serde_json::Value,
    ) -> (Vec<u8>, ExternalSectionPayload) {
        let manifest = serde_json::to_vec(manifest).expect("manifest encodes");
        awfb_with_external_bytecode_and_manifest_bytes(bundle, &manifest)
    }

    fn awfb_with_external_bytecode_and_manifest_bytes(
        bundle: &ArcweftBundle,
        manifest: &[u8],
    ) -> (Vec<u8>, ExternalSectionPayload) {
        let bytecode_bytes = bundle
            .product_awbc_program()
            .encode_canonical()
            .expect("AWBC encodes");
        awfb_with_external_program_bytecode_and_manifest(bundle, bytecode_bytes, manifest)
    }

    fn awfb_with_external_program_bytecode(
        bundle: &ArcweftBundle,
        bytecode_bytes: Vec<u8>,
    ) -> (Vec<u8>, ExternalSectionPayload) {
        let manifest = encode_json(&ProductManifest::from(bundle)).expect("manifest encodes");
        awfb_with_external_program_bytecode_and_manifest(bundle, bytecode_bytes, &manifest)
    }

    fn awfb_with_external_program_bytecode_and_manifest(
        bundle: &ArcweftBundle,
        bytecode_bytes: Vec<u8>,
        manifest: &[u8],
    ) -> (Vec<u8>, ExternalSectionPayload) {
        let mut sections = product_section_inputs(bundle).unwrap();
        let bytecode_id = section_id(BundleSectionKind::ProgramBytecode);
        let program = sections
            .iter_mut()
            .find(|section| section.id() == bytecode_id)
            .unwrap();
        *program = SectionInput::external_ref(
            bytecode_id,
            BundleSectionKind::ProgramBytecode,
            AWFB_SECTION_SCHEMA_VERSION,
            BundleSectionKind::ProgramBytecode.default_residency(),
            true,
            bytecode_bytes.len() as u64,
            BundleDigest::of(&bytecode_bytes),
        );
        let bytes = encode_bundle(container_kind(bundle.bundle_kind), manifest, sections)
            .expect("AWFB encodes");
        (
            bytes,
            ExternalSectionPayload::new(bytecode_id, bytecode_bytes),
        )
    }

    fn product_manifest_json(bundle: &ArcweftBundle) -> serde_json::Value {
        serde_json::to_value(ProductManifest::from(bundle)).expect("manifest is JSON")
    }

    fn empty_bundle() -> ArcweftBundle {
        ArcweftBundle::try_new(
            BundleManifest {
                profile_id: None,
                profile_kind: None,
                entry: Some("main".to_owned()),
                adapter: None,
                locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
                adapter_manifest_ids: Vec::new(),
                required_host_calls: Vec::new(),
                runtime: BundleRuntimeBinding {
                    artifact_fingerprint: test_runtime_artifact_fingerprint(),
                    entry_flow: Some("flow.main".to_owned()),
                },
            },
            source_map("main.arcw", "flow main { return \"ok\" }"),
            minimal_awbc_program(),
            DialogueContentCatalog::new(),
        )
        .expect("standard dialogue source joins source map")
    }

    fn character_package_fixture() -> (BundleCharacterPackage, Vec<crate::BundleVirtualFile>) {
        let manifest = CharacterManifest::decode_runtime_json(include_str!(
            "../tests/fixtures/zundamon.awchar/character.awchar.json"
        ))
        .expect("Character manifest");
        let payloads = manifest
            .parts()
            .iter()
            .flat_map(|part| {
                part.variants().iter().map(|variant| {
                    let bytes: &[u8] = match variant.asset().as_str() {
                        "layers/body--default.png" => include_bytes!(
                            "../tests/fixtures/zundamon.awchar/layers/body--default.png"
                        ),
                        "layers/eyes--normal.png" => include_bytes!(
                            "../tests/fixtures/zundamon.awchar/layers/eyes--normal.png"
                        ),
                        "layers/eyes--smile.png" => include_bytes!(
                            "../tests/fixtures/zundamon.awchar/layers/eyes--smile.png"
                        ),
                        "layers/mouth--neutral.png" => include_bytes!(
                            "../tests/fixtures/zundamon.awchar/layers/mouth--neutral.png"
                        ),
                        "layers/mouth--smile.png" => include_bytes!(
                            "../tests/fixtures/zundamon.awchar/layers/mouth--smile.png"
                        ),
                        _ => unreachable!("known fixture path"),
                    };
                    CharacterLayerPayload::new(variant.asset().clone(), bytes)
                })
            })
            .collect::<Vec<_>>();
        let package = CharacterPackage::new(manifest, payloads).expect("Character package");
        BundleCharacterPackage::from_character_package(&package, "characters/zundamon.awchar")
            .expect("bundle Character package")
    }

    #[test]
    fn product_awfb_roundtrips_character_package_and_rejects_changed_png_bytes() {
        let (package, files) = character_package_fixture();
        let bundle = empty_bundle()
            .with_virtual_files(files)
            .with_character_packages([package.clone()]);
        let bytes = bundle
            .to_format_bytes(BundleFormat::Awfb)
            .expect("AWFB encodes");
        let view = BundleView::parse(&bytes, ReadBudget::default()).expect("AWFB structure");
        assert!(view.sections().iter().any(|section| {
            section.known_kind() == Some(BundleSectionKind::CharacterDialogueGeneration)
                && section.required()
        }));
        let decoded = from_awfb_slice(&bytes).expect("package bytes admit");
        assert_eq!(decoded.character_packages, [package]);
        let catalog = decoded
            .admitted_character_catalog()
            .expect("package bytes produce a typed Character catalog");
        let character = CharacterId::try_new("character.zundamon").expect("Character identity");
        assert!(catalog.visual_manifest(&character).is_some());

        let mut changed = bundle;
        changed
            .virtual_files
            .iter_mut()
            .find(|file| file.path.ends_with("mouth--smile.png"))
            .expect("PNG file")
            .bytes[0] ^= 0xff;
        assert!(matches!(
            changed.to_format_bytes(BundleFormat::Awfb),
            Err(BundleCodecError::InvalidCharacterPackage { .. })
        ));
    }

    #[test]
    fn product_awfb_requires_and_reconstructs_resource_manifest_section_22() {
        let published = published_resource_manifests();
        let expected_digest = published.registry_digest();
        let bundle = empty_bundle().with_resource_type_manifests(published);
        let bytes = to_awfb_bytes(&bundle).expect("resource manifest product encodes");
        let view = BundleView::parse(&bytes, ReadBudget::default()).expect("product container");
        let descriptor = view
            .sections()
            .iter()
            .find(|descriptor| {
                descriptor.known_kind() == Some(BundleSectionKind::ResourceTypeManifests)
            })
            .expect("section 22");
        assert!(descriptor.required());
        assert_eq!(
            descriptor.schema_version(),
            RESOURCE_TYPE_MANIFESTS_SECTION_SCHEMA
        );
        assert!(from_awfb_slice(&bytes).is_err());

        let decoded = from_awfb_slice_with_resource_types(
            &bytes,
            &arcweft_resource_model::registry::ResourceTypeRegistry::empty(),
        )
        .expect("explicit engine base reconstructs registry");
        let decoded = decoded
            .resource_type_manifests()
            .expect("decoded resource manifests");
        assert_eq!(decoded.registry_digest(), expected_digest);
        assert_eq!(decoded.manifests().len(), 1);
    }

    fn published_resource_manifests()
    -> arcweft_resource_manifest::PublishedResourceTypeManifestSetV1 {
        let text =
            include_str!("../../arcweft-resource-manifest/tests/fixtures/minimal.input.json");
        let document = std::sync::Arc::new(
            SourceDocument::try_new(
                SourceDocumentId::try_new("product-resource-manifest").expect("source id"),
                SourceName::Memory,
                text,
            )
            .expect("source document"),
        );
        let coordinate = arcweft_resource_manifest::PackageCoordinateFile::new(
            arcweft_manifest_model::PackageId::new("org.example.weather").expect("package id"),
            arcweft_manifest_model::PackageVersion::new("1.0.0").expect("package version"),
        );
        let manifest = arcweft_resource_manifest::decode_resource_type_manifest(
            document,
            &coordinate,
            ResourceManifestDecodeLimits::PRODUCTION,
        )
        .expect("resource manifest");
        arcweft_resource_manifest::publish_resource_type_manifests_v1(
            &arcweft_resource_model::registry::ResourceTypeRegistry::empty(),
            [manifest],
            ResourceManifestPublicationLimits::PRODUCTION,
        )
        .expect("resource registry")
    }

    fn source_map(label: &str, text: &str) -> SourceMapSection {
        let document = SourceDocument::try_new(
            SourceDocumentId::try_new(label).expect("source ID"),
            SourceName::path(label),
            text,
        )
        .expect("source document");
        SourceMapSection::try_from_documents(&[&document]).expect("source map")
    }

    fn test_runtime_artifact_fingerprint() -> RuntimeArtifactFingerprint {
        RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
            .expect("non-zero runtime artifact fingerprint")
    }

    fn minimal_awbc_program() -> AwbcProgram {
        let flow = arcweft_core::plan::FlowRuntimeId::from_checked_declaration_digest(
            [0xa5; 32],
            "flow.main",
        )
        .expect("test checked Flow identity");
        AwbcProgram {
            strings: vec!["entry.main".to_owned()],
            signatures: vec![AwbcSignature {
                params: Vec::new(),
                result: None,
                effects: AwbcEffectSetId(0),
            }],
            frame_layouts: vec![AwbcFrameLayout {
                scopes: Vec::new(),
                slots: Vec::new(),
                max_scope_depth: 0,
            }],
            functions: vec![AwbcFunction {
                definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-bundle.src.product.minimal_awbc_program.definition.0.v1\0").as_bytes()),
                semantic_role: arcweft_core::plan::RuntimeFunctionSemanticRole::Ordinary,
                public_id: Some(AwbcStringId(0)),
                kind: AwbcFunctionKind::Flow,
                signature: AwbcSignatureId(0),
                type_context: None,
                input_ownership: Vec::new(),
                frame_layout: AwbcFrameLayoutId(0),
                blocks: AwbcTableRange::new(0, 1),
                entry_block: AwbcBlockId(0),
                flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
            }],
            flow_bindings: vec![AwbcFlowBinding {
                flow: flow.clone(),
                function: AwbcFunctionId(0),
            }],
            flow_executables: vec![AwbcFlowExecutable {
                metadata: RuntimeFlowExecutable {
                    flow,
                    contract: FlowContractHash::from_bytes([0xb5; 32]),
                    controller: None,
                },
                function: AwbcFunctionId(0),
            }],
            blocks: vec![AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            }],
            entries: vec![AwbcEntry {
                runtime_id: arcweft_core::plan::EntryRuntimeId::from_source_entity_body(
                    "entry.main",
                )
                .expect("test entry ID is valid"),
                binding: arcweft_core::entry::EntryBindingIdentity::from_bytes([1; 32]),
                public_id: AwbcStringId(0),
                kind: AwbcEntryKind::Cli,
                target: AwbcEntryTarget::Function {
                    function: AwbcFunctionId(0),
                },
                roles: arcweft_core::entry::RuntimeEntryRoles::None,
            }],
            ..AwbcProgram::default()
        }
    }
}
