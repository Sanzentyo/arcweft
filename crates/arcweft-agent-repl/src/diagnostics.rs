//! Typed Agent projections for parser and shared source diagnostics.

use crate::{ReplParseCoordinateSpace, ReplTransactionError};
use arcweft_agent_protocol::ids::{AgentRunId, SessionId, StableHash};
use arcweft_core::effect::{RuntimeArtifactFingerprint, RuntimeAssertionFailure};
use arcweft_debug_model::diagnostic::DebugDiagnostic;
use arcweft_lang_syntax::incremental::SyntaxDiagnostic;
use arcweft_source::{
    Diagnostic, DiagnosticLabelStyle, DiagnosticSeverity, SourceDocument, SourceRange, SourceSpan,
    SourceSpanError, SourceSpanValidationError,
};
use arcweft_tooling::runtime_diagnostic::RuntimeAssertionDiagnostic;
use serde_json::{Value, json};
use thiserror::Error;

/// Revision-validating adapter for shared source diagnostics.
pub struct AgentDiagnosticProjector<'a> {
    document: &'a SourceDocument,
}

/// One shared diagnostic validated for source-local Agent projection.
pub struct AgentDiagnosticProjection<'a> {
    diagnostic: &'a Diagnostic,
}

/// Source-local projection of one typed parser diagnostic.
pub struct AgentSyntaxDiagnosticProjection<'a> {
    diagnostic: &'a SyntaxDiagnostic,
    source_base: usize,
    coordinate_space: ReplParseCoordinateSpace,
}

/// Debug-record metadata supplied by the Agent/debug session owner.
///
/// This context identifies the existing debug program/record and Agent run
/// only. The runtime-plan artifact fingerprint is supplied separately and
/// retained in the typed failure payload. This context never owns a HIR
/// statement, syntax node, assertion condition index, or runtime-plan session
/// identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeAssertionDebugContext {
    diagnostic_id: String,
    program_hash: Option<StableHash>,
    session_id: Option<SessionId>,
    run_id: Option<AgentRunId>,
    sequence: Option<u64>,
    created_unix_ms: i64,
}

impl RuntimeAssertionDebugContext {
    #[must_use]
    pub fn new(
        diagnostic_id: impl Into<String>,
        program_hash: Option<StableHash>,
        session_id: Option<SessionId>,
        run_id: Option<AgentRunId>,
        sequence: Option<u64>,
        created_unix_ms: i64,
    ) -> Self {
        Self {
            diagnostic_id: diagnostic_id.into(),
            program_hash,
            session_id,
            run_id,
            sequence,
            created_unix_ms,
        }
    }
}

/// Failure to bind a diagnostic to a source-local coordinate mapping.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum AgentSourceProjectionError {
    /// A diagnostic range is invalid for the supplied synthetic document bytes.
    #[error(transparent)]
    InvalidSpan(#[from] SourceSpanError),
    /// A bound diagnostic belongs to a different immutable source identity.
    #[error(transparent)]
    InvalidSource(#[from] SourceSpanValidationError),
    /// The mapped synthetic slice differs from the exact authored source.
    #[error("synthetic source mapping does not contain the exact authored source bytes")]
    SourceTextMismatch,
    /// A diagnostic range lies outside the validated authored-source mapping.
    #[error(
        "diagnostic range [{start},{end}) lies outside mapped source [{mapped_start},{mapped_end})"
    )]
    OutsideMappedSource {
        start: usize,
        end: usize,
        mapped_start: usize,
        mapped_end: usize,
    },
}

impl<'a> AgentDiagnosticProjector<'a> {
    /// Binds shared projections to one exact source document revision.
    pub const fn new(document: &'a SourceDocument) -> Self {
        Self { document }
    }

    /// Validates and retains one shared diagnostic for Agent projection.
    pub fn project<'diagnostic>(
        &self,
        diagnostic: &'diagnostic Diagnostic,
    ) -> Result<AgentDiagnosticProjection<'diagnostic>, SourceSpanValidationError> {
        diagnostic.validate_source(self.document)?;
        Ok(AgentDiagnosticProjection { diagnostic })
    }
}

