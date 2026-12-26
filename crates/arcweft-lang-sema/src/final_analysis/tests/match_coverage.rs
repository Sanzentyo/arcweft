use std::sync::atomic::AtomicBool;

use arcweft_lang_hir::expr::HirExprKind;
use arcweft_lang_syntax::ast::module_path::CanonicalModulePath;

use super::*;
use crate::final_analysis::match_coverage::*;
use crate::final_analysis::semantic_transcript::{CheckedMatch, SemanticTranscriptError};
use crate::final_analysis::{CheckedRecordPatternOwner, CheckedRecordPatternRest};
use crate::final_analysis::{FinalSemanticAnalysisControl, FinalSemanticAnalysisError};

fn build_only_checked_match(
    source: &str,
    limits: CheckedMatchLimits,
) -> Result<CheckedMatch, SemanticTranscriptError> {
    let fixture = fixture(source, None);
    let project = fixture.project.analysis_view().expect("executable HIR");
    let report = crate::final_analysis::analyzer::stage_match_inputs_for_test(
        project,
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&AtomicBool::new(false)),
    )
    .unwrap_or_else(|error| panic!("focused Match inputs for {source}: {error:?}"));
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("focused Match expression");
    report.checked_match_with_control(
        project,
        &fixture.symbols,
        owner,
        limits,
        FinalSemanticAnalysisControl::new(&AtomicBool::new(false)),
    )
}

#[test]
fn presentation_slot_clear_result_has_the_complete_optional_match_transcript() {
    let product = build_only_checked_match(
        r"
flow main() -> i64 {
    let previous = clear.bg()
    return match previous {
        .Some(_) => 1i64
        .None => 0i64
    }
}
",
        CheckedMatchLimits::PRODUCTION,
    )
    .expect("slot removal publishes a structural Option of its surface value");
    assert!(product.coverage().exhaustive());
    assert_eq!(product.arms().len(), 2);
    let expected = TypeKind::Option(Box::new(TypeKind::PresentationResource(
        arcweft_interaction_model::presentation::PresentationResourceKind::Background,
    )));
    assert_eq!(
        product.scrutinee_type(),
        expected
            .semantic_identity_digest()
            .expect("optional surface value identity")
    );
}

#[test]
fn presentation_slot_clear_match_requires_the_absent_surface_case() {
    let result = build_only_checked_match(
        r"
flow main() -> i64 {
    let previous = clear.bg()
    return match previous {
        .Some(_) => 1i64
    }
}
",
        CheckedMatchLimits::PRODUCTION,
    );
    assert!(matches!(
        result,
        Err(SemanticTranscriptError::NonExhaustive { .. })
    ));
}

#[test]
fn checked_match_matrix_reports_the_deepest_redundant_or_alternative() {
    let product = build_only_checked_match(
        r"
fn root(pair: (bool, bool)) -> i64 {
    match pair {
        (true | false, true | true) => 1i64
        _ => 0i64
    }
}
",
        CheckedMatchLimits::PRODUCTION,
    )
    .expect("nested Or product coverage");
    assert!(product.coverage().exhaustive());
    let redundant = product
        .coverage()
        .unreachable()
        .iter()
        .find(|row| row.reason() == CheckedUnreachableReason::CoveredByEarlierOrAlternative)
        .expect("nested duplicate Or alternative");
    let coordinate = redundant.alternative_view().expect("precise Or coordinate");
    assert!(matches!(
        coordinate.steps().collect::<Vec<_>>().as_slice(),
        [
            crate::final_analysis::CheckedPatternCoordinateStep::TupleElement(1),
            crate::final_analysis::CheckedPatternCoordinateStep::OrAlternative(1)
        ]
    ));
}

#[test]
fn checked_match_dynamic_guard_checks_intra_arm_or_without_committing_coverage() {
    let product = build_only_checked_match(
        r"
fn root(flag: bool, ready: bool) -> i64 {
    match flag {
        true | true when ready => 1i64
        false when false => 2i64
        _ => 3i64
    }
}
",
        CheckedMatchLimits::PRODUCTION,
    )
    .expect("dynamic and false guard coverage");
    assert!(product.coverage().exhaustive());
    assert!(product.coverage().unreachable().iter().any(|row| {
        row.reason() == CheckedUnreachableReason::CoveredByEarlierOrAlternative
            && row.arm().ordinal() == 0
            && row.has_alternative()
    }));
    assert!(product.coverage().unreachable().iter().any(|row| {
        row.reason() == CheckedUnreachableReason::ConstantFalseGuard && row.arm().ordinal() == 1
    }));
}

