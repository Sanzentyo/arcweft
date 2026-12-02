use arcweft_audio_core::graph::{
    AudioAsset, AudioBusDef, AudioDecodeStrategy, AudioFormat, AudioGraph,
};
use arcweft_bundle::container::{BundleSectionKind, BundleView, ReadBudget};
use arcweft_bundle::resource_codec::{
    CompactAssetCatalogSection, CompactAudioGraphSection, CompactContentCatalogSection,
    CompactDisplayCatalogSection, FieldId, ProductResourceEnvelope, ProductSectionCodecKind,
    ResourceField, ResourceWireType, SectionCodecBudget, SectionCodecError, SourceMapSection,
    product_catalog::ProductCatalogBudget,
};
use arcweft_bundle::{
    ArcweftBundle, BundleFormat, BundleImageAnimation, BundleImageAsset, BundleImageDimensions,
    BundleManifest, BundleRuntimeSummary, BundleVirtualFile, BundleVirtualFileRef,
    BundleVirtualFileSpace,
};
use arcweft_core::awbc::schema::{
    AwbcBlock, AwbcBlockId, AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget,
    AwbcFlowBinding, AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFunction,
    AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId, AwbcFunctionKind, AwbcProgram,
    AwbcSafePointKind, AwbcSignature, AwbcSignatureId, AwbcStringId, AwbcTableRange,
    AwbcTerminator,
};
use arcweft_core::effect::RuntimeArtifactFingerprint;
use arcweft_core::entry::{FlowContractHash, RuntimeFlowExecutable};
use arcweft_interaction_model::audio::{AudioBusId, AudioLoopMode, AudioResourceId, GainDbMilli};
use arcweft_interaction_model::presentation::{
    ImageObjectAlignment, ImageObjectFit, ImageObjectPlayback, ImageObjectTransform,
};
use arcweft_interaction_model::presentation::{PresentationImage, PresentationImageBounds};
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::DialogueContentCatalog;

#[test]
fn product_catalog_compact_codecs_round_trip_current_bundle_resources() {
    let bundle = fixture_bundle();

    let content = CompactContentCatalogSection::from_bundle(&bundle);
    let content_bytes = content
        .encode_canonical_section()
        .expect("content catalog encodes");
    assert_eq!(
        content_bytes[..8],
        ProductSectionCodecKind::ContentCatalog.magic()
    );
    assert_eq!(
        CompactContentCatalogSection::decode_canonical_section(&content_bytes)
            .expect("content catalog decodes"),
        content
    );

    let asset = CompactAssetCatalogSection::from_bundle(&bundle);
    let asset_bytes = asset
        .encode_canonical_section()
        .expect("asset catalog encodes");
    assert_eq!(
        asset_bytes[..8],
        ProductSectionCodecKind::AssetCatalog.magic()
    );
    assert_eq!(
        CompactAssetCatalogSection::decode_canonical_section(&asset_bytes)
            .expect("asset catalog decodes"),
        asset
    );

    let display = CompactDisplayCatalogSection::from_bundle(&bundle);
    let display_bytes = display
        .encode_canonical_section()
        .expect("display catalog encodes");
    assert_eq!(
        display_bytes[..8],
        ProductSectionCodecKind::DisplayCatalog.magic()
    );
    assert_eq!(
        CompactDisplayCatalogSection::decode_canonical_section(&display_bytes)
            .expect("display catalog decodes"),
        display
    );

    let source = bundle.source_map.clone();
    let source_bytes = source.encode_canonical_section().expect("source encodes");
    assert_eq!(
        source_bytes[..8],
        ProductSectionCodecKind::SourceMap.magic()
    );
    assert_eq!(
        SourceMapSection::decode_canonical_section(&source_bytes).expect("source decodes"),
        source
    );

    let audio = CompactAudioGraphSection::from_graph(bundle.audio.clone().expect("audio graph"));
    let audio_bytes = audio.encode_canonical_section().expect("audio encodes");
    assert_eq!(
        audio_bytes[..8],
        ProductSectionCodecKind::AudioGraph.magic()
    );
    assert_eq!(
        CompactAudioGraphSection::decode_canonical_section(&audio_bytes).expect("audio decodes"),
        audio
    );
}

