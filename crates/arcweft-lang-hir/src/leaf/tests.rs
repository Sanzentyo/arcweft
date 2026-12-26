use super::*;

#[test]
fn exact_decimal_scaling_preserves_native_ranges_units_and_signed_extremes() {
    let decimal = |coefficient: &str, scale, exponent| {
        let digits = coefficient
            .bytes()
            .map(|byte| byte - b'0')
            .collect::<Vec<_>>();
        HirDecimal::try_new(
            HirDecimalDigits::try_new(digits.into_boxed_slice()).unwrap(),
            scale,
            exponent,
        )
        .unwrap()
    };
    for (coefficient, scale, exponent, places, multiplier, negative, expected) in [
        ("4294967295", 3, 0, 3, 1, false, 4_294_967_295),
        ("2147483647", 3, 0, 3, 1, false, 2_147_483_647),
        ("2147483648", 3, 0, 3, 1, true, -2_147_483_648),
        ("9223372036854775807", 0, 0, 0, 1, false, i64::MAX),
        ("9223372036854775808", 0, 0, 0, 1, true, i64::MIN),
        ("125", 3, 0, 3, 360, false, 45_000),
        ("955", 1, 0, 1, 1, false, 955),
        ("1", 0, -3, 3, 1, false, 1),
        ("0", 0, 0, 3, 360, true, 0),
    ] {
        assert_eq!(
            decimal(coefficient, scale, exponent).to_scaled_i64(places, multiplier, negative),
            Ok(expected)
        );
    }
    assert_eq!(
        decimal("9223372036854775808", 0, 0).to_scaled_i64(0, 1, false),
        Err(HirDecimalScaleError::Overflow)
    );
    assert_eq!(
        decimal("1", 4, 0).to_scaled_i64(3, 1, false),
        Err(HirDecimalScaleError::PrecisionLoss)
    );
    assert_eq!(
        decimal("1", 0, 1000).to_scaled_i64(3, 1, false),
        Err(HirDecimalScaleError::Overflow)
    );
    assert_eq!(decimal("1", 0, 1000).to_scaled_i64(3, 0, false), Ok(0));
}
use crate::identity::{
    HirDatabaseId, HirIdKind, HirModuleId, HirRevision, HirTypedId, RawHirId, SyntheticRole,
};
use core::num::{NonZeroU32, NonZeroU64};

fn database(value: u64) -> HirDatabaseId {
    HirDatabaseId::from_raw_for_test(NonZeroU64::new(value).expect("non-zero database"))
}

fn module(database: u64, slot: u32) -> HirModuleId {
    HirModuleId::new(
        self::database(database),
        NonZeroU32::new(slot).expect("non-zero module slot"),
    )
}

fn scope(module: HirModuleId, slot: u32) -> ScopeId {
    ScopeId::from_raw(RawHirId::new(
        module,
        NonZeroU32::new(slot).expect("non-zero scope slot"),
        HirIdKind::Scope,
    ))
}

fn type_id(module: HirModuleId, slot: u32) -> TypeId {
    TypeId::from_raw(RawHirId::new(
        module,
        NonZeroU32::new(slot).expect("non-zero type slot"),
        HirIdKind::Type,
    ))
}

fn name(value: &str) -> HirName {
    HirName::try_new(Box::<str>::from(value)).expect("valid test name")
}

fn big_uint(limbs: &[u32]) -> HirBigUint {
    HirBigUint::try_new(Box::<[u32]>::from(limbs)).expect("canonical test magnitude")
}

