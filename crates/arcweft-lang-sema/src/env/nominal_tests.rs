use arcweft_core::{
    pattern::RuntimeOpaqueTypeProducerId,
    value::{RuntimeHandleKind, RuntimeOpaquePersistence, RuntimeOpaqueValueClass},
};
use arcweft_lang_syntax::{
    ast::{
        module_path::{CanonicalModulePath, ModulePathRoot, ModuleSegment},
        symbol_path::{ProjectSymbolPath, ProjectSymbolSegment},
    },
    types::TypePath,
};
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName, SourceRange, SourceSpan};

use super::{
    TypeCheckEnv, TypeCheckEnvBuildError,
    identity::EnvironmentBindingId,
    nominal::{
        AcceptedNominalCatalog, AcceptedNominalCatalogError, AcceptedNominalId,
        AcceptedNominalInstantiationError, AcceptedNominalOrigin, AcceptedNominalOwnerId,
        AcceptedNominalRecord, AcceptedNominalSemantics, AcceptedOpaqueRuntimeCarrier,
        OpenNominalArity, OpenNominalEnvironment, OpenNominalPattern, OpenNominalPatternError,
        OpenNominalRule, OpenNominalRuleId, OpenNominalScope, RustPackageId, standard_exact_record,
        standard_reduction_record,
    },
};
use crate::dialogue_view::DialogueRuntimeValueRole;
use crate::nominal::{AcceptedNominalCatalogLimitKind, AcceptedNominalCatalogLimits};
use crate::types::{AcceptedNominalType, AgentBuiltinType, CompileTimeScalarKind, TypeKind};

fn producer(value: &str) -> RuntimeOpaqueTypeProducerId {
    RuntimeOpaqueTypeProducerId::try_new(value).expect("valid test producer")
}

fn rust_source() -> SourceSpan {
    let document = SourceDocument::try_new(
        SourceDocumentId::try_new("arcweft-test://nominal/rust-publication").unwrap(),
        SourceName::Generated,
        "Rust declaration",
    )
    .unwrap();
    document
        .span(SourceRange::new(0, document.text().len()))
        .unwrap()
}

fn opaque_semantics(value: &str) -> AcceptedNominalSemantics {
    AcceptedNominalSemantics::Opaque(AcceptedOpaqueRuntimeCarrier::new(
        producer(value),
        RuntimeOpaqueValueClass::Plain,
        RuntimeOpaquePersistence::ConstantAndSnapshot,
    ))
}

fn path(source: &str) -> TypePath {
    let segments = source
        .split('.')
        .map(|segment| ProjectSymbolSegment::try_new(segment).expect("test path segment"));
    TypePath::from(
        ProjectSymbolPath::new(ModulePathRoot::ImplicitCrate, segments)
            .expect("test project-symbol path"),
    )
}

fn standard_record(source: &str, semantics: AcceptedNominalSemantics) -> AcceptedNominalRecord {
    let id = AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path(source));
    AcceptedNominalRecord::try_new(id, 0, semantics, AcceptedNominalOrigin::Domain, None)
        .expect("test accepted nominal record")
}

fn rule(
    owner: &str,
    ordinal: u32,
    scope: OpenNominalScope,
    pattern: OpenNominalPattern,
    arity: OpenNominalArity,
) -> Result<OpenNominalRule, AcceptedNominalCatalogError> {
    OpenNominalRule::try_new(
        OpenNominalRuleId::new(
            EnvironmentBindingId::try_new(owner).expect("environment owner"),
            ordinal,
        ),
        scope,
        pattern,
        arity,
        None,
    )
}

#[test]
fn typed_ids_expose_owned_identity_without_inverse_display_parsing() {
    let package = RustPackageId::try_new("adapter-types").expect("package id");
    let id = AcceptedNominalId::new(
        AcceptedNominalOwnerId::RustPackage(package.clone()),
        path("adapter.Widget"),
    );

    assert_eq!(id.owner(), &AcceptedNominalOwnerId::RustPackage(package));
    assert_eq!(id.canonical_path(), &path("adapter.Widget"));
    assert_eq!(id.source_label(), "rust:adapter-types::adapter.Widget");

    let rule_id = OpenNominalRuleId::new(
        EnvironmentBindingId::try_new("adapter.test").expect("environment owner"),
        7,
    );
    assert_eq!(rule_id.owner().as_str(), "adapter.test");
    assert_eq!(rule_id.ordinal(), 7);
}

#[test]
fn accepted_nominal_display_is_owner_independent_but_identity_is_not() {
    let path = path("vendor.Rank");
    let alpha = TypeKind::AcceptedNominal(AcceptedNominalType::new(
        AcceptedNominalId::new(
            AcceptedNominalOwnerId::RustPackage(RustPackageId::try_new("alpha").expect("package")),
            path.clone(),
        ),
        [],
    ));
    let beta = TypeKind::AcceptedNominal(AcceptedNominalType::new(
        AcceptedNominalId::new(
            AcceptedNominalOwnerId::RustPackage(RustPackageId::try_new("beta").expect("package")),
            path,
        ),
        [],
    ));

    assert_eq!(alpha.source_label(), "vendor.Rank");
    assert_eq!(beta.source_label(), "vendor.Rank");
    assert_ne!(alpha, beta);
    assert_ne!(
        alpha.semantic_identity_digest(),
        beta.semantic_identity_digest()
    );
}

