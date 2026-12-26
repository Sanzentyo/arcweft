use annotate_snippets::{Annotation, AnnotationKind, Group, Level, Patch, Renderer, Snippet};
use arcweft_source::{
    Diagnostic, DiagnosticCommand, DiagnosticLabel, DiagnosticLabelStyle, DiagnosticSeverity,
    SourceDocument, SourceDocumentIdentity, SourceEdit, SourceSpan,
};
use std::io::{self, IsTerminal};

/// Terminal diagnostic renderer for source-backed Arcweft diagnostics.
pub(in crate::app) struct DiagnosticEmitter {
    renderer: Renderer,
}

/// One direct source, or the exact set of revisions used by a linked diagnostic.
pub(in crate::app) enum DiagnosticSource<'a> {
    Direct(&'a SourceDocument),
    Project(&'a arcweft_compiler::project::ProjectCompileDiagnostic),
}

impl DiagnosticEmitter {
    pub(in crate::app) fn stderr() -> Self {
        let styled = io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        if styled {
            Self {
                renderer: Renderer::styled(),
            }
        } else {
            Self::plain()
        }
    }

    pub(in crate::app) fn plain() -> Self {
        Self {
            renderer: Renderer::plain(),
        }
    }

    pub(in crate::app) fn emit(&self, diagnostic: &Diagnostic, source: &DiagnosticSource<'_>) {
        let groups = diagnostic_groups(diagnostic, source);
        eprintln!("{}", self.renderer.render(&groups));
    }

    pub(in crate::app) fn emit_without_source(&self, diagnostic: &Diagnostic) {
        let groups = diagnostic_groups_without_source(diagnostic);
        eprintln!("{}", self.renderer.render(&groups));
    }

    pub(in crate::app) fn emit_all<'a>(
        &self,
        diagnostics: impl IntoIterator<Item = &'a Diagnostic>,
        source: &DiagnosticSource<'_>,
    ) {
        for diagnostic in diagnostics {
            self.emit(diagnostic, source);
        }
    }
}

pub(in crate::app) fn emit_diagnostics(document: &SourceDocument, diagnostics: &[Diagnostic]) {
    let emitter = DiagnosticEmitter::stderr();
    let source = DiagnosticSource::new(document);
    emitter.emit_all(diagnostics, &source);
}

impl<'a> DiagnosticSource<'a> {
    pub(in crate::app) const fn new(document: &'a SourceDocument) -> Self {
        Self::Direct(document)
    }

    fn document_for(&self, identity: &SourceDocumentIdentity) -> Option<&'a SourceDocument> {
        match self {
            Self::Direct(document) => (document.identity() == identity).then_some(*document),
            Self::Project(diagnostic) => diagnostic
                .source_for(identity)
                .map(arcweft_compiler::project::ProjectDiagnosticSource::document),
        }
    }

    fn patch(&self, edit: &SourceEdit) -> Option<Snippet<'a, Patch<'a>>> {
        let document = self.document_for(edit.span().source())?;
        Some(
            Snippet::source(document.text())
                .path(document.display_name().display_name())
                .patch(Patch::new(
                    edit.span().range().as_range(),
                    edit.replacement().to_owned(),
                )),
        )
    }
}

fn diagnostic_groups<'source>(
    diagnostic: &Diagnostic,
    source: &'source DiagnosticSource<'source>,
) -> Vec<Group<'source>> {
    diagnostic_groups_with_optional_source(diagnostic, Some(source))
}

fn diagnostic_groups_without_source(diagnostic: &Diagnostic) -> Vec<Group<'static>> {
    diagnostic_groups_with_optional_source(diagnostic, None)
}

