use arcweft_bundle::container::{
    BundleDigest, BundleKind as ContainerBundleKind, BundleSectionKind, BundleView,
    ContentResidency, ReadBudget, SectionId, SectionInput, encode_bundle,
};
use arcweft_bundle::patch::{BundlePatchArtifact, PatchCompatibility};
use arcweft_bundle::resource_codec::runtime::{
    AdapterRequirementsSection, EntrypointDeclaration, EntrypointsSection,
    FunctionInterfaceFingerprint, ProductVisibility, RuntimeFunctionKind, RuntimeResourceBudget,
    RuntimeResourceCompatibility, RuntimeTypeDeclaration, RuntimeTypesSection, RuntimeValueKind,
    TypeCompatibilityLabel, migrated_runtime_section_compatibility,
};
use arcweft_bundle::resource_codec::{
    FieldId, ResourceField, ResourceWireType, SectionCodecBudget, SectionCodecError,
};
use arcweft_core::awbc::schema::{AwbcDigest, AwbcProgram};
use arcweft_core::pattern::RuntimeSemanticTypeId;

#[test]
fn runtime_types_compact_bytes_are_deterministic_and_round_trip() {
    let left = runtime_types_section();
    let right = RuntimeTypesSection::try_new(
        left.abi_version,
        left.runtime_layout_digest,
        left.declarations.iter().cloned().rev(),
        left.function_interfaces.iter().cloned().rev(),
    )
    .expect("runtime types producer canonicalizes");

    let left_bytes = left
        .encode_canonical_section()
        .expect("runtime types encode");
    let right_bytes = right
        .encode_canonical_section()
        .expect("runtime types encode");

    assert_eq!(left_bytes, right_bytes);
    assert_eq!(
        RuntimeTypesSection::decode_canonical_section(&left_bytes).expect("runtime types decode"),
        left
    );
}

#[test]
fn runtime_types_must_match_the_awbc_header_exactly() {
    let program = AwbcProgram::default();
    let section = RuntimeTypesSection::from_awbc_program(&program)
        .expect("default AWBC runtime types project");
    assert!(section.validate_awbc(&program).is_ok());

    let mut abi_mismatch = section.clone();
    abi_mismatch.abi_version += 1;
    assert_eq!(
        abi_mismatch.validate_awbc(&program),
        Err(SectionCodecError::RuntimeLayoutMismatch)
    );

    let mut digest_mismatch = section;
    digest_mismatch.runtime_layout_digest = AwbcDigest([0xa9; 32]);
    assert_eq!(
        digest_mismatch.validate_awbc(&program),
        Err(SectionCodecError::RuntimeLayoutMismatch)
    );
}