#[test]
fn exact_catalog_is_ordered_and_digest_is_insertion_independent() {
    let alpha = standard_record(
        "domain.Alpha",
        AcceptedNominalSemantics::Exact(TypeKind::Duration),
    );
    let beta = standard_record("domain.Beta", opaque_semantics("fixture.lang-sema.beta"));
    let first = AcceptedNominalCatalog::try_new(
        [beta.clone(), alpha.clone()],
        [],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect("catalog");
    let second = AcceptedNominalCatalog::try_new(
        [alpha, beta],
        [],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect("catalog");

    assert_eq!(first.digest(), second.digest());
    assert_eq!(
        first
            .exact_records()
            .map(|record| record.id().canonical_path().canonical_string())
            .collect::<Vec<_>>(),
        ["domain.Alpha", "domain.Beta"]
    );
}

#[test]
fn catalog_digest_tracks_producer_but_excludes_source_span() {
    fn source(id: &str) -> SourceSpan {
        let text = "opaque declaration";
        let document = SourceDocument::try_new(
            SourceDocumentId::try_new(id).expect("source ID"),
            SourceName::Generated,
            text,
        )
        .expect("source document");
        document
            .span(SourceRange::new(0, text.len()))
            .expect("source span")
    }

    fn catalog(producer_id: &str, source_id: &str) -> AcceptedNominalCatalog {
        let record = AcceptedNominalRecord::try_new_opaque(
            AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("domain.Opaque")),
            0,
            producer(producer_id),
            RuntimeOpaqueValueClass::Plain,
            RuntimeOpaquePersistence::ConstantAndSnapshot,
            AcceptedNominalOrigin::Domain,
            Some(source(source_id)),
        )
        .expect("opaque record");
        AcceptedNominalCatalog::try_new([record], [], AcceptedNominalCatalogLimits::PRODUCTION)
            .expect("catalog")
    }

    let first = catalog("fixture.lang-sema.first", "generated://first");
    let moved = catalog("fixture.lang-sema.first", "generated://moved");
    let changed = catalog("fixture.lang-sema.changed", "generated://first");
    assert_eq!(first.digest(), moved.digest());
    assert_ne!(first.digest(), changed.digest());
}

#[test]
fn catalog_digest_tracks_every_runtime_carrier_field() {
    fn catalog(carrier: AcceptedOpaqueRuntimeCarrier) -> AcceptedNominalCatalog {
        let record = AcceptedNominalRecord::try_new(
            AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("domain.Carrier")),
            0,
            AcceptedNominalSemantics::Opaque(carrier),
            AcceptedNominalOrigin::Test,
            None,
        )
        .expect("runtime carrier record");
        AcceptedNominalCatalog::try_new([record], [], AcceptedNominalCatalogLimits::PRODUCTION)
            .expect("catalog")
    }

    let producer = producer("fixture.lang-sema.carrier");
    let opaque = catalog(AcceptedOpaqueRuntimeCarrier::new(
        producer.clone(),
        RuntimeOpaqueValueClass::Plain,
        RuntimeOpaquePersistence::ConstantAndSnapshot,
    ));
    let affine = catalog(AcceptedOpaqueRuntimeCarrier::new(
        producer.clone(),
        RuntimeOpaqueValueClass::AffineHandle(RuntimeHandleKind::Cue),
        RuntimeOpaquePersistence::ConstantAndSnapshot,
    ));
    let snapshot_only = catalog(AcceptedOpaqueRuntimeCarrier::new(
        producer,
        RuntimeOpaqueValueClass::Plain,
        RuntimeOpaquePersistence::SnapshotOnly,
    ));
    assert_ne!(opaque.digest(), affine.digest());
    assert_ne!(opaque.digest(), snapshot_only.digest());
}

#[test]
fn duplicate_exact_path_is_rejected_deterministically() {
    let environment = AcceptedNominalRecord::try_new(
        AcceptedNominalId::new(
            AcceptedNominalOwnerId::Environment(
                EnvironmentBindingId::try_new("z.owner").expect("owner"),
            ),
            path("domain.Value"),
        ),
        0,
        opaque_semantics("fixture.lang-sema.alpha"),
        AcceptedNominalOrigin::Adapter,
        None,
    )
    .expect("record");
    let rust = AcceptedNominalRecord::try_new_rust_adt(
        AcceptedNominalId::new(
            AcceptedNominalOwnerId::RustPackage(
                RustPackageId::try_new("a-owner").expect("package"),
            ),
            path("domain.Value"),
        ),
        0,
        rust_source(),
    )
    .expect("record");

    let left = AcceptedNominalCatalog::try_new(
        [environment.clone(), rust.clone()],
        [],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect_err("duplicate path");
    let right = AcceptedNominalCatalog::try_new(
        [rust, environment],
        [],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect_err("duplicate path");
    assert_eq!(left, right);
    assert!(matches!(
        left,
        AcceptedNominalCatalogError::DuplicateExactPath { path: duplicate, .. }
            if duplicate == path("domain.Value")
    ));
}

#[test]
fn exact_records_reject_reserved_paths_and_nonzero_exact_arity() {
    let reserved = AcceptedNominalRecord::try_new(
        AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("Ref")),
        0,
        opaque_semantics("fixture.lang-sema.alpha"),
        AcceptedNominalOrigin::Standard,
        None,
    );
    assert!(matches!(
        reserved,
        Err(AcceptedNominalCatalogError::ReservedPath { path: reserved })
            if reserved == path("Ref")
    ));

    assert!(matches!(
        AcceptedNominalRecord::try_new(
            AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("ArcError")),
            1,
            AcceptedNominalSemantics::Exact(TypeKind::Named("ArcError".to_owned())),
            AcceptedNominalOrigin::Domain,
            None,
        ),
        Err(AcceptedNominalCatalogError::InvalidArity {
            minimum: 1,
            maximum: 1,
            ..
        })
    ));
}

