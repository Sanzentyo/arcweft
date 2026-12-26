use arcweft_source::SourceRange;
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};

use super::document::parse_document;
use crate::grammar::build::UnattachedGrammarEntry;
use crate::grammar::event::PendingSyntaxDiagnostic;
use crate::grammar::kinds::SyntaxKind;

fn document(text: &str) -> SourceDocument {
    SourceDocument::try_new(
        SourceDocumentId::try_new("arcw:/test-bench-shadow").unwrap(),
        SourceName::path("test-bench-shadow.arcw"),
        text,
    )
    .unwrap()
}

fn kind_count(entries: &[UnattachedGrammarEntry], kind: SyntaxKind) -> usize {
    entries.iter().filter(|entry| entry.kind() == kind).count()
}

#[test]
fn bench_assert_sections_retain_expectation_calls_as_named_plan_blocks() {
    let source = "bench @bench.checked {\n    measure { goto @flow.main }\n    assert { expect.log(.info, contains=\"ready\") }\n    assert { expect.signal(@signal.ready, true) }\n}\n";
    let built = parse_document(&document(source), crate::parser::ParseOptions::default()).unwrap();
    assert!(built.diagnostics().is_empty(), "{:?}", built.diagnostics());
    assert_eq!(
        kind_count(built.index().entries(), SyntaxKind::NamedBlockExpression),
        3
    );
    assert_eq!(
        kind_count(built.index().entries(), SyntaxKind::CallExpression),
        2
    );
    assert_eq!(built.green().to_string(), source);
}

#[test]
fn malformed_measurement_count_preserves_its_exact_span_and_later_statement() {
    let source = "bench @bench.checked {\n    measure iterations = 0 { goto @flow.main }\n    report {}\n}\n";
    let built = parse_document(&document(source), crate::parser::ParseOptions::default()).unwrap();
    let [diagnostic] = built.diagnostics() else {
        panic!("{:?}", built.diagnostics());
    };
    assert_eq!(diagnostic.code(), "syntax.bench.invalid_iterations");
    assert_eq!(&source[diagnostic.range().as_range()], "iterations = 0");
    assert_eq!(
        kind_count(built.index().entries(), SyntaxKind::NamedBlockExpression),
        2
    );
    assert_eq!(
        kind_count(built.index().entries(), SyntaxKind::GotoStatement),
        1
    );
    assert_eq!(built.green().to_string(), source);
}

#[test]
fn test_and_bench_plans_are_structured_and_lossless() {
    let source = r#"/// Headless route check.
#[generated]
test @test.opening scenario {
    goto @flow.opening
    expect.signal(@signal.current_flow, @flow.opening)
}

bench @bench.score {
    setup { let input = fixture("score.json") }
    measure { pure(score) }
    assert(metric.allocations <= 2)
}
"#;
    let built = parse_document(&document(source), crate::parser::ParseOptions::default()).unwrap();
    let entries = built.index().entries();

    for expected in [
        SyntaxKind::TestItem,
        SyntaxKind::BenchItem,
        SyntaxKind::DocBlock,
        SyntaxKind::OuterAttribute,
        SyntaxKind::NameReference,
        SyntaxKind::EntityReferenceExpression,
        SyntaxKind::Block,
        SyntaxKind::OpenBraceNode,
        SyntaxKind::CloseBraceNode,
        SyntaxKind::GotoStatement,
        SyntaxKind::ExpressionStatement,
        SyntaxKind::CallExpression,
        SyntaxKind::NamedBlockExpression,
    ] {
        assert!(
            entries.iter().any(|entry| entry.kind() == expected),
            "missing {expected:?}: kinds={:?}, diagnostics={:?}",
            entries
                .iter()
                .map(UnattachedGrammarEntry::kind)
                .collect::<Vec<_>>(),
            built.diagnostics(),
        );
    }
    assert_eq!(kind_count(entries, SyntaxKind::Block), 4);
    // The nested `setup` expression block owns its ordinary omitted tail; the
    // two outer plan blocks do not reinterpret their last row as a tail.
    assert_eq!(kind_count(entries, SyntaxKind::OmittedBlockTail), 1);
    assert!(built.diagnostics().is_empty(), "{:?}", built.diagnostics());
    assert_eq!(built.green().to_string(), source);
}

