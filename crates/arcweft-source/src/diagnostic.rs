use crate::{SourceDocument, SourceSpan, SourceSpanValidationError};
use serde::{Serialize, Serializer};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct DiagnosticCode(String);

impl DiagnosticCode {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticLabelStyle {
    Primary,
    Secondary,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DiagnosticLabel {
    style: DiagnosticLabelStyle,
    span: SourceSpan,
    message: Option<String>,
}

impl DiagnosticLabel {
    pub fn primary(span: SourceSpan, message: impl Into<Option<String>>) -> Self {
        Self {
            style: DiagnosticLabelStyle::Primary,
            span,
            message: message.into(),
        }
    }

    pub fn secondary(span: SourceSpan, message: impl Into<Option<String>>) -> Self {
        Self {
            style: DiagnosticLabelStyle::Secondary,
            span,
            message: message.into(),
        }
    }

    pub const fn style(&self) -> DiagnosticLabelStyle {
        self.style
    }

    pub const fn span(&self) -> &SourceSpan {
        &self.span
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticApplicability {
    MachineApplicable,
    MaybeIncorrect,
    HasPlaceholders,
    Unspecified,
}

impl Serialize for DiagnosticApplicability {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl DiagnosticApplicability {
    /// Stable protocol-facing spelling for this applicability class.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MachineApplicable => "machine_applicable",
            Self::MaybeIncorrect => "maybe_incorrect",
            Self::HasPlaceholders => "has_placeholders",
            Self::Unspecified => "unspecified",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SourceEdit {
    span: SourceSpan,
    replacement: String,
}

impl SourceEdit {
    pub fn new(span: SourceSpan, replacement: impl Into<String>) -> Self {
        Self {
            span,
            replacement: replacement.into(),
        }
    }

    pub const fn span(&self) -> &SourceSpan {
        &self.span
    }

    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    /// Applies this edit to the exact document revision that owns its span.
    pub fn apply(&self, document: &SourceDocument) -> Result<String, SourceSpanValidationError> {
        self.span.validate_for(document)?;
        let range = self.span.range().as_range();
        let mut edited =
            String::with_capacity(document.text().len() - range.len() + self.replacement.len());
        edited.push_str(&document.text()[..range.start]);
        edited.push_str(&self.replacement);
        edited.push_str(&document.text()[range.end..]);
        Ok(edited)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DiagnosticSuggestion {
    message: String,
    applicability: DiagnosticApplicability,
    edits: Vec<SourceEdit>,
}

impl DiagnosticSuggestion {
    pub fn new(message: impl Into<String>, applicability: DiagnosticApplicability) -> Self {
        Self {
            message: message.into(),
            edits: Vec::new(),
            applicability,
        }
    }

    #[must_use]
    pub fn with_edit(mut self, edit: SourceEdit) -> Self {
        self.edits.push(edit);
        self
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn edits(&self) -> &[SourceEdit] {
        &self.edits
    }

    pub const fn applicability(&self) -> DiagnosticApplicability {
        self.applicability
    }
}

/// Intent of a diagnostic command, independent of its host identifier or title.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCommandKind {
    /// Generate or apply a change that addresses the diagnostic.
    Fix,
    /// Show an obligation or navigate to its declaration.
    Inspect,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DiagnosticCommand {
    kind: DiagnosticCommandKind,
    id: String,
    title: String,
    arguments: Vec<String>,
}

impl DiagnosticCommand {
    pub fn new(
        kind: DiagnosticCommandKind,
        id: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            id: id.into(),
            title: title.into(),
            arguments: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_argument(mut self, argument: impl Into<String>) -> Self {
        self.arguments.push(argument.into());
        self
    }

    pub const fn kind(&self) -> DiagnosticCommandKind {
        self.kind
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn arguments(&self) -> &[String] {
        &self.arguments
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Diagnostic {
    severity: DiagnosticSeverity,
    code: Option<DiagnosticCode>,
    message: String,
    span: Option<SourceSpan>,
    labels: Vec<DiagnosticLabel>,
    notes: Vec<String>,
    suggestions: Vec<DiagnosticSuggestion>,
    commands: Vec<DiagnosticCommand>,
}

impl Diagnostic {
    pub fn new(severity: DiagnosticSeverity, message: impl Into<String>) -> Self {
        Self {
            severity,
            code: None,
            message: message.into(),
            span: None,
            labels: Vec::new(),
            notes: Vec::new(),
            suggestions: Vec::new(),
            commands: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(DiagnosticCode::new(code));
        self
    }

    #[must_use]
    pub fn with_span(mut self, span: SourceSpan) -> Self {
        self.span = Some(span);
        self
    }

    #[must_use]
    pub fn with_label(mut self, label: DiagnosticLabel) -> Self {
        if label.style == DiagnosticLabelStyle::Primary && self.span.is_none() {
            self.span = Some(label.span.clone());
        }
        self.labels.push(label);
        self
    }

    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    #[must_use]
    pub fn with_suggestion(mut self, suggestion: DiagnosticSuggestion) -> Self {
        self.suggestions.push(suggestion);
        self
    }

    #[must_use]
    pub fn with_command(mut self, command: DiagnosticCommand) -> Self {
        self.commands.push(command);
        self
    }

    /// Translate every location as a unit, including all suggested edits.
    /// Failure discards the partial translation. For example, a generated
    /// label must never be published against an unrelated editor document.
    pub fn try_map_spans<E>(
        mut self,
        mut map: impl FnMut(&SourceSpan) -> Result<SourceSpan, E>,
    ) -> Result<Self, E> {
        self.span = self.span.as_ref().map(&mut map).transpose()?;
        for label in &mut self.labels {
            label.span = map(&label.span)?;
        }
        for suggestion in &mut self.suggestions {
            for edit in &mut suggestion.edits {
                edit.span = map(&edit.span)?;
            }
        }
        Ok(self)
    }

    pub const fn severity(&self) -> DiagnosticSeverity {
        self.severity
    }

    pub const fn code(&self) -> Option<&DiagnosticCode> {
        self.code.as_ref()
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub const fn span(&self) -> Option<&SourceSpan> {
        self.span.as_ref()
    }

    pub fn labels(&self) -> &[DiagnosticLabel] {
        &self.labels
    }

    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    pub fn suggestions(&self) -> &[DiagnosticSuggestion] {
        &self.suggestions
    }

    pub fn commands(&self) -> &[DiagnosticCommand] {
        &self.commands
    }

    /// Verifies that every span belongs to the exact supplied document revision.
    pub fn validate_source(
        &self,
        document: &SourceDocument,
    ) -> Result<(), SourceSpanValidationError> {
        self.span
            .iter()
            .chain(self.labels.iter().map(DiagnosticLabel::span))
            .chain(
                self.suggestions
                    .iter()
                    .flat_map(DiagnosticSuggestion::edits)
                    .map(SourceEdit::span),
            )
            .try_for_each(|span| span.validate_for(document))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DiagnosticBag {
    diagnostics: Vec<Diagnostic>,
}

impl DiagnosticBag {
    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Diagnostic> {
        self.diagnostics.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
    }
}

impl<'a> IntoIterator for &'a DiagnosticBag {
    type IntoIter = std::slice::Iter<'a, Diagnostic>;
    type Item = &'a Diagnostic;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Diagnostic, DiagnosticApplicability, DiagnosticBag, DiagnosticCommand,
        DiagnosticCommandKind, DiagnosticLabel, DiagnosticSeverity, DiagnosticSuggestion,
        SourceEdit,
    };
    use crate::{
        SourceDocument, SourceDocumentId, SourceName, SourceRange, SourceSpanValidationError,
    };

    #[test]
    fn diagnostic_applicability_has_stable_protocol_spellings() {
        assert_eq!(
            DiagnosticApplicability::MachineApplicable.as_str(),
            "machine_applicable"
        );
        assert_eq!(
            DiagnosticApplicability::MaybeIncorrect.as_str(),
            "maybe_incorrect"
        );
        assert_eq!(
            DiagnosticApplicability::HasPlaceholders.as_str(),
            "has_placeholders"
        );
        assert_eq!(DiagnosticApplicability::Unspecified.as_str(), "unspecified");
    }

    #[test]
    fn diagnostic_mapping_moves_labels_and_suggested_edits_to_one_revision() {
        let id = SourceDocumentId::try_new("arcweft-test://diagnostic/span").unwrap();
        let text = "猫と犬";
        let original = SourceDocument::try_new(id.clone(), SourceName::Generated, text).unwrap();
        let primary = original.span(SourceRange::new(0, "猫".len())).unwrap();
        let insertion = original
            .span(SourceRange::new("猫と".len(), "猫と".len()))
            .unwrap();
        let mut bag = DiagnosticBag::default();
        bag.push(
            Diagnostic::new(DiagnosticSeverity::Warning, "check")
                .with_code("sample")
                .with_label(DiagnosticLabel::primary(primary, None))
                .with_note("context")
                .with_suggestion(
                    DiagnosticSuggestion::new("insert", DiagnosticApplicability::MachineApplicable)
                        .with_edit(SourceEdit::new(insertion, "子")),
                )
                .with_command(
                    DiagnosticCommand::new(DiagnosticCommandKind::Inspect, "open", "Open")
                        .with_argument("item"),
                ),
        );
        let diagnostic = bag.iter().next().unwrap();
        assert_eq!(diagnostic.validate_source(&original), Ok(()));
        let edit = &diagnostic.suggestions()[0].edits()[0];
        assert_eq!(edit.apply(&original).unwrap(), "猫と子犬");
        let prefix = "🐾 ";
        let current =
            SourceDocument::try_new(id, SourceName::Generated, format!("{prefix}{text}")).unwrap();
        let stale = SourceSpanValidationError::WrongRevision {
            expected: current.identity().revision(),
            actual: original.identity().revision(),
        };
        assert_eq!(edit.apply(&current).unwrap_err(), stale);
        assert_eq!(diagnostic.validate_source(&current).unwrap_err(), stale);

        let mapped = diagnostic
            .clone()
            .try_map_spans(|span| {
                let range = span.range();
                current.span(SourceRange::new(
                    prefix.len() + range.start(),
                    prefix.len() + range.end(),
                ))
            })
            .unwrap();
        assert_eq!(mapped.validate_source(&current), Ok(()));
        let label = mapped.labels()[0].span();
        assert_eq!(mapped.span(), Some(label));
        assert_eq!(&current.text()[label.range().as_range()], "猫");
        let [suggestion] = mapped.suggestions() else {
            panic!("the edit must survive remapping");
        };
        assert_eq!(
            suggestion.applicability(),
            DiagnosticApplicability::MachineApplicable
        );
        assert_eq!(
            suggestion.edits()[0].apply(&current).unwrap(),
            "🐾 猫と子犬"
        );
        let restored = mapped
            .clone()
            .try_map_spans(|span| {
                let range = span.range();
                original.span(SourceRange::new(
                    range.start() - prefix.len(),
                    range.end() - prefix.len(),
                ))
            })
            .unwrap();
        assert_eq!(restored, *diagnostic);
        assert_eq!(
            mapped
                .clone()
                .try_map_spans(|span| {
                    if span.range().is_empty() {
                        Err(span.range())
                    } else {
                        Ok(span.clone())
                    }
                })
                .unwrap_err(),
            suggestion.edits()[0].span().range()
        );
    }
}