#[test]
fn presentation_constructors_cannot_be_shadowed_by_accepted_nominals() {
    use crate::nominal::BuiltinTypeConstructor;

    for constructor in BuiltinTypeConstructor::all().filter(|constructor| {
        matches!(
            constructor,
            BuiltinTypeConstructor::Handle
                | BuiltinTypeConstructor::SlotRef
                | BuiltinTypeConstructor::PresentationResource(_)
        )
    }) {
        let reserved = path(constructor.spelling());
        assert!(matches!(AcceptedNominalRecord::try_new(
            AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, reserved.clone()),
            constructor.arity(), opaque_semantics("fixture.lang-sema.presentation"),
            AcceptedNominalOrigin::Domain, None,
        ), Err(AcceptedNominalCatalogError::ReservedPath { path }) if path == reserved));
        assert!(
            standard_record(
                &format!("vendor.{}", constructor.spelling()),
                opaque_semantics("fixture.lang-sema.presentation")
            )
            .id()
            .canonical_path()
            .segments()
            .len()
                > 1
        );
    }
}

#[test]
fn accepted_record_instantiation_checks_arity_and_preserves_exact_identity() {
    let id = AcceptedNominalId::new(
        AcceptedNominalOwnerId::RustPackage(RustPackageId::try_new("typed-box").expect("package")),
        path("vendor.Box"),
    );
    let record = AcceptedNominalRecord::try_new_rust_adt(id.clone(), 1, rust_source())
        .expect("generic Rust nominal record");

    let instantiated = record
        .try_instantiate(vec![TypeKind::I32])
        .expect("matching arity instantiates");
    assert!(matches!(
        instantiated,
        TypeKind::AcceptedNominal(nominal)
            if nominal.declaration() == &id && nominal.arguments() == [TypeKind::I32]
    ));
    assert!(matches!(
        record.try_instantiate(Vec::<TypeKind>::new()),
        Err(AcceptedNominalInstantiationError::WrongArity {
            expected: 1,
            actual: 0,
            ..
        })
    ));
}

#[test]
fn open_patterns_reject_global_or_unbounded_namespaces() {
    for pattern in [
        OpenNominalPattern::Exact(path("Ref")),
        OpenNominalPattern::Namespace {
            prefix: path("Ref"),
            min_tail_segments: 1,
            max_tail_segments: 1,
        },
    ] {
        assert!(matches!(
            rule(
                "adapter.reserved",
                0,
                OpenNominalScope::AcceptedWorld,
                pattern,
                OpenNominalArity::Exact(1),
            ),
            Err(AcceptedNominalCatalogError::InvalidOpenPattern {
                reason: OpenNominalPatternError::ReservedPath,
                ..
            })
        ));
    }

    let zero_tail = rule(
        "adapter.test",
        0,
        OpenNominalScope::AcceptedWorld,
        OpenNominalPattern::Namespace {
            prefix: path("adapter"),
            min_tail_segments: 0,
            max_tail_segments: 1,
        },
        OpenNominalArity::Exact(0),
    );
    assert!(matches!(
        zero_tail,
        Err(AcceptedNominalCatalogError::InvalidOpenPattern {
            reason: OpenNominalPatternError::ZeroTail,
            ..
        })
    ));

    let too_deep = rule(
        "adapter.test",
        1,
        OpenNominalScope::AcceptedWorld,
        OpenNominalPattern::Namespace {
            prefix: path("adapter"),
            min_tail_segments: 1,
            max_tail_segments: 17,
        },
        OpenNominalArity::Exact(0),
    );
    assert!(matches!(
        too_deep,
        Err(AcceptedNominalCatalogError::InvalidOpenPattern {
            reason: OpenNominalPatternError::TailMaximumExceeded {
                maximum: 17,
                allowed: 16
            },
            ..
        })
    ));
}