#[test]
fn only_an_authenticated_view_body_can_retire_with_its_original_executable() {
    use arcweft_core::{
        awbc::schema::{
            AwbcEffectSetId, AwbcIntrinsic, AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcSignature,
            AwbcSignatureId, AwbcTypeId,
        },
        entry::RuntimeSchemaLimits,
        plan::RuntimeTypeScope,
        presentation::{RuntimePresentationViewCall, RuntimePresentationViewIdentity},
        value::RuntimeCallTarget,
    };
    use arcweft_id::view::ViewId;
    use arcweft_interaction_model::presentation::PresentationResourceKind;
    use std::sync::Arc;

    let view = ViewId::try_new("view.fixture").unwrap();
    let definition = RuntimePresentationViewIdentity::from_checked_declaration([5; 32]).unwrap();
    let resource = RuntimeSemanticTypeId::from_bytes([3; 32]);
    let body = RuntimePresentationViewCall::retained_body_identity(
        &view,
        definition,
        0,
        &[],
        resource,
        &RuntimeTypeScope::root(),
        0,
        |_| None,
    )
    .unwrap();
    let mut program = AwbcProgram::default();
    program.runtime_types.push(AwbcRuntimeType::new(
        resource,
        AwbcRuntimeTypeShape::PresentationResource(PresentationResourceKind::View),
    ));
    let next = RuntimeTypesSection::from_awbc_program(&program).unwrap();
    program.runtime_types.push(AwbcRuntimeType::new(
        body,
        AwbcRuntimeTypeShape::Tuple(Vec::new()),
    ));
    let without_owner = RuntimeTypesSection::from_awbc_program(&program).unwrap();
    assert_eq!(
        without_owner.compatibility_with(&next),
        RuntimeResourceCompatibility::RestartRequired
    );

    let mut forged = without_owner;
    forged
        .declarations
        .iter_mut()
        .find(|row| row.semantic_identity == body)
        .unwrap()
        .compatibility = TypeCompatibilityLabel::CodeGenerational;
    assert_eq!(
        forged.validate_awbc(&program),
        Err(SectionCodecError::RuntimeLayoutMismatch)
    );

    program.signatures.push(AwbcSignature {
        params: Vec::new(),
        result: Some(AwbcTypeId(2)),
        effects: AwbcEffectSetId(0),
    });
    program.intrinsics.push(AwbcIntrinsic {
        identity: RuntimeCallTarget::PresentationView(Arc::new(
            RuntimePresentationViewCall::try_new(
                view,
                definition,
                0,
                Box::new([]),
                resource,
                body,
                RuntimeSchemaLimits::engine_default(),
            )
            .unwrap(),
        )),
        signature: AwbcSignatureId(0),
        revision: 1,
    });
    let owned = RuntimeTypesSection::from_awbc_program(&program).unwrap();
    let bytes = owned.encode_canonical_section().unwrap();
    let decoded = RuntimeTypesSection::decode_canonical_section(&bytes).unwrap();
    decoded.validate_awbc(&program).unwrap();
    assert_eq!(
        decoded.compatibility_with(&next),
        RuntimeResourceCompatibility::CodeGenerational
    );

    program.runtime_types[3] =
        AwbcRuntimeType::new(body, AwbcRuntimeTypeShape::Tuple(vec![AwbcTypeId(0)]));
    assert_eq!(
        RuntimeTypesSection::from_awbc_program(&program),
        Err(SectionCodecError::InvalidRetainedViewBody(body))
    );
}

#[test]
fn executable_record_fingerprints_preserve_empty_shapes_and_field_names() {
    use arcweft_core::{
        awbc::schema::{
            AwbcRecordField, AwbcRuntimeType, AwbcRuntimeTypeShape, AwbcStringId, AwbcTypeId,
        },
        entry::RuntimeNominalRecordShape as Shape,
        value::RuntimeRecordFieldId,
    };
    let fingerprint = |shape, name: Option<&str>| {
        let identity = RuntimeSemanticTypeId::from_bytes([2; 32]);
        let mut program = AwbcProgram::default();
        program.strings = vec!["fixture.Record".to_owned()];
        let fields = name
            .map(|name| {
                program.strings.push(name.to_owned());
                AwbcRecordField {
                    field: RuntimeRecordFieldId::try_from_zero_based_ordinal(0).unwrap(),
                    name: Some(AwbcStringId(1)),
                    ty: AwbcTypeId(0),
                }
            })
            .into_iter()
            .collect();
        program.runtime_types = vec![
            AwbcRuntimeType::new(
                RuntimeSemanticTypeId::from_bytes([1; 32]),
                AwbcRuntimeTypeShape::Bool,
            ),
            AwbcRuntimeType::new(
                identity,
                AwbcRuntimeTypeShape::NominalRecord {
                    public_id: AwbcStringId(0),
                    layout: [3; 32],
                    arguments: vec![],
                    shape,
                    fields,
                },
            ),
        ];
        let section = RuntimeTypesSection::from_awbc_program(&program).unwrap();
        let wire = section.encode_canonical_section().unwrap();
        assert_eq!(
            RuntimeTypesSection::decode_canonical_section(&wire).unwrap(),
            section
        );
        section
            .declarations
            .iter()
            .find(|declaration| declaration.semantic_identity == identity)
            .unwrap()
            .layout_digest
    };
    let unit = fingerprint(Shape::Unit, None);
    let tuple = fingerprint(Shape::Tuple, None);
    let record = fingerprint(Shape::Record, None);
    assert_ne!(unit, tuple);
    assert_ne!(unit, record);
    assert_ne!(tuple, record);
    assert_ne!(
        fingerprint(Shape::Record, Some("first")),
        fingerprint(Shape::Record, Some("second"))
    );
}