impl AgentDiagnosticProjection<'_> {
    /// Structured Agent JSON using explicit source-local UTF-8 byte coordinates.
    #[must_use]
    pub fn json(&self) -> Value {
        let diagnostic = self.diagnostic;
        json!({
            "code": diagnostic.code().map(arcweft_source::DiagnosticCode::as_str),
            "message": diagnostic.message(),
            "range": primary_span(diagnostic).map(|span| {
                json!({
                    "coordinate_space": "source_utf8_bytes",
                    "start": span.range().start(),
                    "end": span.range().end(),
                })
            }),
            "labels": diagnostic.labels().iter().map(|label| {
                json!({
                    "style": diagnostic_label_style_name(label.style()),
                    "message": label.message(),
                    "range": {
                        "coordinate_space": "source_utf8_bytes",
                        "start": label.span().range().start(),
                        "end": label.span().range().end(),
                    },
                })
            }).collect::<Vec<_>>(),
            "notes": diagnostic.notes(),
            "recovery": recovery_json(diagnostic.suggestions(), |span| json!({
                "coordinate_space": ReplParseCoordinateSpace::SourceUtf8Bytes.as_str(),
                "start": span.range().start(),
                "end": span.range().end(),
            })),
        })
    }

    /// Human Agent rendering without parsing code or message text.
    #[must_use]
    pub fn human(&self) -> String {
        let diagnostic = self.diagnostic;
        let code = diagnostic
            .code()
            .map_or("unclassified", arcweft_source::DiagnosticCode::as_str);
        let mut lines = vec![primary_span(diagnostic).map_or_else(
            || {
                format!(
                    "{}[{code}]: {}",
                    severity_name(diagnostic.severity()),
                    diagnostic.message()
                )
            },
            |span| {
                format!(
                    "{}[{code}] source_utf8_bytes {}..{}: {}",
                    severity_name(diagnostic.severity()),
                    span.range().start(),
                    span.range().end(),
                    diagnostic.message()
                )
            },
        )];
        lines.extend(
            diagnostic
                .labels()
                .iter()
                .filter(|label| label.style() == DiagnosticLabelStyle::Secondary)
                .map(|label| {
                    let range = label.span().range();
                    label.message().map_or_else(
                        || {
                            format!(
                                "related source_utf8_bytes {}..{}",
                                range.start(),
                                range.end()
                            )
                        },
                        |message| {
                            format!(
                                "related source_utf8_bytes {}..{}: {message}",
                                range.start(),
                                range.end()
                            )
                        },
                    )
                }),
        );
        lines.extend(
            diagnostic
                .notes()
                .iter()
                .map(|note| format!("note: {note}")),
        );
        for suggestion in diagnostic.suggestions() {
            lines.push(format!(
                "help[{}]: {}",
                suggestion.applicability().as_str(),
                suggestion.message()
            ));
            lines.extend(suggestion.edits().iter().map(|edit| {
                format!(
                    "edit source_utf8_bytes {}..{}: {:?}",
                    edit.span().range().start(),
                    edit.span().range().end(),
                    edit.replacement()
                )
            }));
        }
        lines.join("\n")
    }
}

/// Projects one shared runtime-assertion diagnostic into the existing debug
/// diagnostic record.
///
/// Persisted identity remains the typed core artifact fingerprint and failure
/// payload. Source labels are presentation evidence only. The session-only
/// identity carried by `RuntimeAssertionDiagnostic` is deliberately not copied
/// into the debug payload, so the record cannot claim a `StmtId`, HIR snapshot,
/// assertion mode, or condition index after reload.
#[must_use]
pub fn project_runtime_assertion_debug_diagnostic(
    context: RuntimeAssertionDebugContext,
    artifact: RuntimeArtifactFingerprint,
    failure: &RuntimeAssertionFailure,
    diagnostic: &RuntimeAssertionDiagnostic,
) -> DebugDiagnostic {
    let primary = diagnostic.primary();
    let source_path = primary.map(|label| label.span().source().id().as_str().to_owned());
    let start_byte = primary.map(|label| source_offset(label.span().range().start()));
    let end_byte = primary.map(|label| source_offset(label.span().range().end()));
    let primary_evidence = primary.map(|label| runtime_assertion_debug_label("primary", label));
    let secondary_evidence = diagnostic
        .secondary()
        .iter()
        .map(|label| runtime_assertion_debug_label("secondary", label))
        .collect::<Vec<_>>();

    DebugDiagnostic {
        diagnostic_id: context.diagnostic_id,
        program_hash: context.program_hash,
        session_id: context.session_id,
        run_id: context.run_id,
        sequence: context.sequence,
        code: Some(diagnostic.code().to_owned()),
        severity: "error".to_owned(),
        phase: "runtime".to_owned(),
        message: diagnostic.message().to_owned(),
        source_path,
        start_byte,
        end_byte,
        related_ids: Vec::new(),
        payload: json!({
            "artifact_fingerprint": artifact,
            "failure": failure,
            "source_evidence": {
                "primary": primary_evidence,
                "secondary": secondary_evidence,
            },
        }),
        created_unix_ms: context.created_unix_ms,
    }
}

