use arcweft_bundle::{
    ArcweftBundle, BundleCodecError, BundleFormat, BundleManifest, BundleRuntimeBinding,
    StyleCrossSectionReferenceError as ReferenceError,
    container::{
        BundleDigest, BundleSectionKind, BundleView, ReadBudget, SectionId, SectionInput,
        encode_bundle,
    },
    resource_codec::{
        CrossSectionRef, ProductResourceEnvelope, ProductSectionCodecKind, PublicIdRef,
        SectionCodecBudget, SourceMapSection, ViewStyleResource,
    },
};
use arcweft_core::{
    awbc::schema::{
        AwbcBlock, AwbcBlockId, AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget,
        AwbcFlowBinding, AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFunction,
        AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId, AwbcFunctionKind, AwbcProgram,
        AwbcSafePointKind, AwbcSignature, AwbcSignatureId, AwbcStringId, AwbcTableRange,
        AwbcTerminator,
    },
    effect::RuntimeArtifactFingerprint,
    entry::{FlowContractHash, RuntimeFlowExecutable},
};
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::DialogueContentCatalog;

#[test]
fn style_reference_admission_agrees_for_encode_and_decode() {
    let mut bundle = referenced_bundle();
    let valid = *adapter_reference(style_mut(&mut bundle));
    let bytes = bundle.to_format_bytes(BundleFormat::Awfb).unwrap();
    let decoded = ArcweftBundle::from_format_slice(BundleFormat::Awfb, &bytes).unwrap();
    assert_eq!(decoded.view_style, bundle.view_style);
    let count = public_id_count(&bytes, valid.section_id);
    assert!(count > 0);
    let missing = SectionId::from_bytes([0xa5; 16]);
    let unsupported = section_reference_from_awfb(
        &bytes,
        BundleSectionKind::ProgramBytecode,
        Some(PublicIdRef(0)),
    );
    let other_kind = BundleSectionKind::ViewProgram.into();
    let other_digest = BundleDigest::of(b"tampered Style target");
    let out_of_bounds = u32::try_from(count).unwrap();
    for (invalid, expected) in [
        (
            CrossSectionRef {
                section_id: missing,
                ..valid
            },
            ReferenceError::MissingSection {
                section_id: missing,
            },
        ),
        (
            CrossSectionRef {
                section_kind: other_kind,
                ..valid
            },
            ReferenceError::IdentityMismatch {
                section_id: valid.section_id,
                expected_kind: other_kind.encoded(),
                actual_kind: valid.section_kind.encoded(),
                expected_digest: valid.content_digest,
                actual_digest: valid.content_digest,
            },
        ),
        (
            CrossSectionRef {
                content_digest: other_digest,
                ..valid
            },
            ReferenceError::IdentityMismatch {
                section_id: valid.section_id,
                expected_kind: valid.section_kind.encoded(),
                actual_kind: valid.section_kind.encoded(),
                expected_digest: other_digest,
                actual_digest: valid.content_digest,
            },
        ),
        (
            CrossSectionRef {
                public_id: Some(PublicIdRef(out_of_bounds)),
                ..valid
            },
            ReferenceError::PublicIdOutOfBounds {
                section_id: valid.section_id,
                public_id: out_of_bounds,
                count,
            },
        ),
        (
            unsupported,
            ReferenceError::UnsupportedPublicIdTarget {
                section_id: unsupported.section_id,
                section_kind: unsupported.section_kind.encoded(),
                public_id: 0,
            },
        ),
    ] {
        *adapter_reference(style_mut(&mut bundle)) = invalid;
        let encoded = bundle.to_format_bytes(BundleFormat::Awfb).unwrap_err();
        let BundleCodecError::EncodeStyleReference(error) = encoded else {
            panic!("unexpected encode rejection: {encoded:?}");
        };
        assert_eq!(*error, expected);

        let tampered = tamper_style_reference(&bytes, invalid);
        let decoded = ArcweftBundle::from_format_slice(BundleFormat::Awfb, &tampered).unwrap_err();
        let BundleCodecError::DecodeStyleReference(error) = decoded else {
            panic!("unexpected decode rejection: {decoded:?}");
        };
        assert_eq!(*error, expected);
    }
    *adapter_reference(style_mut(&mut bundle)) = valid;
    assert_eq!(bundle.to_format_bytes(BundleFormat::Awfb).unwrap(), bytes);
}