#[test]
fn overlapping_open_rules_are_rejected_but_disjoint_arity_is_allowed() {
    let broad = rule(
        "adapter.test",
        0,
        OpenNominalScope::ModuleSubtree(module("game")),
        OpenNominalPattern::Namespace {
            prefix: path("adapter"),
            min_tail_segments: 1,
            max_tail_segments: 4,
        },
        OpenNominalArity::Inclusive {
            minimum: 0,
            maximum: 1,
        },
    )
    .expect("rule");
    let nested = rule(
        "adapter.test",
        1,
        OpenNominalScope::ExactModule(module("game.ui")),
        OpenNominalPattern::Namespace {
            prefix: path("adapter.ui"),
            min_tail_segments: 1,
            max_tail_segments: 2,
        },
        OpenNominalArity::Exact(1),
    )
    .expect("rule");
    assert!(matches!(
        AcceptedNominalCatalog::try_new(
            [],
            [nested, broad.clone()],
            AcceptedNominalCatalogLimits::PRODUCTION,
        ),
        Err(AcceptedNominalCatalogError::OverlappingOpenRules { .. })
    ));

    let disjoint_arity = rule(
        "adapter.test",
        2,
        OpenNominalScope::ModuleSubtree(module("game")),
        broad.pattern().clone(),
        OpenNominalArity::Exact(2),
    )
    .expect("rule");
    AcceptedNominalCatalog::try_new(
        [],
        [broad, disjoint_arity],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect("disjoint arity rules do not collide");
}

#[test]
fn duplicate_open_rule_identity_is_rejected_even_for_disjoint_patterns() {
    let first = rule(
        "adapter.test",
        4,
        OpenNominalScope::AcceptedWorld,
        OpenNominalPattern::Exact(path("adapter.First")),
        OpenNominalArity::Exact(0),
    )
    .expect("rule");
    let duplicate = rule(
        "adapter.test",
        4,
        OpenNominalScope::DetachedOnly,
        OpenNominalPattern::Exact(path("adapter.Second")),
        OpenNominalArity::Exact(2),
    )
    .expect("rule");

    assert!(matches!(
        AcceptedNominalCatalog::try_new(
            [],
            [duplicate, first],
            AcceptedNominalCatalogLimits::PRODUCTION,
        ),
        Err(AcceptedNominalCatalogError::OverlappingOpenRules { first, second })
            if first == second && first.ordinal() == 4
    ));
}

#[test]
fn open_lookup_accepts_only_explicit_scope_pattern_and_arity() {
    let open = rule(
        "adapter.open",
        0,
        OpenNominalScope::ExactModule(module("game.ui")),
        OpenNominalPattern::Namespace {
            prefix: path("adapter.ui"),
            min_tail_segments: 1,
            max_tail_segments: 2,
        },
        OpenNominalArity::Exact(1),
    )
    .expect("rule");
    let catalog = AcceptedNominalCatalog::try_new(
        [],
        [open.clone()],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect("catalog");

    assert_eq!(
        catalog
            .matching_open_rule(
                OpenNominalEnvironment::Accepted,
                Some(&module("game.ui")),
                &path("adapter.ui.Widget"),
                1,
            )
            .map(OpenNominalRule::id),
        Some(open.id())
    );
    assert!(
        catalog
            .matching_open_rule(
                OpenNominalEnvironment::Accepted,
                Some(&module("game.other")),
                &path("adapter.ui.Widget"),
                1,
            )
            .is_none()
    );
    assert!(
        catalog
            .matching_open_rule(
                OpenNominalEnvironment::Accepted,
                Some(&module("game.ui")),
                &path("adapter.unknown.Widget"),
                1,
            )
            .is_none()
    );
    assert!(
        catalog
            .matching_open_rule(
                OpenNominalEnvironment::Accepted,
                Some(&module("game.ui")),
                &path("adapter.ui.Widget"),
                0,
            )
            .is_none()
    );
    assert!(catalog.exact(&path("adapter.ui.Unknown")).is_none());
}

#[test]
fn catalog_limits_and_typecheck_environment_updates_are_atomic() {
    let limits = AcceptedNominalCatalogLimits::try_new(1, 1).expect("small limits");
    let alpha = standard_record("domain.Alpha", opaque_semantics("fixture.lang-sema.alpha"));
    let beta = standard_record("domain.Beta", opaque_semantics("fixture.lang-sema.beta"));
    assert!(matches!(
        AcceptedNominalCatalog::try_new([alpha, beta], [], limits),
        Err(AcceptedNominalCatalogError::Limit {
            kind: AcceptedNominalCatalogLimitKind::ExactRecords,
            observed: 2,
            maximum: 1,
        })
    ));

    let first_open = rule(
        "adapter.limit",
        0,
        OpenNominalScope::AcceptedWorld,
        OpenNominalPattern::Exact(path("adapter.First")),
        OpenNominalArity::Exact(0),
    )
    .expect("rule");
    let second_open = rule(
        "adapter.limit",
        1,
        OpenNominalScope::AcceptedWorld,
        OpenNominalPattern::Exact(path("adapter.Second")),
        OpenNominalArity::Exact(0),
    )
    .expect("rule");
    assert!(matches!(
        AcceptedNominalCatalog::try_new([], [first_open, second_open], limits),
        Err(AcceptedNominalCatalogError::Limit {
            kind: AcceptedNominalCatalogLimitKind::OpenRules,
            observed: 2,
            maximum: 1,
        })
    ));

    let env = TypeCheckEnv::default();
    let before = env.nominal_catalog().digest();
    let env = env
        .try_with_nominal_record(standard_record(
            "domain.Duration",
            AcceptedNominalSemantics::Exact(TypeKind::Duration),
        ))
        .expect("record is accepted atomically");
    assert_ne!(before, env.nominal_catalog().digest());
    assert!(
        env.nominal_catalog()
            .exact(&path("domain.Duration"))
            .is_some()
    );
}

#[test]
fn standard_environment_projects_domain_and_structural_nominals_exactly() {
    let environment = TypeCheckEnv::standard();
    assert_exact_standard_domain_nominals(&environment);

    for (name, expected_producer) in [
        ("VirtualPath", "std.virtual_path"),
        ("ArcError", "std.arc_error"),
        ("ReducerError", "std.reducer_error"),
        ("AgentError", "std.agent_error"),
        ("AssetError", "std.asset_error"),
        ("ContentLoadError", "std.content_load_error"),
        ("DialogueText", "std.dialogue_text"),
        ("ImageHandle", "std.image_handle"),
        ("AudioHandle", "std.audio_handle"),
        ("VoiceError", "std.voice_error"),
    ] {
        let record = environment
            .nominal_catalog()
            .exact(&path(name))
            .expect("standard opaque atom is accepted evidence");
        assert!(matches!(
            record.semantics(),
            AcceptedNominalSemantics::Opaque(carrier)
                if carrier.producer().as_str() == expected_producer
        ));
        assert_eq!(record.arity(), 0);
    }
    for name in [
        "PresentationLifetime",
        "DialogueVoice",
        "TextFlushMode",
        "CueStopPolicy",
        "DropPolicy",
    ] {
        let record = environment
            .nominal_catalog()
            .exact(&path(name))
            .expect("closed environment enum has one accepted source type path");
        assert_eq!(record.arity(), 0);
        assert!(matches!(
            record.semantics(),
            AcceptedNominalSemantics::Exact(TypeKind::Named(actual)) if actual == name
        ));
    }
    assert!(
        environment
            .nominal_catalog()
            .exact(&path("VoiceHandle"))
            .is_none(),
        "VoiceHandle is a direct language type, not a parallel accepted nominal"
    );

    let reduction = environment
        .nominal_catalog()
        .exact(&path("Reduction"))
        .expect("Reduction is accepted as a typed generic family");
    assert_eq!(reduction.origin(), AcceptedNominalOrigin::Domain);
    assert!(matches!(
        reduction.semantics(),
        AcceptedNominalSemantics::Opaque(carrier)
            if carrier.producer().as_str() == "std.reduction"
    ));
    assert_eq!(reduction.arity(), 1);

    for (name, expected_producer, argument) in [
        ("Watch", "std.watch", TypeKind::Bool),
        (
            "Sample",
            "std.sample",
            TypeKind::Float(arcweft_primitives::float::FloatFormat::F32),
        ),
    ] {
        let record = environment
            .nominal_catalog()
            .exact(&path(name))
            .expect("standard observable family is accepted evidence");
        assert_eq!(record.origin(), AcceptedNominalOrigin::Domain);
        assert_eq!(record.arity(), 1);
        assert!(matches!(
            record.semantics(),
            AcceptedNominalSemantics::Opaque(carrier)
                if carrier.producer().as_str() == expected_producer
        ));
        assert!(matches!(
            record.try_instantiate([argument.clone()]),
            Ok(TypeKind::AcceptedNominal(nominal))
                if nominal.arguments() == [argument]
        ));
        assert!(matches!(
            record.try_instantiate([]),
            Err(AcceptedNominalInstantiationError::WrongArity {
                expected: 1,
                actual: 0,
                ..
            })
        ));
    }

    let dialogue = environment
        .nominal_catalog()
        .exact(&path("DialogueContent"))
        .expect("standard structural nominal is exact accepted evidence");
    assert_eq!(dialogue.origin(), AcceptedNominalOrigin::NominalRecord);
    assert!(environment.environment_record("DialogueContent").is_some());
    let dialogue_content = environment
        .standard_dialogue_content_type()
        .expect("standard runtime Content identity");
    assert_eq!(
        dialogue.try_instantiate([]),
        Ok(dialogue_content.clone()),
        "the standard runtime Content record publishes its accepted identity"
    );
    assert_eq!(
        environment.canonical_accepted_type(TypeKind::Named("DialogueContent".to_owned())),
        dialogue_content,
        "callable/value analysis joins standard Content to its exact runtime carrier"
    );
    let dialogue_view = environment
        .nominal_catalog()
        .exact(&path("DialogueView"))
        .expect("standard runtime View identity");
    assert_eq!(
        environment.canonical_accepted_type(TypeKind::Named("DialogueView".to_owned())),
        dialogue_view
            .try_instantiate([])
            .expect("standard runtime View"),
        "standard runtime View values retain their accepted identity"
    );

    let transform = environment
        .nominal_catalog()
        .exact(&path("Transform2D"))
        .expect("Transform2D is an exact standard record");
    assert_eq!(transform.origin(), AcceptedNominalOrigin::NominalRecord);
    assert!(matches!(
        transform.semantics(),
        AcceptedNominalSemantics::Record(record)
            if record.ty() == &TypeKind::Named("Transform2D".to_owned())
    ));
    assert_eq!(
        transform.try_instantiate([]),
        Ok(TypeKind::Named("Transform2D".to_owned())),
        "ordinary structural records retain their value-algebra type"
    );
    let transform_fields = environment
        .environment_record("Transform2D")
        .expect("Transform2D publishes its typed field inventory");
    assert_eq!(transform_fields.fields().len(), 10);
    assert_eq!(
        transform_fields.field("rotation").map(|field| field.ty()),
        Some(&TypeKind::Named("Angle".to_owned()))
    );
}

#[test]
fn standard_dialogue_runtime_roles_have_exact_accepted_nominal_identities() {
    let environment = TypeCheckEnv::standard();
    for role in [
        DialogueRuntimeValueRole::Content,
        DialogueRuntimeValueRole::Occurrence,
        DialogueRuntimeValueRole::Stage,
        DialogueRuntimeValueRole::Reveal,
        DialogueRuntimeValueRole::Action,
        DialogueRuntimeValueRole::Character,
        DialogueRuntimeValueRole::View,
    ] {
        let record = environment
            .nominal_catalog()
            .exact(&path(role.standard_type_name()))
            .expect("every standard dialogue runtime role is accepted");
        assert_eq!(record.id().owner(), &AcceptedNominalOwnerId::Standard);
        assert!(record.environment_record().is_some());
        let accepted_type = record
            .try_instantiate([])
            .expect("dialogue runtime role is monomorphic");
        assert!(matches!(
            &accepted_type,
            TypeKind::AcceptedNominal(nominal) if nominal.declaration() == record.id()
        ));

        let carrier = record
            .runtime_carrier()
            .expect("each dialogue role has an exact runtime carrier");
        let owner = role.exact_owner();
        assert_eq!(
            arcweft_core::pattern::RuntimeSemanticTypeId::from(
                accepted_type
                    .semantic_identity_digest()
                    .expect("accepted dialogue role has a semantic identity")
            ),
            owner.semantic_identity(),
            "accepted nominal identity matches its runtime role identity"
        );
        assert_eq!(carrier.producer(), owner.producer());
        assert_eq!(carrier.value_class(), owner.value_class());
        assert_eq!(carrier.persistence(), owner.persistence());
    }
}

#[test]
fn standard_on_click_handler_authenticates_language_owned_result_inference() {
    let environment = TypeCheckEnv::standard();
    let action = environment
        .environment_record("DialogueView")
        .and_then(|record| record.field("primary_action"))
        .map(|field| field.ty())
        .expect("standard View publishes its primary action field");
    let handler = environment
        .standard_methods()
        .iter()
        .find(|method| method.member.as_str() == "on_click")
        .and_then(|method| method.schema.groups().first())
        .and_then(|group| group.parameters().first())
        .and_then(|parameter| parameter.declared_type())
        .expect("on_click publishes its checked handler type");

    assert!(matches!(
        handler,
        TypeKind::Function { params, return_type, .. }
            if params.is_empty() && return_type.as_ref() == &TypeKind::generic_parameter(
                crate::types::GenericTypeParameterId::new(
                    crate::types::GenericParameterOwnerId::LanguageIntrinsic(
                        crate::types::LanguageIntrinsicGenericOwner::ViewHandlerResult,
                    ),
                    0,
                )
            )
    ));
    assert!(matches!(action, TypeKind::AcceptedNominal(_)));
}

#[test]
fn standard_reduction_lookup_ignores_spoof_rows_and_requires_the_exact_standard_path() {
    let spoof = AcceptedNominalRecord::try_new_opaque(
        AcceptedNominalId::new(
            AcceptedNominalOwnerId::Environment(
                EnvironmentBindingId::try_new("spoof-reduction").expect("environment owner"),
            ),
            path("a.Reduction"),
        ),
        1,
        producer("std.reduction"),
        RuntimeOpaqueValueClass::Plain,
        RuntimeOpaquePersistence::ConstantAndSnapshot,
        AcceptedNominalOrigin::Test,
        None,
    )
    .expect("spoof accepted row is structurally valid");

    let with_standard = TypeCheckEnv::standard()
        .nominal_catalog()
        .try_with_record(spoof.clone(), AcceptedNominalCatalogLimits::PRODUCTION)
        .expect("spoof path does not collide with the standard catalog");
    let selected = standard_reduction_record(&with_standard).expect("standard Reduction row");
    assert_eq!(selected.id().owner(), &AcceptedNominalOwnerId::Standard);
    assert_eq!(selected.id().canonical_path(), &path("Reduction"));

    let spoof_only =
        AcceptedNominalCatalog::try_new([spoof], [], AcceptedNominalCatalogLimits::PRODUCTION)
            .expect("spoof-only catalog");
    assert!(standard_reduction_record(&spoof_only).is_none());
}

#[test]
fn environment_record_fields_preserve_declaration_order_and_typed_identity() {
    let first = AcceptedNominalRecord::try_new_record(
        AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("Example")),
        TypeKind::Named("Example".to_owned()),
        [
            ("left".to_owned(), TypeKind::I32),
            ("right".to_owned(), TypeKind::String),
        ],
        AcceptedNominalOrigin::NominalRecord,
        None,
    )
    .expect("ordered environment record");
    let reordered = AcceptedNominalRecord::try_new_record(
        AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("Example")),
        TypeKind::Named("Example".to_owned()),
        [
            ("right".to_owned(), TypeKind::String),
            ("left".to_owned(), TypeKind::I32),
        ],
        AcceptedNominalOrigin::NominalRecord,
        None,
    )
    .expect("reordered environment record");
    let first_catalog = AcceptedNominalCatalog::try_new(
        [first.clone()],
        [],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect("first record catalog");
    let reordered_catalog = AcceptedNominalCatalog::try_new(
        [reordered.clone()],
        [],
        AcceptedNominalCatalogLimits::PRODUCTION,
    )
    .expect("reordered record catalog");
    assert_ne!(first_catalog.digest(), reordered_catalog.digest());
    assert!(matches!(
        AcceptedNominalRecord::try_new(
            AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("Other")),
            0,
            first.semantics().clone(),
            AcceptedNominalOrigin::NominalRecord,
            None,
        ),
        Err(AcceptedNominalCatalogError::RecordIdentityMismatch { .. })
    ));
    let first = first.environment_record().expect("record semantics");
    let reordered = reordered.environment_record().expect("record semantics");

    assert_eq!(
        first
            .fields()
            .iter()
            .map(|field| (field.diagnostic_name(), field.ordinal()))
            .collect::<Vec<_>>(),
        [("left", 0), ("right", 1)]
    );
    assert_eq!(
        first.field("right").map(|field| field.ty()),
        Some(&TypeKind::String)
    );
    assert_ne!(
        first.field("left").expect("left field").semantic_id(),
        reordered
            .field("left")
            .expect("reordered left field")
            .semantic_id()
    );
}

