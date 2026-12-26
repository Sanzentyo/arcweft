use arcweft_bundle::resource_codec::SourceMapSection;
use arcweft_bundle::{
    ArcweftBundle, BundleAwbcProgram, BundleCodecError, BundleFormat, BundleManifest,
    BundleRuntimeBinding,
};
use arcweft_core::awbc::codec::AwbcCodecError;
use arcweft_core::awbc::schema::{
    AwbcBlock, AwbcBlockId, AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget,
    AwbcFlowBinding, AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFunction,
    AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId, AwbcFunctionKind, AwbcProgram,
    AwbcSafePointKind, AwbcSignature, AwbcSignatureId, AwbcStringId, AwbcTableRange,
    AwbcTerminator,
};
use arcweft_core::effect::RuntimeArtifactFingerprint;
use arcweft_core::entry::{FlowContractHash, RuntimeFlowExecutable};
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::DialogueContentCatalog;

#[test]
fn product_awbc_embeds_awbc_only_executable_section() {
    let bundle = minimal_bundle();
    let bytes = bundle
        .to_format_bytes(BundleFormat::Awfb)
        .expect("AWBC-only AWFB encodes");
    let decoded = ArcweftBundle::from_format_slice(BundleFormat::Awfb, &bytes)
        .expect("AWBC-only AWFB decodes");
    assert_eq!(
        decoded.product_awbc().encoding,
        arcweft_bundle::BundleAwbcEncoding::AwbcV1
    );
}

#[test]
fn product_awbc_section_distinguishes_a_short_header_from_invalid_magic() {
    let truncated = b"not-awbc";
    assert!(
        matches!(BundleAwbcProgram::decode_product_section(truncated),
        Err(BundleCodecError::MalformedProductAwbcExecutable(AwbcCodecError::Truncated { offset })) if offset == truncated.len())
    );
    let mut bytes = BundleAwbcProgram::new(minimal_awbc_program())
        .encode_product_section()
        .unwrap();
    bytes[0] ^= 1;
    assert!(matches!(
        BundleAwbcProgram::decode_product_section(&bytes),
        Err(BundleCodecError::MalformedProductAwbcExecutable(
            AwbcCodecError::InvalidMagic
        ))
    ));
}

#[test]
fn product_awbc_section_roundtrip_preserves_the_canonical_core_bytes() {
    let original = BundleAwbcProgram::new(minimal_awbc_program());
    let bytes = original
        .encode_product_section()
        .expect("canonical AWBC section encodes");
    let decoded = BundleAwbcProgram::decode_product_section(&bytes)
        .expect("canonical AWBC section decodes and verifies");

    assert_eq!(decoded, original);
    assert_eq!(
        decoded
            .encode_product_section()
            .expect("decoded AWBC section re-encodes"),
        bytes
    );
}

#[test]
fn product_awbc_section_rejects_a_tampered_envelope_length() {
    let mut bytes = BundleAwbcProgram::new(minimal_awbc_program())
        .encode_product_section()
        .expect("canonical AWBC section encodes");
    bytes.push(0);
    assert!(matches!(BundleAwbcProgram::decode_product_section(&bytes),
        Err(BundleCodecError::MalformedProductAwbcExecutable(AwbcCodecError::PayloadLengthMismatch {
            declared, available,
        })) if declared + 1 == available as u64
    ));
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
        source_map("awbc-only.arcw", ""),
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
        arcweft_core::plan::FlowRuntimeId::from_checked_declaration_digest([0xa1; 32], "flow.main")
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
            definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-bundle.tests.product_awbc_only.minimal_awbc_program.definition.0.v1\0").as_bytes()),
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
                contract: FlowContractHash::from_bytes([0xb1; 32]),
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