fn referenced_bundle() -> ArcweftBundle {
    let mut bundle = minimal_bundle();
    let bytes = bundle.to_format_bytes(BundleFormat::Awfb).unwrap();
    let reference =
        section_reference_from_awfb(&bytes, BundleSectionKind::ViewText, Some(PublicIdRef(0)));
    style_mut(&mut bundle).adapter_requirements.push(reference);
    bundle
}

fn public_id_count(bytes: &[u8], section_id: SectionId) -> usize {
    let view = BundleView::parse(bytes, ReadBudget::default()).unwrap();
    let payload = view
        .decoded_section(section_id)
        .expect("ViewText payload decodes")
        .expect("ViewText payload is embedded");
    let envelope = ProductResourceEnvelope::decode_all_fields(
        &payload,
        ProductSectionCodecKind::ViewText,
        SectionCodecBudget::default(),
    )
    .expect("ViewText compact envelope decodes");
    envelope.public_ids.len()
}

fn section_reference_from_awfb(
    bytes: &[u8],
    kind: BundleSectionKind,
    public_id: Option<PublicIdRef>,
) -> CrossSectionRef {
    let view = BundleView::parse(bytes, ReadBudget::default()).expect("valid AWFB parses");
    let descriptor = view
        .sections()
        .iter()
        .find(|descriptor| descriptor.known_kind() == Some(kind))
        .expect("target section exists");
    CrossSectionRef {
        section_kind: descriptor.kind_code(),
        section_id: descriptor.id(),
        content_digest: descriptor.content_digest(),
        public_id,
    }
}

fn tamper_style_reference(bytes: &[u8], invalid: CrossSectionRef) -> Vec<u8> {
    let view = BundleView::parse(bytes, ReadBudget::default()).expect("valid AWFB parses");
    let sections = view
        .sections()
        .iter()
        .map(|descriptor| {
            let mut payload = view
                .decoded_section(descriptor.id())
                .expect("section payload decodes")
                .expect("test AWFB uses embedded sections");
            if descriptor.known_kind() == Some(BundleSectionKind::ViewStyle) {
                let mut style = ViewStyleResource::decode_canonical_section(&payload)
                    .expect("ViewStyle payload decodes");
                *adapter_reference(&mut style) = invalid;
                payload = style
                    .encode_canonical_section()
                    .expect("locally valid tampered ViewStyle re-encodes");
            }
            SectionInput::embedded(
                descriptor.id(),
                descriptor.kind(),
                descriptor.schema_version(),
                descriptor.residency(),
                descriptor.required(),
                payload,
            )
        })
        .collect::<Vec<_>>();
    encode_bundle(view.kind(), view.manifest(), sections).expect("tampered AWFB re-encodes")
}

fn style_mut(bundle: &mut ArcweftBundle) -> &mut ViewStyleResource {
    bundle
        .view_style
        .as_mut()
        .expect("standard bundle has ViewStyle")
}

fn adapter_reference(style: &mut ViewStyleResource) -> &mut CrossSectionRef {
    style
        .adapter_requirements
        .first_mut()
        .expect("adapter reference exists")
}

fn minimal_bundle() -> ArcweftBundle {
    ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            entry: None,
            adapter: None,
            locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeBinding {
                artifact_fingerprint: RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
                    .expect("non-zero runtime artifact fingerprint"),
                entry_flow: None,
            },
        },
        source_map("style-cross-section.arcw", ""),
        minimal_awbc_program(),
        DialogueContentCatalog::new(),
    )
    .expect("standard dialogue source joins source map")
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

fn minimal_awbc_program() -> AwbcProgram {
    let flow =
        arcweft_core::plan::FlowRuntimeId::from_checked_declaration_digest([0xa2; 32], "flow.main")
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
            definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-bundle.tests.style_cross_section_refs.minimal_awbc_program.definition.0.v1\0").as_bytes()),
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
                contract: FlowContractHash::from_bytes([0xb2; 32]),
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
