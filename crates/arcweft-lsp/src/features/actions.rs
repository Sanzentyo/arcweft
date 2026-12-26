use crate::diagnostics::DocumentAnalysis;
use crate::documents::DocumentSnapshot;
use arcweft_source::{DiagnosticApplicability, DiagnosticCommand, DiagnosticSuggestion};
use arcweft_verify_lsp::{code_actions_from_report, diagnostic_action_kind};
use lsp_types::{CodeAction, CodeActionKind, Command, Range, TextEdit, WorkspaceEdit};
use std::collections::HashMap;

impl DocumentSnapshot {
    pub(crate) fn quick_fix(
        &self,
        suggestion: &DiagnosticSuggestion,
        mut edits: Vec<TextEdit>,
    ) -> Option<CodeAction> {
        // One suggestion is atomic. Never publish a partial or ambiguous replacement.
        if edits.is_empty() {
            return None;
        }
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        if edits
            .windows(2)
            .any(|pair| pair[0].range.end > pair[1].range.start)
        {
            return None;
        }
        Some(CodeAction {
            title: suggestion.message().to_owned(),
            kind: Some(CodeActionKind::QUICKFIX),
            edit: Some(WorkspaceEdit::new(HashMap::from([(
                self.uri().clone(),
                edits,
            )]))),
            is_preferred: Some(
                suggestion.applicability() == DiagnosticApplicability::MachineApplicable,
            ),
            ..CodeAction::default()
        })
    }

    pub(crate) fn command_action(&self, command: &DiagnosticCommand) -> CodeAction {
        let arguments = std::iter::once(self.uri().as_str())
            .chain(command.arguments().iter().map(String::as_str))
            .map(serde_json::Value::from)
            .collect();
        CodeAction {
            title: command.title().to_owned(),
            kind: Some(diagnostic_action_kind(command.kind())),
            command: Some(Command {
                title: command.title().to_owned(),
                command: command.id().to_owned(),
                arguments: Some(arguments),
            }),
            ..CodeAction::default()
        }
    }
}

/// Return fixes and commands for diagnostics at the requested selection.
/// A caret can touch either end of an authored span, including EOF insertions.
pub fn actions(analysis: &DocumentAnalysis, selection: Range) -> Vec<CodeAction> {
    if selection.start > selection.end {
        return Vec::new();
    }
    let for_selection = |action: &CodeAction| {
        action.diagnostics.as_ref().is_some_and(|diagnostics| {
            diagnostics.iter().any(|diagnostic| {
                let range = diagnostic.range;
                if selection.start == selection.end || range.start == range.end {
                    selection.start <= range.end && range.start <= selection.end
                } else {
                    selection.start < range.end && range.start < selection.end
                }
            })
        })
    };
    let mut actions = analysis
        .diagnostic_actions()
        .iter()
        .filter(|action| for_selection(action))
        .cloned()
        .collect::<Vec<_>>();
    if let Some(report) = analysis.verification_report() {
        let snapshot = analysis.snapshot();
        actions.extend(
            code_actions_from_report(
                snapshot.uri(),
                snapshot.source_document(),
                report,
                snapshot.line_index(),
            )
            .into_iter()
            .filter(for_selection),
        );
    }
    actions
}

/// A requested kind includes all descendants separated by a dot.
pub(crate) fn requested_kind(action: &CodeAction, only: Option<&[CodeActionKind]>) -> bool {
    only.is_none_or(|kinds| {
        kinds.iter().any(|parent| {
            parent == &CodeActionKind::EMPTY
                || action.kind.as_ref().is_some_and(|kind| {
                    kind.as_str()
                        .strip_prefix(parent.as_str())
                        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('.'))
                })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{positions::PositionEncoding, test_support::TestProject};
    use lsp_types::Position;

    #[test]
    fn verifier_report_actions_are_included_in_code_actions() {
        let project = TestProject::new("lsp-actions");
        project.write_manifest();
        let source = "proof pending() requires true = ()\n\nfn controller() -> Result<Unit, AgentError>\neffects {}\n{\n    Ok(())\n}\n\nentry agent @entry.agent.main {\n    controller = controller\n}\n";
        let (profile, document) = project.open_agent(source, PositionEncoding::Utf16);
        let uri = document.uri();
        let analysis = DocumentAnalysis::analyze_snapshot(&document, &profile);

        let diagnostic = analysis
            .diagnostics()
            .iter()
            .find(|diagnostic| {
                diagnostic.source.as_deref() == Some("arcweft-verify")
                    && diagnostic.code
                        == Some(lsp_types::NumberOrString::String(
                            "proof.pending.body".into(),
                        ))
            })
            .expect("pending proof obligation");
        assert_eq!(diagnostic.range.start, Position::new(0, 0));
        let code_actions = actions(&analysis, diagnostic.range);

        assert!(code_actions.iter().any(|action| {
            action.command.as_ref().is_some_and(|command| {
                matches!(
                    command.command.as_str(),
                    "arcweft.verify.generateProofStub" | "arcweft.verify.showObligation"
                ) && command.arguments.as_ref().is_some_and(|arguments| {
                    arguments.first().is_some_and(|value| value == uri.as_str())
                        && arguments
                            .get(1)
                            .is_some_and(|value| value == "proof.pending.body")
                })
            })
        }));
    }
}
