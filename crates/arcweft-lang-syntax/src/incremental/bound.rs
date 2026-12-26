//! Immutable data owned by one source-bound parsed snapshot.

use std::sync::Arc;

use arcweft_source::{
    Diagnostic, DiagnosticLabel, DiagnosticSeverity, DiagnosticSuggestion, SourceDocument,
    SourceSpan, SourceSpanError,
};

use crate::attachment::{SyntaxSnapshotData, SyntaxSnapshotId};
use crate::grammar::budget::SyntaxParseStats;
use crate::grammar::build::GrammarBuild;
use crate::grammar::event::PendingSyntaxDiagnostic;

use super::ParseStatus;

/// Data shared by every cheap clone of one accepted parsed source.
#[derive(Clone, Debug)]
pub(crate) struct ParsedSourceData {
    syntax: Arc<SyntaxSnapshotData>,
    document: Arc<SourceDocument>,
    diagnostics: Arc<[SyntaxDiagnostic]>,
    status: ParseStatus,
    stats: SyntaxParseStats,
}

/// Recoverable grammar diagnostic bound to one immutable source revision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxDiagnostic {
    code: &'static str,
    primary: SourceSpan,
    related: Option<SourceSpan>,
    related_message: Option<String>,
    expected: Box<[String]>,
    suggestions: Box<[DiagnosticSuggestion]>,
    message: String,
}

impl ParsedSourceData {
    /// Binds a successfully attached snapshot to the diagnostics produced by
    /// the same grammar event transaction.
    pub(crate) fn try_new(
        syntax: Arc<SyntaxSnapshotData>,
        build: &GrammarBuild,
    ) -> Result<Self, SourceSpanError> {
        let diagnostics = build
            .diagnostics()
            .iter()
            .map(|diagnostic| SyntaxDiagnostic::bind(syntax.document(), diagnostic))
            .collect::<Result<Vec<_>, _>>()?;
        let document = Arc::clone(syntax.document());
        let data = Self {
            syntax,
            document,
            diagnostics: diagnostics.into(),
            status: build.recovery_status(),
            stats: build.stats(),
        };
        debug_assert!(
            data.stats.matches_publication(
                data.document.text().len(),
                build.diagnostic_identity_count()
            ),
            "validated grammar statistics must match publication",
        );
        Ok(data)
    }

    pub(crate) fn snapshot_id(&self) -> &SyntaxSnapshotId {
        self.syntax.snapshot_id()
    }

    pub(crate) const fn document(&self) -> &Arc<SourceDocument> {
        &self.document
    }

    pub(crate) const fn syntax(&self) -> &Arc<SyntaxSnapshotData> {
        &self.syntax
    }

    pub(crate) fn diagnostics(&self) -> &[SyntaxDiagnostic] {
        &self.diagnostics
    }

    pub(crate) const fn status(&self) -> ParseStatus {
        self.status
    }

    pub(crate) const fn stats(&self) -> SyntaxParseStats {
        self.stats
    }
}

impl SyntaxDiagnostic {
    pub(crate) fn bind(
        document: &SourceDocument,
        diagnostic: &PendingSyntaxDiagnostic,
    ) -> Result<Self, SourceSpanError> {
        Ok(Self {
            code: diagnostic.code(),
            primary: document.span(diagnostic.range())?,
            related: diagnostic
                .related_range()
                .map(|range| document.span(range))
                .transpose()?,
            related_message: diagnostic.related_message().map(str::to_owned),
            expected: diagnostic.expected().to_vec().into_boxed_slice(),
            suggestions: diagnostic
                .suggestions()
                .iter()
                .map(|suggestion| {
                    suggestion.edits().iter().try_fold(
                        DiagnosticSuggestion::new(suggestion.message(), suggestion.applicability()),
                        |bound, edit| {
                            Ok(bound.with_edit(arcweft_source::SourceEdit::new(
                                document.span(edit.range())?,
                                edit.replacement(),
                            )))
                        },
                    )
                })
                .collect::<Result<Vec<_>, SourceSpanError>>()?
                .into_boxed_slice(),
            message: diagnostic.message().to_owned(),
        })
    }

    /// Stable diagnostic code emitted by the attached grammar transaction.
    pub const fn code(&self) -> &'static str {
        self.code
    }

    /// Primary span in the exact immutable source revision.
    pub const fn primary(&self) -> &SourceSpan {
        &self.primary
    }

    /// Optional related span in the same immutable source revision.
    pub const fn related(&self) -> Option<&SourceSpan> {
        self.related.as_ref()
    }

    /// The optional label attached to the related source location.
    pub fn related_message(&self) -> Option<&str> {
        self.related_message.as_deref()
    }

    /// Grammar alternatives retained before any human-readable formatting.
    pub fn expected(&self) -> &[String] {
        &self.expected
    }

    /// Suggestions and edits bound to the same source revision as the diagnostic.
    pub fn suggestions(&self) -> &[DiagnosticSuggestion] {
        &self.suggestions
    }

    /// Human-readable diagnostic detail; never an identity key.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Builds the complete generic recovery diagnostic retained by this snapshot.
    pub fn diagnostic(&self) -> Diagnostic {
        let mut diagnostic = Diagnostic::new(DiagnosticSeverity::Error, self.message.clone())
            .with_code(self.code)
            .with_label(DiagnosticLabel::primary(self.primary.clone(), None));
        if let Some(related) = &self.related {
            diagnostic = diagnostic.with_label(DiagnosticLabel::secondary(
                related.clone(),
                self.related_message.clone(),
            ));
        }
        if !self.expected.is_empty() {
            diagnostic = diagnostic.with_note(format!("expected: {}", self.expected.join(", ")));
        }
        self.suggestions
            .iter()
            .cloned()
            .fold(diagnostic, Diagnostic::with_suggestion)
    }
}