#[test]
fn product_awfb_uses_compact_sections_for_migrated_catalog_families() {
    let bundle = fixture_bundle();
    let bytes = bundle
        .to_format_bytes(BundleFormat::Awfb)
        .expect("AWFB encodes");
    let view = BundleView::parse(&bytes, ReadBudget::default()).expect("AWFB parses");

    assert_section_magic(
        &view,
        BundleSectionKind::ContentCatalog,
        ProductSectionCodecKind::ContentCatalog.magic(),
    );
    assert_section_magic(
        &view,
        BundleSectionKind::AssetCatalog,
        ProductSectionCodecKind::AssetCatalog.magic(),
    );
    assert_section_magic(
        &view,
        BundleSectionKind::DisplayCatalog,
        ProductSectionCodecKind::DisplayCatalog.magic(),
    );
    assert_section_magic(
        &view,
        BundleSectionKind::SourceMap,
        ProductSectionCodecKind::SourceMap.magic(),
    );
    assert_section_magic(
        &view,
        BundleSectionKind::AudioGraph,
        ProductSectionCodecKind::AudioGraph.magic(),
    );
    assert_eq!(
        view.sections()
            .iter()
            .map(|section| section.known_kind().expect("canonical product section"))
            .collect::<Vec<_>>(),
        [
            BundleSectionKind::ProgramBytecode,
            BundleSectionKind::RuntimeTypes,
            BundleSectionKind::Entrypoints,
            BundleSectionKind::AdapterRequirements,
            BundleSectionKind::ContentCatalog,
            BundleSectionKind::DisplayCatalog,
            BundleSectionKind::AudioGraph,
            BundleSectionKind::AssetCatalog,
            BundleSectionKind::SourceMap,
            BundleSectionKind::ViewProgram,
            BundleSectionKind::ViewStyle,
            BundleSectionKind::ViewText,
        ],
    );

    let decoded = ArcweftBundle::from_format_slice(BundleFormat::Awfb, &bytes)
        .expect("compact product AWFB decodes");
    assert_eq!(decoded.virtual_files, bundle.virtual_files);
    assert_eq!(decoded.image_assets, bundle.image_assets);
    assert_eq!(decoded.image_objects, bundle.image_objects);
    assert_eq!(decoded.source_map, bundle.source_map);
    assert_eq!(decoded.audio, bundle.audio);
}

#[test]
fn canonical_source_map_rejects_unknown_optional_and_required_fields() {
    let source = fixture_bundle().source_map;
    let bytes = source.encode_canonical_section().expect("source encodes");
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &bytes,
        ProductSectionCodecKind::SourceMap,
        SectionCodecBudget::default(),
    )
    .expect("source envelope decodes");

    let optional_bytes = envelope_with_extra_field(
        &envelope,
        ResourceField::optional(FieldId(30_000), ResourceWireType::Bytes, b"future"),
    );
    assert!(
        SourceMapSection::decode_canonical_section(&optional_bytes).is_err(),
        "canonical source maps reject unknown optional fields rather than accepting a second byte spelling"
    );

    let required_bytes = envelope_with_extra_field(
        &envelope,
        ResourceField::required(FieldId(30_001), ResourceWireType::Bytes, b"future"),
    );
    assert!(
        SourceMapSection::decode_canonical_section(&required_bytes).is_err(),
        "unknown required field must reject"
    );
}

#[test]
fn product_catalog_common_budget_failures_are_reported() {
    let source = fixture_bundle().source_map;
    let bytes = source.encode_canonical_section().expect("source encodes");
    let tiny_budget = SectionCodecBudget {
        bytes: 1,
        ..SectionCodecBudget::default()
    };

    assert!(
        ProductResourceEnvelope::decode_all_fields(
            &bytes,
            ProductSectionCodecKind::SourceMap,
            tiny_budget,
        )
        .is_err(),
        "common section budget must be enforced for product catalog sections"
    );
}

