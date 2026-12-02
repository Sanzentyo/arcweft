//! Final-HIR statement producer coverage.
//!
//! The producer is intentionally exercised through the private fixture and
//! publication helpers in the parent test module.  The table below is kept
//! explicit so adding a HIR family requires an obvious test-row change rather
//! than silently falling through a wildcard.

use std::sync::atomic::AtomicBool;

use arcweft_lang_hir::{module::HirModule, stmt::HirStmtKind};

use crate::final_analysis::{
    CheckedStatementPayload, CheckedSuspensionStatement, FinalSemanticAnalysis,
    FinalSemanticAnalysisControl, FinalSemanticAnalysisError, FinalSemanticCatalogs,
    PreparedAssignmentStatement, PreparedStatementPayload,
};

use super::{Fixture, fixture};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExpectedPayload {
    Structural,
    Assignment,
    RegistryWrite,
    Assertion,
    Defer,
    EvaluatedEffectOrStructural,
    Iteration,
    ControlTransfer,
    Trigger,
    UnsafeAudit,
    Select,
    SourceLocale,
    Scope,
    Include,
    Suspension,
    Yield,
    Reject,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MatrixRow {
    name: &'static str,
    tag: u16,
    payload: ExpectedPayload,
}

const MATRIX: &[MatrixRow] = &[
    MatrixRow {
        name: "Assertion",
        tag: 0x0700,
        payload: ExpectedPayload::Assertion,
    },
    MatrixRow {
        name: "Let",
        tag: 0x0701,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "Assign",
        tag: 0x0702,
        payload: ExpectedPayload::Assignment,
    },
    MatrixRow {
        name: "LetElse",
        tag: 0x0703,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "Return",
        tag: 0x0704,
        payload: ExpectedPayload::ControlTransfer,
    },
    MatrixRow {
        name: "Out",
        tag: 0x0705,
        payload: ExpectedPayload::ControlTransfer,
    },
    MatrixRow {
        name: "Goto",
        tag: 0x0706,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "Defer",
        tag: 0x0707,
        payload: ExpectedPayload::Defer,
    },
    MatrixRow {
        name: "Yield",
        tag: 0x0708,
        payload: ExpectedPayload::Yield,
    },
    MatrixRow {
        name: "Signal",
        tag: 0x0709,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "LifetimeSet",
        tag: 0x070A,
        payload: ExpectedPayload::RegistryWrite,
    },
    MatrixRow {
        name: "Wait",
        tag: 0x070B,
        payload: ExpectedPayload::Suspension,
    },
    MatrixRow {
        name: "On",
        tag: 0x070C,
        payload: ExpectedPayload::Trigger,
    },
    MatrixRow {
        name: "UnsafeLifetime",
        tag: 0x070D,
        payload: ExpectedPayload::UnsafeAudit,
    },
    MatrixRow {
        name: "Choice",
        tag: 0x070E,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "If",
        tag: 0x070F,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "IfLet",
        tag: 0x0710,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "Match",
        tag: 0x0711,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "While",
        tag: 0x0712,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "WhileLet",
        tag: 0x0713,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "For",
        tag: 0x0714,
        payload: ExpectedPayload::Iteration,
    },
    MatrixRow {
        name: "Close",
        tag: 0x0715,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "Select",
        tag: 0x0716,
        payload: ExpectedPayload::Select,
    },
    MatrixRow {
        name: "SourceLocale",
        tag: 0x0717,
        payload: ExpectedPayload::SourceLocale,
    },
    MatrixRow {
        name: "Scope",
        tag: 0x0718,
        payload: ExpectedPayload::Scope,
    },
    MatrixRow {
        name: "Include",
        tag: 0x0719,
        payload: ExpectedPayload::Include,
    },
    MatrixRow {
        name: "Break",
        tag: 0x071A,
        payload: ExpectedPayload::ControlTransfer,
    },
    MatrixRow {
        name: "Continue",
        tag: 0x071B,
        payload: ExpectedPayload::ControlTransfer,
    },
    MatrixRow {
        name: "Expression",
        tag: 0x071C,
        payload: ExpectedPayload::EvaluatedEffectOrStructural,
    },
    MatrixRow {
        name: "ProofCall",
        tag: 0x071D,
        payload: ExpectedPayload::Structural,
    },
    MatrixRow {
        name: "Error",
        tag: 0x071E,
        payload: ExpectedPayload::Reject,
    },
    MatrixRow {
        name: "CancelRule",
        tag: 0x071F,
        payload: ExpectedPayload::Trigger,
    },
];

#[test]
fn producer_matrix_names_and_tags_are_explicit_for_all_hir_families() {
    assert_eq!(MATRIX.len(), 32);
    assert_eq!(
        MATRIX[..30].iter().map(|row| row.tag).collect::<Vec<_>>(),
        (0x0700_u16..=0x071D).collect::<Vec<_>>()
    );
    assert_eq!(MATRIX[30].tag, 0x071E);
    assert_eq!(MATRIX[31].tag, 0x071F);
    assert_eq!(
        MATRIX.iter().map(|row| row.name).collect::<Vec<_>>(),
        [
            "Assertion",
            "Let",
            "Assign",
            "LetElse",
            "Return",
            "Out",
            "Goto",
            "Defer",
            "Yield",
            "Signal",
            "LifetimeSet",
            "Wait",
            "On",
            "UnsafeLifetime",
            "Choice",
            "If",
            "IfLet",
            "Match",
            "While",
            "WhileLet",
            "For",
            "Close",
            "Select",
            "SourceLocale",
            "Scope",
            "Include",
            "Break",
            "Continue",
            "Expression",
            "ProofCall",
            "Error",
            "CancelRule",
        ]
    );
}

fn expected_payload_for_kind(kind: &HirStmtKind) -> ExpectedPayload {
    match kind {
        HirStmtKind::Assertion { .. } => ExpectedPayload::Assertion,
        HirStmtKind::Let { .. } => ExpectedPayload::Structural,
        HirStmtKind::Assign { .. } => ExpectedPayload::Assignment,
        HirStmtKind::LetElse { .. } => ExpectedPayload::Structural,
        HirStmtKind::Return { .. } => ExpectedPayload::ControlTransfer,
        HirStmtKind::Out { .. } => ExpectedPayload::ControlTransfer,
        HirStmtKind::Goto { .. } => ExpectedPayload::Structural,
        HirStmtKind::Defer { .. } => ExpectedPayload::Defer,
        HirStmtKind::Yield { .. } => ExpectedPayload::Yield,
        HirStmtKind::Signal { .. } => ExpectedPayload::Structural,
        HirStmtKind::LifetimeSet { .. } => ExpectedPayload::RegistryWrite,
        HirStmtKind::Wait { .. } => ExpectedPayload::Suspension,
        HirStmtKind::On { .. } => ExpectedPayload::Trigger,
        HirStmtKind::CancelRule { .. } => ExpectedPayload::Trigger,
        HirStmtKind::UnsafeLifetime { .. } => ExpectedPayload::UnsafeAudit,
        HirStmtKind::Choice { .. } => ExpectedPayload::Structural,
        HirStmtKind::If(_) => ExpectedPayload::Structural,
        HirStmtKind::IfLet(_) => ExpectedPayload::Structural,
        HirStmtKind::Match(_) => ExpectedPayload::Structural,
        HirStmtKind::While(_) => ExpectedPayload::Structural,
        HirStmtKind::WhileLet(_) => ExpectedPayload::Structural,
        HirStmtKind::For(_) => ExpectedPayload::Iteration,
        HirStmtKind::Close { .. } => ExpectedPayload::Structural,
        HirStmtKind::Select(_) => ExpectedPayload::Select,
        HirStmtKind::SourceLocale(_) => ExpectedPayload::SourceLocale,
        HirStmtKind::Scope(_) => ExpectedPayload::Scope,
        HirStmtKind::Include(_) => ExpectedPayload::Include,
        HirStmtKind::Break { .. } => ExpectedPayload::ControlTransfer,
        HirStmtKind::Continue { .. } => ExpectedPayload::ControlTransfer,
        HirStmtKind::Expression { .. } => ExpectedPayload::EvaluatedEffectOrStructural,
        HirStmtKind::ProofCall { .. } => ExpectedPayload::Structural,
        HirStmtKind::Error => ExpectedPayload::Reject,
    }
}

fn payload_family(payload: &CheckedStatementPayload) -> ExpectedPayload {
    match payload {
        CheckedStatementPayload::Structural => ExpectedPayload::Structural,
        CheckedStatementPayload::Assignment(_) => ExpectedPayload::Assignment,
        CheckedStatementPayload::RegistryWrite(_) => ExpectedPayload::RegistryWrite,
        CheckedStatementPayload::Assertion(_) => ExpectedPayload::Assertion,
        CheckedStatementPayload::Defer(_) => ExpectedPayload::Defer,
        CheckedStatementPayload::EvaluatedEffect(_) => ExpectedPayload::EvaluatedEffectOrStructural,
        CheckedStatementPayload::Iteration(_) => ExpectedPayload::Iteration,
        CheckedStatementPayload::ControlTransfer(_) => ExpectedPayload::ControlTransfer,
        CheckedStatementPayload::Trigger(_) => ExpectedPayload::Trigger,
        CheckedStatementPayload::UnsafeAudit(_) => ExpectedPayload::UnsafeAudit,
        CheckedStatementPayload::Select(_) => ExpectedPayload::Select,
        CheckedStatementPayload::SourceLocale(_) => ExpectedPayload::SourceLocale,
        CheckedStatementPayload::Scope(_) => ExpectedPayload::Scope,
        CheckedStatementPayload::Include(_) => ExpectedPayload::Include,
        CheckedStatementPayload::Suspension(_) => ExpectedPayload::Suspension,
        CheckedStatementPayload::Yield => ExpectedPayload::Yield,
    }
}

fn payload_matches(expected: ExpectedPayload, actual: ExpectedPayload) -> bool {
    expected == actual
        || matches!(
            (expected, actual),
            (
                ExpectedPayload::EvaluatedEffectOrStructural,
                ExpectedPayload::Structural | ExpectedPayload::EvaluatedEffectOrStructural
            )
        )
}

fn root_module<'a>(fixture: &'a Fixture) -> &'a HirModule {
    fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .next()
        .expect("root module")
        .1
}