#[test]
fn checked_match_matrix_covers_result_payloads_and_choice_injections() {
    let result = build_only_checked_match(
        r"
fn root(value: Result<bool, String>) -> i64 {
    match value {
        .Ok(value) => 1i64
        .Err(error) => 2i64
    }
}
",
        CheckedMatchLimits::PRODUCTION,
    )
    .expect("Result payload constructors");
    assert!(result.coverage().exhaustive());

    let choice = build_only_checked_match(
        r"
fn root(value: String | Bytes) -> i64 {
    match value {
        text: String => 1i64
        bytes: Bytes => 2i64
    }
}
",
        CheckedMatchLimits::PRODUCTION,
    )
    .expect("Choice typed-binding constructors");
    assert!(choice.coverage().exhaustive());
}

#[test]
fn checked_match_matrix_covers_fixed_and_symbolic_sequence_domains() {
    for source in [
        r"
fn root(items: Array<bool, 2>) -> i64 {
    match items {
        [true, true] => 1i64
        [_, ..] => 2i64
    }
}
",
        r"
fn root(items: Vec<bool>) -> i64 {
    match items {
        [] => 0i64
        [_, ..] => 1i64
    }
}
",
        r"
fn root(items: Seq<bool>) -> i64 {
    match items {
        [] => 0i64
        [_, ..] => 1i64
    }
}
",
        r"
fn root(items: Slice<bool>) -> i64 {
    match items {
        [] => 0i64
        [_, ..] => 1i64
    }
}
",
    ] {
        let product = build_only_checked_match(source, CheckedMatchLimits::PRODUCTION)
            .expect("fixed/symbolic sequence coverage");
        assert!(product.coverage().exhaustive());
    }
}

#[test]
fn checked_match_open_literal_domain_retains_other_witness() {
    let result = build_only_checked_match(
        "fn root(value: i64) -> i64 { match value { 1i64 => 1i64 } }\n",
        CheckedMatchLimits::PRODUCTION,
    );
    assert!(matches!(
        result,
        Err(SemanticTranscriptError::NonExhaustive {
            witness: CheckedCoverageWitness::Other { .. }
        })
    ));
}

#[test]
fn checked_match_unobserved_closed_domains_use_exact_catalog_shapes() {
    for (family, source) in [
        (
            "project enum",
            r"
enum Route {
    Opening,
    Closing,
}
fn root(value: Route) -> i64 { match value {} }
",
        ),
        (
            "named environment enum",
            "fn root(value: PresentationLifetime) -> i64 { match value {} }\n",
        ),
        (
            "second named environment enum",
            "fn root(value: DialogueVoice) -> i64 { match value {} }\n",
        ),
        (
            "agent builtin enum",
            "fn root(value: CaptureFormat) -> i64 { match value {} }\n",
        ),
    ] {
        let result = build_only_checked_match(source, CheckedMatchLimits::PRODUCTION);
        assert!(
            matches!(
                &result,
                Err(SemanticTranscriptError::NonExhaustive {
                    witness: CheckedCoverageWitness::Variant { .. }
                })
            ),
            "{family}: {result:?}"
        );
    }
}

#[test]
fn checked_match_unobserved_record_domains_use_full_exact_field_order() {
    let project = build_only_checked_match(
        r"
struct Pair { first: bool, second: bool }
fn root(value: Pair) -> i64 { match value {} }
",
        CheckedMatchLimits::PRODUCTION,
    );
    assert!(matches!(
        project,
        Err(SemanticTranscriptError::NonExhaustive {
            witness: CheckedCoverageWitness::Record { fields, .. }
        }) if matches!(fields.as_ref(), [
            CheckedCoverageWitness::Bool(false),
            CheckedCoverageWitness::Bool(false),
        ])
    ));

    let environment = build_only_checked_match(
        "fn root(value: Transform2D) -> i64 { match value {} }\n",
        CheckedMatchLimits::PRODUCTION,
    );
    assert!(matches!(
        environment,
        Err(SemanticTranscriptError::NonExhaustive {
            witness: CheckedCoverageWitness::Record { fields, .. }
        }) if fields.len() == 10
    ));
}