#[test]
fn names_preserve_validated_code_points_and_path_roots() {
    for valid in ["_", "alpha", "éclair", "名1"] {
        assert_eq!(name(valid).as_str(), valid);
    }
    for invalid in ["", "1alpha", "with-hyphen", "two words", "a/child"] {
        assert!(HirName::try_new(Box::<str>::from(invalid)).is_err());
    }

    for valid in ["project-1", "9patch", "外部_2"] {
        let segment = HirProjectSymbolSegment::try_new(Box::<str>::from(valid))
            .expect("valid external-capable segment");
        assert_eq!(segment.as_str(), valid);
    }
    for invalid in ["", "project/name", "project.name", "line\nfeed"] {
        assert!(HirProjectSymbolSegment::try_new(Box::<str>::from(invalid)).is_none());
    }

    assert_eq!(
        HirPath::try_new(HirPathRoot::Crate, Box::new([])),
        Err(HirPathIssue::Empty)
    );
    let path = HirPath::try_new(
        HirPathRoot::Super { depth: 0 },
        vec![
            HirPathSegment::Identifier(name("game")),
            HirPathSegment::ProjectSymbol(
                HirProjectSymbolSegment::try_new(Box::<str>::from("shared-assets"))
                    .expect("valid segment"),
            ),
        ]
        .into_boxed_slice(),
    )
    .expect("non-empty path");
    assert_eq!(path.root(), HirPathRoot::SelfModule);
    assert_eq!(path.segments().len(), 2);

    let explicit_super = HirPath::try_new(
        HirPathRoot::Super { depth: usize::MAX },
        vec![HirPathSegment::Identifier(name("root"))].into_boxed_slice(),
    )
    .expect("non-zero super depth is retained for resolution");
    assert_eq!(
        explicit_super.root(),
        HirPathRoot::Super { depth: usize::MAX }
    );
}

#[test]
fn lexical_path_names_include_keyword_classified_leaves_but_exclude_qualified_paths() {
    let receiver = HirPath::try_new(
        HirPathRoot::ImplicitCrate,
        vec![HirPathSegment::ProjectSymbol(
            HirProjectSymbolSegment::try_new(Box::<str>::from("self"))
                .expect("receiver keyword is a project-capable segment"),
        )]
        .into_boxed_slice(),
    )
    .expect("receiver path");
    assert_eq!(receiver.lexical_name(), Some("self"));

    let qualified = receiver.with_terminal_member(&name("field"));
    assert_eq!(qualified.lexical_name(), None);
    let explicit = HirPath::try_new(
        HirPathRoot::SelfModule,
        vec![HirPathSegment::Identifier(name("value"))].into_boxed_slice(),
    )
    .expect("explicit module path");
    assert_eq!(explicit.lexical_name(), None);
}

#[test]
fn path_resolution_context_rejects_a_foreign_scope() {
    let owner_module = module(1, 1);
    let snapshot = HirSnapshotId::new(owner_module, HirRevision::INITIAL);
    let owner_scope = scope(owner_module, 1);
    let context =
        HirPathResolutionContext::new(snapshot, owner_scope).expect("same-module scope resolves");
    assert_eq!(context.snapshot(), snapshot);
    assert_eq!(context.owner_scope(), owner_scope);

    assert_eq!(
        HirPathResolutionContext::new(snapshot, scope(module(1, 2), 1)),
        Err(HirPathIssue::ForeignScope)
    );
}

#[test]
fn entity_reference_family_preserves_every_relative_depth() {
    assert_eq!(
        HirEntityReference::try_new(Box::<str>::from("")),
        Err(HirIdRefInvariantError::EmptyAbsolute)
    );
    let absolute = HirEntityReference::try_new(Box::<str>::from("flow.opening@sem:abc"))
        .expect("non-empty absolute body");
    assert_eq!(absolute.as_str(), "flow.opening@sem:abc");

    assert_eq!(
        HirIdSuffix::try_new(Box::<str>::from("")),
        Err(HirIdRefInvariantError::EmptySuffix)
    );
    assert_eq!(
        HirIdSuffix::try_new(Box::<str>::from("@.missing")),
        Err(HirIdRefInvariantError::AuthoredRelativeMarker)
    );
    assert_eq!(
        HirIdSuffix::try_new(Box::<str>::from("next..line")),
        Err(HirIdRefInvariantError::InvalidSuffix)
    );
    assert_eq!(
        HirIdFamily::try_new(Box::<str>::from("invalid-family")),
        Err(HirIdRefInvariantError::InvalidFamily)
    );

    let family = HirIdFamily::try_new(Box::<str>::from("scene")).expect("valid family");
    assert_eq!(family.as_str(), "scene");
    for depth in [0, 1, usize::MAX] {
        let relative = HirRelativeId::new(
            HirIdSuffix::try_new(Box::<str>::from("next.line")).expect("valid suffix"),
            depth,
        );
        assert_eq!(relative.suffix().as_str(), "next.line");
        assert_eq!(relative.parent_depth(), depth);

        let family_relative = HirFamilyRelativeId::new(family.clone(), relative.clone());
        assert_eq!(family_relative.family(), &family);
        assert_eq!(family_relative.relative(), &relative);

        let complete = [
            HirIdRef::absolute(absolute.clone()),
            HirIdRef::relative(relative),
            HirIdRef::family_relative(family_relative),
        ];
        assert_eq!(complete.len(), 3);
    }
}