#[test]
fn asset_catalog_budget_bounds_raw_bytes_without_rejecting_canonical_json_expansion() {
    let section = CompactAssetCatalogSection {
        virtual_files: vec![BundleVirtualFile {
            space: BundleVirtualFileSpace::Asset,
            path: "fonts/portable-font.bin".to_owned(),
            bytes: vec![u8::MAX; 4 * 1024 * 1024 + 1],
        }],
        image_assets: Vec::new(),
    };

    let encoded = section
        .encode_canonical_section()
        .expect("raw payload within the asset budget encodes after JSON expansion");
    assert!(
        encoded.len() > 16 * 1024 * 1024,
        "fixture must exercise a transcript larger than the previous shared limit"
    );

    let budget = ProductCatalogBudget::default();
    let over_budget = CompactAssetCatalogSection {
        virtual_files: vec![BundleVirtualFile {
            space: BundleVirtualFileSpace::Asset,
            path: "fonts/too-large.bin".to_owned(),
            bytes: vec![0; budget.virtual_file_bytes + 1],
        }],
        image_assets: Vec::new(),
    };
    assert_eq!(
        over_budget.encode_canonical_section(),
        Err(SectionCodecError::BudgetExceeded("virtual_file_bytes"))
    );
}

fn assert_section_magic(view: &BundleView<'_>, kind: BundleSectionKind, magic: [u8; 8]) {
    let descriptor = view
        .sections()
        .iter()
        .find(|section| section.known_kind() == Some(kind))
        .unwrap_or_else(|| panic!("{kind:?} section exists"));
    let bytes = view
        .decoded_section(descriptor.id())
        .expect("section decodes")
        .expect("section is embedded");
    assert_ne!(bytes.first(), Some(&b'{'), "{kind:?} must not be JSON");
    assert_eq!(bytes[..8], magic, "{kind:?} compact magic");
}

fn envelope_with_extra_field(envelope: &ProductResourceEnvelope, field: ResourceField) -> Vec<u8> {
    let mut fields = envelope.fields.clone();
    fields.push(field);
    ProductResourceEnvelope::new(
        envelope.header.codec,
        envelope.strings.clone(),
        envelope.public_ids.clone(),
        envelope.enums.clone(),
        fields,
        envelope.header.record_count,
    )
    .expect("envelope rebuilds")
    .encode_canonical()
    .expect("envelope re-encodes")
}

fn fixture_bundle() -> ArcweftBundle {
    let image_file = BundleVirtualFile {
        space: BundleVirtualFileSpace::Asset,
        path: "images/logo.webp".to_owned(),
        bytes: b"webp-bytes".to_vec(),
    };
    let audio_file = BundleVirtualFile {
        space: BundleVirtualFileSpace::Asset,
        path: "audio/opening.wav".to_owned(),
        bytes: b"wav-bytes".to_vec(),
    };
    let master_bus = AudioBusId::new("bus.master").expect("bus id");
    ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            entry: Some("main".to_owned()),
            adapter: None,
            locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeSummary {
                artifact_fingerprint: RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
                    .expect("non-zero runtime artifact fingerprint"),
                entry_flow: Some("flow.main".to_owned()),
                flows: 1,
                bytecode_instructions: 0,
                line_task_groups: 0,
                stream_plans: 0,
            },
        },
        source_map("main.arcw", "flow main { return \"ok\" }"),
        minimal_awbc_program(),
        DialogueContentCatalog::new(),
    )
    .expect("standard dialogue source joins source map")
    .with_virtual_files([image_file, audio_file])
    .with_image_assets([BundleImageAsset {
        id: "asset.view.logo".to_owned(),
        file: BundleVirtualFileRef {
            space: BundleVirtualFileSpace::Asset,
            path: "images/logo.webp".to_owned(),
        },
        format: arcweft_bundle::BundleImageFormat::WebP,
        animation: BundleImageAnimation::Animated,
        dimensions: Some(BundleImageDimensions::new(320, 180)),
    }])
    .with_image_objects([fixture_image_object()])
    .with_audio_graph(AudioGraph {
        master_bus: master_bus.clone(),
        assets: vec![AudioAsset {
            id: AudioResourceId::new("asset.voice.opening").expect("audio asset id"),
            path: "audio/opening.wav".to_owned(),
            format: AudioFormat::Wav,
            strategy: AudioDecodeStrategy::Preload,
            default_loop: AudioLoopMode::None,
        }],
        buses: vec![AudioBusDef {
            id: master_bus,
            parent: None,
            gain: GainDbMilli::UNITY,
            muted: false,
            effects: Vec::new(),
        }],
        snapshots: Vec::new(),
    })
}