#[test]
fn owned_environment_record_retains_the_exact_field_definitions() {
    fn retained(field_type: TypeKind) -> super::nominal::AcceptedEnvironmentRecord {
        let record = AcceptedNominalRecord::try_new_record(
            AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("Example")),
            TypeKind::Named("Example".to_owned()),
            [("value".to_owned(), field_type)],
            AcceptedNominalOrigin::NominalRecord,
            None,
        )
        .expect("accepted record");
        record.owned_environment_record().expect("record owner")
    }

    let integer = retained(TypeKind::I64);
    let text = retained(TypeKind::String);
    assert_eq!(integer.nominal(), text.nominal());
    assert_eq!(integer.semantic_type(), text.semantic_type());
    assert_eq!(integer.field_count(), text.field_count());
    assert_ne!(integer, text);

    let integer_field = &integer.semantics().fields()[0];
    let text_field = &text.semantics().fields()[0];
    assert_eq!(integer_field.ordinal(), 0);
    assert_eq!(integer_field.diagnostic_name(), "value");
    assert_eq!(integer_field.ty(), &TypeKind::I64);
    assert_eq!(text_field.ty(), &TypeKind::String);
    assert_ne!(integer_field.semantic_id(), text_field.semantic_id());
}

#[test]
fn environment_record_rejects_duplicate_fields() {
    assert!(matches!(
        AcceptedNominalRecord::try_new_record(
            AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path("Example")),
            TypeKind::Named("Example".to_owned()),
            [
                ("value".to_owned(), TypeKind::I32),
                ("value".to_owned(), TypeKind::I64),
            ],
            AcceptedNominalOrigin::NominalRecord,
            None,
        ),
        Err(AcceptedNominalCatalogError::DuplicateRecordField { field, .. })
            if field == "value"
    ));
}