#[test]
fn recovered_leaf_values_preserve_typed_shapes_without_dummy_semantics() {
    let id_recovery = HirIdRefRecovery::new(
        HirIdRefShape::FamilyRelative {
            parent_depth: 2,
            suffix_segment_count: 3,
        },
        HirIdRefIssue::Invalid(HirIdRefInvariantError::InvalidSuffix),
    );
    let id = HirIdRefValue::Recovered(id_recovery);
    assert!(id.as_resolved().is_none());
    assert_eq!(id.recovery(), Some(&id_recovery));
    assert_eq!(id.recovery_issue(), Some(id_recovery.issue()));

    let expression = crate::expr::HirExprKind::EntityReference(id.clone());
    let pattern = crate::pattern::HirPatternKind::EntityReference(id);
    assert!(matches!(
        (expression, pattern),
        (
            crate::expr::HirExprKind::EntityReference(HirIdRefValue::Recovered(_)),
            crate::pattern::HirPatternKind::EntityReference(HirIdRefValue::Recovered(_)),
        )
    ));

    let path_recovery = HirPathRecovery::new(
        HirPathRoot::Super { depth: 0 },
        2,
        HirPathIssue::InvalidSegment { ordinal: 1 },
    );
    let path = HirPathValue::Recovered(path_recovery.clone());
    assert!(path.as_resolved().is_none());
    assert_eq!(path.recovery(), Some(&path_recovery));
    assert_eq!(path_recovery.root(), HirPathRoot::SelfModule);
    assert_eq!(path_recovery.segment_count(), 2);

    let lifetime_recovery = HirLifetimePathRecovery::new(
        true,
        2,
        true,
        HirLifetimeRegistryIssue::InvalidKeySegment { ordinal: 1 },
    );
    let lifetime = HirLifetimePathValue::Recovered(lifetime_recovery);
    assert!(lifetime.as_resolved().is_none());
    let retained = lifetime.recovery().expect("typed lifetime recovery");
    assert!(retained.scope_present());
    assert_eq!(retained.segment_count(), 2);
    assert!(retained.optional_marker());
    assert_eq!(
        retained.issue(),
        HirLifetimeRegistryIssue::InvalidKeySegment { ordinal: 1 }
    );

    let short = HirShortVariantName::Recovered(HirNameInvariantError::InvalidIdentifier);
    assert!(short.as_resolved().is_none());
    assert_eq!(
        short.recovery_issue(),
        Some(HirNameInvariantError::InvalidIdentifier)
    );
}

#[test]
fn type_regions_bind_elision_to_the_exact_type_owner() {
    let owner_module = module(2, 1);
    let first = type_id(owner_module, 1);
    let second = type_id(owner_module, 2);
    let key = SyntheticKey::try_new(SyntheticOwner::Type(first), SyntheticRole::ElidedRegion, 0)
        .expect("valid type-owned elision key");
    let region = HirElidedRegion::try_new(first, key).expect("matching type owner");
    assert_eq!(region.owner_type(), first);
    assert_eq!(region.key(), key);

    assert_eq!(
        HirElidedRegion::try_new(second, key),
        Err(HirElidedRegionError::OwnerMismatch {
            expected: second,
            actual: SyntheticOwner::Type(first),
        })
    );

    let named = HirRegionName::new(name("story"));
    assert_eq!(named.name().as_str(), "story");
    assert!(matches!(
        HirTypeRegion::named(named),
        HirTypeRegion::Named(_)
    ));
    assert!(matches!(
        HirTypeRegion::elided(region),
        HirTypeRegion::Elided(_)
    ));
}