fn statement_owner_for_tag(fixture: &Fixture, tag: u16) -> arcweft_lang_hir::identity::StmtId {
    root_module(fixture)
        .statements()
        .find_map(|(owner, statement)| {
            (statement.kind().semantic_transcript_tag() == tag).then_some(owner)
        })
        .unwrap_or_else(|| panic!("missing HIR statement row for tag {tag:#06x}"))
}

fn analyze_with_statement_mutation(
    fixture: &Fixture,
    owner: arcweft_lang_hir::identity::StmtId,
    replacement: PreparedStatementPayload,
) -> Result<FinalSemanticAnalysis, FinalSemanticAnalysisError> {
    let cancellation = AtomicBool::new(false);
    super::super::analyzer::analyze_final_project_with_statement_mutation_for_test(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
        owner,
        replacement,
    )
}

#[derive(Clone, Copy)]
struct SourceRow {
    matrix: MatrixRow,
    source: &'static str,
}

const CALL_FREE_ROWS: &[SourceRow] = &[
    SourceRow {
        matrix: MATRIX[0],
        source: "flow row { assert.check(true) }\n",
    },
    SourceRow {
        matrix: MATRIX[1],
        source: "flow row { let value = true }\n",
    },
    SourceRow {
        matrix: MATRIX[3],
        source: "flow main() -> String { let value = true else { return \"missing\" } return \"done\" }\n",
    },
    SourceRow {
        matrix: MATRIX[4],
        source: "flow row() -> String { return \"done\" }\n",
    },
    SourceRow {
        matrix: MATRIX[6],
        source: "flow row { goto @flow.done }\nflow done {}\n",
    },
    SourceRow {
        matrix: MATRIX[7],
        source: "flow row { defer () }\n",
    },
    SourceRow {
        matrix: MATRIX[8],
        source: "fn row() -> Stream<Unit, Unit> { yield () }\n",
    },
    SourceRow {
        matrix: MATRIX[9],
        source: "flow row { signal true <- true }\n",
    },
    SourceRow {
        matrix: MATRIX[10],
        source: "flow row effects { state.write('flow) } { 'flow.flags.seen <- true }\n",
    },
    SourceRow {
        matrix: MATRIX[11],
        source: "flow row { wait(1s) }\n",
    },
    SourceRow {
        matrix: MATRIX[13],
        source: "flow row { unsafe lifetime @unsafe.row { /// SAFETY: test audit\n } }\n",
    },
    SourceRow {
        matrix: MATRIX[15],
        source: "flow row { if true {} }\n",
    },
    SourceRow {
        matrix: MATRIX[16],
        source: "flow row { if let value = true {} }\n",
    },
    SourceRow {
        matrix: MATRIX[17],
        source: "flow row { match true { _ => {} } }\n",
    },
    SourceRow {
        matrix: MATRIX[18],
        source: "flow row { while true {} }\n",
    },
    SourceRow {
        matrix: MATRIX[19],
        source: "flow row { while let value = true {} }\n",
    },
    SourceRow {
        matrix: MATRIX[20],
        source: "flow row { for value in [true, false] {} }\n",
    },
    SourceRow {
        matrix: MATRIX[21],
        source: "flow row { close () }\n",
    },
    SourceRow {
        matrix: MATRIX[23],
        source: "flow row { source locale en-US {} }\n",
    },
    SourceRow {
        matrix: MATRIX[24],
        source: "flow row { scope local {} }\n",
    },
    SourceRow {
        matrix: MATRIX[26],
        source: "flow row { loop { break } }\n",
    },
    SourceRow {
        matrix: MATRIX[27],
        source: "flow row { loop { continue } }\n",
    },
    SourceRow {
        matrix: MATRIX[28],
        source: "flow row {\n    thread { if true {} }\n    return ()\n}\n",
    },
];