#[test]
fn missing_plan_header_parts_and_bodies_recover_before_following_proofs() {
    let source = concat!(
        "test scenario {}\n",
        "test @test.no_kind {}\n",
        "test @test.no_body scenario\n",
        "bench {}\n",
        "bench @bench.no_body\n",
        "proof next() = ()\n",
    );
    let built = parse_document(&document(source), crate::parser::ParseOptions::default()).unwrap();
    let entries = built.index().entries();
    assert_eq!(kind_count(entries, SyntaxKind::TestItem), 3);
    assert_eq!(kind_count(entries, SyntaxKind::BenchItem), 2);
    assert_eq!(kind_count(entries, SyntaxKind::MissingExpression), 2);
    assert_eq!(kind_count(entries, SyntaxKind::MissingName), 1);
    assert_eq!(kind_count(entries, SyntaxKind::MissingBody), 2);
    assert_eq!(kind_count(entries, SyntaxKind::ProofItem), 1);
    let after = |prefix: &str| {
        let at = source.find(prefix).unwrap() + prefix.len();
        SourceRange::new(at, at)
    };
    let before = |text: &str| {
        let at = source.find(text).unwrap();
        SourceRange::new(at, at)
    };
    let diagnostics = built
        .diagnostics()
        .iter()
        .map(|issue| (issue.code(), issue.range()))
        .collect::<Vec<_>>();
    assert_eq!(
        diagnostics,
        [
            ("syntax.test.missing_id", after("test ")),
            ("syntax.test.missing_kind", after("test @test.no_kind ")),
            ("syntax.test.missing_body", before("bench {}")),
            ("syntax.bench.missing_id", after("bench ")),
            ("syntax.bench.missing_body", before("proof next")),
        ]
    );
    assert_eq!(built.green().to_string(), source);
}

#[test]
fn unclosed_plan_body_synchronizes_before_the_next_declaration() {
    let source = concat!(
        "test @test.broken scenario {\n",
        "    expect.signal(@signal.ready, true)\n",
        "proof after_test() = ()\n",
        "bench @bench.broken {\n",
        "    measure { pure(score) }\n",
        "proof after_bench() = ()\n",
    );
    let built = parse_document(&document(source), crate::parser::ParseOptions::default()).unwrap();
    let entries = built.index().entries();

    assert_eq!(kind_count(entries, SyntaxKind::TestItem), 1);
    assert_eq!(kind_count(entries, SyntaxKind::BenchItem), 1);
    assert_eq!(kind_count(entries, SyntaxKind::ProofItem), 2);
    assert_eq!(kind_count(entries, SyntaxKind::CloseBraceNode), 3);
    assert_eq!(
        built.missing_tokens().len(),
        2,
        "{:?}",
        built.missing_tokens()
    );
    assert_eq!(
        built
            .missing_tokens()
            .iter()
            .map(crate::grammar::build::MissingTokenSite::at)
            .collect::<Vec<_>>(),
        [68, 142]
    );
    assert_eq!(
        built
            .diagnostics()
            .iter()
            .map(PendingSyntaxDiagnostic::code)
            .collect::<Vec<_>>(),
        ["syntax.test.missing_body", "syntax.bench.missing_body"]
    );
    assert_eq!(built.green().to_string(), source);
}

#[test]
fn unexpected_plan_header_tokens_are_recovered_without_hiding_the_body() {
    let source = concat!(
        "test @test.extra scenario unexpected { expect.no_failures() }\n",
        "bench @bench.extra 1234567890 { report { cpu_time } }\n",
        "proof next() = ()\n",
    );
    let built = parse_document(&document(source), crate::parser::ParseOptions::default()).unwrap();
    let entries = built.index().entries();

    assert_eq!(kind_count(entries, SyntaxKind::TestItem), 1);
    assert_eq!(kind_count(entries, SyntaxKind::BenchItem), 1);
    assert_eq!(kind_count(entries, SyntaxKind::ErrorNode), 2);
    assert_eq!(kind_count(entries, SyntaxKind::Block), 3);
    assert_eq!(kind_count(entries, SyntaxKind::ProofItem), 1);
    assert_eq!(
        built
            .diagnostics()
            .iter()
            .map(PendingSyntaxDiagnostic::code)
            .collect::<Vec<_>>(),
        [
            "syntax.item.unexpected_token",
            "syntax.item.unexpected_token"
        ]
    );
    assert_eq!(
        built
            .diagnostics()
            .iter()
            .map(PendingSyntaxDiagnostic::range)
            .collect::<Vec<_>>(),
        [SourceRange::new(26, 36), SourceRange::new(81, 91)]
    );
    assert_eq!(built.green().to_string(), source);
}
