//! Shared, revision-bound transport for rejected projects.

use super::ProjectCompileError;
use arcweft_source::Diagnostic;
use std::borrow::Cow;

/// Compiler rejection published before any executable project exists.
///
/// Diagnostics borrow the compiler's canonical source-backed rejection. The
/// optional obligation family comes from its original typed semantic error;
/// neither a verifier report nor an executable plan is fabricated.
#[derive(serde::Serialize)]
pub struct ProjectCompileFailureReport<'a> {
    version: u32,
    status: &'static str,
    stage: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rejected_obligation_kind: Option<arcweft_verify::ProofObligationKind>,
    diagnostics: Vec<ProjectCompileDiagnosticReport<'a>>,
}

impl<'a> ProjectCompileFailureReport<'a> {
    /// Project all diagnostics onto a single validated source mapping.
    /// The original failure stays available if even one span is outside it.
    pub fn try_map_spans<E>(
        mut self,
        mut map: impl FnMut(&arcweft_source::SourceSpan) -> Result<arcweft_source::SourceSpan, E>,
    ) -> Result<Self, E> {
        for row in &mut self.diagnostics {
            row.diagnostic = Cow::Owned(row.diagnostic.as_ref().clone().try_map_spans(&mut map)?);
        }
        Ok(self)
    }

    /// A verifier rejection after successful project analysis.
    pub fn from_verification(
        diagnostics: &'a [arcweft_source::Diagnostic],
        rejected_obligation_kind: Option<arcweft_verify::ProofObligationKind>,
    ) -> Self {
        Self {
            version: 1,
            status: "denied",
            stage: "verify",
            rejected_obligation_kind,
            diagnostics: diagnostics
                .iter()
                .map(|diagnostic| ProjectCompileDiagnosticReport {
                    module: None,
                    stage: "verify",
                    diagnostic: Cow::Borrowed(diagnostic),
                })
                .collect(),
        }
    }
}

impl<'a> From<&'a ProjectCompileError> for ProjectCompileFailureReport<'a> {
    fn from(error: &'a ProjectCompileError) -> Self {
        use arcweft_lang_sema::final_analysis::FinalSemanticAnalysisError;

        let rejected_obligation_kind = match error.semantic_error() {
            Some(
                FinalSemanticAnalysisError::EffectUpperBoundExceeded { .. }
                | FinalSemanticAnalysisError::TargetCapabilityUnavailable { .. }
                | FinalSemanticAnalysisError::TargetHostCallUnavailable { .. },
            ) => Some(arcweft_verify::ProofObligationKind::EffectCapability),
            Some(_) | None => None,
        };
        Self {
            version: 1,
            status: "denied",
            stage: error.stage().as_str(),
            rejected_obligation_kind,
            diagnostics: error
                .diagnostics()
                .iter()
                .map(|diagnostic| ProjectCompileDiagnosticReport {
                    module: diagnostic.module().map(ToString::to_string),
                    stage: diagnostic.stage().as_str(),
                    diagnostic: Cow::Borrowed(diagnostic.diagnostic()),
                })
                .collect(),
        }
    }
}

#[derive(serde::Serialize)]
struct ProjectCompileDiagnosticReport<'a> {
    module: Option<String>,
    stage: &'static str,
    diagnostic: Cow<'a, Diagnostic>,
}

#[cfg(test)]
mod tests {
    use arcweft_source::{
        Diagnostic, DiagnosticApplicability, DiagnosticCommand, DiagnosticCommandKind,
        DiagnosticLabel, DiagnosticSeverity, DiagnosticSuggestion, SourceDocument,
        SourceDocumentId, SourceEdit, SourceName, SourceRange,
    };