fn diagnostic_groups_with_optional_source<'source>(
    diagnostic: &Diagnostic,
    source: Option<&'source DiagnosticSource<'source>>,
) -> Vec<Group<'source>> {
    let mut groups = Vec::new();
    let mut title = level_for(diagnostic.severity()).primary_title(diagnostic.message().to_owned());
    if let Some(code) = diagnostic.code() {
        title = title.id(code.as_str().to_owned());
    }
    let mut group = Group::with_title(title);
    if let Some(source) = source {
        let labels = diagnostic.labels();
        if labels.is_empty() {
            if let Some(span) = diagnostic.span() {
                if let Some(snippet) = snippet_for_span(source, span) {
                    group = group.element(snippet);
                } else {
                    group = group.element(stale_span_note());
                }
            }
        } else {
            for label in labels {
                if let Some(snippet) = snippet_for_label(source, label) {
                    group = group.element(snippet);
                } else {
                    group = group.element(stale_span_note());
                }
            }
        }
    } else if diagnostic.span().is_some() || !diagnostic.labels().is_empty() {
        group = group.element(
            Level::NOTE.message("source text is unavailable; span labels were omitted".to_owned()),
        );
    }
    for note in diagnostic.notes() {
        group = group.element(Level::NOTE.message(note.to_owned()));
    }
    groups.push(group);

    for suggestion in diagnostic.suggestions() {
        let mut suggestion_group = Group::with_title(
            Level::HELP
                .with_name(Some("help"))
                .secondary_title(suggestion.message().to_owned()),
        );
        if let Some(source) = source {
            for edit in suggestion.edits() {
                if let Some(snippet) = source.patch(edit) {
                    suggestion_group = suggestion_group.element(snippet);
                } else {
                    suggestion_group = suggestion_group.element(stale_span_note());
                }
            }
        } else if !suggestion.edits().is_empty() {
            suggestion_group = suggestion_group.element(
                Level::NOTE.message("source text is unavailable; edit preview omitted".to_owned()),
            );
        }
        groups.push(suggestion_group);
    }
    for command in diagnostic.commands() {
        groups.push(Group::with_title(
            Level::HELP
                .with_name(Some("action"))
                .secondary_title(command_title(command)),
        ));
    }
    groups
}

fn command_title(command: &DiagnosticCommand) -> String {
    let title = format!(
        "Run verifier command `{}`: {}",
        command.id(),
        command.title()
    );
    if command.arguments().is_empty() {
        title
    } else {
        format!("{title} (args: {})", command.arguments().join(", "))
    }
}

fn snippet_for_span<'source>(
    source: &'source DiagnosticSource<'source>,
    span: &SourceSpan,
) -> Option<Snippet<'source, Annotation<'source>>> {
    let document = source.document_for(span.source())?;
    Some(
        Snippet::source(document.text())
            .path(document.display_name().display_name())
            .annotation(AnnotationKind::Primary.span(span.range().as_range())),
    )
}

fn snippet_for_label<'source>(
    source: &'source DiagnosticSource<'source>,
    label: &DiagnosticLabel,
) -> Option<Snippet<'source, Annotation<'source>>> {
    let annotation_kind = match label.style() {
        DiagnosticLabelStyle::Primary => AnnotationKind::Primary,
        DiagnosticLabelStyle::Secondary => AnnotationKind::Context,
    };
    let annotation = annotation_kind.span(label.span().range().as_range());
    let document = source.document_for(label.span().source())?;
    let snippet = Snippet::source(document.text()).path(document.display_name().display_name());
    if let Some(message) = label.message() {
        Some(snippet.annotation(annotation.label(message.to_owned())))
    } else {
        Some(snippet.annotation(annotation))
    }
}

fn stale_span_note() -> annotate_snippets::Message<'static> {
    Level::NOTE.message(
        "diagnostic span belongs to a different source revision; source excerpt was omitted"
            .to_owned(),
    )
}

fn level_for(severity: DiagnosticSeverity) -> Level<'static> {
    match severity {
        DiagnosticSeverity::Error => Level::ERROR,
        DiagnosticSeverity::Warning => Level::WARNING,
        DiagnosticSeverity::Info => Level::INFO,
        DiagnosticSeverity::Hint => Level::HELP.with_name(Some("hint")),
    }
}

#[cfg(test)]
mod tests;