fn assert_exact_standard_domain_nominals(environment: &TypeCheckEnv) {
    for (name, semantics) in [
        ("DataFormat", TypeKind::DataFormat),
        ("DataValue", TypeKind::DataValue),
        ("DataErrorKind", TypeKind::DataErrorKind),
        ("DataPathSegment", TypeKind::DataPathSegment),
        ("DataMapKind", TypeKind::DataMapKind),
        ("AgentValue", TypeKind::AgentValue),
        ("AgentResourceBody", TypeKind::AgentResourceBody),
        (
            "ObservedObjectId",
            TypeKind::AgentBuiltin(AgentBuiltinType::ObservedObjectId),
        ),
        (
            "CaptureFormat",
            TypeKind::AgentBuiltin(AgentBuiltinType::CaptureFormat),
        ),
        (
            "CaptureKind",
            TypeKind::AgentBuiltin(AgentBuiltinType::CaptureKind),
        ),
        (
            "Diagnostics",
            TypeKind::AgentBuiltin(AgentBuiltinType::Diagnostics),
        ),
        (
            "WaitError",
            TypeKind::AgentBuiltin(AgentBuiltinType::WaitError),
        ),
        (
            "ViewportPoint",
            TypeKind::AgentBuiltin(AgentBuiltinType::ViewportPoint),
        ),
        (
            "PointerButton",
            TypeKind::AgentBuiltin(AgentBuiltinType::PointerButton),
        ),
        (
            "RagError",
            TypeKind::AgentBuiltin(AgentBuiltinType::RagError),
        ),
        (
            "AgentSourcePosition",
            TypeKind::AgentBuiltin(AgentBuiltinType::AgentSourcePosition),
        ),
        (
            "AgentProjectFlowControlSummary",
            TypeKind::AgentBuiltin(AgentBuiltinType::AgentProjectFlowControlSummary),
        ),
        (
            "AgentProjectGraphSummary",
            TypeKind::AgentBuiltin(AgentBuiltinType::AgentProjectGraphSummary),
        ),
        (
            "AgentBinaryBody",
            TypeKind::AgentBuiltin(AgentBuiltinType::AgentBinaryBody),
        ),
        (
            "AgentBinaryEncoding",
            TypeKind::AgentBuiltin(AgentBuiltinType::AgentBinaryEncoding),
        ),
        (
            "AgentBinaryData",
            TypeKind::AgentBuiltin(AgentBuiltinType::AgentBinaryData),
        ),
        ("TextCluster", TypeKind::TextCluster),
        ("Duration", TypeKind::Duration),
        ("DebugStatePath", TypeKind::DebugStatePath),
        ("ObservationFieldPath", TypeKind::ObservationFieldPath),
    ] {
        let record = environment
            .nominal_catalog()
            .exact(&path(name))
            .expect("standard domain atom is exact accepted evidence");
        assert_eq!(record.origin(), AcceptedNominalOrigin::Domain);
        assert_eq!(
            record.semantics(),
            &AcceptedNominalSemantics::Exact(semantics)
        );
        assert_eq!(record.arity(), 0);
    }
    for kind in CompileTimeScalarKind::ALL {
        let record = environment
            .nominal_catalog()
            .exact(&path(kind.source_label()))
            .expect("standard compile-time scalar is exact accepted evidence");
        assert_eq!(record.origin(), AcceptedNominalOrigin::Domain);
        assert_eq!(
            record.semantics(),
            &AcceptedNominalSemantics::CompileTimeScalar(kind)
        );
        assert_eq!(record.arity(), 0);
        assert_eq!(
            record.try_instantiate([]),
            Ok(TypeKind::CompileTimeScalar(
                crate::types::CompileTimeScalarType::new(
                    crate::env::nominal::standard_nominal_id(kind.source_label()),
                    kind,
                )
            ))
        );
    }
}