#[test]
fn runtime_registry_paths_remain_separate_from_type_regions() {
    let builtin_scopes = [
        LifetimeScopeKind::Frame,
        LifetimeScopeKind::Tick,
        LifetimeScopeKind::Cue,
        LifetimeScopeKind::Line,
        LifetimeScopeKind::Scene,
        LifetimeScopeKind::Flow,
        LifetimeScopeKind::Session,
        LifetimeScopeKind::Global,
        LifetimeScopeKind::Persistent,
    ];
    let named_scope = LifetimeScopeKind::parse("inventory").unwrap();
    for scope in builtin_scopes.into_iter().chain([named_scope.clone()]) {
        let key = LifetimeRegistryKey::new(scope.clone(), Box::new([]));
        let path = HirLifetimeRegistryPath::new(key.clone(), false);
        assert_eq!(path.scope(), &scope);
        assert_eq!(path.scope_selector(), Some(&scope));
        assert!(
            HirLifetimeRegistryPath::new(key, true)
                .scope_selector()
                .is_none()
        );
    }

    let path = HirLifetimeRegistryPath::new(
        LifetimeRegistryKey::new(
            named_scope.clone(),
            Box::new([
                DeclarationName::try_new("party").unwrap(),
                DeclarationName::try_new("gold").unwrap(),
            ]),
        ),
        false,
    );
    assert_eq!(path.scope(), &named_scope);
    assert_eq!(
        path.segments()
            .iter()
            .map(DeclarationName::as_str)
            .collect::<Vec<_>>(),
        ["party", "gold"]
    );
    assert!(path.scope_selector().is_none());

    let modes = [
        HirLifetimeRegistryAccessMode::Read,
        HirLifetimeRegistryAccessMode::Write,
        HirLifetimeRegistryAccessMode::MoveOut,
        HirLifetimeRegistryAccessMode::Drop,
        HirLifetimeRegistryAccessMode::Expose,
    ];
    assert_eq!(modes.len(), 5);
}

#[test]
fn arbitrary_integer_and_decimal_carriers_are_canonical() {
    let zero = big_uint(&[]);
    assert!(zero.is_zero());
    assert!(zero.limbs_le().is_empty());

    let beyond_u128 = big_uint(&[0, 0, 0, 0, 1]);
    assert_eq!(beyond_u128.limbs_le(), [0, 0, 0, 0, 1]);
    assert!(!beyond_u128.is_zero());
    for invalid in [vec![0], vec![1, 0], vec![u32::MAX, 0]] {
        assert!(HirBigUint::try_new(invalid.into_boxed_slice()).is_none());
    }

    for valid in [vec![0], vec![1], vec![1, 0, 2]] {
        assert!(HirDecimalDigits::try_new(valid.into_boxed_slice()).is_some());
    }
    for invalid in [Vec::new(), vec![0, 0], vec![0, 1], vec![1, 0], vec![10]] {
        assert!(HirDecimalDigits::try_new(invalid.into_boxed_slice()).is_none());
    }

    let coefficient =
        HirDecimalDigits::try_new(vec![1, 2, 3].into_boxed_slice()).expect("canonical digits");
    let decimal =
        HirDecimal::try_new(coefficient, 65_536, -1_000_000).expect("exact decimal limits");
    assert_eq!(decimal.coefficient().digits(), [1, 2, 3]);
    assert_eq!(decimal.scale(), 65_536);
    assert_eq!(decimal.exponent10(), -1_000_000);

    let literal = HirIntegerLiteral::Value {
        magnitude: beyond_u128,
        radix: HirIntegerRadix::Hexadecimal,
        suffix: Some(HirIntegerSuffix::USize),
    };
    assert!(matches!(literal, HirIntegerLiteral::Value { .. }));
}