#[test]
fn entrypoints_compact_bytes_are_deterministic_and_round_trip() {
    let section = EntrypointsSection::new([
        EntrypointDeclaration {
            public_id: "entry.zeta".to_owned(),
            exported_name: Some("zeta".to_owned()),
            awbc_function_index: Some(2),
            source_anchor: None,
            visibility: ProductVisibility::Public,
        },
        EntrypointDeclaration {
            public_id: "entry.alpha".to_owned(),
            exported_name: Some("alpha".to_owned()),
            awbc_function_index: Some(1),
            source_anchor: None,
            visibility: ProductVisibility::Hidden,
        },
    ]);

    let bytes = section
        .encode_canonical_section()
        .expect("entrypoints encode");
    let decoded = EntrypointsSection::decode_canonical_section(&bytes).expect("entrypoints decode");

    assert_eq!(decoded.entries[0].public_id, "entry.alpha");
    assert_eq!(decoded, section);
}

#[test]
fn adapter_requirements_compact_bytes_round_trip_without_json_fallback() {
    let section = AdapterRequirementsSection::new(
        Some("native-file".to_owned()),
        ["native-file".to_owned()],
        ["fs.read_text".to_owned()],
        [arcweft_bundle::BundleAdapterManifest {
            id: "native-file".to_owned(),
            display_name: "Native File".to_owned(),
            effects: vec!["fs.read".to_owned()],
            host_calls: vec![arcweft_bundle::BundleAdapterHostCall {
                id: "fs.read_text".to_owned(),
                effects: vec!["fs.read".to_owned()],
            }],
        }],
    );

    let bytes = section
        .encode_canonical_section()
        .expect("adapter requirements encode");
    let decoded = AdapterRequirementsSection::decode_canonical_section(&bytes)
        .expect("adapter requirements decode");

    assert_eq!(decoded.default_adapter.as_deref(), Some("native-file"));
    assert_eq!(decoded.adapter_manifest_ids, vec!["native-file".to_owned()]);
    assert_eq!(decoded.required_host_calls, vec!["fs.read_text".to_owned()]);
    assert_eq!(decoded.adapter_manifests, section.adapter_manifests);
}

#[test]
fn runtime_resource_budget_failures_are_reported_by_family() {
    let bytes = runtime_types_section()
        .encode_canonical_section()
        .expect("runtime types encode");

    let error = RuntimeTypesSection::decode_canonical_section_with_budget(
        &bytes,
        RuntimeResourceBudget {
            runtime_types: 0,
            ..RuntimeResourceBudget::default()
        },
    )
    .expect_err("runtime type budget rejects");

    assert_eq!(error, SectionCodecError::BudgetExceeded("runtime_types"));
}

#[test]
fn unknown_optional_fields_are_skipped_and_unknown_required_fields_reject() {
    let section = runtime_types_section();
    let envelope = section.envelope_for_test().expect("test envelope builds");
    let mut fields = envelope.fields.clone();
    fields.push(ResourceField::optional(
        FieldId(60_000),
        ResourceWireType::Bytes,
        b"future optional".to_vec(),
    ));
    let record_count = envelope.header.record_count;
    let envelope = arcweft_bundle::resource_codec::ProductResourceEnvelope::new(
        arcweft_bundle::resource_codec::ProductSectionCodecKind::RuntimeTypes,
        envelope.strings,
        envelope.public_ids,
        envelope.enums,
        fields,
        record_count,
    )
    .expect("optional envelope rebuilds");
    let bytes = envelope.encode_canonical().expect("envelope encodes");
    RuntimeTypesSection::decode_canonical_section(&bytes).expect("unknown optional skips");

    let envelope = section.envelope_for_test().expect("test envelope builds");
    let mut fields = envelope.fields.clone();
    fields.push(ResourceField::required(
        FieldId(60_001),
        ResourceWireType::Bytes,
        b"future required".to_vec(),
    ));
    let record_count = envelope.header.record_count;
    let envelope = arcweft_bundle::resource_codec::ProductResourceEnvelope::new(
        arcweft_bundle::resource_codec::ProductSectionCodecKind::RuntimeTypes,
        envelope.strings,
        envelope.public_ids,
        envelope.enums,
        fields,
        record_count,
    )
    .expect("required envelope rebuilds");
    let bytes = envelope.encode_canonical().expect("envelope encodes");
    assert!(matches!(
        RuntimeTypesSection::decode_canonical_section(&bytes),
        Err(SectionCodecError::UnknownRequiredField(FieldId(60_001)))
    ));
}