fn source_map(label: &str, text: &str) -> SourceMapSection {
    let document = SourceDocument::try_new(
        SourceDocumentId::try_new(label).expect("source document id"),
        SourceName::path(label),
        text,
    )
    .expect("source document");
    SourceMapSection::try_from_documents(&[&document]).expect("source map")
}

#[test]
fn image_object_decode_requires_explicit_image_values_and_validates_alignment() {
    let encoded = serde_json::to_value(fixture_image_object()).unwrap();
    for field in ["fit", "alignment", "playback", "transform"] {
        let mut missing = encoded.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<PresentationImage>(missing).is_err(),
            "missing {field} must not select an authoring default"
        );
    }
    for alignment in [
        serde_json::json!({"x_milli": -1, "y_milli": 500}),
        serde_json::json!({"x_milli": 500, "y_milli": 1_001}),
        serde_json::json!({"x_milli": 500}),
        serde_json::json!({"x_milli": 500, "y_milli": "center"}),
    ] {
        let mut malformed = encoded.clone();
        malformed["alignment"] = alignment;
        assert!(serde_json::from_value::<PresentationImage>(malformed).is_err());
    }
    let decoded = serde_json::from_value::<PresentationImage>(encoded.clone()).unwrap();
    assert_eq!(decoded, fixture_image_object());
    assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
}

fn fixture_image_object() -> PresentationImage {
    PresentationImage {
        occurrence: None,
        id: "image.hero.logo".to_owned(),
        asset: "asset.view.logo".to_owned(),
        target: Some("target.hero.logo".to_owned()),
        layer: Some("layer.foreground".to_owned()),
        view: None,
        containing_scroll_region: None,
        bounds: PresentationImageBounds::try_from_px(10, 20, 320, 180)
            .expect("fixed image bounds fit milli-unit storage"),
        placement: None,
        fit: ImageObjectFit::Cover,
        alignment: ImageObjectAlignment::try_new(250, 750).expect("valid fixture alignment"),
        playback: ImageObjectPlayback::from_parts(40, 500, None, Some(160)),
        transform: ImageObjectTransform {
            m11_milli: 1_000,
            m12_milli: 0,
            m21_milli: 0,
            m22_milli: 1_000,
            tx_milli: 12_000,
            ty_milli: -3_000,
        },
        depth_milli: 2_400,
        opacity_milli: 900,
        actions: Vec::new(),
        params: std::collections::BTreeMap::default(),
        proxies: Vec::new(),
        visible: true,
    }
}

fn minimal_awbc_program() -> AwbcProgram {
    let flow =
        arcweft_core::plan::FlowRuntimeId::from_checked_declaration_digest([0xa3; 32], "flow.main")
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
            definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-bundle.tests.product_catalog_resource_codecs.minimal_awbc_program.definition.0.v1\0").as_bytes()),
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
                contract: FlowContractHash::from_bytes([0xb3; 32]),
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
            runtime_id: arcweft_core::plan::EntryRuntimeId::from_source_entity_body("entry.main")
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