#[test]
fn data_errors_and_paths_are_exact_standard_records() {
    let environment = TypeCheckEnv::new();
    let error = environment
        .nominal_catalog()
        .exact(&path("DataError"))
        .expect("DataError accepted record");
    let AcceptedNominalSemantics::Record(error) = error.semantics() else {
        panic!("DataError must retain its record fields");
    };
    assert_eq!(error.ty(), &TypeKind::DataError);
    assert_eq!(
        error
            .fields()
            .iter()
            .map(|field| (field.diagnostic_name(), field.ty()))
            .collect::<Vec<_>>(),
        vec![
            ("kind", &TypeKind::DataErrorKind),
            ("path", &TypeKind::DataPath),
            ("message", &TypeKind::String),
        ]
    );

    let path_record = environment
        .nominal_catalog()
        .exact(&path("DataPath"))
        .expect("DataPath accepted record");
    let AcceptedNominalSemantics::Record(path_semantics) = path_record.semantics() else {
        panic!("DataPath must retain its typed path segments");
    };
    assert_eq!(path_semantics.ty(), &TypeKind::DataPath);
    assert_eq!(path_semantics.fields()[0].diagnostic_name(), "segments");
    assert_eq!(
        path_semantics.fields()[0].ty(),
        &TypeKind::Vec(Box::new(TypeKind::DataPathSegment))
    );
    assert!(
        environment
            .nominal_catalog()
            .exact(&path("DataShape"))
            .is_none()
    );
}