fn assert_drop_policy_payload_types(report: &FinalSemanticAnalysis) {
    let mut payload_records = report
        .patterns()
        .filter_map(|(_, pattern)| match pattern.resolution() {
            CheckedPatternResolution::Record(record)
                if matches!(
                    record.owner(),
                    CheckedRecordPatternOwner::VariantPayload { .. }
                ) =>
            {
                Some((pattern, record))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    payload_records.sort_by_key(|(_, record)| record.has_rest());
    assert_eq!(
        payload_records.len(),
        2,
        "outer payload and direct re-match"
    );
    let payload_type = payload_records[0].0.ty();
    assert!(matches!(payload_type, TypeKind::VariantPayload(payload)
        if matches!(payload.shape(), crate::types::VariantPayloadTypeShape::Record(fields)
            if matches!(fields.as_ref(), [field]
                if field.diagnostic_name() == "fade" && field.ty() == &TypeKind::Duration))));
    assert_eq!(payload_records[1].0.ty(), payload_type);
    let rest = payload_records
        .iter()
        .find_map(|(_, record)| match record.rest() {
            CheckedRecordPatternRest::Binding(binding) => Some(binding),
            CheckedRecordPatternRest::Absent | CheckedRecordPatternRest::Ignore => None,
        })
        .expect("outer record payload retains the complete rest binding");
    assert_eq!(
        report
            .local(rest.raw())
            .expect("record-rest local is published")
            .ty(),
        payload_type
    );
}

fn assert_drop_policy_coverage(fixture: &Fixture, report: &FinalSemanticAnalysis) {
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let coordinates = crate::semantic_coordinate::SemanticCoordinateIndex::new(
        report.accepted_root_catalog(),
        report,
    );
    let cancellation = AtomicBool::new(false);
    let mut coverage_count = 0;
    for (owner, expression) in module.expressions() {
        let HirExprKind::Match(authored) = expression.kind() else {
            continue;
        };
        let fact = report
            .expression(owner)
            .and_then(|checked| checked.match_fact())
            .expect("ordinary Match fact");
        let match_path = coordinates.expression(owner).expect("stable Match path");
        let arms = authored
            .arms()
            .iter()
            .zip(fact.arms())
            .enumerate()
            .map(|(ordinal, (authored, checked))| {
                assert_eq!(authored.guard(), None);
                assert_eq!(checked.guard(), None);
                CoverageArmInput {
                    coordinate: StableMatchArmCoordinate::new(
                        match_path.clone(),
                        u32::try_from(ordinal).expect("fixture arm ordinal"),
                    ),
                    pattern: authored.pattern(),
                    guard: CheckedGuardClass::Absent,
                }
            })
            .collect::<Vec<_>>();
        let scrutinee_type = report
            .expression(authored.scrutinee())
            .expect("checked Match scrutinee")
            .value_type()
            .expect("Match scrutinee value");
        let mut budget = CheckedMatchBudget::new(CheckedMatchLimits::PRODUCTION);
        let coverage = MatchCoverageAnalyzer::new(
            report,
            module,
            FinalSemanticAnalysisControl::new(&cancellation),
            &mut budget,
            crate::semantic_coordinate::StableSemanticCoordinate::new(match_path),
            Vec::new(),
        )
        .analyze(scrutinee_type, &arms)
        .expect("DropPolicy/product coverage is admitted independently of C3 transcription");
        assert!(coverage.exhaustive());
        assert!(coverage.witness().is_none());
        coverage_count += 1;
    }
    assert_eq!(coverage_count, 2, "outer variant and inner payload Matches");
}

#[test]
fn checked_drop_policy_record_payload_rest_keeps_one_internal_product_type() {
    let source = r"
fn root() -> i64 {
    match stop_now {
        .Cancel => 0i64
        .Stop { fade, ..whole } => match whole {
            { fade: _ } => 1i64
        }
        .Finish => 2i64
        .Release => 3i64
        .Detach => 4i64
    }
}
";
    let fixture = fixture(source, None);
    let report = analyze(&fixture).expect("DropPolicy record payload and rest binding analysis");
    assert_drop_policy_payload_types(&report);
    assert_drop_policy_coverage(&fixture, &report);
}

#[test]
fn checked_drop_policy_record_payload_rejects_unknown_missing_and_tuple_shapes() {
    for (label, stop_pattern) in [
        ("unknown field", ".Stop { unknown: _, .. }"),
        ("missing field", ".Stop {}"),
        ("tuple payload", ".Stop(_)"),
    ] {
        let source = format!(
            "fn root() -> i64 {{\n    match stop_now {{\n        {stop_pattern} => 1i64\n        _ => 0i64\n    }}\n}}\n"
        );
        assert!(
            matches!(
                analyze(&fixture(&source, None)),
                Err(FinalSemanticAnalysisError::PatternTypeUnavailable { .. })
            ),
            "{label}"
        );
    }
}

#[test]
fn checked_project_record_variant_patterns_keep_direct_record_payloads() {
    let source = r"
enum Event {
    Start,
    Empty {},
    ChoiceSelected { id: i64 },
}
fn root(event: Event) -> i64 {
    match event {
        .Start => 0i64
        .Empty {} => 1i64
        .ChoiceSelected { id } => id
    }
}
";
    let fixture = fixture(source, None);
    let report = analyze(&fixture).expect("project record variant pattern analysis");
    let mut payloads = report
        .patterns()
        .filter_map(|(_, pattern)| match pattern.resolution() {
            CheckedPatternResolution::Record(record)
                if matches!(
                    record.owner(),
                    CheckedRecordPatternOwner::VariantPayload { .. }
                ) =>
            {
                Some(pattern.ty())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    payloads.sort_by_key(|ty| match ty {
        TypeKind::VariantPayload(payload) => payload.shape().field_count(),
        _ => usize::MAX,
    });
    assert!(matches!(payloads.as_slice(), [empty, selected]
        if matches!(empty, TypeKind::VariantPayload(payload)
            if matches!(payload.shape(), crate::types::VariantPayloadTypeShape::Record(fields)
                if fields.is_empty()))
        && matches!(selected, TypeKind::VariantPayload(payload)
            if matches!(payload.shape(), crate::types::VariantPayloadTypeShape::Record(fields)
                if matches!(fields.as_ref(), [field]
                    if field.diagnostic_name() == "id" && field.ty() == &TypeKind::I64)))));
    assert!(
        build_only_checked_match(source, CheckedMatchLimits::PRODUCTION)
            .expect("all project enum cases are covered")
            .coverage()
            .exhaustive()
    );
}

#[test]
fn checked_project_tuple_variant_rejects_record_payload_pattern() {
    let fixture = fixture(
        r"
struct ChoiceSelectedEvent { id: i64 }
enum Event { ChoiceSelected ChoiceSelectedEvent }
fn root(event: Event) -> i64 {
    match event {
        .ChoiceSelected { id } => id
    }
}
",
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::PatternTypeUnavailable { .. })
    ));
}

#[test]
fn checked_pattern_binding_combo_keeps_inline_variant_record_owner() {
    let fixture = fixture(
        r#"
enum GameEvent { ChoiceSelected { id: i32 } }
flow pattern_edge(opt: Option<i32>, events: Vec<GameEvent>) -> i32 {
    let .Some(first) = opt else { return 0 }
    if let .Some(next) = opt when next > first {
        return next
    } else {
        return first
    }
    while let .Some(event) = events.pop_front() {
        match event {
            .ChoiceSelected { id } => log.info("choice")
            _ => continue
        }
    }
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("pattern-binding combination semantic analysis");
    let record_owners = report
        .patterns()
        .filter_map(|(_, pattern)| match pattern.resolution() {
            CheckedPatternResolution::Record(record) => Some(record.owner()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(matches!(
        record_owners.as_slice(),
        [CheckedRecordPatternOwner::VariantPayload { .. }]
    ));
}

#[test]
fn checked_match_never_domain_is_exhaustive_without_a_witness() {
    let product = build_only_checked_match(
        "fn root(value: Never) -> i64 { match value {} }\n",
        CheckedMatchLimits::PRODUCTION,
    )
    .expect("empty Never domain");
    assert!(product.coverage().exhaustive());
    assert!(product.coverage().witness().is_none());
}

#[test]
fn nested_match_keeps_each_owners_literal_and_sequence_coverage_universe() {
    for (baseline, nested) in [
        (
            "fn root(value: i64, inner: i64) -> i64 { match value { 1i64 => 10i64, _ => 20i64 } }",
            "fn root(value: i64, inner: i64) -> i64 { match value { 1i64 => match inner { 7i64 => 10i64, _ => 20i64 }, _ => 20i64 } }",
        ),
        (
            "fn root(items: Vec<bool>, inner: Vec<bool>) -> i64 { match items { [] => 0i64, [_, ..] => 1i64 } }",
            "fn root(items: Vec<bool>, inner: Vec<bool>) -> i64 { match items { [] => match inner { [true, true] => 0i64, _ => 1i64 }, [_, ..] => 1i64 } }",
        ),
    ] {
        let expected = build_only_checked_match(baseline, CheckedMatchLimits::PRODUCTION)
            .expect("baseline coverage universe");
        let fixture = fixture(nested, None);
        let report = analyze(&fixture).expect("nested Match analysis");
        let project = fixture.project.analysis_view().expect("executable HIR");
        let module = project
            .module(&CanonicalModulePath::crate_root())
            .expect("root module");
        let products = module
            .expressions()
            .filter_map(|(owner, expression)| {
                matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
            })
            .map(|owner| {
                report
                    .checked_match_with_control(
                        project,
                        &fixture.symbols,
                        owner,
                        CheckedMatchLimits::PRODUCTION,
                        FinalSemanticAnalysisControl::new(&AtomicBool::new(false)),
                    )
                    .expect("each nested Match seals its own complete coverage")
            })
            .collect::<Vec<_>>();
        assert_eq!(products.len(), 2);
        let outer = products
            .iter()
            .min_by_key(|product| product.path().steps().len())
            .expect("outer Match");
        assert_eq!(outer.path(), expected.path());
        assert_eq!(
            outer.coverage().domain_digest(),
            expected.coverage().domain_digest()
        );
        assert!(
            products
                .iter()
                .all(|product| product.coverage().exhaustive())
        );
        assert!(products.iter().all(|product| product.arms().len() == 2));
        assert_ne!(outer.semantic_digest(), expected.semantic_digest());
    }
}

#[test]
fn direct_statement_match_query_keeps_nested_expression_coverage_separate() {
    for (baseline, nested) in [
        (
            "flow main(value: i64, inner: i64) { match value { 1i64 => { let result = 10i64 }, _ => { let result = 20i64 } } }",
            "flow main(value: i64, inner: i64) { match value { 1i64 => { let result = match inner { 7i64 => 10i64, _ => 20i64 } }, _ => { let result = 20i64 } } }",
        ),
        (
            "flow main(items: Vec<bool>, inner: Vec<bool>) { match items { [] => { let result = 0i64 }, [_, ..] => { let result = 1i64 } } }",
            "flow main(items: Vec<bool>, inner: Vec<bool>) { match items { [] => { let result = match inner { [true, true] => 0i64, _ => 1i64 } }, [_, ..] => { let result = 1i64 } } }",
        ),
    ] {
        let query = |source| {
            let fixture = fixture(source, None);
            let report = analyze(&fixture).expect("statement Match analysis");
            let project = fixture.project.analysis_view().expect("executable HIR");
            let module = project
                .module(&CanonicalModulePath::crate_root())
                .expect("root module");
            let owner = module
                .statements()
                .find_map(|(owner, statement)| {
                    matches!(
                        statement.kind(),
                        arcweft_lang_hir::stmt::HirStmtKind::Match(_)
                    )
                    .then_some(owner)
                })
                .expect("outer statement Match");
            let product = report
                .checked_match(
                    project,
                    &fixture.symbols,
                    owner,
                    CheckedMatchLimits::PRODUCTION,
                )
                .expect("complete direct statement Match query");
            let statement = report
                .checked_statement_semantic_digest(
                    project,
                    &fixture.symbols,
                    owner,
                    CheckedMatchLimits::PRODUCTION,
                )
                .expect("complete enclosing statement transcript");
            (product, statement)
        };
        let (expected, baseline_statement) = query(baseline);
        let (actual, nested_statement) = query(nested);
        assert_eq!(actual.path(), expected.path());
        assert_eq!(
            actual.coverage().domain_digest(),
            expected.coverage().domain_digest()
        );
        assert!(actual.coverage().exhaustive());
        assert_eq!(actual.arms().len(), 2);
        assert_ne!(actual.semantic_digest(), expected.semantic_digest());
        assert_ne!(nested_statement, baseline_statement);
    }
}

#[test]
fn checked_match_observes_cancellation_and_matrix_limits_atomically() {
    let source = r"
fn root(flag: bool) -> i64 {
    match flag {
        true => 1i64
        false => 2i64
    }
}
";
    let fixture = fixture(source, None);
    let report = analyze(&fixture).expect("cancellation Match final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("Match expression");
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        report.checked_match_with_control(
            project,
            &fixture.symbols,
            owner,
            CheckedMatchLimits::PRODUCTION,
            FinalSemanticAnalysisControl::new(&cancelled),
        ),
        Err(SemanticTranscriptError::Generation(error))
            if matches!(*error, FinalSemanticAnalysisError::Cancelled)
    ));

    let no_matrix_rows =
        CheckedMatchLimits::PRODUCTION.with_limit(CheckedMatchLimitKind::MatrixRows, 0);
    for _ in 0..2 {
        assert!(matches!(
            build_only_checked_match(source, no_matrix_rows),
            Err(SemanticTranscriptError::MatchBuild(
                CheckedMatchBuildError::LimitExceeded {
                    kind: CheckedMatchLimitKind::MatrixRows,
                    limit: 0,
                    attempted: 1,
                }
            ))
        ));
    }
}