#[test]
fn patch_compatibility_fingerprints_classify_runtime_resource_changes() {
    let base = runtime_types_section();
    let added = RuntimeTypesSection::try_new(
        base.abi_version,
        base.runtime_layout_digest,
        base.declarations
            .iter()
            .cloned()
            .chain([RuntimeTypeDeclaration {
                semantic_identity: RuntimeSemanticTypeId::from_bytes([0xe1; 32]),
                public_id: Some("type.extra".to_owned()),
                value_kind: RuntimeValueKind::Record,
                layout_digest: digest(b"extra"),
                compatibility: TypeCompatibilityLabel::CodeCompatible,
            }]),
        base.function_interfaces.clone(),
    )
    .expect("added runtime type section canonicalizes");
    assert_eq!(
        base.compatibility_with(&added),
        RuntimeResourceCompatibility::CodeCompatible
    );

    let mut broken = base.clone();
    broken.abi_version += 1;
    assert_eq!(
        base.compatibility_with(&broken),
        RuntimeResourceCompatibility::RestartRequired
    );

    assert_eq!(
        RuntimeResourceCompatibility::CodeGenerational.patch_compatibility(),
        PatchCompatibility::CodeGenerational
    );
}

#[test]
fn patch_artifact_from_views_uses_compact_runtime_compatibility() {
    let base = runtime_types_section();
    let target = RuntimeTypesSection::try_new(
        base.abi_version,
        base.runtime_layout_digest,
        base.declarations
            .iter()
            .cloned()
            .chain([RuntimeTypeDeclaration {
                semantic_identity: RuntimeSemanticTypeId::from_bytes([0xe1; 32]),
                public_id: Some("type.extra".to_owned()),
                value_kind: RuntimeValueKind::Record,
                layout_digest: digest(b"extra"),
                compatibility: TypeCompatibilityLabel::CodeCompatible,
            }]),
        base.function_interfaces.clone(),
    )
    .expect("target runtime type section canonicalizes");
    let base_bytes = compact_program_with_runtime_types(&base);
    let target_bytes = compact_program_with_runtime_types(&target);
    let base_view = BundleView::parse(&base_bytes, ReadBudget::default()).expect("base parses");
    let target_view =
        BundleView::parse(&target_bytes, ReadBudget::default()).expect("target parses");

    let artifact = BundlePatchArtifact::from_views(&base_view, &target_view)
        .expect("patch artifact classifies compact runtime sections");

    assert_eq!(
        artifact.manifest.compatibility,
        PatchCompatibility::CodeCompatible
    );
}

#[test]
fn migrated_runtime_section_compatibility_decodes_compact_bytes() {
    let base = runtime_types_section();
    let target = RuntimeTypesSection::try_new(
        base.abi_version,
        base.runtime_layout_digest,
        base.declarations.clone(),
        base.function_interfaces
            .iter()
            .cloned()
            .map(|mut fingerprint| {
                fingerprint.signature_digest = digest(b"new signature");
                fingerprint.compatibility = TypeCompatibilityLabel::CodeGenerational;
                fingerprint
            }),
    )
    .expect("target function interfaces canonicalize");

    let compatibility = migrated_runtime_section_compatibility(
        arcweft_bundle::container::BundleSectionKind::RuntimeTypes,
        &base.encode_canonical_section().expect("base encodes"),
        &target.encode_canonical_section().expect("target encodes"),
    )
    .expect("compatibility decodes")
    .expect("runtime section recognized");

    assert_eq!(
        compatibility,
        RuntimeResourceCompatibility::CodeGenerational
    );
}

trait RuntimeTypesSectionTestExt {
    fn envelope_for_test(
        &self,
    ) -> Result<arcweft_bundle::resource_codec::ProductResourceEnvelope, SectionCodecError>;
}

