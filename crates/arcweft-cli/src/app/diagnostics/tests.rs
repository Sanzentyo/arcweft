use arcweft_agent_repl::{AgentDiagnosticProjector, AgentSyntaxDiagnosticProjection};
use arcweft_lang_syntax::{
    incremental::{ParsedSource, SyntaxDatabase, SyntaxDiagnostic},
    parser::ParseOptions,
};
use arcweft_source::{
    Diagnostic, DiagnosticSeverity, SourceDocument, SourceDocumentId, SourceName, SourceRange,
    SourceSpanValidationError, identity::SourceSnapshotId,
};
use serde_json::json;
use std::sync::Arc;

use super::{DiagnosticSource, diagnostic_groups};

const PERCENT: &str = "fn value() -> i32 { /* 前 */ 10%3 }";
const CORRECTED: &str = "fn value() -> i32 { /* 前 */ 10 % 3 }";

fn parse(text: &str) -> ParsedSource {
    let document = Arc::new(
        SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-test://cli/diagnostics").unwrap(),
            SourceName::path("example.arcw"),
            text,
        )
        .unwrap(),
    );
    let mut syntax = SyntaxDatabase::try_new().unwrap();
    syntax
        .parse_initial(
            SourceSnapshotId::initial(document.display_name().clone()),
            document,
            ParseOptions::default(),
        )
        .unwrap()
}

fn by_code<'a>(parsed: &'a ParsedSource, code: &str) -> &'a SyntaxDiagnostic {
    let mut matching = parsed
        .diagnostics()
        .iter()
        .filter(|issue| issue.code() == code);
    let issue = matching
        .next()
        .unwrap_or_else(|| panic!("missing {code}: {:?}", parsed.diagnostics()));
    assert!(matching.next().is_none(), "duplicate {code}");
    issue
}

fn assert_recovery(
    document: &SourceDocument,
    syntax: &SyntaxDiagnostic,
    diagnostic: &Diagnostic,
) -> serde_json::Value {
    let shared = AgentDiagnosticProjector::new(document)
        .project(diagnostic)
        .unwrap()
        .json();
    let attached = AgentSyntaxDiagnosticProjection::source_local(syntax, document)
        .unwrap()
        .json();
    assert_eq!(attached["code"], syntax.code());
    assert_eq!(attached["range"], shared["range"]);
    assert_eq!(attached["recovery"], shared["recovery"]);
    assert_eq!(attached["range"]["coordinate_space"], "source_utf8_bytes");
    attached
}

#[test]
fn missing_alias_preserves_grammar_alternatives_without_inventing_an_edit() {
    let parsed = parse("pub view Card() {\n    export part タイトル heading\n    Panel()\n}\n");
    let syntax = by_code(&parsed, "view::export_part_missing_as");
    let diagnostic = syntax.diagnostic();
    let document = parsed.document();
    assert_eq!(diagnostic.severity(), DiagnosticSeverity::Error);
    assert_eq!(
        &document.text()[syntax.primary().range().as_range()],
        "heading"
    );
    let agent = assert_recovery(document, syntax, &diagnostic);
    assert_eq!(agent["expected"], json!(["as public_name"]));
    assert_eq!(agent["recovery"][0]["applicability"], "unspecified");
    assert_eq!(agent["recovery"][0]["edits"], json!([]));
    assert!(
        diagnostic
            .suggestions()
            .iter()
            .all(|item| item.edits().is_empty())
    );
}

#[test]
fn cli_and_agent_preserve_the_parser_edit_that_repairs_the_source() {
    let parsed = parse(PERCENT);
    let syntax = by_code(&parsed, "syntax.expression.percent_suffix");
    let diagnostic = syntax.diagnostic();
    let document = parsed.document();
    let [suggestion] = diagnostic.suggestions() else {
        panic!("one remainder suggestion")
    };
    let [edit] = suggestion.edits() else {
        panic!("one replacement")
    };
    assert_eq!(edit.span(), syntax.primary());
    let fixed = edit.apply(document).unwrap();
    assert_eq!(fixed, CORRECTED);
    assert!(parse(&fixed).diagnostics().is_empty());

    let agent = assert_recovery(document, syntax, &diagnostic);
    assert_eq!(agent["recovery"][0]["applicability"], "maybe_incorrect");
    assert_eq!(
        agent["recovery"][0]["edits"],
        json!([{
            "range": {"coordinate_space": "source_utf8_bytes", "start": edit.span().range().start(), "end": edit.span().range().end()},
            "replacement": " % ",
        }])
    );
    let source = DiagnosticSource::new(document);
    assert!(source.patch(edit).is_some());
}

#[test]
fn adapters_reject_stale_diagnostics_and_stale_edits_on_a_current_diagnostic() {
    let original = parse(PERCENT);
    let syntax = by_code(&original, "syntax.expression.percent_suffix");
    let stale = syntax.diagnostic();
    let fixed = parse(CORRECTED);
    let current = fixed.document();
    let start = CORRECTED.find('%').unwrap();
    let stale_edit = Diagnostic::new(DiagnosticSeverity::Error, "current")
        .with_span(current.span(SourceRange::new(start, start + 1)).unwrap())
        .with_suggestion(stale.suggestions()[0].clone());
    let source = DiagnosticSource::new(current);
    for (diagnostic, show_source) in [(&stale, false), (&stale_edit, true)] {
        assert!(matches!(
            AgentDiagnosticProjector::new(current).project(diagnostic),
            Err(SourceSpanValidationError::WrongRevision { expected, actual })
                if expected == current.identity().revision()
                    && actual == original.document().identity().revision()
        ));
        assert_eq!(
            super::snippet_for_span(&source, diagnostic.span().unwrap()).is_some(),
            show_source
        );
        let edit = &diagnostic.suggestions()[0].edits()[0];
        assert!(source.patch(edit).is_none());
    }
}

#[test]
fn terminal_groups_bind_labels_and_edits_to_their_revision_and_keep_commands() {
    use arcweft_source::{
        DiagnosticApplicability, DiagnosticCommand, DiagnosticCommandKind, DiagnosticLabel,
        DiagnosticSuggestion, SourceEdit,
    };
    let parsed = parse("flow opening {}");
    let document = parsed.document();
    let name = document.span(SourceRange::new(5, 12)).unwrap();
    let diagnostic = Diagnostic::new(DiagnosticSeverity::Hint, "rename")
        .with_label(DiagnosticLabel::primary(
            name.clone(),
            Some("name".to_owned()),
        ))
        .with_suggestion(
            DiagnosticSuggestion::new("replace", DiagnosticApplicability::MachineApplicable)
                .with_edit(SourceEdit::new(name, "next")),
        )
        .with_command(
            DiagnosticCommand::new(
                DiagnosticCommandKind::Inspect,
                "arcweft.verify.showObligation",
                "open",
            )
            .with_argument("obligation.0001"),
        );
    let source = DiagnosticSource::new(document);
    let stale = parse("flow changed {}");
    let different = DiagnosticSource::new(stale.document());
    let [label] = diagnostic.labels() else {
        panic!("one label")
    };
    assert!(super::snippet_for_label(&source, label).is_some());
    assert!(super::snippet_for_label(&different, label).is_none());
    let groups = diagnostic_groups(&diagnostic, &source);
    assert_eq!(
        groups.len(),
        1 + diagnostic.suggestions().len() + diagnostic.commands().len()
    );
    let edit = &diagnostic.suggestions()[0].edits()[0];
    assert!(source.patch(edit).is_some());
    assert!(different.patch(edit).is_none());
}