    #[test]
    fn edits_outside_a_cell_prevent_partial_rebasing() {
        let generated = SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-test://generated").unwrap(),
            SourceName::Memory,
            "λ+1",
        )
        .unwrap();
        let input = SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-test://input").unwrap(),
            SourceName::Memory,
            "1",
        )
        .unwrap();
        let inside = generated.span(SourceRange::new(3, 4)).unwrap();
        let outside = generated.span(SourceRange::new(0, 2)).unwrap();
        let issues = [Diagnostic::new(DiagnosticSeverity::Error, "generated edit")
            .with_span(inside.clone())
            .with_label(DiagnosticLabel::primary(inside.clone(), None))
            .with_suggestion(
                DiagnosticSuggestion::new("edit", DiagnosticApplicability::Unspecified)
                    .with_edit(SourceEdit::new(inside.clone(), "2"))
                    .with_edit(SourceEdit::new(outside.clone(), "3")),
            )];
        let report = || super::ProjectCompileFailureReport::from_verification(&issues, None);

        let failed = report().try_map_spans(|span| {
            if span != &inside {
                return Err(span.clone());
            }

            Ok(input.span(SourceRange::new(0, 1)).unwrap())
        });
        assert!(matches!(failed, Err(span) if span == outside));
        let mapped = report()
            .try_map_spans(|span| {
                let offset = usize::from(span == &inside);
                input.span(SourceRange::new(offset, offset))
            })
            .unwrap();
        let mapped = serde_json::to_value(mapped).unwrap();
        let row = &mapped["diagnostics"][0]["diagnostic"];
        let start = serde_json::to_value(input.start_span()).unwrap();
        let end = serde_json::to_value(input.end_span()).unwrap();
        assert_eq!(row["span"], end);
        assert_eq!(row["labels"][0]["span"], end);
        assert_eq!(row["suggestions"][0]["edits"][0]["span"], end);
        assert_eq!(row["suggestions"][0]["edits"][1]["span"], start);
        let original = serde_json::to_value(report()).unwrap();
        let diagnostic = &original["diagnostics"][0]["diagnostic"];
        assert_eq!(diagnostic["span"], serde_json::to_value(inside).unwrap());
        assert_eq!(
            diagnostic["suggestions"][0]["edits"][1]["span"],
            serde_json::to_value(outside).unwrap()
        );
    }

    #[test]
    fn diagnostic_json_preserves_complete_graph_and_exact_source_revision() {
        let id = SourceDocumentId::try_new("arcweft-project://diagnostic/main.arcw").unwrap();
        let document =
            SourceDocument::try_new(id.clone(), SourceName::path("main.arcw"), "αbeta").unwrap();
        let primary = document.span(SourceRange::new(0, 2)).unwrap();
        let secondary = document.span(SourceRange::new(2, 6)).unwrap();
        let diagnostic = Diagnostic::new(DiagnosticSeverity::Hint, "complete typed diagnostic")
            .with_code("test.exact_source")
            .with_label(DiagnosticLabel::primary(
                primary.clone(),
                Some("primary label".to_owned()),
            ))
            .with_label(DiagnosticLabel::secondary(
                secondary.clone(),
                Some("related label".to_owned()),
            ))
            .with_note("first witness")
            .with_note("second witness")
            .with_suggestion(
                DiagnosticSuggestion::new(
                    "edit both spans",
                    DiagnosticApplicability::HasPlaceholders,
                )
                .with_edit(SourceEdit::new(primary, "λ"))
                .with_edit(SourceEdit::new(secondary, "next")),
            )
            .with_command(
                DiagnosticCommand::new(
                    DiagnosticCommandKind::Inspect,
                    "test.exact",
                    "Inspect exact source",
                )
                .with_argument("owner"),
            );
        let json = serde_json::to_value(&diagnostic).unwrap();
        assert_eq!(json["severity"], "hint");
        assert_eq!(json["code"], "test.exact_source");
        assert_eq!(json["message"], diagnostic.message());
        assert_eq!(json["notes"], serde_json::json!(diagnostic.notes()));
        assert_eq!(json["labels"][0]["style"], "primary");
        assert_eq!(
            json["labels"][0]["message"],
            diagnostic.labels()[0].message().unwrap()
        );
        assert_eq!(json["labels"][1]["style"], "secondary");
        assert_eq!(
            json["labels"][1]["message"],
            diagnostic.labels()[1].message().unwrap()
        );
        assert_eq!(json["suggestions"][0]["applicability"], "has_placeholders");
        assert_eq!(json["suggestions"][0]["edits"][0]["replacement"], "λ");
        assert_eq!(json["suggestions"][0]["edits"][1]["replacement"], "next");
        assert_eq!(json["commands"][0]["id"], "test.exact");
        assert_eq!(json["commands"][0]["kind"], "inspect");
        assert_eq!(
            json["commands"][0]["arguments"],
            serde_json::json!(["owner"])
        );
        let other = SourceDocument::try_new(id, SourceName::path("main.arcw"), "γbeta").unwrap();
        for value in [
            &json["span"],
            &json["labels"][0]["span"],
            &json["labels"][1]["span"],
            &json["suggestions"][0]["edits"][0]["span"],
            &json["suggestions"][0]["edits"][1]["span"],
        ] {
            let span: arcweft_source::SourceCoordinate =
                serde_json::from_value(value.clone()).unwrap();
            span.resolve(&document).unwrap();
            assert!(matches!(
                span.resolve(&other),
                Err(arcweft_source::SourceCoordinateResolveError::WrongRevision { .. })
            ));
        }
    }
}