#[test]
fn semantic_numeric_values_own_canonical_decimal_formatting() {
    assert_eq!(big_uint(&[]).to_decimal_string(), "0");
    assert_eq!(big_uint(&[u32::MAX]).to_decimal_string(), "4294967295");
    assert_eq!(big_uint(&[0, 1]).to_decimal_string(), "4294967296");

    let decimal = |digits: &[u8], scale, exponent| {
        HirDecimal::try_new(
            HirDecimalDigits::try_new(digits.to_vec().into_boxed_slice())
                .expect("fixture coefficient is canonical"),
            scale,
            exponent,
        )
        .expect("fixture decimal is canonical")
    };
    assert_eq!(decimal(&[0], 0, 0).to_decimal_string(), "0");
    assert_eq!(decimal(&[1], 0, 2).to_decimal_string(), "100");
    assert_eq!(decimal(&[1, 2, 3], 2, 0).to_decimal_string(), "1.23");
    assert_eq!(decimal(&[5], 3, 0).to_decimal_string(), "0.005");
}

#[test]
fn semantic_decimal_float_conversion_checks_finite_range_with_compact_exponents() {
    let decimal = |digits: &[u8], scale, exponent| {
        HirDecimal::try_new(
            HirDecimalDigits::try_new(digits.to_vec().into_boxed_slice()).unwrap(),
            scale,
            exponent,
        )
        .unwrap()
    };
    let value = decimal(&[1, 2, 3], 2, 0);
    assert_eq!(value.to_finite_f32(), Some(1.23_f32));
    assert_eq!(value.to_finite_f64(), Some(1.23_f64));
    assert_eq!(decimal(&[1], 0, 39).to_finite_f32(), None);
    assert_eq!(decimal(&[1], 0, 39).to_finite_f64(), Some(1e39_f64));
    assert_eq!(decimal(&[1], 0, 1_000_000).to_finite_f64(), None);
    assert_eq!(decimal(&[1], 0, -1_000_000).to_finite_f64(), Some(0.0));
}

#[test]
fn decimal_constructor_enforces_every_closed_limit_and_canonical_zero() {
    let coefficient = |count: usize| {
        HirDecimalDigits::try_new(vec![1; count].into_boxed_slice())
            .expect("all-one coefficient is canonical")
    };
    assert!(HirDecimal::try_new(coefficient(65_536), 65_536, 1_000_000).is_ok());
    assert_eq!(
        HirDecimal::try_new(coefficient(65_537), 0, 0),
        Err(HirDecimalInvariantError::CoefficientDigits {
            observed: 65_537,
            maximum: 65_536,
        })
    );
    assert_eq!(
        HirDecimal::try_new(coefficient(1), 65_537, 0),
        Err(HirDecimalInvariantError::Scale {
            observed: 65_537,
            maximum: 65_536,
        })
    );
    assert_eq!(
        HirDecimal::try_new(coefficient(1), 0, 1_000_001),
        Err(HirDecimalInvariantError::ExponentAbs {
            observed: 1_000_001,
            maximum: 1_000_000,
        })
    );
    let zero = HirDecimalDigits::try_new(Box::new([0])).expect("canonical zero coefficient");
    assert_eq!(
        HirDecimal::try_new(zero, 1, 0),
        Err(HirDecimalInvariantError::NonCanonicalZero)
    );
}

#[test]
fn floats_and_units_retain_exact_typed_values_without_narrowing() {
    let digits = HirDecimalDigits::try_new(vec![5].into_boxed_slice()).expect("canonical digit");
    let decimal = HirDecimal::try_new(digits, 1, 0).expect("canonical decimal");
    let float = HirFloatLiteral::Value {
        decimal: decimal.clone(),
        explicit_format: Some(FloatFormat::F32),
    };
    assert!(matches!(
        float,
        HirFloatLiteral::Value {
            explicit_format: Some(FloatFormat::F32),
            ..
        }
    ));

    let checked_f32 = CheckedFloatLiteral::new(HirFloatBits::F32(0x7f7f_ffff));
    let checked_f64 = CheckedFloatLiteral::new(HirFloatBits::F64(0x7fef_ffff_ffff_ffff));
    assert_eq!(checked_f32.bits(), HirFloatBits::F32(0x7f7f_ffff));
    assert_eq!(checked_f64.bits(), HirFloatBits::F64(0x7fef_ffff_ffff_ffff));

    let units = [
        HirUnitNumberUnit::Percent,
        HirUnitNumberUnit::Px,
        HirUnitNumberUnit::Pt,
        HirUnitNumberUnit::Em,
        HirUnitNumberUnit::Rem,
        HirUnitNumberUnit::Vw,
        HirUnitNumberUnit::Vh,
        HirUnitNumberUnit::Deg,
        HirUnitNumberUnit::Rad,
        HirUnitNumberUnit::Turn,
        HirUnitNumberUnit::Db,
        HirUnitNumberUnit::Lufs,
        HirUnitNumberUnit::Bpm,
        HirUnitNumberUnit::Bars,
    ];
    for unit in units {
        assert!(matches!(
            HirUnitNumberLiteral::Value {
                decimal: decimal.clone(),
                unit,
            },
            HirUnitNumberLiteral::Value { .. }
        ));
    }
}