const ANALYZER_ROWS: &[SourceRow] = &[
    SourceRow {
        matrix: MATRIX[5],
        source: concat!(
            "pub character akane {}\n",
            "flow line() -> String {\n",
            "    let (_, cue) = akane(voice=auto)[聞いて。[p]]\n",
            "    with:\n",
            "        let actor = akane.stage.acquire(scope=line)\n",
            "        let cue = at(0.42s):\n",
            "            actor.look(.normal, crossfade=120ms)\n",
            "        let voice = line.voice_handle()\n",
            "        out (voice, cue)\n",
            "    return \"done\"\n",
            "}\n",
        ),
    },
    SourceRow {
        matrix: MATRIX[14],
        source: "flow main { choice @.first { @.next \"Next\" -> @flow.done } }\nflow done() -> String { return \"done\" }\n",
    },
    SourceRow {
        matrix: MATRIX[29],
        source: "proof row() { helper(); () }\nproof helper() {}\n",
    },
    SourceRow {
        matrix: MATRIX[12],
        source: "flow row { on true => defer () }\n",
    },
    SourceRow {
        matrix: MATRIX[22],
        source: concat!(
            "flow row() {\n",
            "    select {\n",
            "        value = true => {}\n",
            "    }\n",
            "}\n",
        ),
    },
    SourceRow {
        matrix: MATRIX[25],
        source: "flow row() { include @flow.shared }\nflow shared() {}\n",
    },
];