fn runtime_assertion_debug_label(
    role: &'static str,
    label: &arcweft_tooling::runtime_diagnostic::RuntimeDiagnosticLabel,
) -> Value {
    let span = label.span();
    json!({
        "role": role,
        "source_id": span.source().id().as_str(),
        "source_revision": span.source().revision().to_hex(),
        "source_len": span.source().source_len(),
        "start_byte": source_offset(span.range().start()),
        "end_byte": source_offset(span.range().end()),
        "message": label.message(),
    })
}

fn source_offset(offset: usize) -> u64 {
    u64::try_from(offset).expect("validated source offsets fit their u64 document length")
}

const fn diagnostic_label_style_name(style: DiagnosticLabelStyle) -> &'static str {
    match style {
        DiagnosticLabelStyle::Primary => "primary",
        DiagnosticLabelStyle::Secondary => "secondary",
    }
}

fn recovery_json(
    suggestions: &[arcweft_source::DiagnosticSuggestion],
    range: impl Fn(&SourceSpan) -> Value,
) -> Vec<Value> {
    suggestions
        .iter()
        .map(|suggestion| {
            json!({
                "message": suggestion.message(),
                "applicability": suggestion.applicability().as_str(),
                "edits": suggestion.edits().iter().map(|edit| json!({
                    "range": range(edit.span()),
                    "replacement": edit.replacement(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect()
}

impl ReplTransactionError {
    /// Projects attached diagnostics in their original transaction coordinate space.
    /// No wrapper is removed until an exact source mapping has been validated.
    pub fn parse_diagnostics(
        &self,
    ) -> Option<impl ExactSizeIterator<Item = AgentSyntaxDiagnosticProjection<'_>>> {
        let Self::AttachedParse {
            diagnostics,
            coordinate_space,
        } = self
        else {
            return None;
        };
        Some(AgentSyntaxDiagnosticProjection::attached(
            diagnostics,
            *coordinate_space,
        ))
    }
}

impl<'a> AgentSyntaxDiagnosticProjection<'a> {
    pub(crate) fn attached(
        diagnostics: &'a [SyntaxDiagnostic],
        coordinate_space: ReplParseCoordinateSpace,
    ) -> impl ExactSizeIterator<Item = Self> {
        diagnostics.iter().map(move |diagnostic| Self {
            diagnostic,
            source_base: 0,
            coordinate_space,
        })
    }

    /// Validates an attached diagnostic against its exact authored source.
    pub fn source_local(
        diagnostic: &'a SyntaxDiagnostic,
        document: &SourceDocument,
    ) -> Result<Self, AgentSourceProjectionError> {
        validate_syntax_diagnostic(
            diagnostic,
            document,
            SourceRange::new(0, document.text().len()),
        )?;
        Ok(Self {
            diagnostic,
            source_base: 0,
            coordinate_space: ReplParseCoordinateSpace::SourceUtf8Bytes,
        })
    }

    /// Validates and removes an exact synthetic wrapper around authored source bytes.
    pub fn dewrapped(
        diagnostic: &'a SyntaxDiagnostic,
        synthetic_document: &SourceDocument,
        source_document: &SourceDocument,
        synthetic_source_range: SourceRange,
    ) -> Result<Self, AgentSourceProjectionError> {
        validate_source_mapping(synthetic_document, source_document, synthetic_source_range)?;
        validate_syntax_diagnostic(diagnostic, synthetic_document, synthetic_source_range)?;
        Ok(Self {
            diagnostic,
            source_base: synthetic_source_range.start(),
            coordinate_space: ReplParseCoordinateSpace::SourceUtf8Bytes,
        })
    }

    /// Structured Agent JSON retaining the accepted attached diagnostic identity.
    #[must_use]
    pub fn json(&self) -> Value {
        let diagnostic = self.diagnostic;
        let range = |span: &SourceSpan| {
            let (start, end) = self.local_range(span);
            json!({"coordinate_space": self.coordinate_space.as_str(), "start": start, "end": end})
        };
        json!({
            "kind": "attached_source",
            "code": diagnostic.code(),
            "message": diagnostic.message(),
            "range": range(diagnostic.primary()),
            "related": diagnostic.related().into_iter().map(|related| json!({
                "range": range(related),
                "message": diagnostic.related_message(),
            })).collect::<Vec<_>>(),
            "expected": diagnostic.expected(),
            "found": Value::Null,
            "recovery": recovery_json(diagnostic.suggestions(), range),
        })
    }

    /// Human Agent rendering of the attached diagnostic and exact coordinates.
    #[must_use]
    pub fn human(&self) -> String {
        use std::fmt::Write as _;
        let diagnostic = self.diagnostic;
        let coordinates = self.coordinate_space.as_str();
        let (start, end) = self.local_range(diagnostic.primary());
        let mut text = format!(
            "error[{}] {coordinates} {start}..{end}: {}",
            diagnostic.code(),
            diagnostic.message()
        );
        if let Some(related) = diagnostic.related() {
            let (start, end) = self.local_range(related);
            write!(text, "\nrelated {coordinates} {start}..{end}").unwrap();
            if let Some(label) = diagnostic.related_message() {
                write!(text, ": {label}").unwrap();
            }
        }
        text
    }

    fn local_range(&self, span: &SourceSpan) -> (usize, usize) {
        let range = span.range();
        (
            range.start() - self.source_base,
            range.end() - self.source_base,
        )
    }
}

/// Validated correspondence between one complete cell and its generated
/// controller document. Only offsets wholly within the cell can be translated.
#[derive(Clone, Debug)]
pub struct ReplSourceMapping {
    synthetic: std::sync::Arc<SourceDocument>,
    input: SourceDocument,
    range: SourceRange,
}

impl ReplSourceMapping {
    pub(crate) fn new(
        synthetic: std::sync::Arc<SourceDocument>,
        input: SourceDocument,
        range: SourceRange,
    ) -> Result<Self, AgentSourceProjectionError> {
        validate_source_mapping(&synthetic, &input, range)?;
        Ok(Self {
            synthetic,
            input,
            range,
        })
    }

    pub(crate) const fn range(&self) -> SourceRange {
        self.range
    }

    /// Translate an exact synthetic span, checking both document revisions
    /// and the original UTF-8 byte boundaries.
    pub fn input_span(&self, span: &SourceSpan) -> Result<SourceSpan, AgentSourceProjectionError> {
        span.validate_for(&self.synthetic)?;
        validate_mapped_range(span.range(), self.range)?;
        let offset = self.range.start();
        Ok(self.input.span(SourceRange::new(
            span.range().start() - offset,
            span.range().end() - offset,
        ))?)
    }
}

fn validate_source_mapping(
    synthetic: &SourceDocument,
    input: &SourceDocument,
    range: SourceRange,
) -> Result<(), AgentSourceProjectionError> {
    synthetic.span(range)?;
    if &synthetic.text()[range.as_range()] != input.text() {
        return Err(AgentSourceProjectionError::SourceTextMismatch);
    }
    Ok(())
}

fn validate_syntax_diagnostic(
    diagnostic: &SyntaxDiagnostic,
    document: &SourceDocument,
    mapped: SourceRange,
) -> Result<(), AgentSourceProjectionError> {
    let edits = diagnostic
        .suggestions()
        .iter()
        .flat_map(arcweft_source::DiagnosticSuggestion::edits)
        .map(arcweft_source::SourceEdit::span);
    for span in std::iter::once(diagnostic.primary())
        .chain(diagnostic.related())
        .chain(edits)
    {
        span.validate_for(document)?;
        validate_mapped_range(span.range(), mapped)?;
    }
    Ok(())
}

fn validate_mapped_range(
    range: SourceRange,
    mapped: SourceRange,
) -> Result<(), AgentSourceProjectionError> {
    if range.start() < mapped.start() || range.end() > mapped.end() {
        return Err(AgentSourceProjectionError::OutsideMappedSource {
            start: range.start(),
            end: range.end(),
            mapped_start: mapped.start(),
            mapped_end: mapped.end(),
        });
    }
    Ok(())
}

fn primary_span(diagnostic: &Diagnostic) -> Option<&SourceSpan> {
    diagnostic.span().or_else(|| {
        diagnostic
            .labels()
            .first()
            .map(arcweft_source::DiagnosticLabel::span)
    })
}

const fn severity_name(severity: DiagnosticSeverity) -> &'static str {
    match severity {
        DiagnosticSeverity::Error => "error",
        DiagnosticSeverity::Warning => "warning",
        DiagnosticSeverity::Info => "info",
        DiagnosticSeverity::Hint => "hint",
    }
}

#[cfg(test)]
mod tests {
    use arcweft_core::effect::{
        RuntimeArtifactFingerprint, RuntimeAssertion, RuntimeAssertionFailure,
        RuntimeAssertionGuardId, RuntimeAssertionProfile,
    };
    use arcweft_lang_syntax::{
        incremental::{ParsedSource, SyntaxDatabase},
        parser::ParseOptions,
    };
    use arcweft_source::{
        Diagnostic, SourceDocument, SourceDocumentId, SourceName, SourceRange,
        SourceSpanValidationError, identity::SourceSnapshotId,
    };
    use arcweft_tooling::runtime_diagnostic::project_persisted_assertion_failure;
    use serde_json::json;
    use std::sync::Arc;

    use super::{
        AgentDiagnosticProjector, AgentSyntaxDiagnosticProjection, RuntimeAssertionDebugContext,
        project_runtime_assertion_debug_diagnostic,
    };

    const SOURCE: &str = "pub view Card() {\n    export part タイトル heading\n    Panel()\n}\n";

    fn document(id: &str, source: &str) -> SourceDocument {
        SourceDocument::try_new(
            SourceDocumentId::try_new(id).expect("fixture source id"),
            SourceName::Generated,
            source,
        )
        .expect("fixture source document")
    }

    fn attached(id: &str, source: &str) -> (Arc<SourceDocument>, ParsedSource) {
        let document = Arc::new(document(id, source));
        let mut syntax = SyntaxDatabase::try_new().expect("fixture syntax database");
        let parsed = syntax
            .parse_initial(
                SourceSnapshotId::initial(document.display_name().clone()),
                Arc::clone(&document),
                ParseOptions::default(),
            )
            .expect("attached fixture source");
        (document, parsed)
    }

    #[test]
    fn syntax_diagnostic_projection_preserves_the_attached_source_payload() {
        let (document, parsed) = attached(
            "arcweft-test://agent-repl/diagnostics/attached-source-payload",
            SOURCE,
        );
        let diagnostic = parsed
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code() == "view::export_part_missing_as")
            .expect("missing-`as` diagnostic");
        let projection = AgentSyntaxDiagnosticProjection::source_local(diagnostic, &document)
            .expect("source-local projection");
        let range = diagnostic.primary().range();

        let json = projection.json();
        assert_eq!(json["kind"], "attached_source");
        assert_eq!(json["code"], diagnostic.code());
        assert_eq!(json["message"], diagnostic.message());
        assert_eq!(
            json["range"],
            json!({
                "coordinate_space": "source_utf8_bytes", "start": range.start(), "end": range.end(),
            })
        );
        assert_eq!(json["expected"], json!(["as public_name"]));
        assert_eq!(json["recovery"][0]["applicability"], "unspecified");
        assert_eq!(json["recovery"][0]["edits"], json!([]));
        assert_eq!(json["related"], json!([]));
    }

    #[test]
    fn syntax_diagnostic_projection_dewraps_an_exact_synthetic_prefix() {
        let prefix = "// synthetic wrapper\n";
        let synthetic_source = format!("{prefix}{SOURCE}");
        let (synthetic_document, parsed) = attached(
            "arcweft-test://agent-repl/diagnostics/synthetic-prefix",
            &synthetic_source,
        );
        let diagnostic = parsed
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code() == "view::export_part_missing_as")
            .expect("wrapped missing-`as` diagnostic");
        let authored = document("arcweft-agent://cell/0", SOURCE);
        let projection = AgentSyntaxDiagnosticProjection::dewrapped(
            diagnostic,
            &synthetic_document,
            &authored,
            SourceRange::new(prefix.len(), synthetic_source.len()),
        )
        .expect("exact wrapper dewrap");
        let primary = diagnostic.primary().range();

        assert_eq!(
            projection.json()["range"],
            json!({
                "coordinate_space": "source_utf8_bytes",
                "start": primary.start() - prefix.len(),
                "end": primary.end() - prefix.len(),
            })
        );
    }

    #[test]
    fn syntax_diagnostic_projection_preserves_and_validates_related_ranges() {
        let source = concat!(
            "character Alice {\n",
            "    display = \"Alice\"\n",
            "    display = \"Other\"\n",
            "}\n",
        );
        let (document, parsed) = attached(
            "arcweft-test://agent-repl/diagnostics/related-ranges",
            source,
        );
        let diagnostic = parsed
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code() == "syntax.character.duplicate_member")
            .expect("duplicate-member diagnostic");
        let projection = AgentSyntaxDiagnosticProjection::source_local(diagnostic, &document)
            .expect("source-local projection");
        let related = &projection.json()["related"][0];
        let first = diagnostic.related().expect("first role source").range();

        assert_eq!(related["range"]["coordinate_space"], "source_utf8_bytes");
        assert_eq!(related["range"]["start"], first.start());
        assert_eq!(related["range"]["end"], first.end());
        assert_eq!(related["message"], json!(diagnostic.related_message()));
        let partial = document
            .text()
            .get(diagnostic.primary().range().as_range())
            .unwrap();
        let authored = self::document("arcweft-agent://cell/duplicate", partial);
        assert!(matches!(
            AgentSyntaxDiagnosticProjection::dewrapped(
                diagnostic,
                &document,
                &authored,
                diagnostic.primary().range()
            ),
            Err(super::AgentSourceProjectionError::OutsideMappedSource { .. })
        ));
    }

    #[test]
    fn syntax_edits_use_the_same_dewrapped_coordinates_as_the_primary_range() {
        let source = "fn value() -> i32 { /* 前 */ 10%3 }";
        let prefix = "// generated context\n";
        let (wrapper, parsed) =
            attached("arcweft-agent://cell/wrapped", &format!("{prefix}{source}"));
        let authored = document("arcweft-agent://cell/original", source);
        let diagnostic = parsed
            .diagnostics()
            .iter()
            .find(|item| item.code() == "syntax.expression.percent_suffix")
            .unwrap();
        let projection = AgentSyntaxDiagnosticProjection::dewrapped(
            diagnostic,
            &wrapper,
            &authored,
            SourceRange::new(prefix.len(), wrapper.text().len()),
        )
        .unwrap()
        .json();
        let edit = &projection["recovery"][0]["edits"][0];
        let percent = source.find('%').unwrap();
        assert_eq!(edit["range"], projection["range"]);
        assert_eq!(edit["range"]["start"], percent);
        assert_eq!(edit["range"]["end"], percent + 1);
        assert_eq!(edit["replacement"], " % ");
        assert_eq!(
            projection["recovery"][0]["applicability"],
            "maybe_incorrect"
        );
    }

    #[test]
    fn runtime_assertion_debug_projection_persists_only_core_identity_and_source_evidence() {
        let source = "flow checks { assert.check(ready) }\n";
        let document = document("arcweft-agent://runtime-assertion/debug", source);
        let condition_start = source.find("ready").expect("condition source");
        let condition_span = document
            .span(SourceRange::new(
                condition_start,
                condition_start + "ready".len(),
            ))
            .expect("condition span");
        let guard = RuntimeAssertionGuardId::try_from_bytes([0x61; 16]).expect("fixture guard");
        let artifact =
            RuntimeArtifactFingerprint::try_from_bytes([0x71; 32]).expect("fixture artifact");
        let failure = RuntimeAssertionFailure::new(RuntimeAssertion::new(
            guard,
            "ready".to_owned(),
            "runtime condition failed".to_owned(),
            RuntimeAssertionProfile::Always,
        ));
        let diagnostic =
            project_persisted_assertion_failure(&failure, Some(condition_span.clone()));

        let projected = project_runtime_assertion_debug_diagnostic(
            RuntimeAssertionDebugContext::new(
                "diagnostic.runtime-assertion.1",
                Some(arcweft_agent_protocol::ids::StableHash::from_blake3_bytes(
                    [0x81; 32],
                )),
                None,
                None,
                Some(3),
                17,
            ),
            artifact,
            &failure,
            &diagnostic,
        );

        assert_eq!(projected.code.as_deref(), Some(diagnostic.code()));
        assert_eq!(projected.phase, "runtime");
        assert_eq!(projected.message, failure.assertion().message());
        assert_eq!(projected.sequence, Some(3));
        assert_eq!(
            projected.start_byte,
            Some(u64::try_from(condition_start).expect("fixture offset fits u64"))
        );
        assert_eq!(
            projected.end_byte,
            Some(u64::try_from(condition_start + "ready".len()).expect("fixture offset fits u64"),)
        );
        assert_eq!(
            projected
                .program_hash
                .as_ref()
                .expect("caller-owned debug program hash")
                .as_str(),
            arcweft_agent_protocol::ids::StableHash::from_blake3_bytes([0x81; 32]).as_str()
        );

        let payload = projected
            .payload
            .as_object()
            .expect("runtime assertion debug payload is an object");
        assert_eq!(payload.len(), 3);
        assert!(payload.contains_key("artifact_fingerprint"));
        assert!(payload.contains_key("failure"));
        assert!(payload.contains_key("source_evidence"));
        let decoded_artifact: RuntimeArtifactFingerprint =
            serde_json::from_value(payload["artifact_fingerprint"].clone())
                .expect("debug payload retains the typed core artifact fingerprint");
        let decoded_failure: RuntimeAssertionFailure =
            serde_json::from_value(payload["failure"].clone())
                .expect("debug payload retains the typed core assertion failure");
        assert_eq!(decoded_artifact, artifact);
        assert_eq!(decoded_failure, failure);

        let evidence = payload["source_evidence"]
            .as_object()
            .expect("typed projection owns source presentation separately");
        assert_eq!(evidence.len(), 2);
        assert_eq!(evidence["primary"]["role"], "primary");
        assert_eq!(
            evidence["primary"]["source_id"],
            condition_span.source().id().as_str()
        );
        assert_eq!(
            evidence["primary"]["start_byte"],
            u64::try_from(condition_start).expect("fixture offset fits u64")
        );
        assert_eq!(
            evidence["primary"]["end_byte"],
            u64::try_from(condition_start + 5).expect("fixture offset fits u64")
        );
        assert_eq!(evidence["secondary"], json!([]));
    }

    #[test]
    fn shared_diagnostic_projection_rejects_stale_diagnostics_and_edits() {
        let id = "arcweft-agent://diagnostic/0";
        let (original, parsed) = attached(id, "fn value() -> i32 { /* 前 */ 10%3 }");
        let diagnostic = parsed
            .diagnostics()
            .iter()
            .find(|item| item.code() == "syntax.expression.percent_suffix")
            .unwrap()
            .diagnostic();
        let [suggestion] = diagnostic.suggestions() else {
            panic!("expected a remainder suggestion");
        };
        let [edit] = suggestion.edits() else {
            panic!("expected a single remainder edit");
        };
        let corrected = edit.apply(&original).unwrap();
        let (current, reparsed) = attached(id, &corrected);
        assert!(
            reparsed.diagnostics().is_empty(),
            "{:?}",
            reparsed.diagnostics()
        );
        let projector = AgentDiagnosticProjector::new(&current);
        let fresh = Diagnostic::new(diagnostic.severity(), diagnostic.message())
            .with_span(current.span(diagnostic.span().unwrap().range()).unwrap());
        assert!(projector.project(&fresh).is_ok());
        let mixed = fresh.with_suggestion(suggestion.clone());
        for stale in [&diagnostic, &mixed] {
            assert!(matches!(
                projector.project(stale),
                Err(SourceSpanValidationError::WrongRevision { expected, actual })
                    if expected == current.identity().revision()
                        && actual == original.identity().revision()
            ));
        }
    }
}