#[test]
fn duration_structural_identity_retains_authored_unit() {
    let semantic = HirDurationSemanticValue::try_new(big_uint(&[1_000_000_000]));
    let one_second = HirDurationValue::new(semantic.clone(), HirDurationUnit::Seconds);
    let thousand_millis = HirDurationValue::new(semantic, HirDurationUnit::Millis);

    assert_ne!(one_second, thousand_millis);
    assert_eq!(
        one_second.semantic_value(),
        thousand_millis.semantic_value()
    );
    assert_eq!(one_second.authored_unit(), HirDurationUnit::Seconds);
    assert_eq!(thousand_millis.authored_unit(), HirDurationUnit::Millis);
    assert_eq!(
        one_second.semantic_value().nanoseconds().limbs_le(),
        [1_000_000_000]
    );
}

#[test]
fn compact_numeric_sequence_keeps_idless_order_and_typed_recovery() {
    let elements = vec![
        HirNumericSequenceElement::new(big_uint(&[1]), HirIntegerRadix::Decimal),
        HirNumericSequenceElement::new(big_uint(&[0, 0, 0, 0, 1]), HirIntegerRadix::Hexadecimal),
    ];
    let sequence = HirNumericSequence::try_new(
        elements.into_boxed_slice(),
        Some(HirIntegerSuffix::U128),
        HirNumericSequenceRecovery::Complete,
    )
    .expect("complete compact sequence");
    assert_eq!(sequence.elements().len(), 2);
    assert_eq!(sequence.elements()[0].magnitude().limbs_le(), [1]);
    assert_eq!(sequence.elements()[1].radix(), HirIntegerRadix::Hexadecimal);
    assert_eq!(sequence.common_suffix(), Some(HirIntegerSuffix::U128));
    assert_eq!(sequence.recovery(), &HirNumericSequenceRecovery::Complete);

    let missing = HirNumericSequence::try_new(
        Box::new([]),
        None,
        HirNumericSequenceRecovery::MissingFinalElement { ordinal: 0 },
    )
    .expect("missing final element owns the next source ordinal");
    assert_eq!(
        missing.recovery(),
        &HirNumericSequenceRecovery::MissingFinalElement { ordinal: 0 }
    );
    assert_eq!(missing.source_element_count(), 1);
    let invalid = HirNumericSequenceRecovery::InvalidElement {
        ordinal: 7,
        issue: HirIntegerIssue::InvalidDigit,
    };
    let conflicting = HirNumericSequenceRecovery::ConflictingSuffix {
        ordinal: 8,
        first: HirIntegerSuffix::I32,
        conflicting: HirIntegerSuffix::U32,
    };
    assert_ne!(invalid, conflicting);

    assert_eq!(
        HirNumericSequence::try_new(
            Box::new([]),
            None,
            HirNumericSequenceRecovery::MissingFinalElement { ordinal: 1 },
        ),
        Err(HirNumericSequenceInvariantError::MissingFinalOrdinal {
            expected: 0,
            actual: 1,
        })
    );
    assert_eq!(
        HirNumericSequence::try_new(
            Box::new([]),
            None,
            HirNumericSequenceRecovery::InvalidElement {
                ordinal: 1,
                issue: HirIntegerIssue::InvalidDigit,
            },
        ),
        Err(HirNumericSequenceInvariantError::InvalidElementOrdinal {
            maximum: 0,
            actual: 1,
        })
    );
    assert_eq!(
        HirNumericSequence::try_new(
            Box::new([]),
            None,
            HirNumericSequenceRecovery::ConflictingSuffix {
                ordinal: 0,
                first: HirIntegerSuffix::I32,
                conflicting: HirIntegerSuffix::U32,
            },
        ),
        Err(HirNumericSequenceInvariantError::ConflictingSuffixOrdinal {
            retained_len: 0,
            actual: 0,
        })
    );
}