const ASSIGNMENT_SOURCE: &str = concat!(
    "struct Point { x: i64, active: bool }\n",
    "fn update(point: Point) -> bool {\n",
    "    point.active = true\n",
    "    point.active\n",
    "}\n",
);

#[test]
fn checked_statement_producer_matrix_p24_publishes_analyzer_rows() {
    for row in ANALYZER_ROWS {
        let fixture = if matches!(row.matrix.name, "Out") {
            super::character_nominal_fixture(row.source)
        } else {
            fixture(row.source, None)
        };
        let report = super::analyze(&fixture)
            .unwrap_or_else(|error| panic!("{} analysis failed: {error:?}", row.matrix.name));
        let owner = statement_owner_for_tag(&fixture, row.matrix.tag);
        let hir = root_module(&fixture)
            .resolve_stmt(owner)
            .expect("matrix HIR statement");
        assert_eq!(
            expected_payload_for_kind(hir.kind()),
            row.matrix.payload,
            "wrong HIR family for {}",
            row.matrix.name
        );
        let statement = report
            .statement(owner)
            .unwrap_or_else(|| panic!("missing checked statement for {}", row.matrix.name));
        let actual = payload_family(statement.payload());
        assert!(
            payload_matches(row.matrix.payload, actual),
            "wrong checked payload family for {}: expected {:?}, got {:?}",
            row.matrix.name,
            row.matrix.payload,
            actual
        );
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn checked_statement_producer_matrix_p24_publishes_exact_rows() {
    for row in CALL_FREE_ROWS {
        let fixture = fixture(row.source, None);
        let report = super::analyze(&fixture)
            .unwrap_or_else(|error| panic!("{} analysis failed: {error:?}", row.matrix.name));
        let owner = statement_owner_for_tag(&fixture, row.matrix.tag);
        let hir = root_module(&fixture)
            .resolve_stmt(owner)
            .expect("matrix HIR statement");
        assert_eq!(
            expected_payload_for_kind(hir.kind()),
            row.matrix.payload,
            "wrong HIR family for {}",
            row.matrix.name
        );
        let statement = report
            .statement(owner)
            .unwrap_or_else(|| panic!("missing checked statement for {}", row.matrix.name));
        let actual = payload_family(statement.payload());
        assert!(
            payload_matches(row.matrix.payload, actual),
            "wrong checked payload family for {}: expected {:?}, got {:?}",
            row.matrix.name,
            row.matrix.payload,
            actual
        );
    }
}

#[test]
fn p28_wait_producer_requires_a_duration_operand() {
    let valid = fixture("flow row { wait(1s) }\n", None);
    let report = super::analyze(&valid).expect("duration wait analysis");
    let owner = statement_owner_for_tag(&valid, MATRIX[11].tag);
    assert!(matches!(
        report.statement(owner).expect("checked wait statement").payload(),
        CheckedStatementPayload::Suspension(suspension)
            if matches!(suspension.as_ref(), CheckedSuspensionStatement::Wait { .. })
    ));

    let wrong_type = fixture("flow row { wait(true) }\n", None);
    assert!(matches!(
        super::analyze(&wrong_type),
        Err(FinalSemanticAnalysisError::StatementOperandTypeMismatch {
            expected,
            actual,
            ..
        }) if *expected == crate::types::TypeKind::Duration
            && *actual == crate::types::TypeKind::Bool
    ));

    let mark_operand = fixture("flow row { wait(mark(@.checkpoint)) }\n", None);
    assert!(
        super::analyze(&mark_operand).is_err(),
        "unresolved mark operand must not publish a wait report"
    );
}

#[test]
fn wait_duration_context_keeps_fractional_and_computed_operands() {
    for source in [
        "flow row { wait(0s) }\n",
        "flow row { wait(0.1s) }\n",
        "flow row { wait(0.35s) }\n",
        "flow row(delay: Duration) { wait(delay) }\n",
        "fn delay() -> Duration { 0.1s }\nflow row { wait(delay()) }\n",
    ] {
        let world = fixture(source, None);
        let report = super::analyze(&world).expect("the Wait owner provides Duration context");
        let owner = statement_owner_for_tag(&world, MATRIX[11].tag);
        let HirStmtKind::Wait { target } = root_module(&world).resolve_stmt(owner).unwrap().kind()
        else {
            panic!("Wait fixture")
        };
        let CheckedStatementPayload::Suspension(suspension) =
            report.statement(owner).unwrap().payload()
        else {
            panic!("accepted suspension")
        };
        assert_eq!(
            suspension.as_ref(),
            &CheckedSuspensionStatement::Wait { target: *target }
        );
        assert_eq!(
            report
                .expression(*target)
                .and_then(|fact| fact.value_type()),
            Some(&crate::types::TypeKind::Duration)
        );
    }
}

#[test]
fn deferred_bodies_publish_wait_operands_and_unit_results() {
    for source in [
        "flow row { defer { wait(0.1s) } }\n",
        "fn row() { defer { wait(0.1s) } }\n",
        "flow row { defer { if true { wait(0.1s) } } }\n",
        "fn row() {\n    defer on completed:\n        wait(0.1s)\n}\n",
        "flow row { scope region { defer { log.info(\"enter\"); wait(0.1s); log.info(\"done\") } } }\n",
        "flow row { defer { defer { wait(0.1s) }; log.info(\"outer\") } }\n",
    ] {
        let world = fixture(source, None);
        let module = root_module(&world);
        let report = super::analyze(&world).unwrap_or_else(|error| {
            if let FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner } = &error {
                panic!(
                    "{error:?}: {:?}",
                    module.resolve_expr(*owner).unwrap().kind()
                );
            }
            panic!("{error:?}");
        });
        for (_, statement) in module.statements() {
            let (expression, expected) = match statement.kind() {
                HirStmtKind::Wait { target } => (*target, crate::types::TypeKind::Duration),
                HirStmtKind::Defer { expression, .. } => {
                    (*expression, crate::types::TypeKind::Unit)
                }
                _ => continue,
            };
            assert_eq!(
                report
                    .expression(expression)
                    .and_then(|fact| fact.value_type()),
                Some(&expected)
            );
        }
    }
}

#[test]
fn wait_publication_rejects_another_statements_duration_operand() {
    let world = fixture("flow row {\n    wait(1s)\n    wait(2s)\n}\n", None);
    let waits = root_module(&world)
        .statements()
        .filter_map(|(owner, statement)| match statement.kind() {
            HirStmtKind::Wait { target } => Some((owner, *target)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(waits.len(), 2);
    let result = analyze_with_statement_mutation(
        &world,
        waits[0].0,
        PreparedStatementPayload::Suspension(Box::new(CheckedSuspensionStatement::Wait {
            target: waits[1].1,
        })),
    );
    assert!(matches!(
        result,
        Err(FinalSemanticAnalysisError::WrongPayloadFamily)
    ));
}

#[test]
fn checked_statement_producer_matrix_p24_rejects_error_family() {
    let fixture = fixture("fn bad() { ??? }\n", None);
    assert!(
        fixture.project.analysis_view().is_err(),
        "Error HIR family must never reach checked publication"
    );
}

fn wrong_prepared_payload(expected: ExpectedPayload) -> PreparedStatementPayload {
    match expected {
        ExpectedPayload::Assertion
        | ExpectedPayload::Iteration
        | ExpectedPayload::Suspension
        | ExpectedPayload::Yield => PreparedStatementPayload::HirOwned,
        ExpectedPayload::Structural
        | ExpectedPayload::Defer
        | ExpectedPayload::ControlTransfer
        | ExpectedPayload::UnsafeAudit
        | ExpectedPayload::SourceLocale
        | ExpectedPayload::Scope
        | ExpectedPayload::EvaluatedEffectOrStructural => PreparedStatementPayload::Assertion(
            crate::final_analysis::CheckedAssertionDisposition::PendingProof,
        ),
        ExpectedPayload::Assignment | ExpectedPayload::RegistryWrite | ExpectedPayload::Reject => {
            PreparedStatementPayload::HirOwned
        }
        ExpectedPayload::Trigger | ExpectedPayload::Select | ExpectedPayload::Include => {
            PreparedStatementPayload::Assertion(
                crate::final_analysis::CheckedAssertionDisposition::PendingProof,
            )
        }
    }
}

#[test]
fn checked_statement_producer_matrix_n16_rejects_one_explicit_payload_mutation_per_row() {
    for row in CALL_FREE_ROWS {
        let fixture = fixture(row.source, None);
        let owner = statement_owner_for_tag(&fixture, row.matrix.tag);
        let result = analyze_with_statement_mutation(
            &fixture,
            owner,
            wrong_prepared_payload(row.matrix.payload),
        );
        assert!(
            result.is_err(),
            "payload mutation for {} must be rejected",
            row.matrix.name
        );
    }
    for row in ANALYZER_ROWS {
        let fixture = if matches!(row.matrix.name, "Out") {
            super::character_nominal_fixture(row.source)
        } else {
            fixture(row.source, None)
        };
        let owner = statement_owner_for_tag(&fixture, row.matrix.tag);
        let result = analyze_with_statement_mutation(
            &fixture,
            owner,
            wrong_prepared_payload(row.matrix.payload),
        );
        assert!(
            result.is_err(),
            "payload mutation for {} must be rejected",
            row.matrix.name
        );
    }
}

#[test]
fn checked_statement_producer_assignment_row_n16_rejects_hir_owned_mutation() {
    let fixture = fixture(ASSIGNMENT_SOURCE, None);
    let report = super::analyze(&fixture).expect("typed assignment producer");
    let module = root_module(&fixture);
    let (owner, target, value) = module
        .statements()
        .find_map(|(owner, statement)| {
            let HirStmtKind::Assign { target, value } = statement.kind() else {
                return None;
            };
            Some((owner, *target, *value))
        })
        .expect("assignment HIR row");
    let CheckedStatementPayload::Assignment(assignment) = report
        .statement(owner)
        .expect("checked assignment statement")
        .payload()
    else {
        panic!("checked assignment payload")
    };
    assert!(
        analyze_with_statement_mutation(&fixture, owner, PreparedStatementPayload::HirOwned)
            .is_err(),
        "Assignment must reject a HIR-owned payload mutation"
    );
    let unrelated_value = report
        .expressions()
        .find_map(|(expression, fact)| {
            (expression != target
                && expression != value
                && fact.value_type() == Some(assignment.value_type()))
            .then_some(expression)
        })
        .expect("independent value of the assignment's type");
    assert!(matches!(
        analyze_with_statement_mutation(
            &fixture,
            owner,
            PreparedStatementPayload::Assignment(PreparedAssignmentStatement::new(
                target,
                unrelated_value,
                assignment.place().local(),
            )),
        ),
        Err(FinalSemanticAnalysisError::WrongPayloadFamily)
    ));
}

#[test]
fn registry_write_keeps_non_value_address_exact_value_and_intrinsic_effect() {
    let world = fixture(
        "flow registry effects { state.write('flow) } { 'flow.flags.seen <- true }",
        None,
    );
    let report = super::analyze(&world).expect("accepted registry write");
    let module = root_module(&world);
    let (owner, target, value) = module
        .statements()
        .find_map(|(owner, statement)| {
            let HirStmtKind::LifetimeSet { target, value } = statement.kind() else {
                return None;
            };
            Some((owner, *target, *value))
        })
        .expect("registry statement");
    let statement = report.statement(owner).expect("checked write");
    let CheckedStatementPayload::RegistryWrite(write) = statement.payload() else {
        panic!("typed registry payload")
    };
    assert_eq!(write.address().statement(), owner);
    assert_eq!(write.address().target(), target);
    assert_eq!(write.value(), value);
    assert_eq!(write.value_type(), &crate::types::TypeKind::Bool);
    assert_eq!(
        write.address().effect().as_str(),
        "state.write('flow.flags.seen)"
    );
    assert_eq!(
        statement.effects().to_labels(),
        ["state.write('flow.flags.seen)"]
    );
    let address = report.expression(target).expect("checked metadata");
    assert_eq!(address.value_type(), None);
    assert!(
        matches!(address.result(), crate::final_analysis::CheckedExpressionResult::NonValue(crate::final_analysis::CheckedNonValueExpressionResult::RegistryAddress(statement)) if *statement == owner)
    );
    assert!(matches!(
        address.execution_plan(),
        Some(
            crate::final_analysis::CheckedExpressionExecutionPlan::Structural {
                value: crate::final_analysis::CheckedRuntimeValueDisposition::Omit,
                reason: crate::final_analysis::CheckedStructuralExecutionReason::RegistryAddress,
                ..
            }
        )
    ));
    assert!(address.effects().is_empty());
    assert_eq!(
        report
            .expression(value)
            .and_then(crate::final_analysis::CheckedExpression::value_type),
        Some(&crate::types::TypeKind::Bool)
    );
    assert!(
        analyze_with_statement_mutation(&world, owner, PreparedStatementPayload::HirOwned).is_err(),
        "registry write cannot be republished as structural"
    );
}

#[test]
fn registry_write_rejects_value_and_optional_targets_before_publication() {
    for target in ["()", "true", "'flow.flags.seen?"] {
        let world = fixture(
            &format!("flow registry effects {{ state.write('flow) }} {{ {target} <- true }}"),
            None,
        );
        assert!(
            matches!(
                super::analyze(&world),
                Err(FinalSemanticAnalysisError::RegistryWriteTarget { .. })
            ),
            "{target}"
        );
    }
}

#[test]
fn optional_registry_reads_require_a_reached_scope() {
    use arcweft_id::LifetimeScopeKind;

    for (source, expected) in [
        (
            "flow main() { let value: Option<bool> = 'line.flag? }",
            LifetimeScopeKind::Line,
        ),
        (
            "fn lookup() -> Option<bool> { let value: Option<bool> = 'flow.flag?; value }",
            LifetimeScopeKind::Flow,
        ),
        (
            "flow main(need: Need<i64>) {
                thread {
                    let _ = await need with {
                        pending _ => { let value: Option<bool> = 'flow.flag?; }
                    }
                }
            }",
            LifetimeScopeKind::Flow,
        ),
    ] {
        let world = fixture(source, None);
        let result = super::analyze(&world);
        assert!(
            matches!(&result, Err(FinalSemanticAnalysisError::RegistryReadScope { scope, .. }) if scope == &expected),
            "{result:?}",
        );
    }
}

#[test]
fn a_pending_observer_read_must_be_valid_on_its_next_invocation() {
    let world = fixture(
        "flow main(need: Need<i64>) {
            'flow.count <- 0i64
            let _ = await need with {
                pending _ => {
                    let count: i64 = 'flow.count
                    'flow.count <- true
                }
            }
        }",
        None,
    );
    let result = super::analyze(&world);
    assert!(
        matches!(
            result,
            Err(FinalSemanticAnalysisError::LocalUse(
                crate::final_analysis::CheckedLocalUseError::RegistryRegistrationUnavailable { .. }
            ))
        ),
        "{result:?}",
    );
}

#[test]
fn required_registry_reads_reject_missing_paths_and_mismatched_registrations() {
    for prefix in [
        "",
        "if false { 'flow.flag <- true }",
        "if flag { 'flow.flag <- true }",
        "while flag { 'flow.flag <- true; break }",
        "'flow.flag <- 1i64",
        "if flag { 'flow.flag <- true } else { 'flow.flag <- 1i64 }",
    ] {
        let world = fixture(
            &format!(
                "flow main(flag: bool) effects {{ state.write('flow) }} {{
                    {prefix}
                    let value: bool = 'flow.flag
                }}"
            ),
            None,
        );
        let result = super::analyze(&world);
        assert!(
            matches!(
                result,
                Err(FinalSemanticAnalysisError::LocalUse(
                    crate::final_analysis::CheckedLocalUseError::RegistryRegistrationUnavailable { .. }
                ))
            ),
            "{prefix:?} => {result:?}",
        );
    }
}

#[test]
fn required_registry_reads_ignore_paths_that_return_before_the_read() {
    let world = fixture(
        "flow main(flag: bool) -> bool effects { state.write('flow) } {
            if flag { 'flow.flag <- true } else { return false }
            let value: bool = 'flow.flag
            return value
        }",
        None,
    );
    super::analyze(&world).expect("the unregistered branch leaves the Flow");
}

#[test]
fn registry_reads_require_registration_on_every_normal_function_return() {
    for early_exit in [
        "if flag { let early: Result<Unit, String> = .Ok(()); return early }",
        "let _ = try input",
    ] {
        let world = fixture(
            &format!(
                "fn missing() -> Result<bool, String> {{ .Err(\"missing\") }}
                fn remember(flag: bool, input: Result<bool, String>) -> Result<Unit, String>
                    effects {{ state.write('flow.flag) }}
                {{
                    {early_exit}
                    'flow.flag <- true
                    return .Ok(())
                }}
                flow main() -> bool effects {{ state.write('flow) }} {{
                    let _ = remember(true, missing())
                    return 'flow.flag
                }}"
            ),
            None,
        );
        let result = super::analyze(&world);
        assert!(
            matches!(
                result,
                Err(FinalSemanticAnalysisError::LocalUse(
                    crate::final_analysis::CheckedLocalUseError::RegistryRegistrationUnavailable { .. }
                ))
            ),
            "{early_exit}: {result:?}"
        );
    }
}

#[test]
fn inferred_registry_read_still_requires_reaching_registration() {
    let world = fixture(
        "flow main(flag: bool) effects { state.write('flow) } {
            if flag { 'flow.flag <- true }
            let value = 'flow.flag
        }",
        None,
    );
    let result = super::analyze(&world);
    assert!(
        matches!(
            result,
            Err(FinalSemanticAnalysisError::LocalUse(
                crate::final_analysis::CheckedLocalUseError::RegistryRegistrationUnavailable { .. }
            ))
        ),
        "{result:?}",
    );
}

#[test]
fn inferred_registry_reads_keep_a_differently_typed_reaching_branch() {
    for read in ["'flow.flag", "'flow.flag?"] {
        let world = fixture(
            &format!(
                "flow main(flag: bool) effects {{ state.write('flow) }} {{
                    'flow.flag <- 1i64
                    'flow.flag <- true
                    if flag {{ 'flow.flag <- 2i64 }}
                    let observed = {read}
                }}"
            ),
            None,
        );
        let result = super::analyze(&world);
        assert!(
            matches!(
                result,
                Err(FinalSemanticAnalysisError::ExpressionTypeUnavailable { .. })
            ),
            "{read}: {result:?}"
        );
    }
}

#[test]
fn inferred_registry_read_excludes_same_key_from_another_flow() {
    let world = fixture(
        "flow first effects { state.write('flow) } { 'flow.flag <- 1i64 }
         flow second() -> bool effects { state.write('flow) } {
             let flag = true
             if flag {
                 'flow.flag <- flag
                 let value = 'flow.flag
                 return value
             } else { return false }
         }",
        None,
    );
    super::analyze(&world).expect("the second Flow's write determines the type");
}

#[test]
fn inferred_optional_registry_read_requires_item_type_after_a_write_effect() {
    let world = fixture(
        "fn replace_flag(flag: bool) -> Unit effects { state.write('flow.flag) } {
             if flag { 'flow.flag <- 1i64 }
             return ()
         }
         flow main(flag: bool) -> Unit effects { state.write('flow) } {
             'flow.flag <- true;
             replace_flag(flag);
             let value = 'flow.flag?
         }",
        None,
    );
    let result = super::analyze(&world);
    assert!(
        matches!(
            result,
            Err(FinalSemanticAnalysisError::LocalUse(
                crate::final_analysis::CheckedLocalUseError::RegistryItemTypeUnavailable { .. }
            ))
        ),
        "{result:?}",
    );
}

#[test]
fn registry_write_retains_a_core_facing_static_key_with_unicode_components() {
    let world = fixture(
        "flow registry effects { state.write('flow) } { 'flow.旗.既読 <- true }",
        None,
    );
    let report = super::analyze(&world).expect("Unicode registry identifiers");
    let write = report
        .statements()
        .find_map(|(_, statement)| match statement.payload() {
            CheckedStatementPayload::RegistryWrite(write) => Some(write),
            _ => None,
        })
        .expect("checked registry write");
    let project = world.project.analysis_view().unwrap();
    let module = project
        .module(&arcweft_lang_syntax::ast::module_path::CanonicalModulePath::crate_root())
        .unwrap();
    let target = module.resolve_expr(write.address().target()).unwrap();
    let arcweft_lang_hir::expr::HirExprKind::LifetimePath(path) = target.kind() else {
        panic!("source registry target")
    };
    let path = path.as_resolved().unwrap();
    assert!(std::ptr::eq(write.address().key(), path.key().as_ref()));
    assert_eq!(
        write.address().key().scope(),
        &arcweft_id::LifetimeScopeKind::Flow
    );
    assert_eq!(
        write
            .address()
            .key()
            .segments()
            .iter()
            .map(arcweft_id::DeclarationName::as_str)
            .collect::<Vec<_>>(),
        ["旗", "既読"]
    );
    assert_eq!(
        write.address().effect(),
        &arcweft_id::EffectId::parse("state.write('flow.旗.既読)").unwrap()
    );
}