impl RuntimeTypesSectionTestExt for RuntimeTypesSection {
    fn envelope_for_test(
        &self,
    ) -> Result<arcweft_bundle::resource_codec::ProductResourceEnvelope, SectionCodecError> {
        let bytes = self.encode_canonical_section()?;
        arcweft_bundle::resource_codec::ProductResourceEnvelope::decode_all_fields(
            &bytes,
            arcweft_bundle::resource_codec::ProductSectionCodecKind::RuntimeTypes,
            SectionCodecBudget::default(),
        )
    }
}

fn runtime_types_section() -> RuntimeTypesSection {
    RuntimeTypesSection::try_new(
        1,
        AwbcDigest([0xa8; 32]),
        [RuntimeTypeDeclaration {
            semantic_identity: RuntimeSemanticTypeId::from_bytes([0xa1; 32]),
            public_id: Some("type.actor".to_owned()),
            value_kind: RuntimeValueKind::Record,
            layout_digest: digest(b"actor layout"),
            compatibility: TypeCompatibilityLabel::RestartRequired,
        }],
        [FunctionInterfaceFingerprint {
            public_id: Some("flow.main".to_owned()),
            awbc_function_index: 0,
            kind: RuntimeFunctionKind::Flow,
            signature_digest: digest(b"signature"),
            frame_layout_digest: digest(b"frame"),
            flags: 0,
            compatibility: TypeCompatibilityLabel::CodeCompatible,
        }],
    )
    .expect("fixture runtime types canonicalize")
}

fn compact_program_with_runtime_types(runtime_types: &RuntimeTypesSection) -> Vec<u8> {
    let entrypoints = EntrypointsSection::new([EntrypointDeclaration {
        public_id: "entry.main".to_owned(),
        exported_name: Some("main".to_owned()),
        awbc_function_index: Some(0),
        source_anchor: None,
        visibility: ProductVisibility::Public,
    }]);
    let adapters = AdapterRequirementsSection::new(
        None,
        Vec::<String>::new(),
        Vec::<String>::new(),
        Vec::<arcweft_bundle::BundleAdapterManifest>::new(),
    );
    encode_bundle(
        ContainerBundleKind::Program,
        br#"{"kind":"program"}"#,
        vec![
            SectionInput::embedded(
                test_section_id(BundleSectionKind::ProgramBytecode),
                BundleSectionKind::ProgramBytecode,
                1,
                ContentResidency::Startup,
                true,
                b"test-awbc",
            ),
            SectionInput::embedded(
                test_section_id(BundleSectionKind::RuntimeTypes),
                BundleSectionKind::RuntimeTypes,
                1,
                ContentResidency::Startup,
                true,
                runtime_types
                    .encode_canonical_section()
                    .expect("runtime types encode"),
            ),
            SectionInput::embedded(
                test_section_id(BundleSectionKind::Entrypoints),
                BundleSectionKind::Entrypoints,
                1,
                ContentResidency::Startup,
                true,
                entrypoints
                    .encode_canonical_section()
                    .expect("entrypoints encode"),
            ),
            SectionInput::embedded(
                test_section_id(BundleSectionKind::AdapterRequirements),
                BundleSectionKind::AdapterRequirements,
                1,
                ContentResidency::Startup,
                true,
                adapters
                    .encode_canonical_section()
                    .expect("adapters encode"),
            ),
            SectionInput::embedded(
                test_section_id(BundleSectionKind::ContentCatalog),
                BundleSectionKind::ContentCatalog,
                1,
                ContentResidency::Startup,
                true,
                b"{}",
            ),
        ],
    )
    .expect("program bundle encodes")
}

fn test_section_id(kind: BundleSectionKind) -> SectionId {
    let mut id = [0_u8; 16];
    id[..4].copy_from_slice(&kind.encoded().to_le_bytes());
    id[4..].copy_from_slice(&BundleDigest::of(b"seq-02.2-runtime-test").as_bytes()[..12]);
    SectionId::from_bytes(id)
}

fn digest(bytes: &[u8]) -> BundleDigest {
    BundleDigest::of(bytes)
}
