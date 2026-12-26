use lsp_server::Notification;
use lsp_types::notification::{DidChangeTextDocument, Notification as _};
use lsp_types::{
    ClientCapabilities, CodeActionKind, CodeActionOrCommand, DidChangeTextDocumentParams,
    DocumentChanges, InitializeParams, OneOf, Position, Range, TextDocumentContentChangeEvent, Uri,
    VersionedTextDocumentIdentifier, WorkspaceClientCapabilities, WorkspaceEditClientCapabilities,
};

use super::ArcweftLspSession;
use super::tests::{action_request, open_text};
use crate::config::LspConfig;

fn change_text(uri: &Uri, version: i32, text: &str) -> Notification {
    Notification::new(
        DidChangeTextDocument::METHOD.to_owned(),
        DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: uri.clone(),
                version,
            },
            content_changes: vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: text.into(),
            }],
        },
    )
}

#[test]
fn conditional_recovery_stays_in_the_source_lease_across_lsp_edits() {
    use arcweft_lang_syntax::incremental::ParseStatus;

    let uri = "file:///conditional-recovery.arcw".parse::<Uri>().unwrap();
    let mut session = ArcweftLspSession::new(&LspConfig::default());
    let valid = "pub character alice { display = \"Alice\" }\nfn speak() -> Unit { alice()[|[夢](ゆめ)]; () }\n";
    open_text(&mut session, uri.clone(), valid);
    let initial = session.documents.get(&uri).unwrap().parsed_source().clone();
    assert_eq!(initial.status(), ParseStatus::Conditional);
    assert!(initial.diagnostics().is_empty());
    assert!(
        initial.syntax_stats().diagnostic_identities() > 0,
        "the rejected candidate's source diagnostics remain retained"
    );

    for (version, text, expected) in [
        (
            2,
            "fn broken() -> Unit { let value = |_ trailing| 0; () }\n",
            ParseStatus::Recovered,
        ),
        (3, valid, ParseStatus::Conditional),
    ] {
        let notifications = session
            .handle_notification(change_text(&uri, version, text))
            .unwrap();
        let current = session.documents.get(&uri).unwrap().parsed_source();
        assert_eq!(current.status(), expected);
        assert!(!current.is_same_snapshot(&initial));
        assert_eq!(
            current.diagnostics().is_empty(),
            expected == ParseStatus::Conditional
        );
        let published = notifications
            .iter()
            .find(|notification| notification.method == "textDocument/publishDiagnostics")
            .expect("diagnostics publication");
        let diagnostics: lsp_types::PublishDiagnosticsParams =
            serde_json::from_value(published.params.clone()).unwrap();
        let has_pattern_error = diagnostics.diagnostics.iter().any(|diagnostic| matches!(diagnostic.code.as_ref(), Some(lsp_types::NumberOrString::String(code)) if code == "syntax.pattern.unexpected_trailing_input"));
        assert_eq!(has_pattern_error, expected == ParseStatus::Recovered);
    }
    assert_eq!(initial.status(), ParseStatus::Conditional);
    assert!(initial.diagnostics().is_empty());
}

#[test]
fn missing_close_quick_fix_follows_the_current_document_version() {
    let uri = "file:///comment.arcw".parse::<Uri>().unwrap();
    let mut session = ArcweftLspSession::new(&LspConfig::default());
    session.initialize(&InitializeParams {
        capabilities: ClientCapabilities {
            workspace: Some(WorkspaceClientCapabilities {
                workspace_edit: Some(WorkspaceEditClientCapabilities {
                    document_changes: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    });
    let original = "fn id(n: i64) -> i64 { n }\r/* あ🍀";
    let changed = original.replace("あ🍀", "🍀あ");
    open_text(&mut session, uri.clone(), original);
    let eof = Position::new(1, 6);
    let mut request = action_request(&uri, Range::new(eof, eof), CodeActionKind::QUICKFIX);
    for (version, text) in [(1, original), (2, changed.as_str())] {
        if version > 1 {
            session
                .handle_notification(change_text(&uri, version, text))
                .unwrap();
        }
        let actions = session.code_actions(&request);
        let [CodeActionOrCommand::CodeAction(action)] = actions.as_slice() else {
            panic!("one EOF insertion: {actions:?}")
        };
        let [diagnostic] = action.diagnostics.as_deref().unwrap() else {
            panic!("one comment diagnostic")
        };
        assert_eq!(diagnostic.range, request.range);
        let related = diagnostic.related_information.as_deref().unwrap();
        assert!(related.iter().all(|info| info.location.uri == uri));
        assert!(related.iter().any(
            |info| info.location.range == Range::new(Position::new(1, 0), Position::new(1, 2))
        ));
        let workspace = action.edit.as_ref().unwrap();
        assert!(workspace.changes.is_none());
        let Some(DocumentChanges::Edits(documents)) = &workspace.document_changes else {
            panic!("versioned edits")
        };
        let [document] = documents.as_slice() else {
            panic!("one document")
        };
        assert_eq!(document.text_document.uri, uri);
        assert_eq!(document.text_document.version, Some(version));
        let [OneOf::Left(edit)] = document.edits.as_slice() else {
            panic!("one plain text edit")
        };
        assert_eq!(edit.range, request.range);
        assert_eq!(edit.new_text, "*/");
        let index = session.documents.get(&uri).unwrap().line_index();
        assert_eq!(
            index.try_byte_offset_from_position(edit.range.start),
            Ok(text.len())
        );
        assert!(
            session
                .code_actions(&action_request(
                    &uri,
                    Range::default(),
                    CodeActionKind::QUICKFIX
                ))
                .is_empty()
        );
        assert!(
            session
                .code_actions(&action_request(
                    &uri,
                    request.range,
                    CodeActionKind::REFACTOR
                ))
                .is_empty()
        );
        request.context.diagnostics = vec![diagnostic.clone()];
        if version == 2 {
            session
                .handle_notification(change_text(&uri, 3, &format!("{text}{}", edit.new_text)))
                .unwrap();
        }
    }
    assert!(
        session
            .documents
            .get(&uri)
            .unwrap()
            .parsed_source()
            .diagnostics()
            .is_empty()
    );
    assert!(session.code_actions(&request).is_empty());
}