#[test]
fn rust_export_publishes_typed_package_and_exact_path_atomically() {
    let package = RustPackageId::try_new("truck_game").expect("package");
    let accepted = AcceptedNominalRecord::try_new_rust_adt(
        AcceptedNominalId::new(
            AcceptedNominalOwnerId::RustPackage(package.clone()),
            path("Rank"),
        ),
        0,
        rust_source(),
    )
    .expect("accepted Rust nominal");
    let environment = TypeCheckEnv::default()
        .try_with_nominal_record(accepted)
        .expect("Rust export");
    let record = environment
        .nominal_catalog()
        .exact(&path("Rank"))
        .expect("Rust export exact record");

    assert_eq!(
        record.id().owner(),
        &AcceptedNominalOwnerId::RustPackage(package)
    );
    assert_eq!(record.origin(), AcceptedNominalOrigin::RustExport);
    assert!(matches!(
        record.semantics(),
        AcceptedNominalSemantics::RustAdt
    ));
}

#[test]
fn world_only_scopes_are_validated_for_the_selected_environment() {
    let accepted = rule(
        "adapter.accepted",
        0,
        OpenNominalScope::AcceptedWorld,
        OpenNominalPattern::Exact(path("adapter.Accepted")),
        OpenNominalArity::Exact(0),
    )
    .expect("rule");
    let catalog =
        AcceptedNominalCatalog::try_new([], [accepted], AcceptedNominalCatalogLimits::PRODUCTION)
            .expect("catalog");
    catalog
        .validate_scopes_for(OpenNominalEnvironment::Accepted)
        .expect("accepted-world rule");
    assert!(matches!(
        catalog.validate_scopes_for(OpenNominalEnvironment::Detached),
        Err(AcceptedNominalCatalogError::InvalidScope {
            scope: OpenNominalScope::AcceptedWorld,
            ..
        })
    ));
}

#[test]
fn named_closed_enum_rejects_a_preexisting_type_path() {
    let environment = TypeCheckEnv::new()
        .try_with_nominal_record(
            standard_exact_record(
                "Collision",
                TypeKind::Named("Other".to_owned()),
                AcceptedNominalOrigin::Domain,
            )
            .expect("preexisting exact record"),
        )
        .expect("preexisting path is accepted");
    let result = environment.try_with_enum_variants(
        EnvironmentBindingId::try_new("Collision").expect("enum owner"),
        TypeKind::Named("Collision".to_owned()),
        ["Only"],
    );
    assert!(matches!(
        result,
        Err(TypeCheckEnvBuildError::NominalCatalog(
            AcceptedNominalCatalogError::DuplicateExactPath { .. }
        ))
    ));
}

fn module(source: &str) -> CanonicalModulePath {
    CanonicalModulePath::from_segments(
        source
            .split('.')
            .map(|segment| ModuleSegment::new(segment).expect("module segment")),
    )
}