#[test]
fn literal_recovery_preserves_the_checked_issue_and_accepts_valid_values() {
    use crate::expr::literal_recovery_issue;

    for (literal, issue) in [
        (
            HirLiteral::String(HirStringLiteral::Invalid(HirStringIssue::Unterminated)),
            HirLiteralIssue::String(HirStringIssue::Unterminated),
        ),
        (
            HirLiteral::Character(HirCharacterLiteral::Invalid(
                HirCharacterIssue::MultipleScalars,
            )),
            HirLiteralIssue::Character(HirCharacterIssue::MultipleScalars),
        ),
        (
            HirLiteral::Integer(HirIntegerLiteral::Invalid(HirIntegerIssue::MissingDigits)),
            HirLiteralIssue::Integer(HirIntegerIssue::MissingDigits),
        ),
        (
            HirLiteral::Float(HirFloatLiteral::Invalid(HirFloatIssue::InvalidSuffix)),
            HirLiteralIssue::Float(HirFloatIssue::InvalidSuffix),
        ),
        (
            HirLiteral::UnitNumber(HirUnitNumberLiteral::Invalid(
                HirUnitNumberIssue::InvalidUnit,
            )),
            HirLiteralIssue::UnitNumber(HirUnitNumberIssue::InvalidUnit),
        ),
        (
            HirLiteral::Duration(HirDurationLiteral::Invalid(
                HirDurationIssue::FractionalNanosecond,
            )),
            HirLiteralIssue::Duration(HirDurationIssue::FractionalNanosecond),
        ),
    ] {
        assert_eq!(literal_recovery_issue(&literal), Some(issue));
    }

    for valid in [
        HirLiteral::Boolean(true),
        HirLiteral::Character(HirCharacterLiteral::Value('語')),
        HirLiteral::String(HirStringLiteral::Value("decoded".into())),
    ] {
        assert_eq!(literal_recovery_issue(&valid), None);
    }
}

#[test]
fn semantic_decimal_binary16_retains_midpoints_subnormals_and_finite_boundaries() {
    let bits = |coefficient: &str, scale, exponent| {
        let digits = coefficient
            .bytes()
            .map(|byte| byte - b'0')
            .collect::<Box<[_]>>();
        HirDecimal::try_new(HirDecimalDigits::try_new(digits).unwrap(), scale, exponent)
            .unwrap()
            .to_finite_f16()
            .map(arcweft_primitives::float::F16::to_bits)
    };
    assert_eq!(bits("0", 0, 0), Some(0));
    assert_eq!(bits("1", 0, 0), Some(0x3c00));
    assert_eq!(bits("100048828125", 11, 0), Some(0x3c00));
    assert_eq!(
        bits("1000488281250000000000000000000001", 33, 0),
        Some(0x3c01)
    );
    assert_eq!(bits("100146484375", 11, 0), Some(0x3c02));
    assert_eq!(bits("298023223876953125", 25, 0), Some(0));
    assert_eq!(bits("2980232238769531251", 26, 0), Some(1));
    assert_eq!(bits("59604644775390625", 24, 0), Some(1));
    assert_eq!(bits("6103515625", 14, 0), Some(0x0400));
    assert_eq!(bits("65504", 0, 0), Some(0x7bff));
    assert_eq!(
        bits("655199999999999999999999999999999", 28, 0),
        Some(0x7bff)
    );
    assert_eq!(bits("6552", 0, 1), None);
    assert_eq!(bits("1", 0, 1_000_000), None);
    assert_eq!(bits("1", 0, -1_000_000), Some(0));
}
